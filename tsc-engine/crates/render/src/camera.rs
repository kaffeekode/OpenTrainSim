//! The free camera: where it is, which way it looks, and the matrices from it.

use glam::camera::lh::{proj::directx::perspective_infinite_reverse, view::look_to_mat4};
use glam::{DVec3, Mat4, Vec3};

/// A free camera. With `yaw` and `pitch` 0 it looks along +Z, with +X to the right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub position: DVec3,
    /// Radians, positive to the right.
    pub yaw: f32,
    /// Radians, positive upwards.
    pub pitch: f32,
    /// Radians the top of the picture leans to the right. Only a head in a vehicle leans.
    pub roll: f32,
    /// Horizontal field of view in radians (the game builds its projection from the horizontal
    /// angle, spec: camera-input).
    pub fov: f32,
}

impl Camera {
    pub(crate) const NEAR: f32 = 0.1;

    pub fn forward(&self) -> Vec3 {
        let (yaw_sin, yaw_cos) = self.yaw.sin_cos();
        let (pitch_sin, pitch_cos) = self.pitch.sin_cos();
        Vec3::new(yaw_sin * pitch_cos, pitch_sin, yaw_cos * pitch_cos)
    }

    pub fn right(&self) -> Vec3 {
        let (sin, cos) = self.roll.sin_cos();
        self.level_right() * cos - self.level_up() * sin
    }

    pub fn up(&self) -> Vec3 {
        let (sin, cos) = self.roll.sin_cos();
        self.level_up() * cos + self.level_right() * sin
    }

    /// Right and up of the picture before it leans.
    pub fn level_right(&self) -> Vec3 {
        let (sin, cos) = self.yaw.sin_cos();
        Vec3::new(cos, 0.0, -sin)
    }

    pub fn level_up(&self) -> Vec3 {
        self.forward().cross(self.level_right())
    }

    /// The direction, of length 1, through the point `u`, `v` of a picture `aspect` times as
    /// wide as it is high: 0 to 1 from the left and from the bottom.
    pub fn ray(&self, u: f32, v: f32, aspect: f32) -> Vec3 {
        let half = (self.fov / 2.0).tan();
        let across = (2.0 * u - 1.0) * half;
        let up = (2.0 * v - 1.0) * half / aspect;
        (self.forward() + self.right() * across + self.up() * up).normalize()
    }

    /// Where `point` is in a picture `aspect` times as wide as it is high: -1 to 1 from the left
    /// and from the bottom, and metres ahead of the camera. Behind the camera, where the last is
    /// below 0, the others are mirrored.
    pub fn project(&self, point: DVec3, aspect: f32) -> Vec3 {
        let from = (point - self.position).as_vec3();
        let half = (self.fov / 2.0).tan();
        let ahead = from.dot(self.forward());
        // Not 0, which would leave no side for it to be on.
        let depth = half * ahead.abs().max(1e-3).copysign(ahead);
        Vec3::new(
            from.dot(self.right()) / depth,
            from.dot(self.up()) * aspect / depth,
            ahead,
        )
    }

    /// Tells whether any part of a sphere may be in a picture `aspect` times as wide as it is high,
    /// by its middle relative to the camera and its radius.
    pub fn sees(&self, aspect: f32) -> impl Fn(Vec3, f32) -> bool + use<> {
        let view = View::new(self, aspect);
        move |centre, radius| view.sees(centre, radius)
    }

    /// From positions relative to the camera to clip space. Depth is 1 at the near plane
    /// and 0 at infinity, which keeps it precise at long range.
    pub(crate) fn view_projection(&self, aspect: f32) -> Mat4 {
        let vertical = 2.0 * ((self.fov / 2.0).tan() / aspect).atan();
        perspective_infinite_reverse(vertical, aspect, Self::NEAR)
            * look_to_mat4(Vec3::ZERO, self.forward(), self.up())
    }
}

/// What a camera sees in one frame.
pub(crate) struct View {
    pub eye: DVec3,
    pub matrix: Mat4,
    /// The way the camera looks, of length 1.
    pub ahead: Vec3,
    /// The width of the picture over its height.
    pub aspect: f32,
    /// What depths are multiplied by before a model picks its level of detail by them.
    pub detail: f32,
    /// Pointing inwards: left, right, bottom, top. The camera is on all of them.
    sides: [Vec3; 4],
}

impl View {
    pub fn new(camera: &Camera, aspect: f32) -> Self {
        let matrix = camera.view_projection(aspect);
        let [x, y, w] = [0, 1, 3].map(|row| matrix.row(row).truncate());
        Self {
            eye: camera.position,
            matrix,
            ahead: camera.forward(),
            aspect,
            detail: 1.0,
            sides: [w + x, w - x, w + y, w - y].map(Vec3::normalize),
        }
    }

    /// Metres across a pixel one metre ahead, in a picture of `size`; the larger of width and
    /// height.
    pub fn pixel(&self, (width, height): (u32, u32)) -> f32 {
        let across =
            |row, pixels: u32| 2.0 / (self.matrix.row(row).truncate().length() * pixels as f32);
        across(0, width).max(across(1, height))
    }

    /// How far a corner of the picture is from its middle, one metre ahead.
    pub fn corner(&self) -> f32 {
        let half = |row| self.matrix.row(row).truncate().length().recip();
        half(0).hypot(half(1))
    }

    /// Whether any part of a sphere may be in view. `centre` is relative to the camera.
    pub fn sees(&self, centre: Vec3, radius: f32) -> bool {
        self.sides.iter().all(|side| side.dot(centre) >= -radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(yaw: f32, pitch: f32) -> Camera {
        Camera {
            position: DVec3::ZERO,
            yaw,
            pitch,
            roll: 0.0,
            fov: 1.0,
        }
    }

    #[test]
    fn x_is_right_y_is_up_and_z_is_ahead() {
        let matrix = camera(0.0, 0.0).view_projection(1.0);
        let point = matrix.project_point3(Vec3::new(1.0, 2.0, 10.0));
        assert!(point.x > 0.0 && point.y > point.x, "{point}");
        assert!(point.z > 0.0 && point.z < 1.0, "{point}");
    }

    #[test]
    fn a_point_is_projected_where_the_matrix_puts_it() {
        let mut camera = camera(0.7, -0.2);
        camera.position = DVec3::new(50_000.0, 20.0, -9_000.0);
        camera.roll = 0.1;
        for from in [Vec3::new(30.0, 5.0, 40.0), Vec3::new(-20.0, 3.0, -60.0)] {
            let seen = camera.project(camera.position + from.as_dvec3(), 1.6);
            let wanted = camera.view_projection(1.6).project_point3(from);
            assert!(seen.truncate().distance(wanted.truncate()) < 1e-3, "{seen}");
            assert_eq!(seen.z > 0.0, from.dot(camera.forward()) > 0.0);
        }
    }

    #[test]
    fn nearer_points_have_more_depth() {
        let matrix = camera(0.0, 0.0).view_projection(1.0);
        let depth = |z| matrix.project_point3(Vec3::new(0.0, 0.0, z)).z;
        assert!((depth(Camera::NEAR) - 1.0).abs() < 1e-6);
        assert!(depth(1.0) > depth(1000.0) && depth(1000.0) > 0.0);
    }

    #[test]
    fn the_field_of_view_is_the_horizontal_one() {
        // 75 degrees across: the edge of a 16:9 picture is 37.5 degrees to the side, and about
        // 47 degrees from the top to the bottom.
        let mut camera = camera(0.0, 0.0);
        camera.fov = 75.0_f32.to_radians();
        let aspect = 16.0 / 9.0;
        let left = camera.ray(0.0, 0.5, aspect);
        let angle = left.dot(camera.forward()).acos().to_degrees();
        assert!((angle - 37.5).abs() < 1e-3, "{angle}");
        let top = camera.ray(0.5, 1.0, aspect);
        let vertical = 2.0 * top.dot(camera.forward()).acos().to_degrees();
        assert!((vertical - 46.8).abs() < 0.3, "{vertical}");
        let edge = camera
            .view_projection(aspect)
            .project_point3(camera.forward() + camera.right() * (37.5_f32.to_radians().tan()));
        assert!((edge.x - 1.0).abs() < 1e-4, "{edge}");
    }

    #[test]
    fn right_is_square_to_forward() {
        let camera = camera(0.7, 0.3);
        assert!(camera.forward().dot(camera.right()).abs() < 1e-6);
        let point = camera
            .view_projection(1.0)
            .project_point3(camera.forward() + camera.right());
        assert!(point.x > 0.0, "{point}");
    }

    #[test]
    fn a_ray_goes_through_the_point_of_the_picture() {
        let camera = camera(0.7, 0.3);
        assert!(camera.ray(0.5, 0.5, 2.0).distance(camera.forward()) < 1e-6);
        for (u, v) in [(0.0, 0.0), (0.9, 0.2), (0.25, 1.0)] {
            let point = camera
                .view_projection(16.0 / 9.0)
                .project_point3(camera.ray(u, v, 16.0 / 9.0) * 5.0);
            let shown = [(point.x + 1.0) / 2.0, (point.y + 1.0) / 2.0];
            assert!(
                (shown[0] - u).abs() < 1e-5 && (shown[1] - v).abs() < 1e-5,
                "{shown:?}"
            );
        }
    }

    #[test]
    fn only_what_is_ahead_is_seen() {
        let view = View::new(&camera(0.0, 0.0), 1.0);
        assert!(view.sees(Vec3::new(0.0, 0.0, 10.0), 1.0));
        assert!(!view.sees(Vec3::new(0.0, 0.0, -10.0), 1.0));
        assert!(!view.sees(Vec3::new(10.0, 0.0, 10.0), 1.0));
        assert!(view.sees(Vec3::new(10.0, 0.0, 10.0), 5.0));
        assert!(view.sees(Vec3::ZERO, 1.0));
    }
}
