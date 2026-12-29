use glam::{Mat4, Vec3};
use thermocoil_core::scene::TubeShape;

pub const FOV: f32 = 0.68;

#[derive(Clone, Copy)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub target: Vec3,
    pub fit_distance: f32,
    pub fit_extent: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: -0.55,
            pitch: 0.42,
            zoom: 1.0,
            target: Vec3::ZERO,
            fit_distance: 2.0,
            fit_extent: 0.7,
        }
    }
}

impl Camera {
    pub fn axes(self) -> (Vec3, Vec3, Vec3) {
        let (sin_y, cos_y) = self.yaw.sin_cos();
        let (sin_p, cos_p) = self.pitch.sin_cos();
        let direction = Vec3::new(-sin_y * cos_p, sin_p, -cos_y * cos_p);
        let right = Vec3::new(-cos_y, 0.0, sin_y);
        let up = direction.cross(right).normalize();
        (direction, right, up)
    }

    pub fn fit(&mut self, aspect: f32, half_size: Vec3) {
        let (direction, right, up) = self.axes();
        let tangent = (0.5 * FOV).tan();
        let mut distance = 0.05_f32;
        let mut extent = 0.015_f32;
        for x in [-1.0, 1.0] {
            for y in [-1.0, 1.0] {
                for z in [-1.0, 1.0] {
                    let corner = half_size * Vec3::new(x, y, z);
                    let required =
                        (corner.dot(right).abs() / aspect).max(corner.dot(up).abs()) / 0.79;
                    extent = extent.max(required);
                    distance = distance.max(corner.dot(direction) + required / tangent);
                }
            }
        }
        self.fit_distance = distance;
        self.fit_extent = extent;
        self.zoom = 1.0;
        self.target = Vec3::ZERO;
    }

    pub fn view_projection(self, aspect: f32, orthographic: bool) -> Mat4 {
        let (direction, _, up) = self.axes();
        let distance = if orthographic {
            self.fit_distance.max(3.0)
        } else {
            self.fit_distance / self.zoom
        };
        let view = Mat4::look_at_rh(self.target + direction * distance, self.target, up);
        let extent = self.fit_extent / self.zoom;
        let far = distance + 30.0;
        let p = if orthographic {
            Mat4::orthographic_rh(
                -extent * aspect,
                extent * aspect,
                -extent,
                extent,
                0.002,
                far,
            )
        } else {
            Mat4::perspective_rh(FOV, aspect, 0.002, far)
        };
        p * view
    }
}

pub fn intersection(
    origin: Vec3,
    ray: Vec3,
    center: Vec3,
    size: Vec3,
    shape: TubeShape,
    cut: f32,
) -> Option<f32> {
    let lower = center - size * 0.5;
    let mut upper = center + size * 0.5;
    upper.x = upper.x.min(cut);
    if upper.x < lower.x {
        return None;
    }
    let (mut start, mut end) = (0.0_f32, f32::INFINITY);
    for axis in 0..3 {
        if ray[axis].abs() < 1e-10 {
            if origin[axis] < lower[axis] || origin[axis] > upper[axis] {
                return None;
            }
        } else {
            let a = (lower[axis] - origin[axis]) / ray[axis];
            let b = (upper[axis] - origin[axis]) / ray[axis];
            start = start.max(a.min(b));
            end = end.min(a.max(b));
        }
    }
    if shape == TubeShape::Round {
        let o = (origin - center) / size;
        let r = ray / size;
        let a = r.y * r.y + r.z * r.z;
        let b = o.y * r.y + o.z * r.z;
        let c = o.y * o.y + o.z * o.z - 0.25;
        if a < 1e-18 {
            if c > 0.0 {
                return None;
            }
        } else {
            let discriminant = b.mul_add(b, -a * c);
            if discriminant < 0.0 {
                return None;
            }
            let delta = discriminant.sqrt();
            start = start.max((-b - delta) / a);
            end = end.min((-b + delta) / a);
        }
    }
    (start <= end).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_ray_picks_visible_solid_and_respects_cut() {
        let origin = Vec3::new(0.3, 0.0, -2.0);
        for shape in [TubeShape::Flat, TubeShape::Round] {
            assert_eq!(
                intersection(origin, Vec3::Z, Vec3::ZERO, Vec3::ONE, shape, 0.4),
                Some(1.5)
            );
            assert_eq!(
                intersection(origin, Vec3::Z, Vec3::ZERO, Vec3::ONE, shape, 0.2),
                None
            );
        }
        let grazing = Vec3::new(-2.0, 0.45, 0.45);
        assert!(
            intersection(
                grazing,
                Vec3::X,
                Vec3::ZERO,
                Vec3::ONE,
                TubeShape::Flat,
                f32::MAX
            )
            .is_some()
        );
        assert!(
            intersection(
                grazing,
                Vec3::X,
                Vec3::ZERO,
                Vec3::ONE,
                TubeShape::Round,
                f32::MAX
            )
            .is_none()
        );
    }

    #[test]
    fn analytical_camera_projects_center_and_uses_zero_to_one_depth() {
        let camera = Camera::default();
        for ortho in [true, false] {
            let projected = camera
                .view_projection(1.6, ortho)
                .project_point3(Vec3::ZERO);
            assert!(projected.x.abs() < 1e-6 && projected.y.abs() < 1e-6);
            assert!((0.0..=1.0).contains(&projected.z));
        }
    }

    #[test]
    fn analytical_fit_includes_all_core_corners_at_wide_and_narrow_aspects() {
        for aspect in [0.45, 2.25] {
            let mut camera = Camera::default();
            let half = Vec3::new(0.5, 0.21, 0.08);
            camera.fit(aspect, half);
            for orthographic in [true, false] {
                let projection = camera.view_projection(aspect, orthographic);
                for x in [-1.0, 1.0] {
                    for y in [-1.0, 1.0] {
                        for z in [-1.0, 1.0] {
                            let ndc = projection.project_point3(half * Vec3::new(x, y, z));
                            assert!(ndc.x.abs().max(ndc.y.abs()) <= 0.790001);
                            assert!((0.0..=1.0).contains(&ndc.z));
                        }
                    }
                }
            }
        }
    }
}
