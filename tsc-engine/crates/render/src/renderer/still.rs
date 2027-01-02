//! Copies of models that never move, like the trees of a forest. Their matrices go on the GPU once,
//! in groups of neighbours, and a frame only decides which groups to draw.

use std::ops::Range;
use std::sync::Arc;

use glam::DVec3;

use super::frame::{Turns, emptied};
use super::shadows::CastCalls;
use super::{Batch, Call, Instance};
use crate::camera::View;
use crate::model::{GpuDraw, GpuModel, Placement, Stage, stretch};
use crate::renderer::Uploader;
use crate::shadow;

/// Fewer copies of a model than this are not worth it.
const FEWEST: usize = 256;
/// The side of the square on the ground whose copies are one group, in metres.
const SIDE: f64 = 128.0;
/// Which draws of a model a group shows is kept in this many bits.
const MOST_DRAWS: usize = u64::BITS as usize;
/// Metres that rounding may move something by, and more.
const SLACK: f32 = 0.1;

/// The copies that stay where they are, of the models in a list.
pub struct Stills {
    /// The matrices of all of them, as [`Instance`]s.
    pub(super) copies: wgpu::Buffer,
    /// By the number of the model; `None` where its copies are placed anew for each frame.
    models: Vec<Option<Still>>,
}

/// The copies of one model.
pub(super) struct Still {
    /// The nodes that something hangs from, each with a matrix for every copy.
    nodes: Vec<Option<usize>>,
    /// Where those are in the buffer: all copies of the first node, then all of the next.
    first: usize,
    pub count: usize,
    /// The most that one of them is enlarged.
    pub stretch: f32,
    /// The model's [`full_reach`](GpuModel::full_reach).
    pub reach: f32,
    groups: Vec<Group>,
}

/// The copies of one model, and the buffer their matrices are in.
pub(super) struct Standstill<'a> {
    still: &'a Still,
    copies: &'a wgpu::Buffer,
}

impl<'a> Standstill<'a> {
    /// Adds the calls for the groups that throw a shadow alike, and gives `apart` the copies that have
    /// to be looked at one by one.
    pub fn cast(
        &self,
        model: &'a GpuModel,
        view: &View,
        cover: &shadow::Cast,
        night: bool,
        casts: &mut CastCalls<'a>,
        apart: &mut dyn FnMut(Range<usize>),
    ) {
        for group in &self.still.groups {
            let (centre, around) = group.sphere(self.still.reach, view);
            let reached = cover.reached(centre, around);
            if reached == 0 {
                continue;
            }
            let in_view = view.sees(centre, around);
            // Some may be in view and others not.
            let middle = shadow::depth(view, in_view, centre);
            let alike = match group.shown_at(model, view, night, middle) {
                Shown::Not => continue,
                Shown::Apart => {
                    apart(group.copies.clone());
                    continue;
                }
                Shown::Alike(alike) => alike,
            };
            for (number, draw) in model.draws.iter().enumerate() {
                if alike >> number & 1 == 0 || draw.cast.is_none() {
                    continue;
                }
                let Some(copies) = self.still.instances(draw, &group.copies) else {
                    continue;
                };
                for (part, calls) in casts.iter_mut().enumerate().take(cover.count()) {
                    if reached >> part & 1 == 1 {
                        calls.push(Call::still(model, draw, copies.clone(), self.copies, 0.0));
                    }
                }
            }
        }
    }
}

/// Copies that stand close to each other.
struct Group {
    /// Which of the model's placements.
    copies: Range<usize>,
    /// A sphere around their origins.
    centre: DVec3,
    radius: f32,
    /// The most that one of them is enlarged.
    stretch: f32,
}

/// How a group shows in a frame.
enum Shown {
    Not,
    /// All copies alike: a bit for each draw of the model that shows.
    Alike(u64),
    /// Each copy has to be looked at.
    Apart,
}

impl Stills {
    /// Puts the copies of the `models` on the GPU that `rests` allows, by their number. Those must
    /// always be drawn as the model has them. Sorts their placements. `None` if there are none, or
    /// no room.
    pub fn new(
        uploader: &Uploader,
        models: &mut [(Arc<GpuModel>, Vec<Placement>)],
        rests: impl Fn(usize) -> bool,
    ) -> Option<Self> {
        let fits = |(number, (model, placements)): (usize, &(Arc<GpuModel>, Vec<Placement>))| {
            placements.len() >= FEWEST
                && model.draws.len() <= MOST_DRAWS
                // Others are put in order by their distance.
                && model.draws.iter().all(|draw| draw.stage == Stage::Solid && draw.bones.is_empty())
                && placements.iter().all(|placement| placement.position.is_finite())
                && rests(number)
        };
        let chosen: Vec<bool> = models.iter().enumerate().map(fits).collect();
        if !chosen.contains(&true) {
            return None;
        }

        let mut instances = Vec::new();
        let stills = models.iter_mut().zip(&chosen);
        let stills = stills
            .map(|((model, placements), chosen)| {
                chosen.then(|| {
                    let groups = group(placements);
                    let still = Still::new(model, placements, &mut instances);
                    Still { groups, ..still }
                })
            })
            .collect();
        Some(Self {
            copies: buffer(uploader, &instances)?,
            models: stills,
        })
    }

    /// The copies of a batch, if it has them here and none is posed: poses move, hide or fade copies,
    /// which these cannot.
    pub(super) fn standing(&self, number: usize, batch: &Batch) -> Option<Standstill<'_>> {
        let still = self.of(number).filter(|still| {
            still.count == batch.placements.len() && batch.poses.iter().all(Option::is_none)
        })?;
        Some(Standstill {
            still,
            copies: &self.copies,
        })
    }

    fn of(&self, number: usize) -> Option<&Still> {
        self.models.get(number)?.as_ref()
    }
}

/// Puts them on the GPU, if there is room and they are not more than one buffer can hold.
pub(super) fn buffer(uploader: &Uploader, instances: &[Instance]) -> Option<wgpu::Buffer> {
    let bytes: &[u8] = bytemuck::cast_slice(instances);
    if bytes.is_empty() || bytes.len() as u64 > uploader.device().limits().max_buffer_size {
        return None;
    }
    uploader.buffer("still copies", bytes, wgpu::BufferUsages::VERTEX)
}

impl Still {
    /// Copies that are not in groups.
    pub fn new(model: &GpuModel, placements: &[Placement], instances: &mut Vec<Instance>) -> Self {
        let mut nodes: Vec<Option<usize>> = Vec::new();
        for draw in &model.draws {
            if !nodes.contains(&draw.node) {
                nodes.push(draw.node);
            }
        }
        let first = instances.len();
        for &node in &nodes {
            let node = model.nodes().node_matrix(node, None);
            let copies = placements.iter();
            instances.extend(copies.map(|placement| Instance::still(placement, &node)));
        }
        Self {
            nodes,
            first,
            count: placements.len(),
            stretch: most_stretched(placements),
            reach: model.full_reach(),
            groups: Vec::new(),
        }
    }

    /// Where the matrices of some copies are for one draw.
    pub fn instances(&self, draw: &GpuDraw, copies: &Range<usize>) -> Option<Range<u32>> {
        let node = self.nodes.iter().position(|&node| node == draw.node)?;
        let first = self.first + node * self.count;
        Some((first + copies.start) as u32..(first + copies.end) as u32)
    }
}

/// Sorts placements so that those in the same square follow each other, and squares near each other
/// are mostly near in the list. Returns the squares.
fn group(placements: &mut [Placement]) -> Vec<Group> {
    let square = |placement: &Placement| {
        let offset = placement.position / SIDE;
        // Counted from far outside the world, so that none is negative.
        let [x, z] = [offset.x, offset.z].map(|at| (at.floor() as i32).wrapping_sub(i32::MIN));
        interleave(x.cast_unsigned()) | interleave(z.cast_unsigned()) << 1
    };
    placements.sort_by_cached_key(square);
    let mut start = 0;
    let squares = placements.chunk_by(|a, b| square(a) == square(b));
    squares
        .map(|copies| {
            let places = copies.iter().map(|copy| copy.position);
            let low = places.clone().fold(DVec3::INFINITY, DVec3::min);
            let high = places.fold(DVec3::NEG_INFINITY, DVec3::max);
            let from = start;
            start += copies.len();
            Group {
                copies: from..start,
                centre: (low + high) / 2.0,
                radius: ((high - low).length() / 2.0) as f32,
                stretch: most_stretched(copies),
            }
        })
        .collect()
}

fn most_stretched(placements: &[Placement]) -> f32 {
    let stretches = placements.iter().map(|copy| stretch(&copy.axes));
    stretches.fold(0.0, f32::max)
}

/// Puts a zero bit before every bit.
fn interleave(number: u32) -> u64 {
    let mut spread = u64::from(number);
    for (shift, mask) in [
        (16, 0x0000_ffff_0000_ffff),
        (8, 0x00ff_00ff_00ff_00ff),
        (4, 0x0f0f_0f0f_0f0f_0f0f),
        (2, 0x3333_3333_3333_3333),
        (1, 0x5555_5555_5555_5555),
    ] {
        spread = (spread | spread << shift) & mask;
    }
    spread
}

impl Group {
    /// A sphere around all of them relative to the camera. `reach` is that of the model.
    fn sphere(&self, reach: f32, view: &View) -> (glam::Vec3, f32) {
        let centre = (self.centre - view.eye).as_vec3();
        (centre, self.radius + reach * self.stretch + SLACK)
    }

    fn shown(&self, model: &GpuModel, reach: f32, view: &View, night: bool) -> Shown {
        let (centre, around) = self.sphere(reach, view);
        if !view.sees(centre, around) {
            return Shown::Not;
        }
        self.shown_at(model, view, night, centre.dot(view.ahead))
    }

    /// How they show if their middle is this deep in the picture.
    fn shown_at(&self, model: &GpuModel, view: &View, night: bool, middle: f32) -> Shown {
        let (mut alike, mut apart) = (0, false);
        for (number, draw) in model.draws.iter().enumerate() {
            let depths = |point: glam::Vec3| {
                let spare = self.radius + point.length() * self.stretch + SLACK;
                [-spare, spare].map(|spare| middle + spare)
            };
            match model.shows_between(draw, view, night, depths) {
                Some(true) => alike |= 1 << number,
                Some(false) => {}
                None => apart = true,
            }
        }
        match (apart, alike) {
            (true, _) => Shown::Apart,
            (false, 0) => Shown::Not,
            (false, alike) => Shown::Alike(alike),
        }
    }
}

/// A group whose copies show alike, the draws of the model that it shows, and how near it comes.
type Alike<'a> = (&'a Range<usize>, u64, f32);

/// The still copies that show in a frame.
#[derive(Default)]
pub(super) struct Standing<'a> {
    /// Models, and where their groups are in `groups`.
    alike: Vec<(&'a GpuModel, &'a Still, Range<usize>)>,
    groups: Vec<Alike<'a>>,
    /// The copies that have to be looked at one by one, by the number of the batch. Those of the
    /// batches without still copies are among them.
    pub apart: Vec<(usize, Range<usize>)>,
    copies: Option<&'a wgpu::Buffer>,
}

impl<'a> Standing<'a> {
    /// An empty one with the memory of this one.
    pub fn emptied<'b>(self) -> Standing<'b> {
        Standing {
            alike: emptied(self.alike),
            groups: emptied(self.groups),
            apart: emptied(self.apart),
            copies: None,
        }
    }

    /// Adds what shows in a frame. `stills` are those of the first batches.
    pub fn find(
        &mut self,
        view: &View,
        batches: &[Batch<'a>],
        stills: Option<&'a Stills>,
        night: bool,
    ) {
        for (number, batch) in batches.iter().enumerate() {
            let still = stills.and_then(|stills| stills.standing(number, batch));
            let Some(Standstill { still, .. }) = still else {
                self.apart.push((number, 0..batch.placements.len()));
                continue;
            };
            let first = self.groups.len();
            for group in &still.groups {
                match group.shown(batch.model, still.reach, view, night) {
                    Shown::Not => {}
                    Shown::Alike(draws) => {
                        let away = (group.centre - view.eye).as_vec3().length() - group.radius;
                        self.groups.push((&group.copies, draws, away));
                    }
                    Shown::Apart => self.apart.push((number, group.copies.clone())),
                }
            }
            let found = first..self.groups.len();
            if !found.is_empty() {
                self.alike.push((batch.model, still, found));
            }
        }
        self.copies = stills.map(|stills| &stills.copies);
    }

    /// Adds the calls for all that show alike. Groups that follow each other share one.
    pub fn add_calls(&self, turns: &mut Turns<'a>) {
        let Some(copies) = self.copies else { return };
        for (model, still, groups) in &self.alike {
            let groups = &self.groups[groups.clone()];
            for (number, draw) in model.draws.iter().enumerate() {
                // All draws of these models are solid.
                let Some(calls) = turns.of(draw) else {
                    continue;
                };
                let shown = groups
                    .iter()
                    .filter(|(_, draws, _)| draws >> number & 1 == 1);
                let ranges = shown
                    .filter_map(|(group, _, away)| Some((still.instances(draw, group)?, *away)));
                let call = |(range, away)| Call::still(model, draw, range, copies, away);
                let mut last: Option<(Range<u32>, f32)> = None;
                for (range, away) in ranges {
                    match &mut last {
                        Some((last, nearest)) if last.end == range.start => {
                            last.end = range.end;
                            *nearest = nearest.min(away);
                        }
                        _ => calls.extend(last.replace((range, away)).map(call)),
                    }
                }
                calls.extend(last.map(call));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Mat3;

    use super::*;

    #[test]
    fn neighbours_end_up_in_one_group() {
        let at = |x: f64, z: f64, size: f32| Placement {
            position: DVec3::new(x, 5.0, z),
            axes: Mat3::IDENTITY * size,
            palettes: [0; 2],
        };
        let mut placements = vec![
            at(10.0, 10.0, 1.0),
            at(-800.0, 10.0, 1.0),
            at(30.0, 10.0, 2.0),
            at(300.0, 10.0, 1.0),
            at(-790.0, 10.0, 1.0),
        ];
        let groups = group(&mut placements);
        let ranges: Vec<_> = groups.iter().map(|group| group.copies.clone()).collect();
        assert_eq!(ranges, [0..2, 2..4, 4..5]);
        for group in &groups {
            for placement in &placements[group.copies.clone()] {
                let away = placement.position.distance(group.centre) as f32;
                assert!(away <= group.radius + 1e-3);
            }
        }
        let own = groups.iter().find(|group| group.centre.x == 20.0).unwrap();
        assert!((own.stretch - 2.0).abs() < 1e-6 && (own.radius - 10.0).abs() < 1e-6);
    }

    #[test]
    fn bits_are_spread() {
        assert_eq!(interleave(0b1011), 0b100_0101);
        assert_eq!(interleave(u32::MAX), 0x5555_5555_5555_5555);
    }
}
