//! Messages along a train: `SendConsistMessage` from a vehicle runs the neighbour's
//! `OnConsistMessage` before it returns (IDA: `cRailVehicle::Lua_SendConsistMessage`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use lua::{Lua, Value};

/// The most messages put off in one go, so that two vehicles answering each other end.
const LATE_LIMIT: usize = 64;

pub(crate) type Vehicle = *const u8;

#[derive(Clone)]
struct Receiver {
    vehicle: Vehicle,
    name: String,
    lua: Rc<RefCell<Lua>>,
}

/// The trains, and the scripts of their vehicles.
#[derive(Default)]
pub(crate) struct Train {
    /// Each train front to back, and whether each vehicle faces the back of its train.
    pub trains: Vec<Vec<(Vehicle, bool)>>,
    receivers: Vec<Receiver>,
    /// Messages for a script that was still running (it sent the message being answered).
    late: VecDeque<(Receiver, Vec<Value>)>,
}

impl Train {
    pub fn add(&mut self, vehicle: Vehicle, name: &str, lua: Rc<RefCell<Lua>>) {
        self.receivers.push(Receiver {
            vehicle,
            name: name.to_string(),
            lua,
        });
    }

    /// Forgets one script.
    pub fn remove(&mut self, lua: &Rc<RefCell<Lua>>) {
        self.receivers.retain(|r| !Rc::ptr_eq(&r.lua, lua));
    }
}

/// Sends from `from` to the vehicle in front (`direction` 0) or behind, as the sender faces.
/// False if there is none.
pub(crate) fn send(
    train: &RefCell<Train>,
    log: &RefCell<Vec<String>>,
    from: Vehicle,
    id: i32,
    text: &[u8],
    direction: i32,
) -> bool {
    let (receivers, args) = {
        let train = train.borrow();
        let found = train.trains.iter().find_map(|cars| {
            let at = cars.iter().position(|&(car, _)| car == from)?;
            Some((cars, at))
        });
        let Some((cars, at)) = found else {
            return false;
        };
        let behind = (direction != 0) != cars[at].1;
        let to = if behind {
            Some(at + 1)
        } else {
            at.checked_sub(1)
        };
        let Some(&(to, flipped)) = to.and_then(|to| cars.get(to)) else {
            return false;
        };
        // The receiver hears the direction as it faces, so that forwarding it on keeps it
        // going the same way along the train.
        let heard = i32::from(behind != flipped);
        let receivers: Vec<_> = train
            .receivers
            .iter()
            .filter(|r| r.vehicle == to)
            .cloned()
            .collect();
        let args = vec![
            Value::Num(id as f32),
            Value::bytes(text),
            Value::Num(heard as f32),
        ];
        (receivers, args)
    };
    for receiver in receivers {
        if !deliver(&receiver, log, &args) {
            train.borrow_mut().late.push_back((receiver, args.clone()));
        }
    }
    true
}

/// False if the script is busy.
fn deliver(receiver: &Receiver, log: &RefCell<Vec<String>>, args: &[Value]) -> bool {
    let Ok(mut lua) = receiver.lua.try_borrow_mut() else {
        return false;
    };
    let f = lua.get_global("OnConsistMessage");
    if matches!(f, Value::Func(_) | Value::Native(_))
        && let Err(e) = lua.call(f, args.to_vec())
    {
        log.borrow_mut()
            .push(format!("{}: OnConsistMessage: {}", receiver.name, e.text()));
    }
    true
}

/// Delivers the messages that had to wait. Call with no script running.
pub(crate) fn deliver_late(train: &RefCell<Train>, log: &RefCell<Vec<String>>) {
    for _ in 0..LATE_LIMIT {
        let Some((receiver, args)) = train.borrow_mut().late.pop_front() else {
            return;
        };
        deliver(&receiver, log, &args);
    }
    train.borrow_mut().late.clear();
}
