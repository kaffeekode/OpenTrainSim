//! Which part of the world each of the sun's shadow maps covers
//! (spec: `tsc-spec/specs/environment.md`, "Shadows of the sun").

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};

use crate::camera::View;

/// The most maps there are at any level.
pub(crate) const MOST_PARTS: usize = 5;
/// How far towards the light something can be from the camera and still throw a shadow, and how far
/// away from it a place can be and still get one. Metres.
const ABOVE: f32 = 2000.0;
const BELOW: f32 = 1000.0;
/// Something with a radius of less than this many pixels of a map leaves no shadow in it that could
/// be told.
const FEWEST_PIXELS: f32 = 1.5;
/// How much of a map from its middle is looked at without the next one (`SHADOW_BLEND` in
/// `frame.wgsl`, and room for the blur).
const OWN: f32 = 0.87;
/// The light only moves on once it has turned this far, in radians. Until then the edges of all
/// shadows rest.
const TURN: f32 = 3e-4;

/// How good the shadows of the sun and the moon are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowLevel {
    /// Pixels along a side of each map.
    pub(crate) pixels: u32,
    /// Where the part of each map ends, in metres ahead of the camera.
    outside: &'static [f32],
    /// The same when the camera sits in a vehicle.
    inside: &'static [f32],
    /// Whether each place looks at 3 by 3 places of the map, not at one.
    pub(crate) soft: bool,
}

impl ShadowLevel {
    /// No shadows, and then the five levels of the game's `DetailShadowQuality`.
    pub const LEVELS: [(&'static str, Option<Self>); 6] = [
        ("Off", None),
        (
            "Lowest",
            Some(Self {
                pixels: 512,
                outside: &[250.0],
                inside: &[100.0],
                soft: false,
            }),
        ),
        (
            "Low",
            Some(Self {
                pixels: 640,
                outside: &[125.0, 250.0],
                inside: &[2.5, 100.0],
                soft: true,
            }),
        ),
        (
            "Medium",
            Some(Self {
                pixels: 768,
                outside: &[25.0, 100.0, 750.0],
                inside: &[2.5, 100.0, 750.0],
                soft: true,
            }),
        ),
        (
            "High",
            Some(Self {
                pixels: 1024,
                outside: &[20.0, 40.0, 125.0, 750.0],
                inside: &[2.0, 5.0, 100.0, 750.0],
                soft: true,
            }),
        ),
        (
            "Highest",
            Some(Self {
                pixels: 1024,
                outside: &[12.5, 25.0, 62.5, 187.5, 750.0],
                inside: &[1.0, 2.5, 25.0, 187.5, 750.0],
                soft: true,
            }),
        ),
    ];
    /// The level to start with.
    pub const DEFAULT_LEVEL: usize = 3;

    /// The level with this number, or the last one.
    pub fn of_level(level: usize) -> Option<Self> {
        Self::LEVELS[level.min(Self::LEVELS.len() - 1)].1
    }

    /// How many maps it has.
    pub(crate) fn parts(&self) -> usize {
        self.outside.len()
    }
}

/// What one map covers: a square across the light.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Part {
    /// The middle relative to the camera, across the light and up it.
    middle: [f32; 2],
    /// From there to each side, in metres.
    half: f32,
    /// Metres across one of its pixels.
    pixel: f32,
}

/// What the maps of a frame cover.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cast {
    /// Across the maps, up them, and towards the light.
    axes: Mat3,
    parts: Vec<Part>,
    soft: bool,
}

/// How the maps are laid out in the frame uniform (see `Shadows` in `frame.wgsl`).
#[derive(Debug, Clone, Copy, Pod, Zeroable, Default, PartialEq)]
#[repr(C)]
pub(crate) struct GpuShadows {
    axes: [[f32; 4]; 3],
    /// The middle, one over half the side, and metres across a pixel.
    parts: [[f32; 4]; MOST_PARTS],
    above: f32,
    /// One over the metres from the least depth to the most.
    depth_scale: f32,
    count: u32,
    soft: u32,
}

/// Across, up and towards a light.
fn axes(towards: Vec3) -> Mat3 {
    let towards = towards.normalize_or(Vec3::Y);
    let across = Vec3::Y.cross(towards).try_normalize().unwrap_or(Vec3::X);
    Mat3::from_cols(across, towards.cross(across), towards)
}

/// The way to the light that the shadows go by, which was `last` in the frame before.
pub(crate) fn settled(last: Option<Vec3>, towards: Vec3) -> Vec3 {
    let towards = towards.normalize_or(Vec3::Y);
    last.filter(|last| last.distance(towards) < TURN)
        .unwrap_or(towards)
}

/// How far ahead the middle of the smallest sphere is that holds all that is seen from `near` to
/// `far`, and its radius. `corner` is how far a corner of the picture is from its middle, one metre
/// ahead.
fn around(near: f32, far: f32, corner: f32) -> (f32, f32) {
    let middle = (0.5 * (near + far) * (1.0 + corner * corner)).min(far);
    (middle, (far - middle).hypot(far * corner))
}

impl Cast {
    /// The maps for a view. `towards` is the way to the light, from [`settled`].
    pub fn new(level: &ShadowLevel, view: &View, towards: Vec3, inside: bool) -> Self {
        let axes = axes(towards);
        let ends = if inside { level.inside } else { level.outside };
        let corner = view.corner();
        let mut near = 0.0;
        let parts = ends.iter().map(|&far| {
            let (ahead, radius) = around(near, far, corner);
            near = far;
            // Room to move by whole pixels, and the same size whatever way the camera looks.
            let half = (radius * 64.0).ceil() / 64.0 * (1.0 + 4.0 / level.pixels as f32);
            let pixel = 2.0 * half / level.pixels as f32;
            // By whole pixels of the world, so that edges do not crawl as the camera moves.
            let middle = [axes.x_axis, axes.y_axis].map(|axis| {
                let eye = view.eye.dot(axis.as_dvec3());
                let wanted = eye + f64::from(axis.dot(view.ahead * ahead));
                let pixel = f64::from(pixel);
                ((wanted / pixel).round() * pixel - eye) as f32
            });
            Part {
                middle,
                half,
                pixel,
            }
        });
        Self {
            axes,
            parts: parts.collect(),
            soft: level.soft,
        }
    }

    /// How many maps there are.
    pub fn count(&self) -> usize {
        self.parts.len()
    }

    /// Across the maps and up them.
    pub fn sides(&self) -> [Vec3; 2] {
        [self.axes.x_axis, self.axes.y_axis]
    }

    /// From places relative to the camera to the clip space of a map.
    pub fn matrix(&self, part: usize) -> Mat4 {
        let Part { middle, half, .. } = self.parts[part];
        let [x, y] = [0, 1].map(|side| {
            let axis = self.axes.col(side) / half;
            axis.extend(-middle[side] / half)
        });
        let scale = (ABOVE + BELOW).recip();
        let z = (-self.axes.z_axis * scale).extend(ABOVE * scale);
        Mat4::from_cols(x, y, z, glam::Vec4::W).transpose()
    }

    /// A bit for each map that a sphere relative to the camera shows in.
    pub fn reached(&self, centre: Vec3, radius: f32) -> u32 {
        let [x, y, z] = [0, 1, 2].map(|axis| self.axes.col(axis).dot(centre));
        if z - radius > ABOVE || z + radius < -BELOW {
            return 0;
        }
        let mut reached = 0;
        for (number, part) in self.parts.iter().enumerate() {
            let far = (x - part.middle[0]).abs().max((y - part.middle[1]).abs());
            if far <= part.half + radius && radius >= FEWEST_PIXELS * part.pixel {
                reached |= 1 << number;
            }
            // Its shadow lies straight behind it, where nothing looks at the later maps.
            if far + radius <= part.half * OWN {
                break;
            }
        }
        reached
    }

    /// For the shaders.
    pub fn uniform(&self) -> GpuShadows {
        let mut parts = [[0.0; 4]; MOST_PARTS];
        for (slot, part) in parts.iter_mut().zip(&self.parts) {
            *slot = [
                part.middle[0],
                part.middle[1],
                part.half.recip(),
                part.pixel,
            ];
        }
        GpuShadows {
            axes: [0, 1, 2].map(|axis| self.axes.col(axis).extend(0.0).to_array()),
            parts,
            above: ABOVE,
            depth_scale: (ABOVE + BELOW).recip(),
            count: self.count() as u32,
            soft: u32::from(self.soft),
        }
    }
}

/// How deep in the picture the points of something are, to pick its level of detail for its shadow:
/// as in the picture if it is in view, so that it fits what is seen, and by its distance if not.
pub(crate) fn depth(view: &View, in_view: bool, point: Vec3) -> f32 {
    if in_view {
        point.dot(view.ahead)
    } else {
        point.length()
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;
    use crate::Camera;

    fn view(yaw: f32, east: f64) -> View {
        let camera = Camera {
            position: DVec3::new(40_000.0 + east, 50.0, -7_000.0),
            yaw,
            pitch: -0.1,
            roll: 0.0,
            fov: 1.3,
        };
        View::new(&camera, 16.0 / 9.0)
    }

    fn levels() -> impl Iterator<Item = ShadowLevel> {
        ShadowLevel::LEVELS
            .into_iter()
            .filter_map(|(_, level)| level)
    }

    #[test]
    fn the_levels_have_the_parts_in_the_spec() {
        assert_eq!(ShadowLevel::of_level(0), None);
        assert_eq!(ShadowLevel::of_level(99), ShadowLevel::of_level(5));
        let counts: Vec<_> = levels().map(|level| level.parts()).collect();
        assert_eq!(counts, [1, 2, 3, 4, 5]);
        assert!(levels().all(|level| level.inside.len() == level.parts()));
        assert!(levels().all(|level| level.parts() <= MOST_PARTS));
    }

    #[test]
    fn each_map_holds_all_that_is_seen_in_its_part() {
        let towards = Vec3::new(0.5, 0.3, -0.4);
        for level in levels() {
            for (yaw, inside) in [(0.0, false), (2.0, true), (4.0, false)] {
                let view = view(yaw, 0.0);
                let cast = Cast::new(&level, &view, towards, inside);
                let ends = if inside { level.inside } else { level.outside };
                let back = view.matrix.inverse();
                let mut near = 0.1;
                for (part, &far) in ends.iter().enumerate() {
                    for depth in [near, far] {
                        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                            let way = back.project_point3(Vec3::new(x, y, 1.0));
                            let place = way * (depth / way.dot(view.ahead));
                            let clip = cast.matrix(part) * place.extend(1.0);
                            assert!(clip.x.abs() <= 1.0 && clip.y.abs() <= 1.0, "{clip}");
                            assert!((0.0..=1.0).contains(&clip.z), "{clip}");
                        }
                    }
                    near = far;
                }
            }
        }
    }

    #[test]
    fn maps_move_by_whole_pixels() {
        let level = ShadowLevel::of_level(4).unwrap();
        let towards = Vec3::new(0.5, 0.3, -0.4);
        let place = DVec3::new(40_010.0, 48.0, -6_990.0);
        let [first, second] = [0.0, 0.37].map(|east| {
            let view = view(0.3, east);
            let cast = Cast::new(&level, &view, towards, false);
            let clip = cast.matrix(0) * (place - view.eye).as_vec3().extend(1.0);
            [clip.x, clip.y].map(|at| at * level.pixels as f32 / 2.0)
        });
        for (a, b) in first.into_iter().zip(second) {
            let moved = b - a;
            assert!((moved - moved.round()).abs() < 0.02, "{moved}");
        }
    }

    #[test]
    fn what_stands_towards_the_light_reaches_the_maps() {
        let level = ShadowLevel::of_level(5).unwrap();
        let towards = Vec3::new(0.0, 0.6, 0.8);
        let cast = Cast::new(&level, &view(0.0, 0.0), towards, false);
        // The first map's place is ahead of the camera, and what throws its shadow well inside it is in
        // no other.
        let ahead = cast.parts[1].middle;
        let inside = cast.axes * Vec3::new(ahead[0], ahead[1], 0.0);
        assert_eq!(cast.reached(inside, 1.0) >> 2, 0);
        assert_eq!(cast.reached(Vec3::ZERO, 50.0), 0b11111);
        // High up in the way of the light, even where no camera would see it.
        assert_eq!(cast.reached(towards * 300.0, 5.0) & 1, 1);
        assert_eq!(cast.reached(towards * 3000.0, 5.0), 0);
        assert_eq!(cast.reached(Vec3::X * 5000.0, 5.0), 0);
        // Less than a pixel of the widest map.
        assert_eq!(cast.reached(Vec3::ZERO, 0.2) >> 4, 0);
    }

    #[test]
    fn the_light_rests_until_it_has_turned_enough() {
        let first = settled(None, Vec3::new(0.0, 2.0, 0.0));
        assert_eq!(first, Vec3::Y);
        let little = Vec3::new(1e-4, 1.0, 0.0);
        assert_eq!(settled(Some(first), little), first);
        let more = Vec3::new(1e-2, 1.0, 0.0);
        assert_eq!(settled(Some(first), more), more.normalize());
    }
}
