//! A player's hands on a train: the levers, and the physics that answers them.
//!
//! This file holds the `Drive` type and what ties the parts together. The children: `vehicle` builds
//! the cars from blueprints, `children` finds what they hold, `input` turns keys and the mouse into
//! control changes, `brakes` runs the brake system and AWS, `cargo` the freight and fuel, `doors` the
//! passenger doors, `desk` the cabs and which one is driven from, `board` what the HUD's layouts show of the vehicle, `exhaust` the smoke, and `report` what the driver reads. `scenario` has what the scenario asks of the train and its script, and `conduct`
//! watches how well it is driven. `unit` is one vehicle's scripted half, `trains` the trains
//! the player does not drive and `gauges` what their engines show, and `hearing` what the camera hears.

use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use assets::Library;
use controls::ControlSet;
use glam::{DVec3, Mat3, Vec3};
use physics::{Car, Consist, Controls, Coupler, Curve, Diesel, Electric, Engine, Resistance};
use script::{
    Callback, Message, RestrictiveSignal, ScenarioState, ScriptHost, ScriptKind, SignalsNear,
    TrackProfile, Value, VehicleObject,
};
use signalling::{Look, PlacedSound, Restrictive};
use winit::keyboard::KeyCode;
use world::{
    Action, CabCamera, EngineSimBlueprint, Guid, InputMapper, Modifiers, NearOrigin, Traction,
    VehicleBlueprint, read_curve,
};

use crate::animate::{Animator, Update};
use crate::audio::{Audio, AudioVehicle, PlatformCrowd, TrainSound, Under};
use crate::cab_input::CabInput;
use crate::coupler::read_coupling;
use crate::hud::{Lever, Reading};
use crate::loader::Result;
use crate::placed_sound::Cycle;

mod board;
mod brakes;
mod cargo;
mod children;
mod conduct;
mod desk;
mod doors;
mod exhaust;
mod gauges;
pub mod headlights;
mod hearing;
mod hud_input;
mod input;
mod pad;
mod report;
mod saving;
mod scenario;
mod trains;
mod unit;
mod vehicle;
use board::Board;
use brakes::*;
use cargo::*;
pub(crate) use children::{CabChild, cab_children};
use children::{Children, children_of};
pub use conduct::Around;
use conduct::{Cause, Conduct};
pub use desk::CabSeat;
use desk::{Desk, Inside};
use exhaust::{Exhaust, Exhausts};
use gauges::Dials;
use saving::objects;
use trains::Other;
pub use trains::{Join, cutting_order};
use unit::*;
pub(crate) use vehicle::in_assets;
use vehicle::*;

const DOORS: [&str; 2] = ["DoorsOpenCloseRight", "DoorsOpenCloseLeft"];

/// A reading of the instruments.
pub struct Gauges {
    /// Metres per second.
    pub speed: f64,
    pub throttle: f32,
    pub reverser: f32,
    /// Fraction of the most the engine can pull.
    pub effort: f32,
    /// Metres per second squared.
    pub acceleration: f64,
}

/// One vehicle of a train to drive.
pub struct Vehicle {
    /// Its blueprint file.
    pub blueprint: std::path::PathBuf,
    /// Faces the back of the train.
    pub flipped: bool,
    /// The running number to give it; `None` for one from its numbering list.
    pub number: Option<String>,
    /// What a scenario has in it: whether its freight is loaded, and the level of each hold.
    pub cargo: Option<(bool, Vec<f32>)>,
    /// An engine out of use.
    pub disabled: bool,
}

/// The notches the `EmergencyBrake` button moves a brake lever to, the first one it has
/// (IDA 0x180bfa520).
const EMERGENCY_NOTCHES: [&str; 9] = [
    "Emergency",
    "Apply",
    "GraduatedSelfLapLimitedHolding",
    "GraduatedSelfLapLimited",
    "GraduatedSelfLapLimitedKeepPressure",
    "GraduatedSelfLap",
    "EPApply",
    "Direct",
    "ContinuousService",
];

/// When and in what a train is opened: what its scripts see from `Initialise`.
#[derive(Debug, Clone, Copy)]
pub struct Opening {
    /// Seconds since midnight.
    pub time_of_day: f64,
    pub season: i32,
    pub weather: environment::Conditions,
}

impl Default for Opening {
    /// Noon in summer, dry.
    fn default() -> Self {
        Self {
            time_of_day: 12.0 * 3600.0,
            season: 1,
            weather: environment::Conditions::default(),
        }
    }
}

/// Tells the scenario model the scripts read the time of day, the season and the weather.
fn tell(scenario: &mut ScenarioState, now: Opening) {
    scenario.time_of_day = now.time_of_day.rem_euclid(86_400.0);
    scenario.season = now.season;
    scenario.weather.precipitation_type = now.weather.precipitation_type;
    scenario.weather.density = now.weather.precipitation_density;
    scenario.weather.speed = now.weather.precipitation_speed;
}

/// A scenario model that says `at` from the start.
fn scenario_at(at: Opening) -> Rc<RefCell<ScenarioState>> {
    let mut scenario = ScenarioState::new();
    tell(&mut scenario, at);
    scenario.into_ref()
}

/// Writes a gauge in each of the units a cab may have a control for: `<name>PSI`, `<name>BAR`
/// and `<name>INCHES` (IDA 0x180bef8d0).
// ASSUMPTION(Q68): the three are conversions of the psi the brakes work in, vacuum too.
fn apply_pressure(controls: &mut ControlSet, name: &str, psi: f32) {
    let mut apply = |suffix: &str, value: f32| {
        let control = format!("{name}{suffix}");
        if controls.exists(&control) {
            controls.apply(&control, value);
        }
    };
    apply("PSI", psi);
    apply("BAR", psi * physics::BAR_PER_PSI);
    apply("INCHES", psi / physics::PSI_PER_INCH);
}

/// The difficulty the player drives at: Expert, so every lever and its keys work.
pub(crate) const LEVEL: controls::Difficulty = controls::Difficulty::Expert;

/// The most script messages (`Print`, errors) shown in all.
const LOG_LIMIT: usize = 200;

/// The distances of each vehicle's front and rear on a [`TrackProfile`].
pub type Places = Vec<(f32, f32)>;

/// Seconds the driver has to acknowledge an AWS warning.
const AWS_TIME: f32 = 3.7;

/// Where the built-in AWS is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Aws {
    Idle,
    /// Seconds left to acknowledge.
    Warning(f32),
    /// Time ran out: the emergency brake stays on until reset.
    Braking,
}

pub struct Drive {
    aws: Aws,
    consist: Consist,
    /// The driven vehicle: its levers, and what its scripts see and set.
    vehicle: Rc<RefCell<VehicleObject>>,
    /// Where positions given to scripts are measured from.
    origin: NearOrigin,
    /// Every vehicle's scripted half, front to back.
    fleet: Vec<Unit>,
    /// The trains nobody drives.
    others: Vec<Other>,
    opener: Opener,
    /// How the train is being driven.
    conduct: Conduct,
    /// The train is off the track: it goes nowhere any more.
    pub(crate) derailed: bool,
    /// The player's `GameplayCouplingOverride` option: any two types of coupling join.
    pub(crate) couple_any: bool,
    host: ScriptHost,
    /// What the scripts' scenario and global calls see.
    scenario: Rc<RefCell<ScenarioState>>,
    /// The driven vehicle has a script, for the report.
    scripted: bool,
    /// It goes on from a saved game, which its scripts are told.
    resumed: bool,
    /// The scenario is a career one (`eCareerScenarioClass`).
    pub(crate) career: bool,
    /// The player's `GameplayExitOnSPAD` option.
    pub(crate) exit_on_spad: bool,
    logged: usize,
    /// What the driver works it with.
    desk: Desk,
    /// The cab looked from.
    inside: Inside,
    /// Another cab the player has gone to, which is looked from once it is loaded.
    going: Option<Inside>,
    /// How many cabs in other vehicles were gone to.
    cabs_entered: u64,
    /// The couplers of the first vehicle to those of the last, metres (`GetConsistLength`).
    length: f32,
    /// What changed on each vehicle's model, not yet taken by [`take_updates`](Self::take_updates).
    updates: Vec<(Option<usize>, usize, Update)>,
    /// What the train sounds like, if it has sounds and a way to play them.
    audio: Option<Audio>,
    /// The slope under each bogie of each vehicle, if the route knows them.
    bogie_slopes: Option<Vec<Vec<f32>>>,
    /// Which vehicle is driven.
    driver: usize,
    /// The power asked for at the last step, for cancelling the dynamic brake.
    last_throttle: f32,
    /// What the `Headlights` control last asked, and each vehicle's channels for it.
    headlights: Option<headlights::Request>,
    channels: Vec<headlights::Channels>,
    /// The vehicle whose scripts were last told that the camera is inside, whether that is the
    /// passenger view, and the cab end they were told.
    camera_inside: Option<(script::ObjectRef, bool, u8)>,
    /// The line, for the scripts, and each vehicle's front and rear on it.
    line: Option<(Rc<TrackProfile>, Places)>,
}

impl Drive {
    /// What the scripts of a vehicle have done to its lights, by the name they used.
    pub fn lights(
        &self,
        train: Option<usize>,
        car: usize,
    ) -> Option<std::cell::Ref<'_, HashMap<String, script::Light>>> {
        let object = self.units(train).get(car)?.object.borrow();
        Some(std::cell::Ref::map(object, |object| &object.lights))
    }

    /// Whether `ActivateEntity` has switched off the child at `path` on a vehicle.
    pub fn is_off(&self, train: Option<usize>, car: usize, path: &[usize]) -> bool {
        let unit = self.units(train).get(car);
        unit.is_some_and(|unit| unit.object.borrow().is_off(path))
    }

    /// The head and tail lights asked of a vehicle. A train without a driver has none on
    /// (spec: `lights.md`).
    pub fn channels(&self, train: Option<usize>, car: usize) -> headlights::Channels {
        let channels = match train {
            None => Some(&self.channels),
            Some(other) => {
                let lit = self.others.get(other).and_then(|other| other.lit.as_ref());
                lit.map(|lit| &lit.channels)
            }
        };
        let channels = channels.and_then(|channels| channels.get(car));
        channels.copied().unwrap_or_default()
    }

    /// Passes the `Headlights` control to the lights. A change takes over the named lights from
    /// scripts, except those a script has just set.
    fn update_headlights(&mut self) {
        let request = {
            // The reverser as the vehicle has it, not the cab the driver sits in.
            let way = if self.consist.rear_cab { -1.0 } else { 1.0 };
            let controls = self.controls();
            let maximum = controls.setting("Headlights").map_or(0.0, |s| s.maximum);
            headlights::Request::read(
                controls.value("Headlights").unwrap_or(0.0),
                maximum,
                controls.value("Reverser").unwrap_or(0.0) * way,
            )
        };
        let changed = self.headlights.is_some_and(|last| last != request);
        for unit in &self.fleet {
            for (name, light) in &mut unit.object.borrow_mut().lights {
                let named = headlights::named(&name.to_lowercase()).is_some();
                // Switched on again with the vehicle, they go by the control as before. A change
                // reaches one that is switched off too.
                let again = std::mem::take(&mut light.with_vehicle);
                if (changed || again) && named && !light.written {
                    light.active = None;
                    light.awake |= changed;
                }
                light.written = false;
            }
        }
        if self.headlights != Some(request) {
            let flipped: Vec<_> = self.fleet.iter().map(|unit| unit.flipped).collect();
            self.channels = request.channels(&flipped, self.driver);
            self.headlights = Some(request);
        }
    }

    /// A train of one vehicle, from its blueprint file.
    pub fn open(library: &Arc<Library>, path: &Path, throttle: f32) -> Result<Self> {
        let vehicle = Vehicle {
            blueprint: path.to_owned(),
            flipped: false,
            number: None,
            cargo: None,
            disabled: false,
        };
        Self::open_consist(library, &[vehicle], 0, throttle)
    }

    /// A train of these vehicles, front to back, driven from the one at `driver`.
    pub fn open_consist(
        library: &Arc<Library>,
        vehicles: &[Vehicle],
        driver: usize,
        throttle: f32,
    ) -> Result<Self> {
        Self::open_consist_at(library, vehicles, driver, throttle, Opening::default())
    }

    /// As `open_consist`, with the time, season and weather the scripts see from `Initialise`,
    /// which runs as they load.
    pub fn open_consist_at(
        library: &Arc<Library>,
        vehicles: &[Vehicle],
        driver: usize,
        throttle: f32,
        opening: Opening,
    ) -> Result<Self> {
        let driver = driver.min(vehicles.len().saturating_sub(1));
        let driven = vehicles.get(driver).ok_or("a train needs a vehicle")?;
        let mut opener = Opener::new(library.clone());
        let mut consist = opener.consist(vehicles)?;
        consist.driver = driver;
        let opened = opener.open(&driven.blueprint)?;
        let blueprint = opened.blueprint.clone();
        for vehicle in vehicles {
            library.use_pack_of(&vehicle.blueprint);
        }
        let mut controls = ControlSet::new(blueprint.controls.clone());
        let desk = Desk::of(&mut opener, &opened, &driven.blueprint, &mut controls);
        let (power, brake) = (desk.power, desk.brake);
        println!(
            "keys: {}",
            desk.mapper
                .as_ref()
                .map_or("no input mapper found", |m| m.name.as_str())
        );
        println!(
            "driving {} vehicles of {:.0} t, {} pulling",
            consist.cars.len(),
            consist.cars.iter().map(|car| car.mass).sum::<f32>(),
            consist
                .cars
                .iter()
                .filter(|car| car.engine.is_some() && car.powered)
                .count(),
        );
        let seat = CabSeat {
            vehicle: driver,
            rear: false,
        };
        let inside = Inside::of(library, &blueprint, seat);
        println!(
            "cab: {} at {:?}",
            inside
                .model
                .as_ref()
                .map_or("no model".into(), |p| p.display().to_string()),
            inside.camera.as_ref().map(|cab| cab.viewpoints[0].offset),
        );
        // Without a throttle to start with, the lever goes to its default like any other.
        if throttle > 0.0 && power == Some("CombinedThrottleBrake") {
            controls.set_combined_throttle(throttle);
        } else if throttle > 0.0
            && let Some(power) = power
        {
            controls.set_value(power, throttle);
        }
        controls.set_value("Reverser", 1.0);
        println!(
            "controls: {} ({} with a lever); throttle keys move {}, brake keys move {}",
            controls.names().count(),
            controls
                .names()
                .filter(|name| controls.setting(name).is_some_and(|s| !s.levers.is_empty()))
                .count(),
            power.unwrap_or("nothing"),
            brake.or(power).unwrap_or("nothing"),
        );
        let mut vehicle = VehicleObject::new(controls);
        // Every vehicle of the player's consist answers `GetIsPlayer` with 1 (IDA: the flag is the
        // consist's); only the driven engine holds the key.
        vehicle.state.is_player = true;
        vehicle.state.has_key = true;
        let vehicle = vehicle.into_ref();
        let reader = library.clone();
        let scenario = scenario_at(opening);
        let mut host = ScriptHost::new(scenario.clone(), move |path| {
            reader.read(&in_assets(path))?.ok()
        });
        // The game's own `io.open` reads loose files only, from its folder.
        let finder = library.clone();
        host.set_file_finder(move |path| finder.find(&in_assets(path)));
        let mut fleet = vehicles
            .iter()
            .enumerate()
            .map(|(index, own)| opener.unit(own, (index == driver).then(|| vehicle.clone())))
            .collect::<Result<Vec<_>>>()?;
        fleet.iter_mut().for_each(|unit| unit.start_engine(true));
        // Before the scripts, which may send messages along the train as they start.
        host.set_consist(fleet.iter().map(Unit::listed));
        let mut scripted = false;
        for (index, unit) in fleet.iter().enumerate() {
            unit.object.borrow_mut().state.is_player = true;
            println!("vehicle {index}: RV number {}", unit.number());
            let ok = unit.load_script(&mut host, ScriptKind::Engine);
            unit.load_script(&mut host, ScriptKind::EngineSim);
            if index == driver {
                scripted = ok;
            }
        }
        println!(
            "{} scripts loaded; the driven vehicle's {}",
            host.len(),
            if scripted {
                "has one"
            } else {
                "has none, so the engine moves its levers"
            }
        );
        let audio = Audio::open(
            library,
            &fleet.iter().map(Unit::voice).collect::<Vec<_>>(),
            blueprint.cab_occlusion.as_ref(),
        );
        let drive = Self {
            length: fleet.iter().map(|unit| unit.opened.length()).sum(),
            consist,
            others: Vec::new(),
            opener,
            conduct: Conduct::default(),
            derailed: false,
            couple_any: false,
            vehicle,
            origin: NearOrigin::default(),
            fleet,
            host,
            scripted,
            resumed: false,
            career: false,
            exit_on_spad: false,
            logged: 0,
            desk,
            inside,
            going: None,
            cabs_entered: 0,
            updates: Vec::new(),
            audio,
            scenario,
            bogie_slopes: None,
            aws: Aws::Idle,
            driver,
            last_throttle: 0.0,
            headlights: None,
            channels: Vec::new(),
            camera_inside: None,
            line: None,
        };
        Ok(drive)
    }

    pub fn controls(&self) -> Ref<'_, ControlSet> {
        Ref::map(self.vehicle.borrow(), |vehicle| &vehicle.controls)
    }

    fn controls_mut(&self) -> RefMut<'_, ControlSet> {
        RefMut::map(self.vehicle.borrow_mut(), |vehicle| &mut vehicle.controls)
    }

    /// Where the driven vehicle's levers are, as its engine and brakes read them.
    fn levers(&self) -> Controls {
        Controls::read(&self.controls(), self.consist.cars.get(self.driver))
    }

    /// A vehicle of the driven train, front to back.
    pub fn vehicle(&self, index: usize) -> Option<&Rc<RefCell<VehicleObject>>> {
        self.fleet.get(index).map(|unit| &unit.object)
    }

    /// Where a vehicle is in the driven train now.
    pub fn place_of(&self, vehicle: &Rc<RefCell<VehicleObject>>) -> Option<usize> {
        let mut units = self.fleet.iter();
        units.position(|unit| Rc::ptr_eq(&unit.object, vehicle))
    }

    /// The wipers of a vehicle of the driven train.
    pub fn wiper_pairs(&self, index: usize) -> &[world::WiperPair] {
        let unit = self.fleet.get(index);
        unit.map_or(&[], |unit| &unit.opened.blueprint.animations.wipers)
    }

    /// The reverser starts at its default, not forwards.
    pub fn leave_reverser(&mut self) {
        self.controls_mut().start_at_default("Reverser");
    }

    /// Sets a control of the driven vehicle, as a script would.
    pub fn set_control(&mut self, name: &str, value: f32) {
        self.controls_mut().set_value(name, value);
    }

    /// The slope under each bogie of each vehicle, rise per metre in the direction the train
    /// runs. Without it every bogie has the `advance` slope.
    pub fn set_bogie_slopes(&mut self, slopes: Vec<Vec<f32>>) {
        self.bogie_slopes = Some(slopes);
    }

    /// Updates a vehicle's world position, for script calls such as `getNearPosition` and for
    /// its sounds, and which way its axes point.
    pub fn set_place(&mut self, train: Option<usize>, vehicle: usize, position: DVec3, axes: Mat3) {
        let origin = self.origin.metres();
        let units = match train {
            None => &mut self.fleet,
            Some(other) => match self.others.get_mut(other) {
                Some(other) => &mut other.fleet,
                None => return,
            },
        };
        if let Some(unit) = units.get_mut(vehicle) {
            unit.axes = axes;
            let mut object = unit.object.borrow_mut();
            object.position = position.into();
            object.axes = axes.to_cols_array_2d();
            object.origin = origin;
        }
    }

    /// Where positions given to scripts are measured from, from the next [`set_place`](Self::set_place).
    pub fn set_origin(&mut self, origin: NearOrigin) {
        self.origin = origin;
    }

    /// What `GetConsistType` answers in the scripts of a train: its driver's `ServiceClass`.
    pub fn set_class(&mut self, train: Option<usize>, class: i32) {
        for unit in self.units(train) {
            unit.object.borrow_mut().state.consist_type = class;
        }
    }

    /// What a vehicle's scripts call: who draws a child needs it for [`script::child_key`].
    pub fn children(&self, train: Option<usize>, vehicle: usize) -> Option<Rc<[script::Child]>> {
        let unit = self.units(train).get(vehicle)?;
        unit.object.borrow().children.clone()
    }

    /// Where a child of the driven train is on its vehicle now, if any there stands on a node.
    /// `path` is as in [`script::Child`].
    pub fn child_place(&self, vehicle: usize, path: &[usize]) -> Option<glam::Mat4> {
        let object = self.units(None).get(vehicle)?.object.borrow();
        let children = object.children.as_deref()?;
        let index = children.iter().position(|child| child.path == path)?;
        let matrix = object.follower.as_ref()?.matrix(index);
        Some(glam::Mat4::from_cols_array_2d(&matrix))
    }

    /// The latest `SetText` values sent by scripts, indexed by vehicle, child, and texture set.
    pub fn texts(&self, train: Option<usize>, vehicle: usize) -> HashMap<(String, i32), String> {
        self.units(train)
            .get(vehicle)
            .map(|unit| unit.object.borrow().texts.clone())
            .unwrap_or_default()
    }

    /// Which vehicle is driven.
    pub fn driver(&self) -> usize {
        self.driver
    }

    /// Tells every vehicle whether it is night, for its lights.
    pub fn set_night(&mut self, night: bool) {
        let others = self.others.iter().flat_map(|other| &other.fleet);
        for unit in self.fleet.iter().chain(others) {
            unit.object.borrow_mut().state.night = night;
        }
    }

    /// Tells the scripts and the sounds the time of day (seconds), the season and the weather.
    /// Returns the weather event chain a script has asked for since the last call.
    pub fn set_surroundings(
        &mut self,
        time: f64,
        season: i32,
        weather: &environment::Conditions,
    ) -> Option<String> {
        if let Some(audio) = &mut self.audio {
            audio.set_surroundings(time, season, weather.weather_type as i32);
        }
        let mut scenario = self.scenario.borrow_mut();
        tell(
            &mut scenario,
            Opening {
                time_of_day: time,
                season,
                weather: *weather,
            },
        );
        scenario.weather.chain_request.take()
    }

    /// Seconds of motion the physics has run.
    pub fn ran(&self) -> f64 {
        self.consist.ran()
    }

    /// The share of the physics' next step that has passed.
    pub fn share(&self) -> f64 {
        self.consist.share()
    }

    /// Runs the physics and returns how far the front vehicle went along its way, metres.
    /// `slope` is the rise per metre in the direction it faces.
    pub fn advance(&mut self, seconds: f64, slope: f32) -> f64 {
        self.desk.input.step(seconds);
        self.work_horn_button(seconds);
        self.tell_scripts(slope);
        self.host.frame(seconds);
        self.show_log();
        for other in self.others.iter_mut().filter(|other| other.settling > 0) {
            other.settling -= 1;
            other.tell_speeds();
        }
        // The host moves the levers of every vehicle that has a script of any kind. The engine
        // reads `Regulator` or `CombinedThrottleBrake` and nothing else: a lever that only a
        // script turns into power (`ThrottleAndBrake`) gives none without one.
        let others = self.others.iter().filter(|other| other.awake);
        for unit in others.flat_map(|other| &other.fleet).chain(&self.fleet) {
            if !self.host.is_scripted(&unit.listed().0) {
                unit.object.borrow_mut().controls.update(seconds);
            }
        }
        self.update_aws(seconds);
        self.update_headlights();
        self.hold_headlights();
        self.work_brake_controls();
        let (fuel, moved) = self.work_stores(seconds as f32);
        self.conduct.fuel += fuel;
        self.conduct.moved |= moved;
        self.apply_to_consist();
        self.apply_hand_brakes();
        self.apply_brake_failures();
        let levers = self.levers();
        let throttle = levers.throttle.clamp(0.0, 1.0);
        let moved = match &self.bogie_slopes {
            Some(slopes) => self.consist.advance_by_bogie(seconds, levers, slopes),
            None => self.consist.advance(seconds, levers, slope),
        };
        let moved = if self.derailed {
            self.consist.halt();
            0.0
        } else {
            moved
        };
        self.show_brake_gauges();
        self.show_speed_gauges(seconds as f32, throttle, levers.reverser != 0.0);
        if seconds > 0.0 {
            let others = self.others.iter_mut().filter(|other| other.awake);
            others.for_each(|other| other.show_gauges(seconds as f32));
        }
        self.animate(seconds as f32, moved);
        if let Some(audio) = &mut self.audio {
            let cars: Vec<f32> = (0..self.fleet.len())
                .map(|car| self.consist.car_speed(car) as f32)
                .collect();
            audio.feed(seconds, self.consist.speed() as f32, &cars);
        }
        moved
    }

    /// Whether the driver's vehicle runs on electricity.
    pub fn is_electric(&self) -> bool {
        let car = self.consist.cars.get(self.driver);
        matches!(
            car.and_then(|car| car.engine.as_ref()),
            Some(Engine::Electric(_))
        )
    }

    /// The couplers of the first vehicle to those of the last, metres, with the slack between.
    pub fn length(&self) -> f32 {
        self.length + self.gaps().iter().sum::<f64>() as f32
    }

    /// How far each vehicle stands from the next, metres between their coupling pivots.
    pub fn gaps(&self) -> &[f64] {
        self.consist.gaps()
    }

    /// Metres from the front of the train to each bogie that makes a sound.
    pub fn bogie_places(&self) -> &[f32] {
        self.audio
            .as_ref()
            .map_or(&[], |audio| audio.own().bogie_places())
    }

    /// Metres from the front of the train to where it is nearest to the camera, if that is near
    /// enough for the reverb to be that of the track there.
    pub fn nearest_the_camera(&self) -> Option<f32> {
        self.audio.as_ref()?.own().nearest()
    }

    /// The reverb of the track there, or none.
    pub fn set_reverb(&mut self, reverb: Option<world::BlueprintId>) {
        if let Some(audio) = &mut self.audio {
            audio.set_reverb(&self.opener.library, reverb);
        }
    }

    /// Sounds by the line, heard with the train's: those of a scenery `tile`, or with `None`
    /// those of the objects scripts run.
    pub fn place_sounds<'a>(
        &mut self,
        library: &Library,
        tile: Option<[i32; 2]>,
        sounds: impl Iterator<Item = (&'a PlacedSound, Option<Cycle>)>,
    ) {
        if let Some(audio) = &mut self.audio {
            audio.place(library, tile, sounds);
        }
    }

    /// Drops the sounds of the scenery tiles that are not ones to `keep`.
    pub fn keep_sound_tiles(&mut self, keep: impl Fn([i32; 2]) -> bool) {
        if let Some(audio) = &mut self.audio {
            audio.keep_tiles(keep);
        }
    }

    /// Lets the people of a platform be heard, or none.
    pub fn set_crowd(&mut self, library: &Library, crowd: Option<PlatformCrowd>) {
        if let Some(audio) = &mut self.audio {
            audio.set_crowd(library, crowd);
        }
    }

    /// What the script of an object by the line has told its sounds.
    pub fn tell_object(&mut self, object: Guid, look: &Look) {
        if let Some(audio) = &mut self.audio {
            audio.tell_object(object, look);
        }
    }

    /// Which sounds by the line the scripts of their objects have switched off.
    pub fn switch_objects(&mut self, is_off: impl Fn(Guid, &[usize]) -> bool) {
        if let Some(audio) = &mut self.audio {
            audio.switch_objects(is_off);
        }
    }

    /// What the track under a train is like, for its sounds.
    pub fn set_track(&mut self, train: Option<usize>, under: Under) {
        let sound = match train {
            None => self.audio.as_mut().map(Audio::own_mut),
            Some(other) => {
                let other = self.others.get_mut(other);
                other.and_then(|other| other.sound.as_mut())
            }
        };
        if let Some(sound) = sound {
            sound.set_track(under);
        }
    }

    /// What the scripts' scenario and global calls see, for the signal scripts to share.
    pub fn scenario(&self) -> Rc<RefCell<ScenarioState>> {
        self.scenario.clone()
    }

    /// The signals on the line that show warning or stop: how far each is ahead of the front
    /// of the train, or behind its rear, and in `speeds` the same of the speeds of the routes
    /// they are set for. `train` as for [`set_line`](Self::set_line).
    pub fn set_signals(
        &mut self,
        ahead: &[Restrictive],
        behind: &[Restrictive],
        [speeds_ahead, speeds_behind]: [Vec<(f32, f32)>; 2],
        (back, front): (f32, f32),
    ) {
        let at = |signal: &Restrictive, at: f32| RestrictiveSignal {
            at,
            state: signal.state,
            map_pro_state: signal.map_pro_state,
        };
        let near = Rc::new(SignalsNear {
            forwards: ahead.iter().map(|s| at(s, front + s.distance)).collect(),
            backwards: behind.iter().map(|s| at(s, back - s.distance)).collect(),
            speeds_forwards: speeds_ahead
                .into_iter()
                .map(|(distance, limit)| (front + distance, limit))
                .collect(),
            speeds_backwards: speeds_behind
                .into_iter()
                .map(|(distance, limit)| (back - distance, limit))
                .collect(),
        });
        for unit in &self.fleet {
            unit.object.borrow_mut().state.signals = near.clone();
        }
    }

    /// A signal's `SendConsistMessage`. The game reads the number: 15 is for the scripts'
    /// `OnCustomSignalMessage`, 11 the built-in AWS; the others are its own safety systems
    /// (spec: `signalling.md`).
    pub fn signal_message(&mut self, message: i32, argument: &[u8]) {
        match message {
            15 => {
                let heard = Callback::new("OnCustomSignalMessage", vec![Value::bytes(argument)]);
                for unit in &self.fleet {
                    if unit.object.borrow().state.is_engine {
                        let object: script::ObjectRef = unit.object.clone();
                        self.host.deliver_to_object(&object, &heard);
                    }
                }
                self.show_log();
            }
            // The built-in AWS (`cEngine::vf10`): nothing without an `AWSReset` control. A warning
            // starts a 3.7 s timer that the driver stops with `AWSReset`.
            // The game acts on 11 only when its control type is 2, which is Expert
            // (`cEngineSimCabControls::selectController`); the player drives at `LEVEL`.
            11 if LEVEL == controls::Difficulty::Expert => {
                let mut controls = self.controls_mut();
                if !controls.exists("AWSReset") {
                    return;
                }
                controls.set_value("AWS", 0.0);
                controls.set_value("AWSReset", 0.0);
                if argument == b"clear" {
                    if let Some(value) = controls.value("AWSClearCount") {
                        controls.set_value("AWSClearCount", value + 1.0);
                    }
                } else {
                    controls.set_value("AWSWarnCount", 1.0);
                    drop(controls);
                    self.aws = Aws::Warning(AWS_TIME);
                }
            }
            // TPWS (`cEngine::vf11`): these two arguments brake in emergency, above the simplest
            // level (`GameplayControlMethod` over 0).
            12 if controls::Difficulty::Intermediate.usable_at(LEVEL)
                && matches!(argument, b"blocked" | b"overspeed2") =>
            {
                self.conduct.cause = Cause::Safety;
                self.controls_mut().set_value("EmergencyBrake", 1.0);
            }
            // A signal passed at danger (`cEngine::vf14`): the drive ends if the player's option
            // `GameplayExitOnSPAD` is on (it is off by default) or in a career scenario.
            14 if self.career || self.exit_on_spad => {
                self.scenario.borrow_mut().signal_passed_at_danger();
            }
            // Otherwise it is scored as an operational error of type 2, worth 1.
            14 => self.scenario.borrow_mut().record_operational_error(2, 1.0),
            _ => {}
        }
    }

    /// The volume of everything and of ambient sounds, 0 to 1.
    pub fn set_volumes(&mut self, volumes: [f32; 2]) {
        if let Some(audio) = &mut self.audio {
            audio.set_volumes(volumes);
        }
    }

    /// Silences the sound until the next [`listen`](Self::listen).
    pub fn hold_sound(&mut self) {
        if let Some(audio) = &mut self.audio {
            audio.hold();
        }
    }

    /// Turns the sound effects on or off: see [`Audio::set_effects`].
    pub fn set_sound_effects(&mut self, on: bool) {
        if let Some(audio) = &mut self.audio {
            audio.set_effects(on);
        }
    }

    /// The line as it is now. `places` are the front and rear of each vehicle on it, and
    /// `train` the stretch the whole train covers, whose lowest limit is the current one.
    // The lowest limit anywhere under the train (spec: track, rule 2a).
    pub fn set_line(&mut self, profile: Rc<TrackProfile>, places: Places, train: (f32, f32)) {
        let (back, front) = train;
        let under = profile
            .limits
            .iter()
            .filter(|&&(from, _)| back < from && from <= front)
            .filter_map(|&(_, limit)| limit);
        let limit = under.chain(profile.limit_at(back)).reduce(f32::min);
        for unit in &self.fleet {
            unit.object.borrow_mut().state.track_speed_limit = limit;
        }
        self.line = Some((profile, places));
    }

    /// Takes the named lights of trains the computer drives back from their scripts, except those
    /// a script has just set, and on any train those switched on again with their vehicle.
    fn hold_headlights(&mut self) {
        for other in &self.others {
            let held = other.lit.as_ref().is_some_and(|lit| lit.held);
            for unit in &other.fleet {
                for (name, light) in &mut unit.object.borrow_mut().lights {
                    let again = std::mem::take(&mut light.with_vehicle);
                    let named = headlights::named(&name.to_lowercase()).is_some();
                    if (held || again) && named && !light.written {
                        light.active = None;
                    }
                    if held {
                        light.written = false;
                    }
                }
            }
        }
    }

    /// Shows and hides the lamp nodes of every vehicle's model, also of trains whose scripts are
    /// not loaded, and notes what that changed.
    fn show_lamp_nodes(&mut self) {
        let mut step = |train, fleet: &mut [Unit], lamps: Option<&[headlights::Channels]>, held| {
            let of = |index| {
                let channels = lamps.and_then(|cars| cars.get(index)).copied();
                channels.unwrap_or_default()
            };
            // A new request sets the lamps of the whole train, also where they stay the same.
            let asked = fleet.iter().enumerate().any(|(index, unit)| {
                let last = unit.lamps.as_ref();
                last.is_none_or(|last| last.channels != of(index))
            });
            for (index, unit) in fleet.iter_mut().enumerate() {
                let channels = of(index);
                let nodes = &mut unit.object.borrow_mut().nodes;
                let last = unit.lamps.as_ref();
                let anew = held || asked;
                let Some(lamps) = headlights::LampNodes::follow(last, channels, anew, nodes) else {
                    continue;
                };
                unit.lamps = Some(lamps.clone());
                let update = Update {
                    lamps: Some(lamps),
                    ..Update::default()
                };
                self.updates.push((train, index, update));
            }
        };
        step(None, &mut self.fleet, Some(&self.channels), false);
        for (other, train) in self.others.iter_mut().enumerate() {
            let lit = train.lit.as_ref();
            let held = lit.is_some_and(|lit| lit.held);
            let channels = lit.map(|lit| &lit.channels[..]);
            step(Some(other), &mut train.fleet, channels, held);
        }
    }

    /// Moves every vehicle's animations on, and notes what that changed.
    fn animate(&mut self, seconds: f32, moved: f64) {
        self.show_lamp_nodes();
        let mut step = |train, fleet: &mut [Unit], moved| {
            for (index, unit) in fleet.iter_mut().enumerate() {
                let object = &mut unit.object.borrow_mut();
                let update = unit
                    .animator
                    .step(seconds, moved, unit.flipped, LEVEL, object);
                if !update.is_empty() {
                    self.updates.push((train, index, update));
                }
            }
        };
        step(None, &mut self.fleet, moved);
        for (other, train) in self.others.iter_mut().enumerate() {
            if train.awake {
                step(
                    Some(other),
                    &mut train.fleet,
                    std::mem::take(&mut train.moved),
                );
            }
        }
    }

    /// What changed on the vehicles' models since the last call, as (train, vehicle, change) in
    /// order; the train is `None` for the driven one.
    /// Poses and visibility are for the vehicle's model, and for the cab if it is the driven one.
    pub fn take_updates(&mut self) -> Vec<(Option<usize>, usize, Update)> {
        std::mem::take(&mut self.updates)
    }

    /// Gives every vehicle's scripts what the simulation knows now.
    fn tell_scripts(&self, slope: f32) {
        let mass: f32 = self
            .consist
            .cars
            .iter()
            .map(|car| car.mass + car.cargo)
            .sum();
        for (index, unit) in self.fleet.iter().enumerate() {
            let mut object = unit.object.borrow_mut();
            let state = &mut object.state;
            if let Some((profile, places)) = &self.line
                && let Some(&(front, rear)) = places.get(index)
            {
                state.track = Some(profile.clone());
                (state.front, state.rear) = (front, rear);
            }
            // Speed is the vehicle's own and takes the sign of the way it faces, as effort does;
            // acceleration is the consist's and is the same for every vehicle (spec: GetSpeed,
            // GetAcceleration).
            let facing = if unit.flipped { -1.0 } else { 1.0 };
            state.speed = self.consist.car_speed(index) as f32 * facing;
            state.acceleration = self.consist.acceleration() as f32;
            state.tractive_effort = self.consist.effort() * facing;
            // Negative when the front points uphill (spec: GetGradient).
            state.gradient = -slope * 100.0;
            state.total_mass = mass;
            state.consist_mass = mass;
            state.consist_length = self.length;
        }
    }

    /// The train hit the end of the track.
    pub fn halt(&mut self) {
        self.consist.halt();
    }
}

#[cfg(test)]
mod tests;
