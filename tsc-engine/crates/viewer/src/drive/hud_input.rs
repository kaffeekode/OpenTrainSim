//! The HUD's levers and buttons: which control each works, and what the mouse does to it (spec:
//! `hud.md`).

use super::*;
use crate::hud::control as number;
use crate::hud_mouse::HudLever;

/// The places of the lights button, one after another.
const LIGHTS: u8 = 3;

/// The first of `names` that the vehicle has: a scripted vehicle's own lever goes before the
/// control the physics reads, which its script writes (`ResolveVirtualControlName`).
fn first_of(controls: &ControlSet, names: &[&'static str]) -> Option<&'static str> {
    names.iter().copied().find(|name| controls.exists(name))
}

/// The control a lever of the HUD shows and moves. With `combined`, one lever does power and brake;
/// a vehicle may still have a lever of its own for the brake beside it.
fn lever_control(controls: &ControlSet, lever: HudLever, combined: bool) -> Option<&'static str> {
    let names: &[_] = match lever {
        HudLever::Power if combined => &["VirtualThrottleAndBrake", "ThrottleAndBrake"],
        HudLever::Power => &["VirtualThrottle", "Regulator", "CombinedThrottleBrake"],
        HudLever::Reverser => &["UserVirtualReverser", "Reverser"],
        HudLever::Brake if combined => &["VirtualBrake", "M8Brake"],
        HudLever::Brake => &["VirtualBrake", "M8Brake", "TrainBrakeControl"],
        HudLever::Numbered(_) => &[],
    };
    first_of(controls, names)
}

/// What the lights are set to at the next click: the number of the button's next picture, as the
/// original does it, whatever the control's range.
fn next_light(value: f32) -> f32 {
    let next = value.round().clamp(0.0, f32::from(LIGHTS - 1)) + 1.0;
    if next < f32::from(LIGHTS) { next } else { 0.0 }
}

impl Drive {
    /// The control a lever of the HUD shows and moves.
    pub(super) fn hud_control(&self, lever: HudLever) -> Option<String> {
        if let HudLever::Numbered(id) = lever {
            // The one brake slider is that of the brake in hand.
            let id = if id == number::TRAIN_BRAKE {
                self.brake_in_hand()?
            } else {
                id
            };
            return self.desk.board.name(id).map(str::to_owned);
        }
        // Where one lever is all there is to the brake (the board joins them), none is beside it.
        if lever == HudLever::Brake && self.desk.board.brake_is_joined() {
            return None;
        }
        let combined = self.desk.power == Some("ThrottleAndBrake");
        lever_control(&self.controls(), lever, combined).map(str::to_owned)
    }

    /// Puts a lever of the HUD at `share` of its range. Scripts hear of it, unlike of a drag in
    /// the cab.
    pub fn hud_drag(&mut self, lever: HudLever, share: f32) {
        self.hud_place(lever, |_, minimum, maximum| {
            minimum + (maximum - minimum) * share
        });
    }

    /// Moves a lever of the HUD on by `gain`.
    pub fn hud_turn(&mut self, lever: HudLever, gain: f32) {
        self.hud_place(lever, |value, minimum, maximum| {
            (value + gain).clamp(minimum, maximum)
        });
    }

    /// Puts a lever of the HUD where `to` says, of its value, minimum and maximum.
    fn hud_place(&mut self, lever: HudLever, to: impl Fn(f32, f32, f32) -> f32) {
        let Some(name) = self.hud_control(lever) else {
            return;
        };
        if !self.vehicle.borrow().player_may_use(&name) {
            return;
        }
        let mut controls = self.controls_mut();
        if let (Some(value), Some(minimum), Some(maximum)) = (
            controls.value(&name),
            controls.minimum(&name),
            controls.maximum(&name),
        ) {
            controls.place(&name, to(value, minimum, maximum));
        }
    }

    /// Lets go of a lever of the HUD: it settles as when its key is let go.
    pub fn hud_release(&mut self, lever: HudLever) {
        if let Some(name) = self.hud_control(lever)
            && self.vehicle.borrow().player_may_use(&name)
        {
            self.controls_mut().release(&name);
        }
    }

    /// The button of the HUD for the control numbered `id` goes down or comes up. The horn sounds
    /// and the warning is answered while it is held, the emergency brake only goes on, and the
    /// others change over at each click.
    pub fn hud_switch(&mut self, id: u32, pressed: bool) {
        if id == number::HORN {
            return self.press_horn(pressed);
        }
        let Some(name) = self.desk.board.name(id).map(str::to_owned) else {
            return;
        };
        if !self.vehicle.borrow().player_may_use(&name) {
            return;
        }
        let mut controls = self.controls_mut();
        let (Some(value), Some(minimum), Some(maximum)) = (
            controls.target(&name),
            controls.minimum(&name),
            controls.maximum(&name),
        ) else {
            return;
        };
        match (id, pressed) {
            (number::AWS_RESET | number::EMERGENCY_BRAKE, true) => {
                controls.set_target(&name, maximum);
            }
            (number::AWS_RESET, false) => controls.set_target(&name, minimum),
            (number::LIGHTS, true) => controls.set_target(&name, next_light(value)),
            (_, true) => controls.toggle(&name),
            (_, false) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use controls::Setting;

    use super::*;

    fn controls(names: &[&str]) -> ControlSet {
        let setting = |name: &&str| Setting::new(name, 0.0, 1.0, 0.0);
        ControlSet::new(names.iter().map(setting).collect())
    }

    #[test]
    fn a_scripted_vehicles_own_levers_go_first() {
        let plain = controls(&["Regulator", "TrainBrakeControl", "Reverser"]);
        let of = |controls: &ControlSet, lever| lever_control(controls, lever, false);
        assert_eq!(of(&plain, HudLever::Power), Some("Regulator"));
        assert_eq!(of(&plain, HudLever::Brake), Some("TrainBrakeControl"));
        assert_eq!(of(&plain, HudLever::Reverser), Some("Reverser"));
        let scripted = controls(&[
            "Regulator",
            "VirtualThrottle",
            "TrainBrakeControl",
            "M8Brake",
            "VirtualBrake",
            "Reverser",
            // The game does not take this one for the reverser.
            "VirtualReverser",
        ]);
        assert_eq!(of(&scripted, HudLever::Power), Some("VirtualThrottle"));
        assert_eq!(of(&scripted, HudLever::Brake), Some("VirtualBrake"));
        assert_eq!(of(&scripted, HudLever::Reverser), Some("Reverser"));
    }

    #[test]
    fn a_combined_lever_has_no_brake_beside_it() {
        let controls = controls(&["ThrottleAndBrake", "Regulator", "TrainBrakeControl"]);
        let of = |lever| lever_control(&controls, lever, true);
        assert_eq!(of(HudLever::Power), Some("ThrottleAndBrake"));
        assert_eq!(of(HudLever::Brake), None);
    }

    #[test]
    fn a_brake_lever_of_its_own_stands_beside_a_combined_one() {
        let controls = controls(&["ThrottleAndBrake", "VirtualBrake", "TrainBrakeControl"]);
        let of = |lever| lever_control(&controls, lever, true);
        assert_eq!(of(HudLever::Brake), Some("VirtualBrake"));
    }

    #[test]
    fn the_lights_go_round_their_places() {
        assert_eq!(next_light(0.0), 1.0);
        assert_eq!(next_light(1.0), 2.0);
        assert_eq!(next_light(2.0), 0.0);
        assert_eq!(next_light(3.0), 0.0);
    }
}
