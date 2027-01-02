//! The people on the platforms near the player, and those seated in the trains (spec:
//! `passengers.md`). What they do is worked out in the `passengers` crate.
//!
//! `platforms` reads the platforms on a worker thread, `boarding` lets trains load at them,
//! `seated` shows and hides the people in the carriages.

mod boarding;
mod found;
mod seated;

use glam::Vec2;
use passengers::{Conditions, Person, Platform as Walked, State};

use super::*;
use crate::audio::PlatformCrowd;
use boarding::Loading;
use found::Found;
pub(super) use seated::{AFTER_STOP, Seated};

/// Metres from the player to the start of a platform within which it has people.
const REACH: f64 = 800.0;

/// The player's choices about the people on platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassengerOptions {
    /// The game's `GameplayPassengerCharacters`: there are any.
    pub shown: bool,
    /// The game's `DetailPassengerCharacters`, 0 to 2: how many.
    pub detail: u8,
}

impl PassengerOptions {
    /// None, few, some and many, as the settings page has them.
    pub const LEVELS: [&str; 4] = ["Off", "Few", "Some", "Many"];

    /// Which of [`LEVELS`](Self::LEVELS) it is.
    pub fn level(self) -> usize {
        if self.shown {
            1 + usize::from(self.detail.min(2))
        } else {
            0
        }
    }

    /// The options for one of [`LEVELS`](Self::LEVELS), or `None` past the last.
    pub fn of_level(level: usize) -> Option<Self> {
        let detail = u8::try_from(level.saturating_sub(1)).ok()?;
        (level < Self::LEVELS.len()).then_some(Self {
            shown: level > 0,
            detail,
        })
    }
}

impl Default for PassengerOptions {
    /// As the game begins on its two highest graphics settings.
    fn default() -> Self {
        Self {
            shown: true,
            detail: 2,
        }
    }
}

/// A platform with its people.
struct Station {
    found: Found,
    walked: Walked,
}

pub(super) struct People {
    pub options: PassengerOptions,
    workers: Workers<Tile, Vec<Found>>,
    /// Those of the tiles round the player.
    stations: HashMap<Tile, Vec<Station>>,
    /// The tile the player was on when they were last asked for.
    chosen_at: Option<Tile>,
    /// The trains that load.
    loadings: Vec<Loading>,
    /// The computer's trains that stand for people to get on and off, and whether the train is
    /// empty afterwards.
    calling: HashMap<usize, bool>,
    /// The player's doors were open at the last look.
    open: bool,
}

impl People {
    pub fn new(source: &Arc<Source>) -> Self {
        let source = source.clone();
        Self {
            options: PassengerOptions::default(),
            workers: Workers::with_threads(1, move |tile| source.platforms(tile)),
            stations: HashMap::new(),
            chosen_at: None,
            loadings: Vec::new(),
            calling: HashMap::new(),
            open: false,
        }
    }

    /// Forgets the trains, as when others take their place, and everyone on the platforms.
    pub fn clear(&mut self) {
        self.loadings.clear();
        self.calling.clear();
        self.open = false;
        for station in self.stations.values_mut().flatten() {
            station.walked.empty();
            for side in [0, 1] {
                station.walked.end_loading(side);
            }
        }
    }

    /// Asks for the platforms round `centre`, and takes those that have been read. The first
    /// time it waits for them, while the route is still loading.
    fn load(&mut self, centre: DVec3) {
        let here = tile_at(centre);
        let first = self.chosen_at.is_none();
        let near = |tile: Tile| (tile[0] - here[0]).abs() <= 1 && (tile[1] - here[1]).abs() <= 1;
        if self.chosen_at != Some(here) {
            self.chosen_at = Some(here);
            self.stations.retain(|&tile, _| near(tile));
            let around = (-1..=1).flat_map(|x| (-1..=1).map(move |z| [here[0] + x, here[1] + z]));
            let mut wanted: Vec<Tile> = around
                .filter(|tile| !self.stations.contains_key(tile))
                .collect();
            wanted.sort_by_key(|&tile| distance_squared(tile, here));
            self.workers.want(wanted.into_iter());
        }
        while let Some((tile, found)) = if first {
            self.workers.wait()
        } else {
            self.workers.take()
        } {
            if near(tile) {
                let stations = found.into_iter().map(Station::new);
                self.stations.insert(tile, stations.collect());
            }
        }
    }

    fn stations(&self) -> impl Iterator<Item = &Station> {
        self.stations.values().flatten()
    }

    fn station(&mut self, id: Guid) -> Option<&mut Station> {
        let mut stations = self.stations.values_mut().flatten();
        stations.find(|station| station.found.ribbon.id == id)
    }

    /// The platform that is heard from `ear`: the nearest one, if it is near enough.
    fn heard(&self, ear: DVec3) -> Option<PlatformCrowd<'_>> {
        /// Level metres to the nearest point of its line.
        const REACH: f64 = 300.2;
        let crowds = self.stations().filter_map(|station| {
            let place = station.beside(ear);
            let away = place - ear;
            let near = away.x.hypot(away.z) < REACH;
            near.then(|| PlatformCrowd {
                platform: station.found.ribbon.id,
                control: &station.found.sound,
                place,
                people: station.walked.people().len(),
            })
        });
        let away = |crowd: &PlatformCrowd| crowd.place.distance_squared(ear);
        crowds.min_by(|a, b| away(a).total_cmp(&away(b)))
    }

    /// How many people there are.
    pub fn count(&self) -> usize {
        self.stations()
            .map(|station| station.walked.people().len())
            .sum()
    }
}

impl Station {
    fn new(mut found: Found) -> Self {
        let Guid([a, b]) = found.ribbon.id;
        let seed = (a ^ b) as u32 ^ ((a ^ b) >> 32) as u32;
        let walked = Walked::new(std::mem::take(&mut found.setup), seed);
        Self { found, walked }
    }

    fn is_near(&self, centre: DVec3) -> bool {
        let away = self.found.origin - centre;
        away.x.hypot(away.z) < REACH
    }

    /// The point of its line nearest to `place`.
    fn beside(&self, place: DVec3) -> DVec3 {
        let origin = self.found.origin;
        let local = (place - origin).as_vec3();
        let point = self.walked.ground().nearest(Vec2::new(local.x, local.z));
        let [x, z] = point.place.as_dvec2().to_array();
        origin + DVec3::new(x, point.height.into(), z)
    }

    fn placement(&self, person: &Person) -> Placement {
        let place = person.place();
        let offset = DVec3::new(place.x.into(), person.height().into(), place.y.into());
        let ahead = person.ahead();
        // Their models look backwards.
        let back = Vec3::new(-ahead.x, 0.0, -ahead.y);
        Placement {
            position: self.found.origin + offset,
            axes: Mat3::from_cols(Vec3::Y.cross(back), Vec3::Y, back),
            palettes: person.palettes,
        }
    }
}

/// The people that are drawn, by model.
#[derive(Default)]
pub(super) struct Drawn<'a> {
    models: Vec<(&'a Arc<GpuModel>, Vec<Placement>, Vec<Posed<'a>>)>,
}

enum Posed<'a> {
    Own(NodePose),
    Shared(&'a NodePose),
}

impl Posed<'_> {
    fn pose(&self) -> &NodePose {
        match self {
            Self::Own(pose) => pose,
            Self::Shared(pose) => pose,
        }
    }
}

impl<'a> Drawn<'a> {
    fn add(&mut self, model: &'a Arc<GpuModel>, place: Placement, pose: Posed<'a>) {
        let mut models = self.models.iter();
        let known = models.position(|(known, ..)| Arc::ptr_eq(known, model));
        let at = known.unwrap_or_else(|| {
            self.models.push((model, Vec::new(), Vec::new()));
            self.models.len() - 1
        });
        self.models[at].1.push(place);
        self.models[at].2.push(pose);
    }

    pub fn models(&self) -> impl Iterator<Item = &GpuModel> {
        self.models.iter().map(|(model, ..)| &***model)
    }

    /// The poses, for [`Self::batches`].
    pub fn poses(&self) -> Vec<Vec<Option<&NodePose>>> {
        let models = self.models.iter();
        models
            .map(|(_, _, poses)| poses.iter().map(|pose| Some(pose.pose())).collect())
            .collect()
    }

    pub fn batches<'b>(
        &'b self,
        poses: &'b [Vec<Option<&'b NodePose>>],
    ) -> impl Iterator<Item = Batch<'b>> {
        let models = self.models.iter().zip(poses);
        models.map(|((model, placements, _), poses)| Batch {
            model,
            placements,
            poses,
            casts: true,
        })
    }
}

impl People {
    /// Everyone within `distance` metres of the camera.
    pub fn drawn(&self, camera: &Camera, distance: f64) -> Drawn<'_> {
        /// Metres beyond which those who wait stand still.
        const STILL: f64 = 100.0;
        /// Metres within which people out of the picture are posed, for their shadows.
        const BESIDE: f64 = 30.0;
        let eye = camera.position;
        let ahead = camera.forward().as_dvec3();
        // To the corners of the picture, and a little more.
        let widest = f64::from(camera.fov * 0.65 + 0.1).cos();
        let mut drawn = Drawn::default();
        for station in self.stations() {
            for person in station.walked.people() {
                let place = station.placement(person);
                let away = place.position.distance(eye);
                let figure = station.found.figures.get(person.character);
                let Some(figure) = figure.filter(|_| away < distance && person.opacity > 0.0)
                else {
                    continue;
                };
                let seen = (place.position - eye).dot(ahead) >= away * widest;
                let waits = person.state == State::Waiting && person.opacity >= 1.0;
                let still = away > STILL && waits || away > BESIDE && !seen;
                for (part, (model, to_person, own)) in figure.parts().enumerate() {
                    let offset = place.axes * to_person.w_axis.truncate();
                    let at = Placement {
                        position: place.position + DVec3::from(offset),
                        axes: place.axes * Mat3::from_mat4(to_person),
                        palettes: [0, 1].map(|at| own[at].unwrap_or(place.palettes[at])),
                    };
                    let pose = match figure.still(part).filter(|_| still) {
                        Some(pose) => Posed::Shared(pose),
                        None => Posed::Own(figure.pose(part, &person.playing, person.opacity)),
                    };
                    drawn.add(model, at, pose);
                }
            }
        }
        drawn
    }
}

impl RouteView {
    /// Whether there are people on the platforms, and how many.
    pub fn set_passengers(&mut self, options: PassengerOptions) {
        self.people.options = options;
    }

    /// Moves the people on the platforms on, and those seated in and out of sight.
    pub(super) fn run_people(&mut self, seconds: f64) {
        let player = self.train.as_ref().and_then(Train::driver_placement);
        let Some(centre) = player.map(|place| place.position).or(self.seen_from) else {
            return;
        };
        self.people.load(centre);
        let now = Conditions {
            appear: self.people.options.shown,
            detail: self.people.options.detail,
            season: self.surroundings.season().rem_euclid(4) as usize,
            raining: self.surroundings.conditions().precipitation_density > 0.0,
            time: (self.midnight_offset + self.clock).rem_euclid(86400.0) as f32,
        };
        self.let_board(&now);
        let mut ended = Vec::new();
        for station in self.people.stations.values_mut().flatten() {
            if !station.is_near(centre) {
                station.walked.empty();
            }
            let over = station.walked.update(seconds as f32, &now);
            let sides = [0, 1].into_iter().filter(|side| over[*side]);
            ended.extend(sides.map(|side| (station.found.ribbon.id, side)));
        }
        self.end_boarding(&ended);
        if let Some(train) = &mut self.train {
            train.show_seated(seconds as f32);
            if let Some(drive) = &mut train.drive {
                let ear = self.seen_from.unwrap_or(centre);
                drive.set_crowd(&self.library, self.people.heard(ear));
            }
        }
    }
}
