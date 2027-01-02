//! Loading scripts and running their lifecycle (spec: `script-lifecycle.md`).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use lua::{Lua, Value};

use crate::args::{aligned, b, bytes, flag, int, text};
use crate::object::{Callback, Event, ObjectRef};
use crate::scenario::ScenarioRef;
use crate::train::{self, Train};

/// Longest time step a script is told about, seconds (spec: lifecycle rule 7).
pub const MAX_DT: f64 = 1.0 / 15.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct ScriptId(pub usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptKind {
    /// Engine, coach or wagon script: asks for `Update` with `BeginUpdate`.
    Engine,
    /// Engine simulation: `Setup` once, then `Update` every frame without asking.
    EngineSim,
    /// The scenario's script (`ScenarioScript.luac`).
    Scenario,
    /// Signals, level crossings and scenery.
    Scenery,
}

/// What came of calling a function in a script.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handled {
    /// The script has no such function.
    NotDefined,
    Ok,
    /// The function raised an error (logged; the script stays loaded, spec: runtime rule 8).
    Failed,
}

struct Ctx {
    owner: Option<ObjectRef>,
    scenario: ScenarioRef,
    wants_update: Cell<bool>,
    /// `SetStateName`: the name the owner shows for its state (debug text only).
    state_name: RefCell<String>,
    /// `SetDebugDisplay`: whether the owner shows its debug text.
    debug_display: Cell<bool>,
    log: Rc<RefCell<Vec<String>>>,
    name: String,
    train: Weak<RefCell<Train>>,
}

struct Script {
    name: String,
    kind: ScriptKind,
    lua: Rc<RefCell<Lua>>,
    ctx: Rc<Ctx>,
    in_list: bool,
}

type Reader = Rc<dyn Fn(&str) -> Option<Vec<u8>>>;
type Finder = Rc<dyn Fn(&str) -> Option<PathBuf>>;

pub struct ScriptHost {
    scripts: Vec<Script>,
    list: Vec<usize>,
    paused: bool,
    scenario: ScenarioRef,
    log: Rc<RefCell<Vec<String>>>,
    reader: Reader,
    finder: Option<Finder>,
    events: Vec<(ScriptId, Event)>,
    next_address: usize,
    train: Rc<RefCell<Train>>,
    /// The vehicles of one kind have the same scripts.
    chunks: lua::Chunks,
}

fn owner_key(o: &ObjectRef) -> *const u8 {
    Rc::as_ptr(o) as *const u8
}

impl ScriptHost {
    /// `reader` finds files for `require`, `dofile` and [`load_path`](Self::load_path).
    pub fn new(
        scenario: ScenarioRef,
        reader: impl Fn(&str) -> Option<Vec<u8>> + 'static,
    ) -> ScriptHost {
        ScriptHost {
            scripts: Vec::new(),
            list: Vec::new(),
            paused: false,
            scenario,
            log: Rc::new(RefCell::new(Vec::new())),
            reader: Rc::new(reader),
            finder: None,
            events: Vec::new(),
            next_address: 0x1000,
            train: Rc::default(),
            chunks: lua::Chunks::default(),
        }
    }

    /// The vehicles of the one train, front to back, and whether each faces backwards. Messages
    /// along the train (`SendConsistMessage`) need it; give it before loading the scripts.
    pub fn set_consist(&mut self, vehicles: impl IntoIterator<Item = (ObjectRef, bool)>) {
        self.set_consists([vehicles]);
    }

    /// The same for every train there is: messages go no further than the train they are sent in.
    /// Give it again when trains couple or part.
    pub fn set_consists<T: IntoIterator<Item = (ObjectRef, bool)>>(
        &mut self,
        trains: impl IntoIterator<Item = T>,
    ) {
        self.train.borrow_mut().trains = trains
            .into_iter()
            .map(|train| {
                let vehicles = train.into_iter();
                vehicles
                    .map(|(object, flipped)| (owner_key(&object), flipped))
                    .collect()
            })
            .collect();
    }

    /// Whether `object` has a script of this kind.
    pub fn has_script(&self, object: &ObjectRef, kind: ScriptKind) -> bool {
        let key = owner_key(object);
        self.scripts.iter().any(|script| {
            let owner = script.ctx.owner.as_ref();
            script.kind == kind && owner.is_some_and(|owner| owner_key(owner) == key)
        })
    }

    /// Whether an object has a script of any kind, so that [`frame`](Self::frame) moves its levers.
    pub fn is_scripted(&self, object: &ObjectRef) -> bool {
        let key = owner_key(object);
        let mut owners = self.scripts.iter().filter_map(|s| s.ctx.owner.as_ref());
        owners.any(|owner| owner_key(owner) == key)
    }

    // ----- loading --------------------------------------------------------------------

    /// `finder` says where `io.open` reads a file from. Applies to scripts loaded afterwards.
    pub fn set_file_finder(&mut self, finder: impl Fn(&str) -> Option<PathBuf> + 'static) {
        self.finder = Some(Rc::new(finder));
    }

    /// Load a script from source or compiled bytes: run its top level, then `Initialise`
    /// (`Setup` first for an engine simulation). An error in the top level destroys the script: it
    /// is logged, nothing runs and this returns `Err` (spec: script-lifecycle, rule 17). Errors in
    /// `Initialise` and the callbacks are logged and the script stays.
    pub fn load(
        &mut self,
        name: &str,
        bytes: &[u8],
        kind: ScriptKind,
        owner: Option<ObjectRef>,
    ) -> Result<ScriptId, String> {
        let ctx = Rc::new(Ctx {
            owner,
            scenario: self.scenario.clone(),
            wants_update: Cell::new(false),
            state_name: RefCell::new(String::new()),
            debug_display: Cell::new(false),
            log: self.log.clone(),
            name: name.to_string(),
            train: Rc::downgrade(&self.train),
        });
        let mut lua = Lua::new();
        lua.chunks = self.chunks.clone();
        install(&mut lua, &ctx, &self.reader, self.next_address);
        if let Some(finder) = self.finder.clone() {
            lua.find_file = Some(Box::new(move |p| finder(p)));
        }
        self.next_address += 0x20;
        let log = self.log.clone();
        let tag = name.to_string();
        lua.out = Box::new(move |s| log.borrow_mut().push(format!("{tag}: {s}")));
        let func = lua
            .load(bytes, &format!("@{name}"))
            .inspect_err(|e| self.log.borrow_mut().push(format!("{name}: {e}")))?;
        let id = self.scripts.len();
        let lua = Rc::new(RefCell::new(lua));
        if kind != ScriptKind::EngineSim
            && let Some(o) = &ctx.owner
        {
            self.train.borrow_mut().add(owner_key(o), name, lua.clone());
        }
        self.scripts.push(Script {
            name: name.to_string(),
            kind,
            lua,
            ctx,
            in_list: false,
        });
        let sid = ScriptId(id);
        let (top, trace) = {
            let mut lua = self.scripts[id].lua.borrow_mut();
            let top = lua.call(func, vec![]);
            (top, lua.take_traceback())
        };
        if let Err(e) = top {
            let message = format!("Error creating instance of script {name}");
            let mut log = self.log.borrow_mut();
            log.push(with_traceback(format!("{name}: {}", e.text()), &trace));
            log.push(message.clone());
            drop(log);
            // The slot stays so that the ids keep their numbers; it has no functions left.
            self.train.borrow_mut().remove(&self.scripts[id].lua);
            self.events.retain(|(script, _)| *script != sid);
            self.scripts[id].lua = Rc::new(RefCell::new(Lua::new()));
            self.scripts[id].ctx.wants_update.set(false);
            return Err(message);
        }
        train::deliver_late(&self.train, &self.log);
        if kind == ScriptKind::EngineSim {
            self.invoke(sid, "Setup", vec![]);
        }
        self.invoke(sid, "Initialise", vec![]);
        Ok(sid)
    }

    /// Load by path: `.out` wins over `.lua` when both exist (spec: runtime rule 6); the
    /// content, not the extension, says whether it is compiled.
    pub fn load_path(
        &mut self,
        path: &str,
        kind: ScriptKind,
        owner: Option<ObjectRef>,
    ) -> Result<ScriptId, String> {
        let stem = path
            .rsplit_once('.')
            .filter(|(_, e)| matches!(*e, "out" | "lua" | "luac"))
            .map_or(path, |(s, _)| s);
        for ext in ["out", "luac", "lua"] {
            let p = format!("{stem}.{ext}");
            if let Some(bytes) = (self.reader)(&p) {
                return self.load(&p, &bytes, kind, owner);
            }
        }
        Err(format!("script not found: {path}"))
    }

    pub fn len(&self) -> usize {
        self.scripts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty()
    }

    pub fn name(&self, id: ScriptId) -> &str {
        &self.scripts[id.0].name
    }

    /// What the script last gave `SetStateName`.
    pub fn state_name(&self, id: ScriptId) -> String {
        self.scripts[id.0].ctx.state_name.borrow().clone()
    }

    /// What the script last gave `SetDebugDisplay`.
    pub fn debug_display(&self, id: ScriptId) -> bool {
        self.scripts[id.0].ctx.debug_display.get()
    }

    /// Messages scripts printed, and errors they raised, since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.log.borrow_mut())
    }

    /// Things scripts asked the simulation to do, with the script that asked.
    pub fn take_events(&mut self) -> Vec<(ScriptId, Event)> {
        std::mem::take(&mut self.events)
    }

    /// Read a global of a script (tests, tools).
    pub fn global(&self, id: ScriptId, name: &str) -> Value {
        self.scripts[id.0].lua.borrow().get_global(name)
    }

    // ----- calling into scripts -------------------------------------------------------

    /// Call a function if the script defines it. Errors are logged, never raised.
    pub fn invoke(&mut self, id: ScriptId, func: &str, args: Vec<Value>) -> Handled {
        self.invoke_with(id, func, args).0
    }

    /// As [`invoke`](Self::invoke), and the function's results.
    pub fn invoke_with(
        &mut self,
        id: ScriptId,
        func: &str,
        args: Vec<Value>,
    ) -> (Handled, Vec<Value>) {
        let s = &self.scripts[id.0];
        let (r, trace) = {
            let mut lua = s.lua.borrow_mut();
            let f = lua.get_global(func);
            if !matches!(f, Value::Func(_) | Value::Native(_)) {
                return (Handled::NotDefined, vec![]);
            }
            let r = lua.call(f, args);
            (r, lua.take_traceback())
        };
        let (h, vals) = match r {
            Ok(v) => (Handled::Ok, v),
            Err(e) => {
                self.log.borrow_mut().push(with_traceback(
                    format!("{}: {func}: {}", s.name, e.text()),
                    &trace,
                ));
                (Handled::Failed, vec![])
            }
        };
        train::deliver_late(&self.train, &self.log);
        self.after_call(id.0);
        (h, vals)
    }

    fn after_call(&mut self, idx: usize) {
        // any script may have run, through a message
        for (i, s) in self.scripts.iter_mut().enumerate() {
            if s.ctx.wants_update.get() && !s.in_list {
                s.in_list = true;
                self.list.push(i);
            }
        }
        let s = &mut self.scripts[idx];
        if let Some(o) = s.ctx.owner.clone() {
            for ev in o.borrow_mut().drain_events() {
                self.events.push((ScriptId(idx), ev));
            }
        }
    }

    /// Deliver a callback to every script of `owner`. True if one of them handled it.
    fn deliver(&mut self, owner: &ObjectRef, cb: &Callback) -> bool {
        let key = owner_key(owner);
        let mut handled = false;
        for i in 0..self.scripts.len() {
            let s = &self.scripts[i];
            if s.kind == ScriptKind::EngineSim
                || s.ctx.owner.as_ref().is_none_or(|o| owner_key(o) != key)
            {
                continue;
            }
            if self.invoke(ScriptId(i), &cb.name, cb.args.clone()) == Handled::Ok {
                handled = true;
            }
        }
        handled
    }

    /// Deliver a callback to every script attached to `object` (signal messages, camera events ...).
    pub fn deliver_to_object(&mut self, object: &ObjectRef, cb: &Callback) -> bool {
        self.deliver(object, cb)
    }

    /// Deliver a callback to every script of the owner of `id` (consist messages, camera
    /// events, ...). Returns whether any script handled it.
    pub fn deliver_to_owner_of(&mut self, id: ScriptId, cb: &Callback) -> bool {
        match self.scripts[id.0].ctx.owner.clone() {
            Some(o) => self.deliver(&o, cb),
            None => self.invoke(id, &cb.name, cb.args.clone()) == Handled::Ok,
        }
    }

    // ----- the frame ------------------------------------------------------------------

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// One frame of `real_dt` seconds. Paused: nothing is called at all (spec: rules 13, 14).
    ///
    /// Order, as in the game: the update pass over scripts that asked for it, the engine
    /// simulations, then lever movement and the change reports.
    pub fn frame(&mut self, real_dt: f64) {
        if self.paused {
            return;
        }
        let dt = real_dt.clamp(0.0, MAX_DT);
        self.scenario.borrow_mut().advance(dt);
        self.run_scenario_scripts();

        // update pass; a script that joins during it is visited in the same pass
        let mut i = 0;
        while i < self.list.len() {
            let idx = self.list[i];
            if self.scripts[idx].ctx.wants_update.get() && !self.switched_off(idx) {
                self.invoke(ScriptId(idx), "Update", vec![Value::Num(dt as f32)]);
            }
            i += 1;
        }
        let scripts = &mut self.scripts;
        self.list.retain(|&idx| {
            let keep = scripts[idx].ctx.wants_update.get();
            scripts[idx].in_list = keep;
            keep
        });

        for idx in 0..self.scripts.len() {
            if self.scripts[idx].kind == ScriptKind::EngineSim && !self.switched_off(idx) {
                self.invoke(ScriptId(idx), "Update", vec![Value::Num(dt as f32)]);
            }
        }

        for owner in self.owners() {
            // One part at a time, as what it does may change what the next one does.
            for part in 0.. {
                let Some(moved) = owner.borrow_mut().frame(dt, part) else {
                    break;
                };
                for callback in moved {
                    if !self.deliver(&owner, &callback) {
                        owner.borrow_mut().unhandled(&callback);
                    }
                }
            }
        }
    }

    /// Whether `ActivateEntity` has switched off what the script belongs to.
    fn switched_off(&self, script: usize) -> bool {
        let owner = self.scripts[script].ctx.owner.as_ref();
        owner.is_some_and(|owner| !owner.borrow().is_active())
    }

    /// Deferred events come due (`OnEvent`) and running condition tests get a turn (`TestCondition`).
    fn run_scenario_scripts(&mut self) {
        let due = self.scenario.borrow_mut().take_due_events();
        let conds = self.scenario.borrow().active_conditions();
        for i in 0..self.scripts.len() {
            if self.scripts[i].kind != ScriptKind::Scenario {
                continue;
            }
            for ev in &due {
                self.invoke(ScriptId(i), "OnEvent", vec![Value::str(ev)]);
            }
            for c in &conds {
                self.ask_condition(ScriptId(i), c);
            }
        }
        // Last, so that what the events and conditions asked for runs in the same frame.
        let calls = self.scenario.borrow_mut().take_calls();
        for i in 0..self.scripts.len() {
            if self.scripts[i].kind == ScriptKind::Scenario {
                for name in &calls {
                    self.invoke(ScriptId(i), name, vec![]);
                }
            }
        }
    }

    /// Calls a script's `TestCondition` and keeps what it says.
    fn ask_condition(&mut self, id: ScriptId, name: &str) {
        let (handled, results) = self.invoke_with(id, "TestCondition", vec![Value::str(name)]);
        if handled == Handled::Ok
            && let Some(v) = results.first().and_then(Value::to_num)
        {
            self.scenario.borrow_mut().condition_result(name, v as i32);
        }
    }

    /// What the scenario's script says of a condition: 0 not yet, 1 met, 2 failed. Once it is not
    /// 0 it stays and the script is not asked again.
    pub fn test_condition(&mut self, name: &str) -> i32 {
        for i in 0..self.scripts.len() {
            if self.scenario.borrow().condition_status(name) != 0 {
                break;
            }
            if self.scripts[i].kind == ScriptKind::Scenario {
                self.ask_condition(ScriptId(i), name);
            }
        }
        self.scenario.borrow().condition_status(name)
    }

    /// The game is about to be saved: `OnSave` in the script of every vehicle
    /// (spec: `save-load.md`).
    pub fn save(&mut self) {
        for owner in self.owners() {
            self.deliver(&owner, &Callback::new("OnSave", vec![]));
        }
    }

    /// A saved game goes on with these vehicles, their scripts loaded again and their controls as
    /// they were: the scripts hear of each control as it is put back, and then `OnResume` runs.
    pub fn resume_vehicles(&mut self, vehicles: &[ObjectRef]) {
        for vehicle in vehicles {
            let restored = vehicle.borrow().restored();
            for (callback, told) in restored {
                // Undoes what a script did to it when it heard of an earlier one.
                vehicle.borrow_mut().unhandled(&callback);
                if told {
                    self.deliver(vehicle, &callback);
                }
            }
        }
        for vehicle in vehicles {
            self.deliver(vehicle, &Callback::new("OnResume", vec![]));
        }
    }

    /// The same for the scenario's script, which comes last.
    pub fn resume_scenario(&mut self) {
        for i in 0..self.scripts.len() {
            if self.scripts[i].kind == ScriptKind::Scenario {
                self.invoke(ScriptId(i), "OnResume", vec![]);
            }
        }
    }

    /// What scripts are on, each once, in the order their first script loaded.
    fn owners(&self) -> Vec<ObjectRef> {
        let mut owners: Vec<ObjectRef> = Vec::new();
        for script in &self.scripts {
            if let Some(owner) = &script.ctx.owner
                && !owners.iter().any(|own| owner_key(own) == owner_key(owner))
            {
                owners.push(owner.clone());
            }
        }
        owners
    }
}

fn install(lua: &mut Lua, ctx: &Rc<Ctx>, reader: &Reader, address: usize) {
    {
        let r = reader.clone();
        lua.read_file = Some(Box::new(move |p| r(p)));
    }
    let c = ctx.clone();
    lua.register("Call", move |_, a| call(&c, a));
    let c = ctx.clone();
    lua.register("SysCall", move |_, a| sys_call(&c, a));
    let c = ctx.clone();
    lua.register("Print", move |_, a| {
        let t = a
            .iter()
            .map(Value::to_display)
            .collect::<Vec<_>>()
            .join(" ");
        c.log.borrow_mut().push(format!("{}: {t}", c.name));
        Ok(vec![])
    });
    lua.register("Is64Bit", |_, _| Ok(vec![Value::Bool(true)]));
    for (n, off) in [("mEntityAddress", 0usize), ("mScriptAddress", 0x10)] {
        let u = lua::Userdata {
            data: RefCell::new(Box::new(address + off)),
            meta: RefCell::new(None),
        };
        lua.set_global(n, Value::Userdata(Rc::new(u)));
    }
}

fn split_target(target: &str) -> (&str, &str) {
    target.rsplit_once(':').unwrap_or(("", target))
}

fn call(ctx: &Ctx, a: Vec<Value>) -> lua::LResult<Vec<Value>> {
    let Some(target) = text(&a, 0) else {
        return Err(lua::Throw::msg(
            "bad argument #1 to 'Call' (string expected)",
        ));
    };
    let (child, func) = split_target(&target);
    let args = aligned(func, &a[1..]);
    match func {
        "BeginUpdate" => {
            ctx.wants_update.set(true);
            return Ok(vec![]);
        }
        "EndUpdate" => {
            ctx.wants_update.set(false);
            return Ok(vec![]);
        }
        // Registered by every script component (IDA: `cScriptComponent::Lua_SetStateName` and
        // `Lua_SetDebugDisplay`): they only hand a string / a flag to the owning object's debug
        // text, so nothing in the simulation changes.
        "SetStateName" if child.is_empty() => {
            *ctx.state_name.borrow_mut() = text(&args, 0).unwrap_or_default();
            return Ok(vec![]);
        }
        "SetDebugDisplay" if child.is_empty() => {
            ctx.debug_display.set(flag(&args, 0));
            return Ok(vec![]);
        }
        // Registered by every script component (IDA: cScriptComponent::Lua_GetSimulationTime):
        // the simulation clock in seconds, whatever the script is attached to.
        // `IsExpertMode` too (1 if the difficulty option is Expert). Scripts also ask through
        // the any-part target, `Call("*:GetSimulationTime", 0)`.
        "GetSimulationTime" | "IsExpertMode" if child.is_empty() || child == "*" => {
            let answer = ctx
                .scenario
                .try_borrow_mut()
                .ok()
                .and_then(|mut s| s.syscall("", func, &[]));
            return answer.unwrap_or(Ok(vec![]));
        }
        _ => {}
    }
    let Some(owner) = &ctx.owner else {
        return Ok(vec![]);
    };
    // Sent here, with the owner not borrowed: the receiver runs before this returns.
    if func == "SendConsistMessage"
        && (child.is_empty() || child == "*")
        && let Some(train) = ctx.train.upgrade()
        && train
            .borrow()
            .trains
            .iter()
            .flatten()
            .any(|&(v, _)| v == owner_key(owner))
    {
        let Some(id) = int(&args, 0) else {
            return Ok(vec![]);
        };
        let sent = train::send(
            &train,
            &ctx.log,
            owner_key(owner),
            id,
            &bytes(&args, 1).unwrap_or_default(),
            int(&args, 2).unwrap_or(0),
        );
        // 1 or 0, as `GetIsPlayer` pushes (a capture shows the number 1).
        return Ok(vec![b(sent)]);
    }
    let Ok(mut o) = owner.try_borrow_mut() else {
        return Ok(vec![]);
    };
    match o.call(child, func, &args) {
        Some(r) => r,
        None => Ok(vec![]),
    }
}

fn sys_call(ctx: &Ctx, a: Vec<Value>) -> lua::LResult<Vec<Value>> {
    let Some(target) = text(&a, 0) else {
        return Err(lua::Throw::msg(
            "bad argument #1 to 'SysCall' (string expected)",
        ));
    };
    let (path, func) = split_target(&target);
    let Ok(mut s) = ctx.scenario.try_borrow_mut() else {
        return Ok(vec![]);
    };
    match s.syscall(path, func, &aligned(func, &a[1..])) {
        Some(r) => r,
        None => Ok(vec![]),
    }
}

/// The log entry for an error, with its traceback on the following lines.
fn with_traceback(entry: String, trace: &[String]) -> String {
    trace.iter().fold(entry, |mut acc, line| {
        acc.push('\n');
        acc.push_str(line);
        acc
    })
}
