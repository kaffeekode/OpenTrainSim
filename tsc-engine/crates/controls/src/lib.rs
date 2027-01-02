//! The named numbers of a vehicle: levers, buttons and gauges.
//!
//! Spec: `tsc-spec/specs/controls.md`. Settings come from the vehicle blueprint (`world` reads
//! them); the values move here by the spec's rules (speed, notches, springs). Nothing here
//! knows about keys, files or physics.

mod brake_lever;
mod set;
mod setting;

pub use brake_lever::{
    BRAKE_STATES, BrakeLever, EMERGENCY, brake_state, known_brake_state, read_brake_lever,
};
pub use set::{ControlSet, MAX_STEP};
pub use setting::{Difficulty, Lever, Link, Notch, Notches, Setting};
