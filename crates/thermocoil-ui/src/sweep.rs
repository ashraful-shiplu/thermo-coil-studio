//! Plan path of the core in the 3D view.
//!
//! The scene places tubes and fins on the developed (unrolled) core: `x` along
//! the tubes, `y` up and an offset across the depth. The path carries them
//! around the bends, here and in the vertex shader. Lengths are divided by the
//! largest overall dimension and centred on the core.

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use thermocoil_core::{
    scene::TubeShape,
    shape::{CoilShape, MAX_BENDS},
};

use crate::camera::intersection;

/// Straight faces and bends of the longest path.
pub const MAX_PIECES: usize = 2 * MAX_BENDS + 1;
/// Largest turn of one straight mesh length.
const STEP_DEG: f64 = 9.0;

/// A straight face (zero curvature) or a bend, laid out for the shader.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
pub struct Piece {
    start: f32,
    x: f32,
    z: f32,
    heading: f32,
    curvature: f32,
    padding: [f32; 3],
}

pub struct Sweep {
    pub scale_m: f64,
    pub bent: bool,
    /// Half of the overall plan size along world X and Z.
    pub plan_half: Vec2,
    /// Developed positions that cut a tube into straight mesh lengths.
    pub stations: Vec<f32>,
    /// Developed ends of the straight faces that have a length.
    pub faces: Vec<[f32; 2]>,
    pieces: Vec<Piece>,
    half_depth: f32,
    tightest_radius: f32,
}

impl Sweep {
    /// Mesh lengths per tube of a shape, at most.
    pub fn segments(shape: Option<&CoilShape>) -> u32 {
        shape.map_or(1, |shape| {
            let turns = (shape.total_angle_rad().to_degrees() / STEP_DEG) as u32;
            turns.saturating_add(2 * shape.bends.len() as u32 + 1)
        })
    }

    /// The path of a valid shape with developed length, height and depth (m).
    pub fn new(shape: Option<&CoilShape>, [length, height, depth]: [f64; 3]) -> Self {
        let flat = CoilShape::flat();
        let shape = shape.unwrap_or(&flat);
        let [low, high] = shape.plan_bounds(length, depth);
        let plan = [high[0] - low[0], high[1] - low[1]];
        let scale_m = plan[0].max(plan[1]).max(height);
        let scaled = |m: f64| (m / scale_m) as f32;
        let developed = |x: f64| scaled(x - 0.5 * length);
        let piece = |start: f64, curvature_per_m: f64| {
            let ([x, z], heading) = shape.plan_position(depth, start);
            Piece {
                start: developed(start),
                x: scaled(x - 0.5 * (low[0] + high[0])),
                // World Y is up, so the plan seen from above has its z along
                // world -Z. The bends then turn as they do in the plan view.
                z: -scaled(z - 0.5 * (low[1] + high[1])),
                heading: heading as f32,
                curvature: (curvature_per_m * scale_m) as f32,
                padding: [0.0; 3],
            }
        };
        let mut pieces = Vec::with_capacity(MAX_PIECES);
        let mut stations = vec![developed(0.0)];
        let mut faces = Vec::new();
        let straight = shape.straight_faces(length, depth);
        for (index, &[from, to]) in straight.iter().enumerate() {
            if to > from {
                pieces.push(piece(from, 0.0));
                stations.push(developed(to));
                faces.push([developed(from), developed(to)]);
            }
            if let Some(bend) = shape.bends.get(index) {
                let end = straight[index + 1][0];
                pieces.push(piece(to, 1.0 / CoilShape::mid_radius_m(bend, depth)));
                let steps = (bend.angle_rad.to_degrees() / STEP_DEG - 1e-9)
                    .ceil()
                    .max(1.0) as u32;
                stations.extend(
                    (1..=steps)
                        .map(|k| developed(to + (end - to) * f64::from(k) / f64::from(steps))),
                );
            }
        }
        Self {
            scale_m,
            bent: !shape.bends.is_empty(),
            plan_half: Vec2::new(scaled(0.5 * plan[0]), scaled(0.5 * plan[1])),
            stations,
            faces,
            pieces,
            half_depth: scaled(0.5 * depth),
            tightest_radius: shape
                .bends
                .iter()
                .map(|bend| scaled(CoilShape::mid_radius_m(bend, depth)))
                .fold(f32::INFINITY, f32::min),
        }
    }

    /// Fixed-size path for the shader, with the number of pieces in use.
    pub fn uniform(&self) -> ([Piece; MAX_PIECES], usize) {
        let mut pieces = [Piece::default(); MAX_PIECES];
        pieces[..self.pieces.len()].copy_from_slice(&self.pieces);
        (pieces, self.pieces.len())
    }

    /// World position of a developed point. A positive offset lies toward the
    /// outside of the bends. `coil.wgsl` repeats this mapping.
    pub fn point(&self, x: f32, y: f32, offset: f32) -> Vec3 {
        let index = self.pieces.partition_point(|piece| piece.start <= x);
        let piece = self.pieces[index.saturating_sub(1)];
        let along = x - piece.start;
        let heading = piece.heading + piece.curvature * along;
        let (sin, cos) = heading.sin_cos();
        let (sin0, cos0) = piece.heading.sin_cos();
        let (dx, dz) = if piece.curvature == 0.0 {
            (along * cos, -along * sin)
        } else {
            (
                (sin - sin0) / piece.curvature,
                (cos - cos0) / piece.curvature,
            )
        };
        Vec3::new(piece.x + dx + offset * sin, y, piece.z + dz + offset * cos)
    }

    /// Spacing factor across the depth. Around a bend, the inner rows stop
    /// short of the bend's centre.
    pub fn spread(&self, explode: f32) -> f32 {
        (1.0 + explode)
            .min(0.9 * self.tightest_radius / self.half_depth)
            .max(1.0)
    }

    /// Half the world size of the drawn core with exploded spacing.
    pub fn half_size(&self, half_height: f32, explode: f32) -> Vec3 {
        let y = half_height * (1.0 + explode);
        if self.bent {
            let out = self.half_depth * (self.spread(explode) - 1.0);
            Vec3::new(self.plan_half.x + out, y, self.plan_half.y + out)
        } else {
            Vec3::new(
                self.plan_half.x * (1.0 + 0.28 * explode),
                y,
                self.plan_half.y * (1.0 + explode),
            )
        }
    }

    /// Distance along a world ray to a tube, up to the axial section `cut`.
    /// Every tube starts at the coil's `x = 0` end.
    pub fn pick(
        &self,
        origin: Vec3,
        ray: Vec3,
        (center, size): (Vec3, Vec3),
        shape: TubeShape,
        cut: f32,
    ) -> Option<f32> {
        let cut = cut.min(center.x + 0.5 * size.x);
        self.stations
            .windows(2)
            .filter_map(|ends| {
                let a = self.point(ends[0], center.y, center.z);
                let b = self.point(ends[1], center.y, center.z);
                let length = (b - a).length();
                let along = (b - a) / length;
                let across = along.cross(Vec3::Y);
                let local = |v: Vec3| Vec3::new(v.dot(along), v.y, v.dot(across));
                let share = (cut - ends[0]) / (ends[1] - ends[0]);
                intersection(
                    local(origin - 0.5 * (a + b)),
                    local(ray),
                    Vec3::ZERO,
                    Vec3::new(length, size.y, size.z),
                    shape,
                    (share - 0.5) * length,
                )
            })
            .min_by(f32::total_cmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::shape::{AirInletSide, ShapePreset};

    const DIMENSIONS: [f64; 3] = [2.5, 1.134, 0.0547];

    fn bent(preset: ShapePreset) -> CoilShape {
        CoilShape::preset(
            preset,
            DIMENSIONS[0],
            DIMENSIONS[2],
            0.09,
            AirInletSide::Outside,
        )
    }

    #[test]
    fn analytical_path_matches_the_plan_and_turns_counterclockwise_from_above() {
        let [length, _, depth] = DIMENSIONS;
        for preset in ShapePreset::ALL {
            let shape = bent(preset);
            let sweep = Sweep::new(Some(&shape), DIMENSIONS);
            let [low, high] = shape.plan_bounds(length, depth);
            assert!(sweep.stations.len() as u32 - 1 <= Sweep::segments(Some(&shape)));
            assert!(sweep.stations.windows(2).all(|w| w[1] > w[0]));
            for k in 0..=200 {
                let x = length * f64::from(k) / 200.0;
                for offset in [-0.5 * depth, 0.0, 0.5 * depth] {
                    let ([px, pz], heading) = shape.plan_position(depth, x);
                    let px = px + offset * heading.sin() - 0.5 * (low[0] + high[0]);
                    let pz = pz - offset * heading.cos() - 0.5 * (low[1] + high[1]);
                    let found = sweep.point(
                        ((x - 0.5 * length) / sweep.scale_m) as f32,
                        0.1,
                        (offset / sweep.scale_m) as f32,
                    );
                    let expected = Vec3::new(
                        (px / sweep.scale_m) as f32,
                        0.1,
                        (-pz / sweep.scale_m) as f32,
                    );
                    assert!(
                        (found - expected).length() < 2e-6,
                        "{preset:?} at {x}: {found} and {expected}"
                    );
                    assert!(found.x.abs() <= sweep.plan_half.x + 2e-6);
                    assert!(found.z.abs() <= sweep.plan_half.y + 2e-6);
                }
            }
        }
    }

    #[test]
    fn analytical_flat_path_keeps_the_developed_coordinates() {
        let sweep = Sweep::new(None, DIMENSIONS);
        assert_eq!(sweep.stations.len(), 2);
        assert_eq!(Sweep::segments(None), 1);
        // Exploded fins continue past both ends.
        for x in [-0.64, -0.5, 0.0, 0.31, 0.5, 0.64] {
            let found = sweep.point(x, 0.2, -0.01);
            assert!((found - Vec3::new(x, 0.2, -0.01)).length() < 1e-7);
        }
    }

    #[test]
    fn analytical_picking_follows_the_bends_and_the_section() {
        let sweep = Sweep::new(Some(&bent(ShapePreset::U)), DIMENSIONS);
        let half = -sweep.stations[0];
        let size = Vec3::new(2.0 * half, 0.006, 0.006);
        let tube = (Vec3::new(0.0, 0.1, 0.01), size);
        for k in 1..60 {
            // From above onto the tube's axis, anywhere around the coil.
            let x = half * (k as f32 / 30.0 - 1.0);
            let origin = sweep.point(x, 2.1, 0.01);
            let pick = |cut| sweep.pick(origin, -Vec3::Y, tube, TubeShape::Round, cut);
            let distance = pick(f32::MAX).expect("tube below the pointer");
            assert!((distance - 1.997).abs() < 5e-4, "{distance} at {x}");
            assert!(pick(x + 0.01).is_some());
            assert!(pick(x - 0.01).is_none());
        }
        // The straight chord between the ends is empty space in a bent coil.
        let gap = Vec3::new(0.0, 2.1, 0.0);
        assert!(
            sweep
                .pick(gap, -Vec3::Y, tube, TubeShape::Round, f32::MAX)
                .is_none()
        );
    }

    #[test]
    fn analytical_picking_ends_with_a_shorter_tube() {
        let sweep = Sweep::new(Some(&bent(ShapePreset::U)), DIMENSIONS);
        let half = -sweep.stations[0];
        // Ends on a straight face, in a bend and at the end of the coil.
        for end in [-0.8, -0.35, 0.1, 0.4, 1.0].map(|part: f32| part * half) {
            let tube = (
                Vec3::new(0.5 * (end - half), 0.1, 0.01),
                Vec3::new(end + half, 0.006, 0.006),
            );
            for k in 1..200 {
                let x = half * (k as f32 / 100.0 - 1.0);
                if (x - end).abs() < 0.002 {
                    continue;
                }
                let origin = sweep.point(x, 2.1, 0.01);
                let found = sweep.pick(origin, -Vec3::Y, tube, TubeShape::Round, f32::MAX);
                assert_eq!(found.is_some(), x < end, "at {x} of a tube to {end}");
            }
        }
    }

    #[test]
    fn analytical_exploded_rows_stay_outside_the_bend_centre() {
        let mut shape = bent(ShapePreset::G);
        for bend in &mut shape.bends {
            bend.inner_radius_m.0 = 0.01;
        }
        let sweep = Sweep::new(Some(&shape), DIMENSIONS);
        for explode in [0.0, 0.5, 2.0] {
            let spread = sweep.spread(explode);
            assert!((1.0..=1.0 + explode).contains(&spread));
            assert!(spread * sweep.half_depth < sweep.tightest_radius);
        }
        assert_eq!(Sweep::new(None, DIMENSIONS).spread(2.0), 3.0);
    }
}
