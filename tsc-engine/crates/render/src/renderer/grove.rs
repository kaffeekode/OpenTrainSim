//! Plants of one kind in an area that is planted as one (spec: `formats/asset-blocks.md`). They are
//! all drawn at the same level of detail, or none is.

use std::ops::Range;
use std::sync::Arc;

use glam::DVec3;

use super::frame::Turns;
use super::shadows::CastCalls;
use super::still::{Still, buffer};
use super::{Call, Uploader};
use crate::camera::View;
use crate::model::{GpuDraw, GpuModel, Placement, Stage};
use crate::shadow;

/// How far each level of a grove that thins out reaches, in metres.
const THINNING: [f32; 8] = [500.0, 750.0, 1000.0, 1500.0, 2000.0, 2500.0, 3000.0, 3500.0];
/// The most materials an area shows, over all its kinds.
const MOST_MATERIALS: usize = 8;

/// Copies of a model that stand on the GPU.
pub struct Grove {
    model: Arc<GpuModel>,
    still: Still,
    copies: wgpu::Buffer,
    /// Which draws of the model are planted.
    planted: Vec<bool>,
    /// Around the origins of the plants.
    bounds: [DVec3; 2],
    levels: Levels,
}

/// The levels of detail, nearest first.
#[derive(Debug, PartialEq)]
struct Levels {
    /// How far the levels of the model itself go.
    model: Vec<f32>,
    /// The finest level at any distance, with ever fewer plants.
    thins: bool,
}

impl Grove {
    /// The copies keep their order, as the last ones are the first to go. `bounds` are the lowest
    /// and highest corner of a box around them. `before` counts the materials that the kinds
    /// before this one have. `None` if nothing of the model is planted or there is no room.
    pub fn new(
        uploader: &Uploader,
        model: &Arc<GpuModel>,
        placements: &[Placement],
        bounds: [DVec3; 2],
        thins: bool,
        before: usize,
    ) -> Option<Self> {
        let room = MOST_MATERIALS.saturating_sub(before);
        let planted = |draw: &GpuDraw| draw.material < room && model.can_be_planted(draw.material);
        let planted: Vec<bool> = model.draws.iter().map(planted).collect();
        if !planted.contains(&true) {
            return None;
        }
        let mut instances = Vec::new();
        let still = Still::new(model, placements, &mut instances);
        Some(Self {
            copies: buffer(uploader, &instances)?,
            still,
            planted,
            bounds,
            levels: Levels::new(&model.draws, thins),
            model: model.clone(),
        })
    }

    pub fn model(&self) -> &Arc<GpuModel> {
        &self.model
    }

    /// A sphere around the origins of the plants, relative to the camera.
    fn sphere(&self, view: &View) -> (glam::Vec3, f32) {
        let [low, high] = self.bounds;
        let centre = ((low + high) / 2.0 - view.eye).as_vec3();
        (centre, ((high - low).length() / 2.0) as f32)
    }

    /// The draws that show, all with the same copies, how many those are and how near they come.
    fn shown(
        &self,
        view: &View,
        night: bool,
        sees: impl Fn(glam::Vec3, f32) -> bool,
    ) -> Option<(impl Iterator<Item = &GpuDraw>, usize, f32)> {
        let (low, high) = (self.bounds[0], self.bounds[1]);
        let (depth, count) = self.levels.at(view.eye, [low, high], self.still.count)?;
        let (centre, radius) = self.sphere(view);
        if count == 0 || !sees(centre, radius + self.still.reach * self.still.stretch) {
            return None;
        }
        let draws = self.model.draws.iter().zip(&self.planted);
        let draws = draws.filter_map(|(draw, planted)| planted.then_some(draw));
        let draws = draws.filter(|draw| draw.stage != Stage::ShadowOnly);
        Some((
            draws.filter(move |draw| self.model.shows_at(draw, depth, night)),
            count,
            centre.length() - radius,
        ))
    }

    /// Adds the calls for its shadows.
    pub(super) fn cast<'a>(
        &'a self,
        view: &View,
        cover: &shadow::Cast,
        night: bool,
        casts: &mut CastCalls<'a>,
    ) {
        let sees = |centre, radius| cover.reached(centre, radius) != 0;
        let Some((draws, count, _)) = self.shown(view, night, sees) else {
            return;
        };
        let (centre, radius) = self.sphere(view);
        let reached = cover.reached(centre, radius + self.still.reach * self.still.stretch);
        for draw in draws.filter(|draw| draw.cast.is_some()) {
            let Some(copies) = self.still.instances(draw, &(0..count)) else {
                continue;
            };
            for (part, calls) in casts.iter_mut().enumerate() {
                if reached >> part & 1 == 1 {
                    calls.push(Call::still(
                        &self.model,
                        draw,
                        copies.clone(),
                        &self.copies,
                        0.0,
                    ));
                }
            }
        }
    }
}

/// Adds the calls for the groves.
pub(super) fn add_calls<'a>(groves: &[&'a Grove], view: &View, night: bool, turns: &mut Turns<'a>) {
    for &grove in groves {
        let Some((draws, count, away)) =
            grove.shown(view, night, |centre, radius| view.sees(centre, radius))
        else {
            continue;
        };
        for draw in draws {
            let copies: Option<Range<u32>> = grove.still.instances(draw, &(0..count));
            let call =
                copies.map(|copies| Call::still(&grove.model, draw, copies, &grove.copies, away));
            match turns.of(draw).filter(|_| draw.stage == Stage::Solid) {
                Some(calls) => calls.extend(call),
                None => turns.planted.extend(call),
            }
        }
    }
}

impl Levels {
    fn new(draws: &[GpuDraw], thins: bool) -> Self {
        let mut model: Vec<f32> = draws
            .iter()
            .flat_map(GpuDraw::reaches)
            .filter(|reach| reach.is_finite() && *reach > 0.0)
            .collect();
        model.sort_by(f32::total_cmp);
        model.dedup();
        Self { model, thins }
    }

    /// The first level that reaches from the box to the camera: a distance at which the model shows
    /// itself so, and how many of the `count` copies there are. The camera's detail and field of
    /// view play no part.
    fn at(&self, eye: DVec3, [low, high]: [DVec3; 2], count: usize) -> Option<(f32, usize)> {
        let within = |reach: f32| {
            let reach = DVec3::splat(reach.into());
            eye.cmpgt(low - reach).all() && eye.cmplt(high + reach).all()
        };
        if self.thins {
            let level = THINNING.iter().position(|&reach| within(reach))?;
            // Where the finest level of the model is shown.
            let finest = self.model.first().copied().unwrap_or(f32::MIN_POSITIVE);
            return Some((finest, (THINNING.len() - level) * count / THINNING.len()));
        }
        let level = self.model.iter().find(|&&reach| within(2.0 * reach))?;
        Some((*level, count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: [DVec3; 2] = [DVec3::ZERO, DVec3::new(100.0, 10.0, 100.0)];

    fn seen_from(levels: &Levels, east: f64) -> Option<(f32, usize)> {
        levels.at(DVec3::new(east, 5.0, 50.0), BOX, 80)
    }

    #[test]
    fn a_grove_goes_twice_as_far_as_its_model() {
        let levels = Levels {
            model: vec![50.0, 200.0],
            thins: false,
        };
        assert_eq!(seen_from(&levels, 50.0), Some((50.0, 80)));
        assert_eq!(seen_from(&levels, 199.0), Some((50.0, 80)));
        assert_eq!(seen_from(&levels, 201.0), Some((200.0, 80)));
        assert_eq!(seen_from(&levels, 499.0), Some((200.0, 80)));
        assert_eq!(seen_from(&levels, 501.0), None);
        // Above it counts just as much as beside it.
        let above = DVec3::new(50.0, 411.0, 50.0);
        assert_eq!(levels.at(above, BOX, 80), None);
    }

    #[test]
    fn a_grove_that_thins_out_stays_fine() {
        let levels = Levels {
            model: vec![50.0, 200.0],
            thins: true,
        };
        assert_eq!(seen_from(&levels, 599.0), Some((50.0, 80)));
        assert_eq!(seen_from(&levels, 601.0), Some((50.0, 70)));
        assert_eq!(seen_from(&levels, 3599.0), Some((50.0, 10)));
        assert_eq!(seen_from(&levels, 3601.0), None);
    }
}
