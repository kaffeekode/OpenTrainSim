//! Vehicles coupled together on the track: where each stands, and joining and cutting them.

mod rumble;
mod suspension;

use super::*;
use crate::drive::{Join, headlights};
use crate::scenery::palettes;
pub(super) use suspension::{Held, Ride};

mod drawn;
pub(super) use drawn::Drawn;
use drawn::to_vehicle;

/// What makes a stretch of track uneven.
#[derive(Clone, Copy)]
pub(super) struct Unevenness<'a> {
    pub properties: &'a Properties,
    pub rules: &'a Rules,
    /// The X and Z of the origin tile, which the noise is measured from.
    pub origin: [f64; 2],
}

/// The track as vehicles stand on it.
#[derive(Clone, Copy)]
pub(super) struct Rails<'a> {
    pub graph: &'a TrackGraph,
    pub shapes: &'a Shapes,
}

impl Rails<'_> {
    /// Moves a place on the track by `metres` on the ground, which some curves do not measure
    /// right. In the game the wheels move and the place follows them (spec: consist, rule 10).
    /// Returns the metres left where the track ends.
    fn go(&self, place: &mut TrackFollower, metres: f32, wanted: impl Fn(Guid) -> bool) -> f32 {
        /// The error left is at most a fiftieth of the one before.
        const PASSES: usize = 3;
        let from = *place;
        let mut distance = metres;
        for _ in 0..PASSES {
            *place = from;
            let mut more = 0.0;
            let left = place.advance_over(self.graph, distance, &wanted, |ribbon, a, b| {
                let shape = self.shapes.get(&ribbon);
                more += shape.map_or(0.0, |(curves, _)| world::stretch(curves, a, b));
            });
            if more == 0.0 || left > 0.0 {
                return left;
            }
            distance = metres - more * metres.signum();
        }
        *place = from;
        place.advance_preferring(self.graph, distance, &wanted)
    }
}

/// Coupled vehicles, front to back: the driven train, or one of the others.
pub(super) struct Stock {
    /// What the signals know it by. The driven train is 0.
    pub number: usize,
    /// The name of its service, or empty.
    pub service: String,
    /// The `ServiceClass` of its driver: 0 special, 1 light engine, 2 express passenger, 3 stopping
    /// passenger, 4 to 8 freight, 9 empty stock, 10 international. 0 if it has none.
    pub class: i32,
    /// Which of the scenario's other trains it is, if it is one of them.
    pub order: Option<usize>,
    pub cars: Vec<TrainCar>,
    /// The front of the train.
    pub follower: TrackFollower,
    /// The ribbons the front has been over lately, so cars behind it take the same branches.
    pub trail: Vec<Guid>,
    /// Its front and its back, facing outwards. Kept up to date for the other trains only.
    pub ends: [TrackFollower; 2],
    /// Its scripts run and its lettering is drawn.
    pub awake: bool,
}

impl Stock {
    /// Metres from the front of the train to its rear.
    pub fn length(&self) -> f32 {
        self.cars
            .last()
            .map_or(0.0, |car| car.behind + car.length / 2.0)
    }

    /// The track `behind` metres behind the front of the train.
    pub fn back(&self, rails: Rails, behind: f32) -> TrackFollower {
        let mut follower = self.follower;
        if behind != 0.0 {
            rails.go(&mut follower, -behind, |id| self.trail.contains(&id));
        }
        follower
    }

    /// One end of the train, facing outwards.
    pub fn end(&self, rails: Rails, front: bool) -> TrackFollower {
        if front {
            return self.follower;
        }
        let mut rear = self.back(rails, self.length());
        rear.turn_round();
        rear
    }

    /// As [`Self::back`]: the point, and the way a car there faces.
    pub fn on_track(&self, rails: Rails, behind: f32, flipped: bool) -> Option<(DVec3, Vec3)> {
        let follower = self.back(rails, behind);
        let (curves, heights) = rails.shapes.get(&follower.ribbon)?;
        let point = world::point_at(curves, heights, follower.at)?;
        let [dx, dz] = point.direction;
        // Facing backwards along a ribbon is the other way round on the map. A flipped car
        // faces the other way again.
        let sign = if follower.forward != flipped {
            1.0
        } else {
            -1.0
        };
        let [x, y, z] = point.position;
        Some((DVec3::new(x, y, z), Vec3::new(dx * sign, 0.0, dz * sign)))
    }

    /// The rise per metre of track under the train in the direction it faces, from the height
    /// a bogie's axle spacing either side of the middle. 0 where the track is not known.
    pub fn slope(&self, rails: Rails) -> f32 {
        const HALF_SPACING: f32 = 1.3;
        let Some((curves, heights)) = rails.shapes.get(&self.follower.ribbon) else {
            return 0.0;
        };
        let height = |at| world::point_at(curves, heights, at);
        let at = self.follower.at;
        let (Some(back), Some(front)) = (height(at - HALF_SPACING), height(at + HALF_SPACING))
        else {
            return 0.0;
        };
        let run = front.at - back.at;
        if run < 0.5 {
            return 0.0;
        }
        let rise = ((front.position[1] - back.position[1]) as f32) / run;
        if self.follower.forward { rise } else { -rise }
    }

    /// The stretches of ribbon the train stands on, from its front.
    pub fn spans(&self, rails: Rails) -> Vec<(Guid, f32, f32)> {
        let mut rearwards = self.follower;
        rearwards.forward = !rearwards.forward;
        let mut spans = Vec::new();
        walk(
            rails.graph,
            rearwards,
            self.length().max(1.0),
            |id| self.trail.contains(&id),
            |ribbon, a, b, _| spans.push((ribbon, a.min(b), a.max(b))),
        );
        spans
    }

    /// The ribbons it stands on, front to back, each once.
    pub fn ribbons(&self, rails: Rails) -> Vec<Guid> {
        let mut ribbons: Vec<_> = self.spans(rails).into_iter().map(|span| span.0).collect();
        ribbons.dedup();
        ribbons
    }

    /// Whether it stands on some of the track that `other` stands on.
    pub fn overlaps(&self, other: &Self, rails: Rails) -> bool {
        let theirs = other.spans(rails);
        let own = self.spans(rails);
        own.iter().any(|&(ribbon, from, to)| {
            let mut theirs = theirs.iter();
            theirs.any(|&(other, start, end)| ribbon == other && from <= end && to >= start)
        })
    }

    /// Moves its front along the track. Returns the metres left at the end of the track. Going
    /// back, it takes the way it came at points, even ones set against it, as the cars do.
    pub fn roll(&mut self, rails: Rails, metres: f32) -> f32 {
        let (back, trail) = (metres < 0.0, &self.trail);
        let wanted = |id| !back || trail.contains(&id);
        let left = rails.go(&mut self.follower, metres, wanted);
        self.leave_trail();
        left
    }

    /// As [`Self::roll`], by the track's own measure: the computer keeps count of where its
    /// trains are by that, and so does the game (spec: consist, rule 11).
    pub fn carry(&mut self, graph: &TrackGraph, metres: f32) -> f32 {
        let (back, trail) = (metres < 0.0, &self.trail);
        let wanted = |id| !back || trail.contains(&id);
        let left = self.follower.advance_preferring(graph, metres, wanted);
        self.leave_trail();
        left
    }

    fn leave_trail(&mut self) {
        if self.trail.last() != Some(&self.follower.ribbon) {
            self.trail.push(self.follower.ribbon);
            if self.trail.len() > 64 {
                self.trail.remove(0);
            }
        }
    }

    /// Moves each car back by the slack in the couplers ahead of it.
    pub fn open_gaps(&mut self, gaps: &[f64]) {
        let mut slack = 0.0;
        for (car, gap) in self.cars.iter_mut().skip(1).zip(gaps) {
            slack += gap;
            [car.behind, car.origin] = car.closed.map(|at| at + slack as f32);
        }
    }

    /// Works out where every car is behind the front, with all couplers closed.
    pub(super) fn measure(&mut self) {
        let mut behind = 0.0;
        for car in &mut self.cars {
            let middle = behind + car.length / 2.0;
            // The model's origin keeps its place in the car.
            let origin = car.closed[1] - car.closed[0];
            car.closed = [middle, middle + origin];
            [car.behind, car.origin] = car.closed;
            behind += car.length;
        }
    }

    /// Counts the cars from the other end; none of them moves.
    fn turn(&mut self, rails: Rails) {
        // Back to front, as a trail is.
        self.trail = self.ribbons(rails);
        self.follower = self.end(rails, false);
    }

    /// Takes in the cars of `other`, whose near end is `gap` metres from this one's.
    pub fn join(&mut self, mut other: Stock, join: Join, gap: f32, rails: Rails) {
        if join.turn_own {
            self.turn(rails);
        }
        if join.turn_other {
            other.turn(rails);
        }
        let (front, back) = if join.ahead {
            (&other, &*self)
        } else {
            (&*self, &other)
        };
        // Back to front, what is under each train.
        let mut trail = back.ribbons(rails);
        trail.reverse();
        // What lies between, if anything does.
        if let Some(&last) = trail.last() {
            let rear = front.back(rails, front.length());
            let between = rails.graph.way_behind(rear, last, gap.max(0.0) + 5.0);
            trail.extend(between.into_iter().skip(1));
        }
        trail.extend(front.ribbons(rails).into_iter().rev());
        trail.dedup();
        (self.follower, self.trail) = (front.follower, trail);
        join.apply(&mut self.cars, other.cars, |car| {
            car.flipped = !car.flipped;
            car.closed = [0.0, car.closed[0] - car.closed[1]];
        });
        self.measure();
    }

    /// Cuts the train in front of the car at `at`. The part that is not `keep_ahead` is returned,
    /// known to the signals as `number`.
    pub fn cut(&mut self, at: usize, keep_ahead: bool, number: usize, rails: Rails) -> Stock {
        let first = &self.cars[at];
        let follower = self.back(rails, first.behind - first.length / 2.0);
        let mut rear = Stock {
            number,
            service: String::new(),
            class: 0,
            order: None,
            cars: self.cars.split_off(at),
            follower,
            trail: self.trail.clone(),
            ends: [follower; 2],
            awake: true,
        };
        if !keep_ahead {
            std::mem::swap(&mut self.cars, &mut rear.cars);
            std::mem::swap(&mut self.follower, &mut rear.follower);
        }
        for part in [&mut *self, &mut rear] {
            part.measure();
            // Its own ribbons only: it may be moved off over other points.
            let mut trail = part.ribbons(rails);
            trail.reverse();
            part.trail = trail;
        }
        rear
    }

    /// Where a car stands and how far each of its bogies is turned: on its axles, or for one
    /// without bogies, on the track under its middle.
    fn stand(&self, rails: Rails, car: &TrainCar, rough: Option<Unevenness>) -> Option<Stood> {
        let ahead = if car.flipped { -1.0 } else { 1.0 };
        let bogies: Option<Vec<_>> = car
            .gear
            .bogies
            .iter()
            .enumerate()
            .map(|(index, bogie)| {
                let previous = car.frames.get(index).copied().flatten();
                let frame = place::bogie(bogie, previous, |offset| {
                    let behind = car.origin - ahead * (bogie.pivot + offset);
                    let (position, tangent) = self.on_track(rails, behind, car.flipped)?;
                    let under = self.back(rails, behind);
                    let (knocked, jolt) = rough.map_or((DVec3::ZERO, 0.0), |rough| {
                        let value = rumble::unevenness(rough.properties, rough.rules, &under);
                        rumble::knock(position, rough.origin, value)
                    });
                    Some(place::Axle {
                        position: position + knocked,
                        tangent,
                        cant: lean(rails, &under, car.flipped) + jolt,
                    })
                })?;
                Some((bogie, frame))
            })
            .collect();
        if let Some(bogies) = bogies.filter(|bogies| !bogies.is_empty()) {
            let body = place::body(&bogies)?;
            let yaws = bogies.iter().map(|(_, frame)| place::yaw(frame, &body));
            let slopes = bogies
                .iter()
                .map(|(bogie, frame)| bogie_slope(car, bogie, frame))
                .collect();
            return Some(Stood {
                place: body,
                yaws: yaws.collect(),
                frames: bogies.iter().map(|(_, frame)| Some(*frame)).collect(),
                slopes,
                supports: [bogies.first(), bogies.last()]
                    .map(|bogie| bogie.map_or(0.0, |(_, frame)| roll_of(frame.axes))),
            });
        }
        let (position, forward) = self.on_track(rails, car.origin, car.flipped)?;
        let level = Mat3::from_cols(Vec3::new(forward.z, 0.0, -forward.x), Vec3::Y, forward);
        let under = self.back(rails, car.origin);
        let axes = Mat3::from_axis_angle(forward, lean(rails, &under, car.flipped)) * level;
        Some(Stood {
            place: Placement {
                position,
                axes,
                palettes: [0; 2],
            },
            yaws: Vec::new(),
            frames: Vec::new(),
            slopes: Vec::new(),
            supports: [roll_of(axes); 2],
        })
    }

    /// Works out where every car stands, knocked about by uneven track, and turns the bogies
    /// of their models. A car that cannot be placed stays where it was.
    pub fn place_cars(&mut self, rails: Rails, rough: Unevenness) {
        let stands: Vec<_> = self
            .cars
            .iter()
            .map(|car| self.stand(rails, car, Some(rough)))
            .collect();
        for (car, stand) in self.cars.iter_mut().zip(stands) {
            let Some(Stood {
                place,
                yaws,
                frames,
                slopes,
                supports,
            }) = stand
            else {
                continue;
            };
            let held = Held { place, supports };
            car.held = Some(held);
            // Also called between two steps, as when lettering changes: it stays where it is drawn.
            car.place = Some(car.drawn(&held));
            car.frames = frames;
            car.slopes = slopes;
            let Some(nodes) = car.model.as_ref().and_then(|model| model.nodes()) else {
                continue;
            };
            let mut turned = false;
            for (bogie, yaw) in car.gear.bogies.iter().zip(yaws) {
                if nodes.has_node(&bogie.geometry) {
                    let pose = car.pose.get_or_insert_with(|| nodes.rest_pose());
                    let turn = Some(Quat::from_rotation_y(yaw));
                    turned |= nodes.pose_node(pose, &bogie.geometry, None, turn, None);
                }
            }
            if let Some(pose) = car.pose.as_mut().filter(|_| turned) {
                nodes.solve(pose);
            }
        }
    }

    /// The cars as their couplers need them.
    pub fn coupler_cars(&self) -> Vec<Option<coupler::Car<'_>>> {
        let cars = self.cars.iter().map(|car| {
            Some(coupler::Car {
                place: car.place?,
                flipped: car.flipped,
                ends: &car.ends,
            })
        });
        cars.collect()
    }

    /// Whether any of it is within `distance` metres of `eye`.
    pub fn is_near(&self, eye: DVec3, distance: f64) -> bool {
        let places = self.cars.iter().filter_map(|car| car.place);
        let distances = places.map(|place| place.position.distance_squared(eye));
        distances.fold(f64::INFINITY, f64::min) <= distance * distance
    }

    /// Adds the lights of the cars that are on. `train` is which it is of the drive's.
    #[allow(clippy::too_many_arguments)]
    pub fn add_lamps<'a>(
        &'a self,
        drive: Option<&Drive>,
        train: Option<usize>,
        eye: DVec3,
        darkness: f32,
        seconds: f64,
        lamp_list: &mut Vec<render::Lamp>,
        flares: &mut Vec<render::Flare<'a>>,
    ) {
        for (index, car) in self.cars.iter().enumerate() {
            let Some(place) = car.place else { continue };
            let scripted = drive.and_then(|drive| drive.lights(train, index));
            let children = drive.and_then(|drive| drive.children(train, index));
            for mount in &car.lamps {
                let state = scripted.as_ref().and_then(|lights| {
                    let name = mount.names.last()?;
                    let own = script::child_key(children.as_deref(), &mount.path, name);
                    (lights.iter()).find(|(key, _)| key.eq_ignore_ascii_case(&own))
                });
                let state = state.map(|(_, state)| state);
                let off = drive.is_some_and(|drive| drive.is_off(train, index, &mount.path));
                if off && !state.is_some_and(|state| state.awake) {
                    continue;
                }
                let shown = flares.len();
                // Only the vehicle's own children are head and tail lights.
                let name = match &mount.names[..] {
                    [name] => Some(name.as_str()),
                    _ => None,
                };
                let channels = drive
                    .map(|drive| drive.channels(train, index))
                    .unwrap_or_default();
                let lit = lamps::Lit {
                    strength: headlights::strength(
                        name,
                        mount.spec.day_night
                            && !state.is_some_and(|state| state.settled || state.awake),
                        darkness,
                        state.and_then(|state| state.active),
                        channels,
                    ),
                    colour: state.and_then(|state| state.colour),
                    saved_colour: None,
                    range: state.and_then(|state| state.range),
                    outer: state.and_then(|s| s.umbra).filter(|angle| *angle > 0.0),
                    inner: state.and_then(|s| s.penumbra).filter(|angle| *angle > 0.0),
                    seconds,
                };
                lamps::add(
                    mount,
                    place.position,
                    place.axes,
                    eye,
                    lit,
                    lamp_list,
                    flares,
                );
                if off {
                    flares.truncate(shown);
                }
            }
        }
    }

    /// Adds its models that are on the GPU to what is drawn. Of the car the camera is `inside`, in
    /// its cab if the second is set, a model only made for the outside is left out. In the passenger view that car's
    /// children for the inside are drawn; the cab draws its own.
    pub fn add_places<'a>(&'a self, inside: Option<(usize, bool)>, drawn: &mut Drawn<'a>) {
        for (index, car) in self.cars.iter().enumerate() {
            let hidden = inside.is_some_and(|(car, _)| car == index);
            let seated = inside == Some((index, false));
            let Some(place) = car.place else { continue };
            let own = || car.lettered.clone().or_else(|| car.model.as_ref()?.model());
            if let (true, Some(model)) = (car.views.body.drawn(hidden), own()) {
                drawn.add(model, place, car.pose.as_ref(), true);
            }
            let children = car.text_models.iter().enumerate();
            for (number, child) in children.filter(|(_, child)| match child.internal {
                true => seated,
                false => !hidden || child.all_views,
            }) {
                let plain = || child.model.as_ref().filter(|_| child.plain)?.model();
                let Some(model) = child.lettered.clone().or_else(plain) else {
                    continue;
                };
                let nodes = car.model.as_ref().and_then(|model| model.nodes());
                let nodes = nodes.map(|nodes| (&**nodes, car.pose.as_ref()));
                let name = child.parent_node.as_deref();
                let to_car = to_vehicle(child.matrix, name, child.on_animated, nodes);
                let offset = place.axes * to_car.w_axis.truncate();
                let placement = Placement {
                    position: place.position + DVec3::from(offset),
                    axes: place.axes * Mat3::from_mat4(to_car),
                    // For those seated in it. The car moves, so its number stands for the place.
                    palettes: palettes(child.palettes, DVec3::ZERO, &[index, number]),
                };
                drawn.add(model, placement, child.pose.as_ref(), child.casts);
            }
        }
    }
}

/// How far a level frame has been rolled about its forward, positive leaning left.
fn roll_of(axes: Mat3) -> f32 {
    axes.x_axis.y.clamp(-1.0, 1.0).asin()
}

/// The roll the banking of the track at `under` gives a car there, about the way it faces:
/// positive leans left.
fn lean(rails: Rails, under: &TrackFollower, flipped: bool) -> f32 {
    let Some((curves, _)) = rails.shapes.get(&under.ribbon) else {
        return 0.0;
    };
    let cant = rails.graph.cant(under.ribbon).at(curves, under.at);
    // The cant is right side low going up the ribbon; the car may face the other way.
    if under.forward != flipped {
        -cant
    } else {
        cant
    }
}

/// The rise per metre between a bogie's first two axles, in the direction the train runs:
/// 0 for a bogie with fewer than two (spec: Gradient). The pose already runs along them.
fn bogie_slope(car: &TrainCar, bogie: &place::Bogie, frame: &place::Frame) -> f32 {
    if bogie.axles.len() < 2 {
        return 0.0;
    }
    let rise = frame.axes.z_axis.y;
    if car.flipped { -rise } else { rise }
}

#[cfg(test)]
mod tests;
