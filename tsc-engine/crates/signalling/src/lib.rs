//! Signalling: the signal scripts of a route, the walk along the track between them, the
//! messages they send each other and what trains and points tell them (spec: `signalling.md`).
//! Level crossings (spec: `level-crossings.md`) are run here too: they are scripted the same way
//! and are told of trains the same way, but no signal's walk finds them.
//!
//! The scripts decide every aspect. This runs them: all in one Lua state, each with its own
//! globals, so that a message runs the receiver's `OnSignalMessage` before the sender's call
//! returns, however deep that goes (even back into the sender).

mod calls;
mod links;
mod load;
mod pass;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use animation::Clips;
use assets::Animation;
use lua::{Lua, OpenCalls, Table, Value};
use script::{Light, LightDefaults, ScenarioRef};
use world::{End, Guid, NearOrigin, TrackFollower, TrackGraph};

pub use links::{Found, LinkId, Links, Place, Walk};
pub use load::{PlacedSound, Setups, light_defaults, read_setups};
use pass::Approval;
pub use pass::{Beyond, Permission};

/// The number of the player's train.
const PLAYER: usize = 0;

/// How far behind and ahead of a train its signal links are told where it is, metres (IDA).
const PASS_REACH: f32 = 1250.0;

/// The longest time step a script is told about, seconds (spec: lifecycle rule 7).
const MAX_DT: f64 = script::MAX_DT;

/// Which part of an object: its child's place among the blueprint's children, then that child's
/// child's and so on. The object's own model has none.
pub type PartId = Vec<usize>;

/// The object itself or something it holds, however deep.
#[derive(Debug, Clone, Default)]
pub struct Part {
    pub id: PartId,
    /// As the blueprint has it: scripts must use the same letter case. "" for the object itself.
    pub name: String,
    /// It has a model, so it answers calls about nodes and texts.
    pub model: bool,
    /// It is a sound, so it answers `SetParameter`.
    pub sound: bool,
    /// Set if it is a light, so it answers calls about those: what its blueprint gives it.
    pub light: Option<LightDefaults>,
}

/// One signal or level crossing as the route and its blueprint have it.
#[derive(Default)]
pub struct Setup {
    /// What `GetId` answers.
    pub id: String,
    pub guid: Guid,
    /// The route's name for it, by which scripts may call it too.
    pub name: String,
    /// One per link the blueprint has, placed on the track or not.
    pub links: Vec<Link>,
    pub stopping: bool,
    pub junction_type: i32,
    /// The blueprint's.
    pub control_mode: i32,
    pub aspect_limiting_speed: f32,
    pub client_data: String,
    /// What the game writes on its plate at load, primary and secondary.
    pub plate: Option<(String, String)>,
    /// The script's path in `Assets`.
    pub script: Option<String>,
    /// The animations its parts have, by (part, name).
    pub animations: Vec<(PartId, String, Arc<Animation>)>,
    /// Itself and everything it holds, each part before what is in it.
    pub parts: Rc<[Part]>,
    /// Where each of the parts is, metres from the route's origin: X, height, Z.
    pub positions: Vec<[f64; 3]>,
    /// Set on a level crossing: where it is on each line that crosses. It has no `links`.
    pub crossing: Vec<Place>,
}

#[derive(Debug, Clone, Default)]
pub struct Link {
    pub place: Option<Place>,
    /// The route's record, for links 1 and up.
    pub record: world::LinkData,
    /// The track's speed limit where the link is, m/s.
    pub track_speed: Option<f32>,
    /// The same limit as the route stores it, in the track rules' unit (mph or km/h): what
    /// `GetLinkSpeedLimit(0)` gives, unconverted.
    pub track_raw: Option<i32>,
}

/// A signal a train may have to slow or stop for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Restrictive {
    pub distance: f32,
    /// 1 warning, 2 stop.
    pub state: i32,
    /// -1 if the signal gave none.
    pub map_pro_state: i32,
}

/// Something a signal did that reaches outside the signalling.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// `SendConsistMessage` to the player's train, which the signal is handling.
    Consist { message: i32, argument: Vec<u8> },
}

/// A train as the signals are told of it.
pub struct Train<'a> {
    pub front: TrackFollower,
    /// Metres.
    pub length: f32,
    /// The ribbons the front has been over lately: which way it came at points.
    pub trail: &'a [Guid],
    /// Metres per second.
    pub speed: f32,
    /// The `ServiceClass` of its driver; 0 if it has none.
    pub class: i32,
}

/// How a signal's parts look, as its script set them.
#[derive(Default)]
pub struct Look {
    /// `ActivateNode`: by (part, node), the node in lower case.
    pub nodes: BTreeMap<(PartId, String), bool>,
    /// The parts that are switched off (`ActivateEntity`), each for itself.
    pub inactive: BTreeSet<PartId>,
    /// What was done to its lights (`Activate`, `SetColour` and so on, and `ActivateEntity`).
    pub lights: BTreeMap<PartId, Light>,
    /// `SetText`: by (part, text set).
    pub texts: BTreeMap<(PartId, i32), String>,
    /// Nodes its animations have moved, by (part, node).
    pub moved: HashMap<(PartId, String), animation::NodePose>,
    /// `SetParameter`: what its sounds were told, by (part, name).
    pub sounds: BTreeMap<(PartId, String), f32>,
    /// By part, each before what is in it.
    clips: BTreeMap<PartId, Clips>,
}

impl Look {
    /// `ActivateEntity`: switches a part on or off and then what it holds, passing over what
    /// already is as wanted, with all in it. Whether anything changed.
    fn switch(&mut self, parts: &[Part], part: &PartId, on: bool, night: bool) -> bool {
        let changed = if on {
            self.inactive.remove(part)
        } else {
            self.inactive.insert(part.clone())
        };
        if changed {
            if !on {
                // A sound switched off is stopped, and later starts anew.
                self.sounds.retain(|(of, _), _| of != part);
            }
            let known = parts.iter().find(|known| known.id == *part);
            if let Some(defaults) = known.and_then(|known| known.light) {
                let light = self.lights.entry(part.clone()).or_default();
                light.awake = false;
                if on {
                    light.relight(defaults.day_night, night);
                }
            }
            let inside = parts.iter().filter(|inner| {
                inner.id.len() == part.len() + 1 && inner.id.starts_with(part.as_slice())
            });
            for inner in inside {
                self.switch(parts, &inner.id, on, night);
            }
        }
        changed
    }
}

impl Setup {
    /// The part a call to `child` reaches: the first of that name that `answers`, or the first
    /// of any name for `*`. Without a name only the object itself is asked.
    fn part(&self, child: &str, answers: impl Fn(&Part) -> bool) -> Option<PartId> {
        if child.is_empty() {
            return Some(PartId::new());
        }
        let named = |part: &&Part| {
            let own = if part.id.is_empty() {
                &self.name
            } else {
                &part.name
            };
            child == "*" || own == child
        };
        let found = self.parts.iter().filter(named).find(|part| answers(part));
        found.map(|part| part.id.clone())
    }

    /// How it is named in messages.
    fn label(&self) -> String {
        let kind = if self.crossing.is_empty() {
            "signal"
        } else {
            "level crossing"
        };
        format!("{kind} {}", self.id)
    }
}

/// What the game has for every signal's present control mode, `GetCurrentControlMode`. Setting it
/// tells the signal's script the new one, and then puts it back to this.
const CURRENT_MODE: f32 = 0.0;

struct Signal {
    setup: Setup,
    globals: Rc<RefCell<Table>>,
    /// The calls open in its script while that of another signal runs.
    open_calls: OpenCalls,
    wants_update: bool,
    /// What `SetSignalState`, `Set2DMapSignalState` and `Set2DMapProSignalState` were given.
    state: i32,
    map_state: i32,
    map_pro_state: i32,
    crossing_state: i32,
    look: Look,
}

/// What signals can ask about the train they are handling.
#[derive(Debug, Clone, Copy)]
struct Handled {
    /// It is the player's: signals' messages to other trains do nothing.
    player: bool,
    speed: f32,
    class: i32,
}

impl Handled {
    fn of(train: &Train, number: usize) -> Self {
        Self {
            player: number == PLAYER,
            speed: train.speed,
            class: train.class,
        }
    }
}

#[derive(Default)]
struct Data {
    signals: Vec<Signal>,
    links: Links,
    /// Where level crossings are on the lines; `link` numbers the lines of one.
    crossings: Links,
    graph: TrackGraph,
    /// The train the signals are handling.
    handled: Option<Handled>,
    outputs: Vec<Output>,
    /// Where positions given to scripts are measured from.
    origin: NearOrigin,
    /// Permission to pass a signal at danger.
    approval: Option<Approval>,
    changed: HashSet<usize>,
    log: Vec<String>,
    night: bool,
}

struct Shared {
    /// The signal whose script is running.
    current: Cell<usize>,
    data: RefCell<Data>,
    scenario: ScenarioRef,
}

/// How a script file is read by its path.
type Reader = Rc<dyn Fn(&str) -> Option<Vec<u8>>>;

/// The nodes of a junction: the ends of ribbons that meet there.
pub type JunctionEnds = Vec<Vec<(Guid, End)>>;

pub struct Signalling {
    lua: Lua,
    shared: Rc<Shared>,
    /// Compiled scripts by path: the signals of one kind share one.
    compiled: HashMap<String, Value>,
    reader: Reader,
    junctions: JunctionEnds,
    /// Points still moving: when they arrive, and which.
    moving: Vec<(f64, usize)>,
    time: f64,
    /// Where each link near the train last was from its front and back.
    passing: HashMap<usize, HashMap<LinkId, (f32, f32)>>,
    /// Scripts not running their main chunk yet have no address.
    next_address: usize,
}

impl Signalling {
    /// `graph` is the track with its points as they are now; say when they move with
    /// [`set_points`](Self::set_points). `reader` reads scripts by their path in `Assets`.
    pub fn new(
        graph: TrackGraph,
        junctions: JunctionEnds,
        scenario: ScenarioRef,
        reader: impl Fn(&str) -> Option<Vec<u8>> + 'static,
    ) -> Self {
        let shared = Rc::new(Shared {
            current: Cell::new(0),
            data: RefCell::new(Data {
                graph,
                ..Data::default()
            }),
            scenario,
        });
        let reader: Reader = Rc::new(reader);
        let mut lua = Lua::new();
        let found = reader.clone();
        lua.read_file = Some(Box::new(move |path| found(path)));
        calls::install(&mut lua, &shared);
        Signalling {
            lua,
            shared,
            compiled: HashMap::new(),
            reader,
            junctions,
            moving: Vec::new(),
            time: 0.0,
            passing: HashMap::new(),
            next_address: 0x10_0000,
        }
    }

    /// Whether it is night, for lights that scripts switch.
    pub fn set_night(&mut self, night: bool) {
        self.shared.data.borrow_mut().night = night;
    }

    /// How many of [`len`](Self::len) are level crossings.
    pub fn crossing_count(&self) -> usize {
        let data = self.shared.data.borrow();
        let signals = data.signals.iter();
        signals.filter(|s| !s.setup.crossing.is_empty()).count()
    }

    pub fn len(&self) -> usize {
        self.shared.data.borrow().signals.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    // ASSUMPTION(Q89): a crossing's script is not told the route's stored state by `SetState`.
    /// Adds every signal, runs its script's top level and `Initialise`, then tells them how
    /// the points are set. [`start`](Self::start) comes next.
    pub fn load(&mut self, setups: Vec<Setup>) {
        let first = self.len();
        {
            let mut data = self.shared.data.borrow_mut();
            let base = self.lua.globals.clone();
            for setup in setups {
                let index = data.signals.len();
                for (link, at) in setup.links.iter().enumerate() {
                    if let Some(place) = at.place {
                        data.links.add(
                            LinkId {
                                signal: index,
                                link,
                            },
                            place,
                        );
                    }
                }
                for (link, &place) in setup.crossing.iter().enumerate() {
                    let id = LinkId {
                        signal: index,
                        link,
                    };
                    data.crossings.add(id, place);
                }
                let mut look = Look::default();
                if let Some((primary, secondary)) = &setup.plate {
                    // ASSUMPTION(Q99): written on the signal's own model only.
                    look.texts.insert((PartId::new(), 0), primary.clone());
                    look.texts.insert((PartId::new(), 1), secondary.clone());
                }
                for (part, name, animation) in &setup.animations {
                    look.clips
                        .entry(part.clone())
                        .or_default()
                        .add(name, animation.clone());
                }
                let globals = own_globals(&base, self.next_address);
                self.next_address += 0x20;
                data.signals.push(Signal {
                    setup,
                    globals,
                    open_calls: OpenCalls::default(),
                    wants_update: false,
                    state: 0,
                    // As the game starts them: nothing shown yet.
                    map_state: -1,
                    map_pro_state: -1,
                    crossing_state: 0,
                    look,
                });
            }
        }
        for index in first..self.len() {
            self.start_script(index);
        }
        for junction in 0..self.junctions.len() {
            self.junction_changed(junction, "0");
        }
    }

    /// The route starts, with these trains on it. In the game's order (IDA and a capture): the
    /// trains take up the blocks around them (message 10), every signal is reset (0), which
    /// forgets that, and then the trains set them to blocked (1) and prepared (3). The player's
    /// is the first.
    pub fn start(&mut self, trains: &[Train]) {
        for (number, train) in trains.iter().enumerate() {
            self.tell_blocks(number, train, 10, false, 1);
        }
        for signal in 0..self.len() {
            if !self.shared.data.borrow().signals[signal]
                .setup
                .crossing
                .is_empty()
            {
                continue;
            }
            let head = LinkId { signal, link: 0 };
            calls::deliver(&mut self.lua, &self.shared, head, 0, b"", 1);
        }
        for (number, train) in trains.iter().enumerate() {
            self.tell_blocks(number, train, 1, false, 1);
            self.tell_blocks(number, train, 3, true, -1);
        }
    }

    /// Lets the signals be for a while before anyone sees them: nearly all have lamps to fade in at
    /// first, which takes far longer than a frame. No train moves meanwhile.
    pub fn settle(&mut self) {
        const SECONDS: f64 = 1.0;
        for _ in 0..(SECONDS / MAX_DT).ceil() as usize {
            self.frame(MAX_DT);
        }
    }

    /// A train is there that was not, such as one of the parts of a train just uncoupled
    /// (message 10, `cConsist::vf89`).
    pub fn occupy(&mut self, number: usize, train: &Train) {
        self.tell_blocks(number, train, 10, false, 1);
    }

    /// A train is about to be no more, as it is coupled or uncoupled (message 11,
    /// `cConsist::vf90`). `number` is what [`pass_train`](Self::pass_train) knew it by.
    pub fn vacate(&mut self, number: usize, train: &Train) {
        self.tell_blocks(number, train, 11, false, 1);
        self.passing.remove(&number);
    }

    fn start_script(&mut self, index: usize) {
        let Some(path) = self.shared.data.borrow().signals[index]
            .setup
            .script
            .clone()
        else {
            return;
        };
        let Some(chunk) = self.compile(&path) else {
            return;
        };
        let globals = self.shared.data.borrow().signals[index].globals.clone();
        let outer = std::mem::replace(&mut self.lua.globals, globals);
        self.shared.current.set(index);
        if let Err(error) = self.lua.call(chunk, vec![]) {
            self.log(format!("{path}: {}", error.text()));
        }
        self.lua.globals = outer;
        run(&mut self.lua, &self.shared, index, "Initialise", vec![]);
    }

    /// The script at `path` (`.out` before `.luac` before `.lua`), compiled once.
    fn compile(&mut self, path: &str) -> Option<Value> {
        if let Some(found) = self.compiled.get(path) {
            return (!found.is_nil()).then(|| found.clone());
        }
        let stem = path
            .rsplit_once('.')
            .filter(|(_, e)| matches!(*e, "out" | "lua" | "luac"))
            .map_or(path, |(stem, _)| stem);
        let read = ["out", "luac", "lua"].iter().find_map(|extension| {
            let name = format!("{stem}.{extension}");
            Some(((self.reader)(&name)?, name))
        });
        let chunk = match read {
            Some((bytes, name)) => self.lua.load(&bytes, &format!("@{name}")),
            None => Err("script not found".to_owned()),
        };
        let chunk = chunk.unwrap_or_else(|error| {
            self.log(format!("{path}: {error}"));
            Value::Nil
        });
        self.compiled.insert(path.to_owned(), chunk.clone());
        (!chunk.is_nil()).then_some(chunk)
    }

    fn log(&self, line: String) {
        self.shared.data.borrow_mut().log.push(line);
    }

    /// Points have been thrown to `state`; they take `seconds` to get there.
    pub fn set_points(&mut self, junction: usize, state: u8, seconds: f32) {
        if !self
            .shared
            .data
            .borrow_mut()
            .graph
            .set_state(junction, state)
        {
            return;
        }
        self.moving.retain(|&(_, moving)| moving != junction);
        self.shared.data.borrow_mut().links.moving.insert(junction);
        self.junction_changed(junction, "1");
        self.moving
            .push((self.time + f64::from(seconds.max(0.0)), junction));
    }

    /// Message 2 to the first signal link each way from the points that faces them.
    fn junction_changed(&mut self, junction: usize, moving: &str) {
        let told: Vec<LinkId> = {
            let data = self.shared.data.borrow();
            let Some(ends) = self.junctions.get(junction) else {
                return;
            };
            ends.iter()
                .filter_map(|&(ribbon, end)| {
                    let forward = end == End::Start;
                    let at = if forward {
                        0.0
                    } else {
                        data.graph.length(ribbon)?
                    };
                    let from = TrackFollower {
                        ribbon,
                        at,
                        forward,
                    };
                    let mut walk = data.links.walk(from, f32::INFINITY);
                    std::iter::from_fn(|| walk.next(&data.links, &data.graph))
                        .find(|found| !found.same_way)
                        .map(|found| found.id)
                })
                .collect()
        };
        for id in told {
            calls::deliver(&mut self.lua, &self.shared, id, 2, moving.as_bytes(), 1);
        }
    }

    /// Sends `message` from each end of the train, through it and on, to the signal links
    /// that face the way of that walk (`same_way`) or against it: those under the train, told
    /// not to pass it on, and the first beyond.
    fn tell_blocks(
        &mut self,
        number: usize,
        train: &Train,
        message: i32,
        same_way: bool,
        direction: i32,
    ) {
        if train.length <= 0.0 {
            return;
        }
        self.shared.data.borrow_mut().handled = Some(Handled::of(train, number));
        let mut rear = train.front;
        rear.advance_preferring(&self.shared.data.borrow().graph, -train.length, |id| {
            train.trail.contains(&id)
        });
        let mut back_from_front = train.front;
        back_from_front.turn_round();
        for start in [rear, back_from_front] {
            let told: Vec<(LinkId, bool)> = {
                let data = self.shared.data.borrow();
                let mut walk = data.links.walk(start, f32::INFINITY).heeding_points();
                let mut told = Vec::new();
                while let Some(found) = walk.next(&data.links, &data.graph) {
                    if found.same_way != same_way {
                        continue;
                    }
                    let under = found.distance > 0.0 && found.distance <= train.length;
                    told.push((found.id, under));
                    if !under {
                        break;
                    }
                }
                told
            };
            for (id, under) in told {
                let argument: &[u8] = if under { b"DoNotForward" } else { b"" };
                calls::deliver(
                    &mut self.lua,
                    &self.shared,
                    id,
                    message,
                    argument,
                    direction,
                );
            }
        }
        self.shared.data.borrow_mut().handled = None;
    }

    /// What the track tells of a train near by, every frame: `OnConsistPass` for every signal
    /// link, with where the train's front and back are from it now and were the last time, and
    /// `OnConsistApproach` for every level crossing, with where they are now. `number` tells the
    /// trains apart from one frame to the next; 0 is the player's.
    pub fn pass_train(&mut self, number: usize, train: &Train) {
        let passing = self.passing.remove(&number).unwrap_or_default();
        let (near, crossings) = {
            let data = self.shared.data.borrow();
            (
                near(&data.links, &data.graph, train),
                near(&data.crossings, &data.graph, train),
            )
        };
        let mut seen = HashMap::new();
        self.shared.data.borrow_mut().handled = Some(Handled::of(train, number));
        for (id, front, facing) in near {
            if seen.contains_key(&id) {
                continue;
            }
            // Seen from a link that faces against the train, the train is on its other side
            // (IDA: the dispatcher flips both signs when the facings differ).
            let sign = if facing { 1.0 } else { -1.0 };
            let (front, back) = (sign * front, sign * (front + train.length));
            seen.insert(id, (front, back));
            let Some(&(last_front, last_back)) = passing.get(&id) else {
                continue;
            };
            let args = [last_front, last_back, front, back, id.link as f32];
            run(
                &mut self.lua,
                &self.shared,
                id.signal,
                "OnConsistPass",
                args.map(Value::Num).to_vec(),
            );
        }
        let mut told = HashSet::new();
        for (id, front, _) in crossings {
            if !told.insert(id) {
                continue;
            }
            let args = [front, front + train.length, train.speed.abs()];
            run(
                &mut self.lua,
                &self.shared,
                id.signal,
                "OnConsistApproach",
                args.map(Value::Num).to_vec(),
            );
        }
        self.shared.data.borrow_mut().handled = None;
        self.passing.insert(number, seen);
    }

    /// A frame: points that were moving arrive, then `Update` for the scripts that ask.
    pub fn frame(&mut self, seconds: f64) {
        self.time += seconds;
        if let Some(approval) = &mut self.shared.data.borrow_mut().approval {
            approval.left -= seconds;
        }
        let time = self.time;
        let arrived: Vec<usize> = self
            .moving
            .iter()
            .filter(|&&(at, _)| at <= time)
            .map(|&(_, junction)| junction)
            .collect();
        self.moving.retain(|&(at, _)| at > time);
        for junction in arrived {
            self.shared.data.borrow_mut().links.moving.remove(&junction);
            self.junction_changed(junction, "0");
        }
        let dt = seconds.clamp(0.0, MAX_DT) as f32;
        for index in 0..self.len() {
            let updates = {
                let signal = &self.shared.data.borrow().signals[index];
                signal.wants_update && !signal.look.inactive.contains([].as_slice())
            };
            if updates {
                run(
                    &mut self.lua,
                    &self.shared,
                    index,
                    "Update",
                    vec![Value::Num(dt)],
                );
            }
        }
    }

    /// The signals a train ahead of `from` may have to stop at, nearest first, within `reach`
    /// metres.
    pub fn restrictive_ahead(&mut self, from: TrackFollower, reach: f32) -> Vec<Restrictive> {
        let found: Vec<(usize, f32)> = {
            let data = self.shared.data.borrow();
            let mut walk = data.links.walk(from, reach);
            std::iter::from_fn(|| walk.next(&data.links, &data.graph))
                .filter(|found| {
                    found.same_way
                        && found.id.link == 0
                        && found.distance > 0.01
                        && data.signals[found.id.signal].setup.stopping
                })
                .map(|found| (found.id.signal, found.distance))
                .collect()
        };
        found
            .into_iter()
            .filter_map(|(signal, distance)| {
                let state = self.script_state(signal)?;
                let pro = self.map_states(signal)?.1;
                matches!(state, 1 | 2).then_some(Restrictive {
                    distance,
                    state,
                    map_pro_state: pro,
                })
            })
            .collect()
    }

    /// Where the speeds of the routes set begin and end, nearest first, within `reach` metres of
    /// `from`: the distance to a signal whose way ahead has a speed, with that speed as the route
    /// stores it, and to the link where that way ends, with `None`.
    pub fn route_speeds(&self, from: TrackFollower, reach: f32) -> Vec<(f32, Option<i32>)> {
        let found = self.links_ahead(from, reach);
        let found = found.into_iter().filter(|found| found.same_way);
        // The links of one signal come one after the other, and share the answer.
        let mut ways = HashMap::new();
        found
            .filter_map(|found| {
                let LinkId { signal, link } = found.id;
                let way = ways.entry(signal).or_insert_with(|| self.way_set(signal));
                let (set, speed) = (*way)?;
                (link == 0 || link == set).then_some((found.distance, (link == 0).then_some(speed)))
            })
            .collect()
    }

    /// The link that ends the way set from a signal's head, and the speed of that way. `None` if
    /// it has no speed.
    fn way_set(&self, signal: usize) -> Option<(usize, i32)> {
        let data = self.shared.data.borrow();
        let links = &data.signals[signal].setup.links;
        let speed = |link: &Link| Some(link.record.speed_limit).filter(|&speed| speed > 0);
        // Following the track can take very long where it leads to no other link of the signal,
        // and few signals have a speed at all.
        links.iter().skip(1).find_map(speed)?;
        let set = calls::connected_link(&self.shared, signal, 0).filter(|&set| set > 0)?;
        Some((set, speed(links.get(set)?)?))
    }

    /// What the script of the signal answers to `GetSignalState`: 0 clear, 1 warning, 2 stop.
    pub fn script_state(&mut self, signal: usize) -> Option<i32> {
        calls::answer(&mut self.lua, &self.shared, signal, "GetSignalState")
    }

    /// The track as the signals have it, with the points as they were last told.
    pub fn graph(&self) -> std::cell::Ref<'_, TrackGraph> {
        std::cell::Ref::map(self.shared.data.borrow(), |data| &data.graph)
    }

    /// The object ids of the signals, by their numbers here.
    pub fn ids(&self) -> Vec<Guid> {
        let data = self.shared.data.borrow();
        data.signals
            .iter()
            .map(|signal| signal.setup.guid)
            .collect()
    }

    /// The object id of one signal.
    pub fn id(&self, signal: usize) -> Option<Guid> {
        let data = self.shared.data.borrow();
        Some(data.signals.get(signal)?.setup.guid)
    }

    /// Where positions given to scripts are measured from.
    pub fn set_origin(&mut self, origin: NearOrigin) {
        self.shared.data.borrow_mut().origin = origin;
    }

    /// Reads how a signal looks now.
    pub fn look<T>(&self, signal: usize, read: impl FnOnce(&Look) -> T) -> Option<T> {
        let data = self.shared.data.borrow();
        Some(read(&data.signals.get(signal)?.look))
    }

    /// The signals whose looks changed since the last call.
    pub fn take_changed(&mut self) -> Vec<usize> {
        let mut changed: Vec<usize> = self.shared.data.borrow_mut().changed.drain().collect();
        changed.sort_unstable();
        changed
    }

    pub fn take_outputs(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.shared.data.borrow_mut().outputs)
    }

    /// Messages scripts printed, and errors they raised, since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.shared.data.borrow_mut().log)
    }

    /// The links met going `reach` metres on from `from`, for displays and tools.
    pub fn links_ahead(&self, from: TrackFollower, reach: f32) -> Vec<Found> {
        let data = self.shared.data.borrow();
        let mut walk = data.links.walk(from, reach);
        std::iter::from_fn(|| walk.next(&data.links, &data.graph)).collect()
    }

    /// What the signal's script last gave `SetSignalState`.
    pub fn signal_state(&self, signal: usize) -> Option<i32> {
        Some(self.shared.data.borrow().signals.get(signal)?.state)
    }

    /// What the signal's script last gave the 2D map calls and `SetCrossingState`.
    pub fn map_states(&self, signal: usize) -> Option<(i32, i32, i32)> {
        let data = self.shared.data.borrow();
        let signal = data.signals.get(signal)?;
        Some((
            signal.map_state,
            signal.map_pro_state,
            signal.crossing_state,
        ))
    }

    /// Whether trains stop at a signal; not at distants and repeaters.
    pub fn is_stopping(&self, signal: usize) -> Option<bool> {
        let data = self.shared.data.borrow();
        Some(data.signals.get(signal)?.setup.stopping)
    }

    /// A signal's control mode by its blueprint: 0 automatic, 1 controlled, 2 controlled with
    /// call on.
    pub fn control_mode(&self, signal: usize) -> Option<i32> {
        let data = self.shared.data.borrow();
        Some(data.signals.get(signal)?.setup.control_mode)
    }

    /// A saved game goes on: every controlled signal is told its mode, which is always
    /// [`CURRENT_MODE`].
    pub fn resume(&mut self) {
        for signal in 0..self.len() {
            if self.control_mode(signal).is_some_and(|mode| mode != 0) {
                let mode = vec![Value::Num(CURRENT_MODE)];
                run(
                    &mut self.lua,
                    &self.shared,
                    signal,
                    "OnControlModeChange",
                    mode,
                );
            }
        }
    }

    /// Runs a piece of Lua with a signal's globals, as if it were part of its script (tools:
    /// watching what one signal is told).
    pub fn run_in(&mut self, signal: usize, source: &str) -> Result<(), String> {
        let globals = self
            .shared
            .data
            .borrow()
            .signals
            .get(signal)
            .ok_or("no such signal")?
            .globals
            .clone();
        let chunk = self.lua.load(source.as_bytes(), "=tool")?;
        let outer = std::mem::replace(&mut self.lua.globals, globals);
        let before = self.shared.current.replace(signal);
        let result = self.lua.call(chunk, vec![]);
        self.lua.globals = outer;
        self.shared.current.set(before);
        result.map(|_| ()).map_err(|error| error.text())
    }

    /// A global of a signal's script (tests, tools).
    pub fn global(&self, signal: usize, name: &str) -> Value {
        let data = self.shared.data.borrow();
        data.signals
            .get(signal)
            .map_or(Value::Nil, |signal| signal.globals.borrow().get_str(name))
    }
}

/// The globals of one signal: its own, with everything common behind them.
fn own_globals(base: &Rc<RefCell<Table>>, address: usize) -> Rc<RefCell<Table>> {
    let mut meta = Table::new();
    meta.set_str("__index", Value::Table(base.clone()));
    let mut globals = Table::new();
    globals.meta = Some(Rc::new(RefCell::new(meta)));
    // The game gives each script a Lua state of its own, so each runs what it requires.
    let loaded = Rc::new(RefCell::new(Table::new()));
    globals.set_str("_LOADED", Value::Table(loaded));
    for (name, offset) in [("mEntityAddress", 0), ("mScriptAddress", 0x10)] {
        let data = lua::Userdata {
            data: RefCell::new(Box::new(address + offset)),
            meta: RefCell::new(None),
        };
        globals.set_str(name, Value::Userdata(Rc::new(data)));
    }
    let globals = Rc::new(RefCell::new(globals));
    let own = Value::Table(globals.clone());
    globals.borrow_mut().set_str("_G", own);
    globals
}

/// Goes from the Lua state of one signal's script to that of another, as each has its own in the
/// game. Returns the calls open in the first, to go back with.
fn switch_state(lua: &mut Lua, shared: &Shared, from: usize, to: usize) -> OpenCalls {
    let signals = &mut shared.data.borrow_mut().signals;
    let left = lua.switch_state(OpenCalls::default());
    if let Some(from) = signals.get_mut(from) {
        from.open_calls = left.of_main_thread();
    }
    lua.switch_state(signals[to].open_calls);
    left
}

/// Calls a signal's function, if its script has it, with that signal current. Errors are
/// logged, never raised.
fn run(
    lua: &mut Lua,
    shared: &Shared,
    signal: usize,
    function: &str,
    args: Vec<Value>,
) -> Option<Vec<Value>> {
    let globals = shared.data.borrow().signals.get(signal)?.globals.clone();
    let found = globals.borrow().get_str(function);
    if !matches!(found, Value::Func(_)) {
        return None;
    }
    let outer_globals = std::mem::replace(&mut lua.globals, globals);
    let outer = shared.current.replace(signal);
    let outer_calls = switch_state(lua, shared, outer, signal);
    let result = lua.call(found, args);
    lua.switch_state(outer_calls);
    lua.globals = outer_globals;
    shared.current.set(outer);
    match result {
        Ok(values) => Some(values),
        Err(error) => {
            let mut data = shared.data.borrow_mut();
            let name = data.signals[signal].setup.label();
            data.log
                .push(format!("{name}: {function}: {}", error.text()));
            None
        }
    }
}

/// The links within [`PASS_REACH`] of the train, ahead and behind: how far each is from its
/// front, positive ahead, and whether it faces the way the train does.
fn near(links: &Links, graph: &TrackGraph, train: &Train) -> Vec<(LinkId, f32, bool)> {
    let mut near = Vec::new();
    let mut walk = links.walk(train.front, PASS_REACH);
    while let Some(found) = walk.next(links, graph) {
        near.push((found.id, found.distance, found.same_way));
    }
    // Back along the ribbons the train came by.
    let mut behind = train.front;
    behind.turn_round();
    for (ribbon, from, to, covered) in spans(graph, behind, train.length + PASS_REACH, train.trail)
    {
        let place = TrackFollower {
            ribbon,
            at: from,
            forward: to >= from,
        };
        let length = (to - from).abs();
        let mut walk = links.walk(place, length);
        while let Some(found) = walk.next(links, graph) {
            if walk.ribbon() != ribbon {
                break;
            }
            // This walk goes against the train.
            near.push((found.id, -(covered + found.distance), !found.same_way));
        }
    }
    near
}

/// The stretches of ribbon from a place on, no further than `reach` metres, taking the
/// ribbons of `trail` at points: ribbon, from, to, and the metres covered before `from`.
fn spans(
    graph: &TrackGraph,
    from: TrackFollower,
    reach: f32,
    trail: &[Guid],
) -> Vec<(Guid, f32, f32, f32)> {
    let mut spans = Vec::new();
    let mut place = from;
    let mut covered = 0.0;
    while covered < reach && spans.len() < 10_000 {
        let Some(length) = graph.length(place.ribbon) else {
            break;
        };
        let to = if place.forward { length } else { 0.0 };
        let stretch = (to - place.at).abs().min(reach - covered);
        let stop = if place.forward {
            place.at + stretch
        } else {
            place.at - stretch
        };
        spans.push((place.ribbon, place.at, stop, covered));
        covered += stretch;
        // Just over the end.
        let over = (to - place.at).abs() + 0.001;
        if place.advance_preferring(graph, over, |id| trail.contains(&id)) > 0.0 {
            break;
        }
        place.at = if place.forward {
            0.0
        } else {
            graph.length(place.ribbon).unwrap_or(0.0)
        };
    }
    spans
}
