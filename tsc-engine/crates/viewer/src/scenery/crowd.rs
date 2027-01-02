//! All the scenery on screen: moving parts, scripted objects, blocking tests and the poses to draw.

use super::*;

impl Crowd {
    /// `elapsed` is how long the route has been running, so that what was already moving does
    /// not start again when the objects are chosen anew.
    ///
    /// The objects named in `scripted` can be [dressed](Self::dress).
    pub fn new<'a>(
        objects: impl Iterator<Item = &'a Object>,
        elapsed: f32,
        scripted: &HashMap<Guid, usize>,
    ) -> Self {
        let mut known: HashMap<Guid, Vec<_>> = HashMap::new();
        let mut index = HashMap::new();
        let mut models: Vec<(Arc<GpuModel>, Vec<Placement>)> = Vec::new();
        let mut moving: Vec<Vec<Option<Moving>>> = Vec::new();
        let mut clocks = Vec::new();
        let (mut surfaces, mut casts) = (Vec::new(), Vec::new());
        let mut texted = HashMap::new();
        let mut levers: HashMap<Guid, Vec<_>> = HashMap::new();
        for object in objects {
            let Object {
                parts, place, id, ..
            } = object;
            for part in parts.iter() {
                let mut add = |models: &mut Vec<(Arc<GpuModel>, Vec<Placement>)>| {
                    models.push((part.model.clone(), Vec::new()));
                    moving.push(Vec::new());
                    surfaces.push(part.pickable.then(|| part.surfaces.clone()));
                    casts.push(part.casts);
                    if let Some(face) = &part.clock {
                        clocks.push((models.len() - 1, face.clone()));
                    }
                    models.len() - 1
                };
                let at = match &part.text {
                    // A script writes on this one, so the object has a model of its own.
                    Some(source) if scripted.contains_key(id) => {
                        let at = add(&mut models);
                        texted.insert(
                            at,
                            TextModel {
                                source: source.clone(),
                                shown: None,
                            },
                        );
                        at
                    }
                    _ => *index
                        .entry((Arc::as_ptr(&part.model), part.casts))
                        .or_insert_with(|| add(&mut models)),
                };
                let offset = place.axes * part.to_object.w_axis.truncate();
                let placement = Placement {
                    position: place.position + offset.as_dvec3(),
                    axes: place.axes * Mat3::from_mat4(part.to_object),
                    palettes: object.palettes_of(part),
                };
                if scripted.contains_key(id) {
                    let copy = (at, models[at].1.len(), part.slots.clone());
                    known.entry(*id).or_default().push(copy);
                }
                if let Some(animation) = &part.lever {
                    let copy = (at, models[at].1.len(), animation.clone());
                    levers.entry(*id).or_default().push(copy);
                }
                models[at].1.push(placement);
                moving[at].push(part.animation.as_ref().map(|animation| Moving {
                    animation: animation.clone(),
                    time: start_time(&placement, animation.duration) + elapsed,
                    pose: part.model.nodes().rest_pose(),
                }));
            }
        }
        for row in &mut moving {
            if row.iter().all(Option::is_none) {
                *row = Vec::new();
            }
        }
        let mut crowd = Self {
            models,
            surfaces,
            casts,
            moving,
            clocks,
            known,
            texted,
            levers,
            ..Self::default()
        };
        crowd.advance(0.0);
        crowd
    }

    /// Puts the copies of models that nothing ever moves on the GPU for good, so that not every
    /// frame has to.
    pub fn keep_stills(&mut self, uploader: &Uploader) {
        // Whatever finds a copy by its number, or changes the model.
        let known = self.known.values().flatten().map(|(at, ..)| *at);
        let levers = self.levers.values().flatten().map(|(at, ..)| *at);
        let clocks = self.clocks.iter().map(|(at, _)| *at);
        let texted = self.texted.keys().copied();
        let changing: HashSet<usize> = known.chain(levers).chain(clocks).chain(texted).collect();
        let moving = &self.moving;
        self.stills = Stills::new(uploader, &mut self.models, |at| {
            moving[at].is_empty() && !changing.contains(&at)
        });
    }

    /// Puts the lever `object` this far through its animation, 0 to 1.
    pub fn throw(&mut self, object: Guid, ratio: f32) {
        for (at, placement, animation) in self.levers.get(&object).into_iter().flatten() {
            let model = &self.models[*at].0;
            let mut pose = model.nodes().rest_pose();
            apply(model, &mut pose, animation, ratio * animation.duration);
            model.nodes().solve(&mut pose);
            let dressed = self.dressed.entry(*at).or_default();
            dressed.insert(*placement, pose);
        }
    }

    /// The objects here that scripts may dress.
    pub fn scripted(&self) -> impl Iterator<Item = Guid> + '_ {
        self.known.keys().copied()
    }

    /// Shows the object as its script has it: the nodes it hid or showed and moved, the texts it
    /// wrote and the parts it switched off.
    pub fn dress(&mut self, id: Guid, look: &Look, loader: &Loader) {
        let Look {
            nodes: shown,
            moved,
            texts,
            inactive,
            ..
        } = look;
        for (at, placement, slots) in self.known.get(&id).into_iter().flatten() {
            let here = |of: &[usize]| *of == **slots;
            let off = inactive.contains(&**slots);
            if let Some(text) = self.texted.get_mut(at) {
                let written = |wanted: i32| {
                    texts
                        .iter()
                        .find(|((of, set), _)| here(of) && *set == wanted)
                        .map(|(_, text)| text.clone())
                };
                let wanted = (written(0), written(1));
                if wanted != (None, None) {
                    let or_unwritten =
                        |text: Option<String>| text.unwrap_or_else(|| UNWRITTEN.to_owned());
                    let wanted = (or_unwritten(wanted.0), or_unwritten(wanted.1));
                    if text.shown.as_ref() != Some(&wanted) {
                        if let Some(model) =
                            loader.written_model(&text.source, &wanted.0, &wanted.1)
                        {
                            self.models[*at].0 = model;
                        }
                        text.shown = Some(wanted);
                    }
                }
            }
            let Some((model, _)) = self.models.get(*at) else {
                continue;
            };
            let mut pose = model.nodes().rest_pose();
            // "all" sorts where its name falls, so it goes first by hand.
            for ((_, _), &visible) in shown
                .iter()
                .filter(|((of, node), _)| here(of) && node == "all")
            {
                model.nodes().show_all(&mut pose, visible);
            }
            for ((of, node), &visible) in shown {
                if here(of) && node != "all" {
                    model.nodes().show_node(&mut pose, node, visible);
                }
            }
            if off {
                model.nodes().show_all(&mut pose, false);
            }
            for ((of, node), at) in moved {
                if here(of) {
                    model.nodes().pose_node(
                        &mut pose,
                        node,
                        at.translation.map(Vec3::from),
                        at.rotation.map(glam::Quat::from_array),
                        Some(Vec3::splat(if at.mirrored { -1.0 } else { 1.0 })),
                    );
                }
            }
            model.nodes().solve(&mut pose);
            let dressed = self.dressed.entry(*at).or_default();
            dressed.insert(*placement, pose);
        }
    }

    /// Whether anything stands between two places.
    pub fn blocks(&self, from: glam::DVec3, to: glam::DVec3) -> bool {
        let line = (to - from).as_vec3();
        let length_squared = line.length_squared().max(1e-6);
        self.models
            .iter()
            .zip(&self.surfaces)
            .filter_map(|(model, surfaces)| Some((model, surfaces.as_ref()?)))
            .any(|((model, placements), surfaces)| {
                placements.iter().any(|place| {
                    // Objects nowhere near the line are passed over before their triangles.
                    let offset = (place.position - from).as_vec3();
                    let along = (offset.dot(line) / length_squared).clamp(0.0, 1.0);
                    let scale = [place.axes.x_axis, place.axes.y_axis, place.axes.z_axis]
                        .into_iter()
                        .fold(0.0_f32, |most, axis| most.max(axis.length()));
                    if offset.distance(line * along) > model.reach() * scale {
                        return false;
                    }
                    let into = place.axes.inverse();
                    surfaces.blocks(into * -offset, into * line, 1.0, |node| {
                        model.nodes().node_matrix(node, None)
                    })
                })
            })
    }

    /// Whether each of [`models`](Self::models) throws shadows.
    pub fn casts(&self) -> &[bool] {
        &self.casts
    }

    /// Lets time pass for everything that plays an animation.
    pub fn advance(&mut self, seconds: f32) {
        for ((model, _), moving) in self.models.iter().zip(&mut self.moving) {
            for moving in moving.iter_mut().flatten() {
                let length = moving.animation.duration;
                if length <= 0.0 {
                    continue;
                }
                moving.time = (moving.time + seconds) % length;
                apply(model, &mut moving.pose, &moving.animation, moving.time);
                model.nodes().solve(&mut moving.pose);
            }
        }
    }

    /// Moves the clocks to `time`, seconds since midnight. They step once a second.
    pub fn set_time(&mut self, time: f64, loader: &Loader) {
        let second = time.rem_euclid(86400.0) as u32;
        if self.second.replace(second) == Some(second) {
            return;
        }
        for (at, face) in &self.clocks {
            let model = &mut self.models[*at].0;
            match face {
                Face::Digits(digits) => *model = Arc::new(loader.show(digits, second)),
                Face::Hands(hands) => {
                    let pose = self
                        .hands
                        .entry(*at)
                        .or_insert_with(|| model.nodes().rest_pose());
                    for (animation, turn) in hands.iter().zip(turns(second)) {
                        let Some(animation) = animation else { continue };
                        apply(model, pose, animation, turn * animation.duration);
                    }
                    model.nodes().solve(pose);
                }
            }
        }
    }

    /// Where the nodes of each copy are. `poses` is empty, and gives its memory.
    pub fn poses<'a>(&'a self, mut poses: Poses<'a>) -> Poses<'a> {
        poses.of.resize(self.models.len(), 0..0);
        // Most scenery stands still, so only the models that do not are looked up.
        let moving = self.moving.iter().enumerate();
        let moving = moving.filter_map(|(at, moving)| (!moving.is_empty()).then_some(at));
        let posed = self.hands.keys().chain(self.dressed.keys()).copied();
        for at in moving.chain(posed) {
            let Some((_, placements)) = self.models.get(at) else {
                continue;
            };
            if !poses.of[at].is_empty() {
                continue;
            }
            let (hands, dressed) = (self.hands.get(&at), self.dressed.get(&at));
            let moving = &self.moving[at];
            let first = poses.all.len();
            poses.all.extend((0..placements.len()).map(|placement| {
                let dressed = dressed.and_then(|copies| copies.get(&placement));
                let moving = moving.get(placement).and_then(Option::as_ref);
                let moving = moving.map(|moving| &moving.pose);
                dressed.or(moving).or(hands)
            }));
            poses.of[at] = first..poses.all.len();
        }
        poses
    }
}

impl<'a> Poses<'a> {
    /// Those of each model, in the order of [`Crowd::models`]. None for a model whose copies are all
    /// as it has them.
    pub fn each(&self) -> impl Iterator<Item = &[Option<&'a NodePose>]> {
        self.of.iter().map(|of| &self.all[of.clone()])
    }

    /// An empty one with the memory of this one.
    pub fn emptied<'b>(self) -> Poses<'b> {
        Poses {
            all: render::emptied(self.all),
            of: render::emptied(self.of),
        }
    }
}

/// How far round the hour, minute and second hands are, 0 to 1.
/// Whether `needle` is somewhere in `bytes`.
pub(super) fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

pub(super) fn turns(second: u32) -> [f32; 3] {
    [43200, 3600, 60].map(|round| (second % round) as f32 / round as f32)
}

/// Puts a model's nodes where an animation has them at `time`.
pub(super) fn apply(model: &GpuModel, nodes: &mut NodePose, animation: &Animation, time: f32) {
    for pose in animation.sample(time) {
        model.nodes().pose_node(
            nodes,
            pose.node,
            pose.translation.map(Vec3::from),
            pose.rotation.map(glam::Quat::from_array),
            Some(Vec3::splat(if pose.mirrored { -1.0 } else { 1.0 })),
        );
    }
}

/// Where in its animation an object starts: anywhere in the first minute, as the game chooses
/// (a random number to a minute, wrapped), here from the object's place.
pub(super) fn start_time(placement: &Placement, length: f32) -> f32 {
    let mut seed = placement.position.x.to_bits() ^ placement.position.z.to_bits().rotate_left(21);
    seed = seed.wrapping_mul(0x343FD).wrapping_add(0x26_9EC3);
    let fraction = ((seed >> 16) & 0x7fff) as f32 / 32768.0;
    if length > 0.0 {
        fraction * 60.0 % length
    } else {
        0.0
    }
}
