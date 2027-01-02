//! What a signal script can ask and do (`Call`, `SysCall`, `Print`), and delivering to it.
//! Arguments are read leniently, as the game reads them.

use std::rc::Rc;

use lua::{LResult, Lua, Throw, Value};
use script::LightDefaults;

use crate::{CURRENT_MODE, LinkId, Part, Shared, Signal, pass, run};

/// Runs `OnSignalMessage` of the signal that has link `to`, before returning.
pub(crate) fn deliver(
    lua: &mut Lua,
    shared: &Shared,
    to: LinkId,
    message: i32,
    argument: &[u8],
    direction: i32,
) {
    let args = vec![
        number(message as f32),
        Value::bytes(argument),
        number(direction as f32),
        number(to.link as f32),
    ];
    run(lua, shared, to.signal, "OnSignalMessage", args);
}

/// The number the signal's script answers `function` with. `None` if it has no answer, which
/// includes -1.
pub(crate) fn answer(lua: &mut Lua, shared: &Shared, signal: usize, function: &str) -> Option<i32> {
    let values = run(lua, shared, signal, function, Vec::new())?;
    let value = values.first()?.to_num()? as i32;
    (value != -1).then_some(value)
}

pub(crate) fn install(lua: &mut Lua, shared: &Rc<Shared>) {
    let own = shared.clone();
    lua.register("Call", move |lua, args| call(lua, &own, &args));
    let own = shared.clone();
    lua.register("SysCall", move |_, args| sys_call(&own, &args));
    let own = shared.clone();
    lua.register("Print", move |_, args| {
        let text: Vec<_> = args.iter().map(Value::to_display).collect();
        print(&own, &text.join(" "));
        Ok(vec![])
    });
    lua.register("Is64Bit", |_, _| Ok(vec![Value::Bool(true)]));
    let own = shared.clone();
    lua.out = Box::new(move |text| print(&own, text));
}

fn print(shared: &Shared, text: &str) {
    let mut data = shared.data.borrow_mut();
    let name = data
        .signals
        .get(shared.current.get())
        .map_or(String::new(), |signal| signal.setup.label());
    data.log.push(format!("{name}: {text}"));
}

fn number(value: f32) -> Value {
    Value::Num(value)
}

fn num(args: &[Value], at: usize) -> Option<f32> {
    args.get(at).and_then(Value::to_num)
}

fn int(args: &[Value], at: usize) -> i32 {
    num(args, at).map_or(0, |value| value as i32)
}

fn text(args: &[Value], at: usize) -> String {
    match args.get(at) {
        Some(value @ (Value::Str(_) | Value::Num(_))) => value.to_display(),
        _ => String::new(),
    }
}

/// The argument of a message as the bytes the script made it of. Scripts put numbers into single
/// bytes with `string.char`, and those over 127 are no UTF-8.
fn bytes(args: &[Value], at: usize) -> Vec<u8> {
    match args.get(at) {
        Some(Value::Str(value)) => value.to_vec(),
        _ => text(args, at).into_bytes(),
    }
}

/// Flags are written as 0 and 1 as often as false and true.
fn flag(args: &[Value], at: usize) -> bool {
    match args.get(at) {
        Some(Value::Num(value)) => *value != 0.0,
        Some(value) => value.truthy(),
        None => false,
    }
}

fn sys_call(shared: &Shared, args: &[Value]) -> LResult<Vec<Value>> {
    let Some(target) = args.first().map(Value::to_display) else {
        return Err(Throw::msg("bad argument #1 to 'SysCall' (string expected)"));
    };
    let (path, function) = target.rsplit_once(':').unwrap_or(("", &target));
    let Ok(mut scenario) = shared.scenario.try_borrow_mut() else {
        return Ok(vec![]);
    };
    scenario
        .syscall(path, function, &args[1..])
        .unwrap_or(Ok(vec![]))
}

fn call(lua: &mut Lua, shared: &Shared, args: &[Value]) -> LResult<Vec<Value>> {
    let Some(target) = args.first().map(Value::to_display) else {
        return Err(Throw::msg("bad argument #1 to 'Call' (string expected)"));
    };
    let (child, function) = target.rsplit_once(':').unwrap_or(("", &target));
    let args = &from_top(&args[1..], arity(function));
    let me = shared.current.get();
    if me >= shared.data.borrow().signals.len() {
        return Ok(vec![]);
    }
    Ok(match function {
        "SendSignalMessage" => send(lua, shared, me, args),
        "GetNextSignalState" => {
            vec![number(next_state(lua, shared, me, args, "GetSignalState"))]
        }
        "GetNextDistantState" => {
            vec![number(next_state(lua, shared, me, args, "GetDistantState"))]
        }
        "GetConnectedLink" => {
            let from = usize::try_from(int(args, 2)).ok();
            let link = from.and_then(|from| connected_link(shared, me, from));
            vec![number(link.map_or(-1.0, |link| link as f32))]
        }
        "GetSimulationTime" | "IsExpertMode" => {
            let Ok(mut scenario) = shared.scenario.try_borrow_mut() else {
                return Ok(vec![]);
            };
            return scenario.syscall("", function, &[]).unwrap_or(Ok(vec![]));
        }
        "SendConsistMessage" => {
            let (message, argument) = (int(args, 0), bytes(args, 1));
            // Only while the signal is handling a train is there one to send to.
            let handled = shared.data.borrow().handled;
            if handled.is_some_and(|train| train.player)
                && !pass::is_excused(lua, shared, me, message)
            {
                let output = crate::Output::Consist { message, argument };
                shared.data.borrow_mut().outputs.push(output);
            }
            Vec::new()
        }
        _ => own(shared, me, child, function, args),
    })
}

/// How many values the game reads for a signal call, where that is fixed.
fn arity(function: &str) -> Option<usize> {
    Some(match function {
        "SendSignalMessage" => 5,
        "GetNextSignalState" | "GetNextDistantState" => 4,
        "GetConnectedLink" => 3,
        "SendConsistMessage" | "ActivateNode" | "SetText" => 2,
        "GetTrackSpeedLimit"
        | "GetLinkSpeedLimit"
        | "GetLinkFeatherChar"
        | "GetLinkApproachControl"
        | "GetLinkLimitedToYellow"
        | "SetSignalState"
        | "Set2DMapSignalState"
        | "Set2DMapProSignalState"
        | "SetCrossingState"
        | "ActivateEntity" => 1,
        _ => return None,
    })
}

/// The arguments as the game reads them: from the top of the stack, the last one first. So
/// extra ones at the front are never read, and missing ones are the first ones, read as nil
/// (spec: lua-runtime, "Argument order in native functions").
fn from_top(args: &[Value], count: Option<usize>) -> Vec<Value> {
    let Some(count) = count else {
        return args.to_vec();
    };
    let kept = &args[args.len().saturating_sub(count)..];
    let mut aligned = vec![Value::Nil; count - kept.len()];
    aligned.extend_from_slice(kept);
    aligned
}

/// `SendSignalMessage(message, argument, direction, link, index)`: whether a signal link was
/// found, and whether the track ran out. The receiver has run when this returns.
fn send(lua: &mut Lua, shared: &Shared, me: usize, args: &[Value]) -> Vec<Value> {
    let (message, argument) = (int(args, 0), bytes(args, 1));
    let (direction, link, index) = (int(args, 2), int(args, 3), int(args, 4));
    let (found, ran_out) = {
        let data = shared.data.borrow();
        let id = usize::try_from(index)
            .ok()
            .map(|link| LinkId { signal: me, link });
        let ahead = direction > 0;
        let walk = id.and_then(|id| {
            let place = data.signals[me].setup.links.get(id.link)?.place?;
            data.links.walk_from(id, place, ahead)
        });
        match walk {
            Some(mut walk) => {
                let found = std::iter::from_fn(|| walk.next(&data.links, &data.graph))
                    // Whether it faces as the sending link does, against what was asked.
                    .find(|found| (found.same_way == ahead) == (link == 1));
                (found.map(|found| found.id), walk.ran_out())
            }
            None => (None, false),
        }
    };
    if let Some(to) = found
        && message >= 0
    {
        // The receiver sees it come from the other side, unless it faces the other way.
        let heard = if link < 0 { direction } else { -direction };
        deliver(lua, shared, to, message, &argument, heard);
    }
    // The game has no boolean result: both are pushed as integers (`cScriptState::PushInt`).
    let flag = |set: bool| number(if set { 1.0 } else { 0.0 });
    vec![flag(found.is_some()), flag(ran_out)]
}

/// `GetNextSignalState(argument, direction, link, index)`: what the next signal with an answer
/// says; 0 if none has.
fn next_state(lua: &mut Lua, shared: &Shared, me: usize, args: &[Value], function: &str) -> f32 {
    let (direction, link, index) = (int(args, 1), int(args, 2), int(args, 3));
    let Ok(index) = usize::try_from(index) else {
        return 0.0;
    };
    let from = LinkId {
        signal: me,
        link: index,
    };
    let next = next_with_answer(lua, shared, from, (direction > 0, link != 0), function);
    next.map_or(0.0, |(_, state)| state as f32)
}

/// Asks the heads (link 0) of the signals on from a link until one has an answer: which, and
/// what it is.
///
/// As in the game, each step walks on from the link found last: `ahead` and `same_way` are taken
/// relative to that link, and its own signal's links are passed over. Coming back to a link
/// already met ends it.
pub(crate) fn next_with_answer(
    lua: &mut Lua,
    shared: &Shared,
    mut from: LinkId,
    (ahead, same_way): (bool, bool),
    function: &str,
) -> Option<(usize, i32)> {
    let mut met = vec![from];
    loop {
        let found = {
            let data = shared.data.borrow();
            let links = &data.signals[from.signal].setup.links;
            let mut walk = data
                .links
                .walk_from(from, links.get(from.link)?.place?, ahead)?;
            std::iter::from_fn(|| walk.next(&data.links, &data.graph)).find(|found| {
                (found.same_way == ahead) == same_way && found.id.signal != from.signal
            })?
        };
        if met.contains(&found.id) {
            return None;
        }
        met.push(found.id);
        // Only a signal's head has a say; other links are stepped over.
        if found.id.link == 0
            && let Some(state) = answer(lua, shared, found.id.signal, function)
        {
            return Some((found.id.signal, state));
        }
        from = found.id;
    }
}

/// `GetConnectedLink(argument, direction, index)`: the link of this signal that the track
/// leads to from link `index` as the points are set.
pub(crate) fn connected_link(shared: &Shared, me: usize, index: usize) -> Option<usize> {
    let data = shared.data.borrow();
    let place = data.signals[me].setup.links.get(index)?.place?;
    let id = LinkId {
        signal: me,
        link: index,
    };
    let mut walk = data.links.walk_from(id, place, true)?;
    std::iter::from_fn(|| walk.next(&data.links, &data.graph))
        .find(|found| found.same_way && found.id.signal == me)
        .map(|found| found.id.link)
}

/// The calls that only concern the signal itself.
fn own(shared: &Shared, me: usize, child: &str, function: &str, args: &[Value]) -> Vec<Value> {
    let mut data = shared.data.borrow_mut();
    let (handled, origin) = (data.handled, data.origin);
    let data = &mut *data;
    let night = data.night;
    let signal = &mut data.signals[me];
    let setup = &signal.setup;
    // Links past the first have a record in the route.
    let record = usize::try_from(int(args, 0))
        .ok()
        .filter(|&index| index > 0)
        .and_then(|index| setup.links.get(index))
        .map(|link| &link.record);
    let track_speed = || {
        let link = usize::try_from(int(args, 0))
            .ok()
            .and_then(|index| setup.links.get(index));
        link.and_then(|link| link.track_speed).unwrap_or(-1.0)
    };
    match function {
        "BeginUpdate" => signal.wants_update = true,
        "EndUpdate" => signal.wants_update = false,
        "GetId" => return vec![Value::str(&setup.id)],
        "GetClientData" => return vec![Value::str(&setup.client_data)],
        "GetLinkCount" => return vec![number(setup.links.len() as f32)],
        "GetControlMode" => return vec![number(setup.control_mode as f32)],
        "GetCurrentControlMode" => return vec![number(CURRENT_MODE)],
        "GetJunctionType" => return vec![number(setup.junction_type as f32)],
        "GetAspectLimitingSpeed" => return vec![number(setup.aspect_limiting_speed)],
        "GetTrackSpeedLimit" => return vec![number(track_speed())],
        "GetLinkSpeedLimit" => {
            let limit = if int(args, 0) == 0 {
                // Link 0 has no record: the track's limit there, raw in the rules' unit.
                setup
                    .links
                    .first()
                    .and_then(|link| link.track_raw)
                    .map_or(-1.0, |raw| raw as f32)
            } else {
                record
                    .filter(|record| record.speed_limit != 0)
                    .map_or(-1.0, |record| record.speed_limit as f32)
            };
            return vec![number(limit)];
        }
        "GetLinkFeatherChar" => {
            let letter = record.and_then(|record| record.indicator.bytes().next());
            return vec![number(f32::from(letter.unwrap_or(0)))];
        }
        "GetLinkApproachControl" => {
            let control = record.map_or(0, |record| record.approach_control);
            return vec![number(control as f32)];
        }
        "GetLinkLimitedToYellow" => {
            // 1 or 0, an integer: scripts test `~= 0`, which `false` would pass.
            let limited = record.is_some_and(|record| record.limit_to_yellow);
            return vec![number(if limited { 1.0 } else { 0.0 })];
        }
        "GetConsistSpeed" => return vec![number(handled.map_or(0.0, |train| train.speed.abs()))],
        "GetConsistType" => return vec![number(handled.map_or(0.0, |train| train.class as f32))],
        "SetSignalState" => signal.state = int(args, 0),
        "Set2DMapSignalState" => signal.map_state = int(args, 0),
        "Set2DMapProSignalState" => signal.map_pro_state = int(args, 0),
        "SetCrossingState" => signal.crossing_state = int(args, 0),
        // Scripts ask this of a child to find out whether they have it.
        "getNearPosition" => {
            let Some(part) = setup.part(child, |_| true) else {
                return Vec::new();
            };
            let places = setup.parts.iter().zip(&setup.positions);
            let place = places.into_iter().find(|(known, _)| known.id == part);
            let [x, height, z] = place.map_or([0.0; 3], |(_, &place)| place);
            let [east, north] = origin.metres();
            return [x - east, height, z - north]
                .map(|metres| number(metres as f32))
                .into();
        }
        "ActivateNode" => {
            let Some(part) = setup.part(child, |part| part.model) else {
                return Vec::new();
            };
            let node = text(args, 0).to_lowercase();
            let shown = flag(args, 1);
            let nodes = &mut signal.look.nodes;
            if node == "all" {
                nodes.retain(|(of, _), _| *of != part);
            }
            if nodes.insert((part, node), shown) != Some(shown) {
                data.changed.insert(me);
            }
        }
        "ActivateEntity" => {
            let Some(part) = setup.part(child, |_| true) else {
                return Vec::new();
            };
            let on = num(args, 0) == Some(1.0);
            if signal.look.switch(&setup.parts, &part, on, night) {
                data.changed.insert(me);
            }
        }
        // IDA `cSoundComponent::Lua_SetParameter` 0x180d1d5e0: a plain set of the controller, and
        // nothing for a sound that is switched off.
        "SetParameter" => {
            if let Some(value) = num(args, 1)
                && let Some(part) = setup.part(child, |part| part.sound)
                && !signal.look.inactive.contains(&part)
            {
                signal.look.sounds.insert((part, text(args, 0)), value);
            }
        }
        "Activate" | "SetColour" | "GetColour" | "SetRange" | "GetRange" | "SetUmbraAngle"
        | "GetUmbraAngle" | "SetPenumbraAngle" | "GetPenumbraAngle" => {
            // A point light has no cone, and does not have the functions for it.
            let answers =
                |light: LightDefaults| light.cone.is_some() || !function.ends_with("mbraAngle");
            let Some(part) = setup.part(child, |part| part.light.is_some_and(answers)) else {
                return Vec::new();
            };
            let defaults = setup.parts.iter().find(|known| known.id == part);
            let defaults = defaults.and_then(|known| known.light);
            let light = signal.look.lights.entry(part).or_default();
            return light.call(function, args, defaults).unwrap_or_default();
        }
        "SetText" => {
            let Some(part) = setup.part(child, |part| part.model) else {
                return Vec::new();
            };
            let written = text(args, 0);
            let key = (part, int(args, 1));
            if signal.look.texts.get(&key) != Some(&written) {
                signal.look.texts.insert(key, written);
                data.changed.insert(me);
            }
        }
        _ => {
            let (values, moved) = animate(signal, child, function, args);
            if moved {
                data.changed.insert(me);
            }
            return values;
        }
    }
    Vec::new()
}

/// The animation calls, on the first part `child` names that has the animation: one without it
/// leaves the call to the next. Returns what the script gets and whether any node moved.
fn animate(signal: &mut Signal, child: &str, function: &str, args: &[Value]) -> (Vec<Value>, bool) {
    let name = text(args, 0);
    let look = &mut signal.look;
    let has = |part: &Part| (look.clips.get(&part.id)).is_some_and(|clips| clips.contains(&name));
    let Some(part) = signal.setup.part(child, has) else {
        return (Vec::new(), false);
    };
    let Some(clips) = look.clips.get_mut(&part).filter(|c| c.contains(&name)) else {
        return (Vec::new(), false);
    };
    let seconds = num(args, 1).unwrap_or(0.0);
    let value = match function {
        "AddTime" | "AddAnimTime" => Some(clips.add_time(&name, seconds).unwrap_or(0.0)),
        "SetTime" => Some(clips.set_time(&name, seconds).unwrap_or(0.0)),
        "SetAnimTime" => {
            clips.set_time(&name, seconds);
            None
        }
        "Reset" | "ResetAnim" => {
            clips.reset(&name);
            None
        }
        "PlayAnim" => {
            clips.play(&name, flag(args, 1), num(args, 2).unwrap_or(1.0));
            None
        }
        "StopAnim" => {
            clips.stop(&name);
            None
        }
        "GetAnimTime" => clips.time(&name),
        "GetAnimLength" => clips.length(&name),
        _ => return (Vec::new(), false),
    };
    let mut moved = false;
    for pose in clips.apply() {
        let node = (part.clone(), pose.node.to_lowercase());
        look.moved.insert(node, pose);
        moved = true;
    }
    (value.map(number).into_iter().collect(), moved)
}
