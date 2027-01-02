//! Finds what throws a shadow in a frame.

use std::ops::Range;

use super::*;

/// A copy that may throw a shadow: where it is, its nodes, its maps, and whether it is in view.
struct Caster<'a> {
    place: Mat4,
    pose: Option<&'a NodePose>,
    reached: u32,
    in_view: bool,
}

/// What throws a shadow in a frame.
#[derive(Default)]
pub(in crate::renderer) struct Casters<'a> {
    pub calls: CastCalls<'a>,
    instances: Vec<Instance>,
    bones: Vec<Mat4>,
}

impl Casters<'_> {
    /// An empty one with the memory of this one.
    pub fn emptied<'b>(self) -> Casters<'b> {
        Casters {
            calls: self.calls.map(emptied),
            instances: emptied(self.instances),
            bones: emptied(self.bones),
        }
    }

    /// Puts its instances and bones behind those of the scene, which go on the GPU with them.
    pub fn append_to(&mut self, instances: &mut Vec<Instance>, bones: &mut Vec<Mat4>) {
        let (first, first_bone) = (instances.len() as u32, bones.len() as u32);
        for instance in &mut self.instances {
            instance.extra += first_bone;
        }
        for call in self.calls.iter_mut().flatten() {
            if call.still.is_none() {
                call.instances.start += first;
                call.instances.end += first;
            }
        }
        instances.append(&mut self.instances);
        bones.append(&mut self.bones);
    }
}

/// Finds what throws a shadow into the maps. `found` is empty.
pub(in crate::renderer) fn casters<'a>(
    mut found: Casters<'a>,
    view: &View,
    cover: &shadow::Cast,
    batches: &[Batch<'a>],
    (stills, groves): (Option<&'a Stills>, &[&'a Grove]),
    night: bool,
) -> Casters<'a> {
    let mut casters = Vec::new();
    let mut shown = Vec::new();
    for (number, batch) in batches.iter().enumerate() {
        let model = batch.model;
        if !batch.casts || model.draws.iter().all(|draw| draw.cast.is_none()) {
            continue;
        }
        casters.clear();
        let mut add = |among: Range<usize>| {
            let copies = batch.placements[among.clone()].iter().zip(among);
            casters.extend(copies.filter_map(|(placement, index)| {
                let (centre, radius) = model.sphere(placement, view);
                let reached = cover.reached(centre, radius);
                if reached == 0 {
                    return None;
                }
                let offset = (placement.position - view.eye).as_vec3();
                let place = Mat4::from_mat3_translation(placement.axes, offset);
                let pose = batch.poses.get(index).copied().flatten();
                // What is mostly faded out throws none.
                let there = pose.is_none_or(|pose| pose.opacity() >= 0.5);
                there.then(|| Caster {
                    place,
                    pose,
                    reached,
                    in_view: view.sees(centre, radius),
                })
            }));
        };
        match stills.and_then(|stills| stills.standing(number, batch)) {
            Some(still) => still.cast(model, view, cover, night, &mut found.calls, &mut add),
            None => add(0..batch.placements.len()),
        }
        if casters.is_empty() {
            continue;
        }
        for draw in model.draws.iter().filter(|draw| draw.cast.is_some()) {
            shown.clear();
            for caster in &casters {
                let depth = |point| {
                    let point = caster.place.transform_point3(point);
                    shadow::depth(view, caster.in_view, point)
                };
                if !model.shows_by(draw, view, caster.pose, night, depth) {
                    continue;
                }
                let matrix = caster.place * model.nodes().node_matrix(draw.node, caster.pose);
                let first_bone = found.bones.len();
                let (centre, radius) = if draw.bones.is_empty() {
                    draw.sphere(&matrix)
                } else {
                    let (nodes, bones) = (model.nodes(), &mut found.bones);
                    pose_bones(&draw.bones, nodes, caster.pose, &caster.place, bones)
                };
                let reached = caster.reached & cover.reached(centre, radius);
                if reached == 0 {
                    found.bones.truncate(first_bone);
                    continue;
                }
                let instance = Instance::new(&matrix, false, 0.0, first_bone as u32, [0; 2]);
                shown.push((instance, reached));
            }
            if shown.is_empty() {
                continue;
            }
            for (part, calls) in found.calls.iter_mut().enumerate().take(cover.count()) {
                let first = found.instances.len() as u32;
                let here = shown.iter().filter(|(_, reached)| reached >> part & 1 == 1);
                found.instances.extend(here.map(|(instance, _)| *instance));
                let instances = first..found.instances.len() as u32;
                if !instances.is_empty() {
                    calls.push(Call {
                        model,
                        draw,
                        key: draw.key,
                        instances,
                        still: None,
                        away: 0.0,
                    });
                }
            }
        }
    }
    for grove in groves {
        grove.cast(view, cover, night, &mut found.calls);
    }
    // What has no test hides what does, and is changed between less often.
    for calls in &mut found.calls {
        calls.sort_by_key(|call| {
            call.draw
                .cast
                .map(|cast| (cast.test as u8, cast.shape as u8))
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bones_are_found_behind_those_of_the_scene() {
        let instance = |bone| Instance::new(&Mat4::IDENTITY, false, 0.0, bone, [0; 2]);
        let (mut instances, mut bones) = (vec![instance(0)], vec![Mat4::IDENTITY; 3]);
        let mut casters = Casters {
            instances: vec![instance(0), instance(2)],
            bones: vec![Mat4::ZERO; 4],
            ..Default::default()
        };
        casters.append_to(&mut instances, &mut bones);
        let first_bones: Vec<_> = instances.iter().map(|instance| instance.extra).collect();
        assert_eq!(first_bones, [0, 3, 5]);
        assert_eq!((bones.len(), bones[3]), (7, Mat4::ZERO));
    }
}
