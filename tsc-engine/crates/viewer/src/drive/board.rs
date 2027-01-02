//! What the driver's HUD shows of the driven vehicle: its controls by the numbers the HUD layouts
//! know them by, and which brake is in hand (spec: `hud.md`).

use world::Cargo;

use super::*;
use crate::hud::control::{self, Dial};
use crate::hud::{EngineKind, OwnLayouts};

/// The state of the train brake in hand: the first of the brake's levers the vehicle has with a
/// notch the brake knows (`VirtualBrake`, `M8Brake`, then the combined lever), else the valve's
/// control `valve`, read as it always was.
pub(super) fn brake_in_hand_state(controls: &ControlSet, valve: &str) -> Option<usize> {
    let levers = ["VirtualBrake", "M8Brake", "ThrottleAndBrake"];
    let known = levers.into_iter().find_map(|name| {
        let lever = controls.setting(name)?;
        controls::known_brake_state(lever, controls.value(name)?)
    });
    known.or_else(|| {
        let lever = controls.setting(valve)?;
        Some(controls::read_brake_lever(lever, controls.value(valve)?).state)
    })
}

/// The HUD's side of the driven vehicle.
pub(super) struct Board {
    /// The control each number stands for.
    pub names: Vec<(u32, String)>,
    pub layouts: Option<Arc<OwnLayouts>>,
    /// The brake that the one brake slider works: of the train, the engine, or the dynamic one.
    pub hand: u32,
    /// Those of the brakes, from the train's on, that the power lever works too.
    joined: [bool; 3],
    horn: HornButton,
}

/// The HUD's horn button: the longer it is held, the further it opens the horn.
#[derive(Debug, Default)]
struct HornButton {
    held: bool,
    /// 0 to 1.
    pressure: f32,
}

impl HornButton {
    /// How far the pressure goes in a second, as all layouts have it.
    const RATE: f32 = 1.0;

    /// The pressure after `seconds`, if it changed.
    fn step(&mut self, seconds: f32) -> Option<f32> {
        let by = if self.held { Self::RATE } else { -Self::RATE } * seconds;
        let pressure = (self.pressure + by).clamp(0.0, 1.0);
        let changed = pressure != self.pressure;
        self.pressure = pressure;
        changed.then_some(pressure)
    }
}

impl Board {
    pub fn of(library: &Library, opened: &Opened, path: &Path, controls: &ControlSet) -> Self {
        let blueprint = &opened.blueprint;
        let gear = opened.car.brake_gear.as_ref();
        let vacuum = gear.is_some_and(physics::BrakeGear::is_vacuum_only);
        let mut names = control::of_vehicle(controls, vacuum);
        names.extend(blueprint.hud.controls.iter().cloned());
        // The levers that one for power and brake moves are not shown beside it.
        let links = controls
            .setting("ThrottleAndBrake")
            .map_or(&[][..], |lever| &lever.links[..lever.lending]);
        let moves = |name: &str| links.iter().any(|link| link.control == name);
        // The game has this one class by its name.
        let all = controls.exists("ThrottleAndBrake") && blueprint.name.starts_with("Class 377");
        Self {
            names,
            layouts: own_layouts(library, blueprint, path),
            hand: control::TRAIN_BRAKE,
            joined: [
                all,
                all || moves("EngineBrakeControl"),
                // The first of the M8's own levers does the dynamic brake.
                all || moves("DynamicBrake") || controls.exists("M8Brake"),
            ],
            horn: HornButton::default(),
        }
    }

    /// The name of the control numbered `id`.
    pub fn name(&self, id: u32) -> Option<&str> {
        let found = self.names.iter().find(|(own, _)| *own == id);
        found.map(|(_, name)| name.as_str())
    }

    /// Whether the train brake is worked by the lever for power and brake alone.
    pub fn brake_is_joined(&self) -> bool {
        self.joined[0]
    }

    /// Whether `id` is a brake with a lever of its own.
    fn has_brake(&self, id: u32) -> bool {
        let at = id.checked_sub(control::TRAIN_BRAKE);
        let joined = at.and_then(|at| self.joined.get(at as usize));
        joined == Some(&false) && self.name(id).is_some()
    }

    /// Takes the next brake there is in hand, or `id` if it is there.
    pub fn take_brake(&mut self, id: Option<u32>) {
        let first = control::TRAIN_BRAKE;
        let order = match id {
            Some(id) => vec![id],
            None => (1..3)
                .map(|by| first + (self.hand - first + by) % 3)
                .collect(),
        };
        if let Some(&id) = order.iter().find(|&&id| self.has_brake(id)) {
            self.hand = id;
        }
    }
}

/// The files of the HUD layouts a vehicle brings.
fn own_layouts(
    library: &Library,
    blueprint: &VehicleBlueprint,
    path: &Path,
) -> Option<Arc<OwnLayouts>> {
    let inside = path.strip_prefix(library.root()).ok()?;
    let product: PathBuf = inside.iter().take(2).collect();
    let find = |file: &str, ending: &str| {
        let file = file.replace('\\', "/");
        if file.is_empty() {
            return None;
        }
        let file = format!("{}/{file}", product.to_str()?);
        let whole = || library.find(&format!("{file}{ending}"));
        library.find(&file).or_else(whole)
    };
    let files = &blueprint.hud;
    let layouts = OwnLayouts {
        full: find(&files.full, ".dlg"),
        minimal: find(&files.minimal, ".dlg"),
        picture: find(&files.picture, ".tga"),
    };
    (layouts.full.is_some() || layouts.minimal.is_some()).then(|| Arc::new(layouts))
}

impl Drive {
    /// Takes the next brake in hand, or this one.
    pub fn take_brake(&mut self, id: Option<u32>) {
        self.desk.board.take_brake(id);
    }

    /// The HUD's horn button goes down or comes up.
    pub(super) fn press_horn(&mut self, held: bool) {
        self.desk.board.horn.held = held;
    }

    /// Opens or closes the horn by the HUD's button.
    pub(super) fn work_horn_button(&mut self, seconds: f64) {
        let board = &mut self.desk.board;
        let Some(pressure) = board.horn.step(seconds as f32) else {
            return;
        };
        if let Some(name) = board.name(control::HORN).map(str::to_owned)
            && self.vehicle.borrow().player_may_use(&name)
        {
            self.controls_mut().set_target(&name, pressure);
        }
    }

    /// The brake in hand, if the vehicle has one apart from the power lever.
    pub(super) fn brake_in_hand(&self) -> Option<u32> {
        let board = &self.desk.board;
        board.has_brake(board.hand).then_some(board.hand)
    }

    /// The brakes that have a lever of their own.
    pub(super) fn brakes_there(&self) -> Vec<u32> {
        let ids = control::TRAIN_BRAKE..=control::DYNAMIC_BRAKE;
        ids.filter(|&id| self.desk.board.has_brake(id)).collect()
    }

    /// The controls the HUD layouts show, by their numbers.
    pub(super) fn dials(&self) -> Vec<(u32, Dial)> {
        let controls = self.controls();
        let scenario = self.scenario.borrow();
        let emergency = controls.value("EmergencyBrake").is_some_and(|v| v != 0.0);
        let board = &self.desk.board;
        let dial = |(id, name): &(u32, String)| {
            let max = controls.maximum(name)?;
            let mut value = controls.value(name)?;
            // The train brake's lever stands at its end then (0x180F015D9).
            if emergency && *id == control::TRAIN_BRAKE {
                value = max;
            }
            let mut pointed_out = scenario.highlighted.keys();
            let dial = Dial {
                lever: Lever {
                    value,
                    min: controls.minimum(name)?,
                    max,
                },
                notch: controls.shown_notch(name).cloned(),
                pointed_out: pointed_out.any(|own| own.eq_ignore_ascii_case(name)),
            };
            Some((*id, dial))
        };
        board.names.iter().filter_map(dial).collect()
    }

    /// The state the train brake's lever has it in, if the vehicle has one (spec: `hud.md`, rules
    /// 10 and 25).
    pub(super) fn brake_state(&self) -> Option<usize> {
        let car = &self.fleet.get(self.driver)?.opened.car;
        car.brake_gear.as_ref()?;
        brake_in_hand_state(&self.controls(), car.train_brake_control())
    }

    /// What kind of engine the driven vehicle has, for which layout its HUD has.
    pub(super) fn engine_kind(&self) -> EngineKind {
        let unit = self.fleet.get(self.driver);
        match unit.and_then(|unit| unit.opened.car.engine.as_ref()) {
            Some(Engine::Electric(_)) => EngineKind::Electric,
            Some(Engine::Geared(engine)) if !engine.automatic => EngineKind::Geared,
            Some(Engine::Diesel(_) | Engine::Geared(_)) => EngineKind::Diesel,
            None => EngineKind::Steam,
        }
    }

    /// How full the driven vehicle's tank of `cargo` is, 0 to 1.
    pub(super) fn tank(&self, cargo: Cargo) -> Option<f32> {
        let mut loads = self.fleet.get(self.driver)?.loads.iter();
        loads.find_map(|load| load.share_of(cargo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(names: &[u32], joined: [bool; 3]) -> Board {
        Board {
            horn: HornButton::default(),
            names: names.iter().map(|&id| (id, String::new())).collect(),
            layouts: None,
            hand: control::TRAIN_BRAKE,
            joined,
        }
    }

    #[test]
    fn the_brakes_there_are_taken_in_turn() {
        use control::{DYNAMIC_BRAKE, ENGINE_BRAKE, TRAIN_BRAKE};
        let mut all = board(&[TRAIN_BRAKE, ENGINE_BRAKE, DYNAMIC_BRAKE], [false; 3]);
        for next in [ENGINE_BRAKE, DYNAMIC_BRAKE, TRAIN_BRAKE] {
            all.take_brake(None);
            assert_eq!(all.hand, next);
        }
        let mut joined = board(
            &[TRAIN_BRAKE, ENGINE_BRAKE, DYNAMIC_BRAKE],
            [false, true, false],
        );
        joined.take_brake(None);
        assert_eq!(joined.hand, DYNAMIC_BRAKE);
        joined.take_brake(Some(ENGINE_BRAKE));
        assert_eq!(joined.hand, DYNAMIC_BRAKE);
        joined.take_brake(Some(TRAIN_BRAKE));
        assert_eq!(joined.hand, TRAIN_BRAKE);
        let mut alone = board(&[TRAIN_BRAKE], [false; 3]);
        alone.take_brake(None);
        assert_eq!(alone.hand, TRAIN_BRAKE);
    }

    #[test]
    fn the_horn_opens_while_its_button_is_held() {
        let mut horn = HornButton::default();
        assert_eq!(horn.step(0.5), None);
        horn.held = true;
        assert_eq!(horn.step(0.25), Some(0.25));
        assert_eq!(horn.step(2.0), Some(1.0));
        assert_eq!(horn.step(1.0), None);
        horn.held = false;
        assert_eq!(horn.step(0.5), Some(0.5));
        assert_eq!(horn.step(3.0), Some(0.0));
    }
}
