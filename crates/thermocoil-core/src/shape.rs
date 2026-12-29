//! Bent coils: L, U (C), G and wraparound shapes.
//!
//! A bent coil is a flat fin pack bent about axes across its tubes, so the
//! tubes turn the corners and the face wraps around the unit. The developed
//! (unrolled) coil keeps one face coordinate `x` along the tubes, measured on
//! the mid-depth line from the coil's `x = 0` end, so the face map, the axial
//! cells and the bends share one coordinate.
//!
//! The finned length is the mid-depth developed length. A bend of angle `θ`
//! keeps the mid-depth line at its length, as the neutral surface of a
//! symmetric section in pure bending does (Timoshenko and Gere, *Mechanics of
//! Materials*, flexure of curved bars). The fin plates keep their count. A tube
//! row at radial offset `e` from mid-depth, positive toward the outside of the
//! bend, follows an arc `θ (r_mid + e)` instead of `θ r_mid`. Rows outside the
//! mid-depth line are longer and rows inside it shorter, by `θ e` each, and
//! the total tube length of a bank symmetric about mid-depth is unchanged.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, positive, units::LengthM};

/// Bends one coil may have.
pub const MAX_BENDS: usize = 8;

/// The side of the bends that the air enters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AirInletSide {
    /// Air enters on the outside of the bends and leaves inside, as in a
    /// wraparound outdoor unit with its fan inside or on top.
    #[default]
    Outside,
    /// Air enters inside the bends and leaves on the outside.
    Inside,
}

impl AirInletSide {
    pub const ALL: [Self; 2] = [Self::Outside, Self::Inside];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Outside => "Outside of the bends",
            Self::Inside => "Inside of the bends",
        }
    }
}

fn unit() -> f64 {
    1.0
}

fn is_unit(value: &f64) -> bool {
    *value == 1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoilBend {
    /// Developed distance on the mid-depth line from the coil's `x = 0` end
    /// to the start of the bend arc.
    pub start_m: LengthM,
    /// Bend angle in radians.
    pub angle_rad: f64,
    /// Bend radius of the core's inner face.
    pub inner_radius_m: LengthM,
    /// Dry-air mass flux through the bend arc relative to the rest of the
    /// face. One leaves the face unchanged. Enter a measured value: no
    /// default reduction is assumed.
    #[serde(default = "unit", skip_serializing_if = "is_unit")]
    pub air_flow_factor: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoilShape {
    #[serde(default)]
    pub air_inlet: AirInletSide,
    /// Bends in order from the `x = 0` end.
    pub bends: Vec<CoilBend>,
}

/// Common bent-coil shapes with equal straight faces and 90° bends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapePreset {
    L,
    U,
    G,
}

impl ShapePreset {
    pub const ALL: [Self; 3] = [Self::L, Self::U, Self::G];

    pub const fn label(self) -> &'static str {
        match self {
            Self::L => "L (two faces)",
            Self::U => "U or C (three faces)",
            Self::G => "G (four faces)",
        }
    }

    pub const fn bends(self) -> usize {
        match self {
            Self::L => 1,
            Self::U => 2,
            Self::G => 3,
        }
    }
}

impl CoilShape {
    /// Equal straight faces joined by 90° bends of one inner radius.
    pub fn preset(
        preset: ShapePreset,
        length_m: f64,
        depth_m: f64,
        inner_radius_m: f64,
        air_inlet: AirInletSide,
    ) -> Self {
        let n = preset.bends();
        let arc = FRAC_PI_2 * (inner_radius_m + 0.5 * depth_m);
        let straight = ((length_m - n as f64 * arc) / (n + 1) as f64).max(0.0);
        Self {
            air_inlet,
            bends: (0..n)
                .map(|j| CoilBend {
                    start_m: LengthM((j + 1) as f64 * straight + j as f64 * arc),
                    angle_rad: FRAC_PI_2,
                    inner_radius_m: LengthM(inner_radius_m),
                    air_flow_factor: 1.0,
                })
                .collect(),
        }
    }

    /// Checks the bends against a developed length and core depth (m).
    pub fn validate(&self, length_m: f64, depth_m: f64) -> Result<()> {
        if self.bends.is_empty() || self.bends.len() > MAX_BENDS {
            return Err(Error::Input(format!(
                "a bent coil has 1–{MAX_BENDS} bends. Select a flat coil for none"
            )));
        }
        let mut end = 0.0;
        let mut turned = 0.0;
        for (index, bend) in self.bends.iter().enumerate() {
            let name = |what: &str| format!("bend {} {what}", index + 1);
            positive(&name("inner radius"), bend.inner_radius_m.0)?;
            positive(&name("air flow factor"), bend.air_flow_factor)?;
            if !(bend.angle_rad.is_finite() && bend.angle_rad > 0.0 && bend.angle_rad <= PI) {
                return Err(Error::Input(format!(
                    "bend {} angle must be above 0° and at most 180°",
                    index + 1
                )));
            }
            let start = bend.start_m.0;
            if !start.is_finite() || start < end {
                return Err(Error::Input(format!(
                    "bend {} must start at or after the end of the previous bend, measured from the x = 0 end",
                    index + 1
                )));
            }
            end = start + Self::arc_m(bend, depth_m);
            turned += bend.angle_rad;
        }
        if end > length_m * (1.0 + 1e-12) {
            return Err(Error::Input(format!(
                "the bends end {end:.4} m along the mid-depth line, past the {length_m:.4} m finned length"
            )));
        }
        if turned > TAU * (1.0 + 1e-12) {
            return Err(Error::Input(
                "the bends turn more than 360° in total".into(),
            ));
        }
        Ok(())
    }

    /// Bend radius of the mid-depth line (m).
    pub fn mid_radius_m(bend: &CoilBend, depth_m: f64) -> f64 {
        bend.inner_radius_m.0 + 0.5 * depth_m
    }

    /// Developed arc length of a bend on the mid-depth line (m).
    pub fn arc_m(bend: &CoilBend, depth_m: f64) -> f64 {
        bend.angle_rad * Self::mid_radius_m(bend, depth_m)
    }

    /// Radial distance (m) from the mid-depth line, positive toward the
    /// outside of the bends, of a point `z` m downstream of the air inlet face.
    pub fn offset_m(&self, depth_m: f64, z_m: f64) -> f64 {
        match self.air_inlet {
            AirInletSide::Outside => 0.5 * depth_m - z_m,
            AirInletSide::Inside => z_m - 0.5 * depth_m,
        }
    }

    /// Bend angle (rad) turned between developed positions `from` and `to`
    /// (m) on the mid-depth line.
    pub fn turned_rad(&self, depth_m: f64, from_m: f64, to_m: f64) -> f64 {
        self.bends
            .iter()
            .map(|bend| {
                let start = bend.start_m.0;
                let overlap =
                    (to_m.min(start + Self::arc_m(bend, depth_m)) - from_m.max(start)).max(0.0);
                overlap / Self::mid_radius_m(bend, depth_m)
            })
            .sum()
    }

    /// The position (m) on the mid-depth line where a row at radial offset
    /// `offset` has run `own` metres of its own length from the `x = 0` end.
    pub fn mid_depth_position_m(&self, depth_m: f64, offset_m: f64, own_m: f64) -> f64 {
        let (mut at, mut run) = (0.0, 0.0);
        for bend in &self.bends {
            let straight = bend.start_m.0 - at;
            if own_m <= run + straight {
                break;
            }
            run += straight;
            at = bend.start_m.0;
            let mid = Self::mid_radius_m(bend, depth_m);
            let arc = bend.angle_rad * (mid + offset_m);
            if own_m <= run + arc {
                return at + (own_m - run) * mid / (mid + offset_m);
            }
            run += arc;
            at += Self::arc_m(bend, depth_m);
        }
        at + (own_m - run)
    }

    /// Mean relative air mass flux over developed positions `from`..`to`.
    pub fn air_weight(&self, depth_m: f64, from_m: f64, to_m: f64) -> f64 {
        let span = to_m - from_m;
        1.0 - self
            .bends
            .iter()
            .map(|bend| {
                let start = bend.start_m.0;
                let overlap =
                    (to_m.min(start + Self::arc_m(bend, depth_m)) - from_m.max(start)).max(0.0);
                overlap * (1.0 - bend.air_flow_factor)
            })
            .sum::<f64>()
            / span
    }

    /// Whether every bend passes the same air mass flux as the straight faces.
    pub fn uniform_air(&self) -> bool {
        self.bends.iter().all(|bend| bend.air_flow_factor == 1.0)
    }

    /// Total bend angle (rad).
    pub fn total_angle_rad(&self) -> f64 {
        self.bends.iter().map(|bend| bend.angle_rad).sum()
    }

    /// Plan position `[x, z]` (m) and heading (rad) of the mid-depth line at
    /// developed position `x`. The `x = 0` end is the origin, heading along
    /// `+x`, and the bends turn toward `+z`. The unit vector toward the
    /// outside of the bends is `[sin, -cos]` of the heading.
    pub fn plan_position(&self, depth_m: f64, x_m: f64) -> ([f64; 2], f64) {
        let ([mut x, mut z], mut heading, mut at) = ([0.0; 2], 0.0_f64, 0.0);
        for bend in self.bends.iter().filter(|bend| bend.start_m.0 < x_m) {
            let straight = bend.start_m.0 - at;
            x += straight * heading.cos();
            z += straight * heading.sin();
            let radius = Self::mid_radius_m(bend, depth_m);
            let end = (bend.start_m.0 + Self::arc_m(bend, depth_m)).min(x_m);
            let turned = heading + (end - bend.start_m.0) / radius;
            x += radius * (turned.sin() - heading.sin());
            z += radius * (heading.cos() - turned.cos());
            heading = turned;
            at = end;
        }
        let rest = x_m - at;
        (
            [x + rest * heading.cos(), z + rest * heading.sin()],
            heading,
        )
    }

    /// A straight core, which lets drawings treat flat and bent coils alike.
    pub const fn flat() -> Self {
        Self {
            air_inlet: AirInletSide::Outside,
            bends: Vec::new(),
        }
    }

    /// Developed `[from, to]` (m) of the straight faces: one before each bend
    /// and one after the last. A face between touching bends is empty.
    pub fn straight_faces(&self, length_m: f64, depth_m: f64) -> Vec<[f64; 2]> {
        let mut from = 0.0;
        let mut faces = Vec::with_capacity(self.bends.len() + 1);
        for bend in &self.bends {
            faces.push([from, bend.start_m.0]);
            from = (bend.start_m.0 + Self::arc_m(bend, depth_m)).min(length_m);
        }
        faces.push([from, length_m]);
        faces
    }

    /// Smallest and largest plan `[x, z]` (m) of the core, in the axes of
    /// [`Self::plan_position`].
    pub fn plan_bounds(&self, length_m: f64, depth_m: f64) -> [[f64; 2]; 2] {
        let mut at: Vec<f64> = self
            .straight_faces(length_m, depth_m)
            .into_iter()
            .flatten()
            .collect();
        // An arc is also extreme where it runs along a plan axis.
        let mut heading = 0.0;
        for bend in &self.bends {
            let end = heading + bend.angle_rad;
            let mut axis = (heading / FRAC_PI_2).ceil() * FRAC_PI_2;
            while axis < end {
                let turned = axis - heading;
                at.push(bend.start_m.0 + turned * Self::mid_radius_m(bend, depth_m));
                axis += FRAC_PI_2;
            }
            heading = end;
        }
        let mut bounds = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
        for x in at {
            let ([x, z], heading) = self.plan_position(depth_m, x);
            for offset in [-0.5 * depth_m, 0.5 * depth_m] {
                let point = [x + offset * heading.sin(), z - offset * heading.cos()];
                for i in 0..2 {
                    bounds[0][i] = bounds[0][i].min(point[i]);
                    bounds[1][i] = bounds[1][i].max(point[i]);
                }
            }
        }
        bounds
    }

    /// Developed tube length (m) of a row whose centre lies `z` m downstream
    /// of the air inlet face.
    pub fn row_length_m(&self, length_m: f64, depth_m: f64, z_m: f64) -> f64 {
        length_m + self.offset_m(depth_m, z_m) * self.total_angle_rad()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_row_lengths_differ_by_angle_times_offset() {
        let shape = CoilShape::preset(ShapePreset::G, 3.0, 0.066, 0.05, AirInletSide::Outside);
        shape.validate(3.0, 0.066).unwrap();
        let theta = 1.5 * PI;
        // Three rows at 22 mm pitch: the inlet row is 22 mm outside mid-depth.
        let front = shape.row_length_m(3.0, 0.066, 0.011);
        let middle = shape.row_length_m(3.0, 0.066, 0.033);
        let back = shape.row_length_m(3.0, 0.066, 0.055);
        assert!((front - 3.0 - theta * 0.022).abs() < 1e-14);
        assert!((middle - 3.0).abs() < 1e-14);
        assert!((front + back - 6.0).abs() < 1e-14);
        let total = shape.turned_rad(0.066, 0.0, 3.0);
        assert!((total - theta).abs() < 1e-13);
    }

    #[test]
    fn analytical_own_lengths_and_mid_depth_positions_agree() {
        let shape = CoilShape::preset(ShapePreset::G, 3.0, 0.066, 0.05, AirInletSide::Outside);
        for offset in [-0.022, 0.0, 0.022] {
            for step in 0..=60 {
                let x = 0.05 * f64::from(step);
                let own = x + offset * shape.turned_rad(0.066, 0.0, x);
                let back = shape.mid_depth_position_m(0.066, offset, own);
                assert!((back - x).abs() < 1e-13, "{offset} {x} {back}");
            }
        }
        // A quarter turn at a mid-depth radius of 83 mm: the outer row has run
        // 105 mm times the angle where the mid-depth line has run 83 mm times it.
        let start = shape.bends[0].start_m.0;
        let at = shape.mid_depth_position_m(0.066, 0.022, start + 0.105 * 0.7);
        assert!((at - start - 0.083 * 0.7).abs() < 1e-14);
        assert_eq!(
            CoilShape::flat().mid_depth_position_m(0.066, 0.022, 1.7),
            1.7
        );
    }

    #[test]
    fn analytical_air_weight_averages_the_bend_factor() {
        let mut shape = CoilShape::preset(ShapePreset::L, 1.0, 0.02, 0.09, AirInletSide::Inside);
        shape.bends[0].air_flow_factor = 0.5;
        let bend = shape.bends[0];
        let arc = CoilShape::arc_m(&bend, 0.02);
        assert!((arc - FRAC_PI_2 * 0.1).abs() < 1e-15);
        let start = bend.start_m.0;
        assert!((start - 0.5 * (1.0 - arc)).abs() < 1e-15);
        assert!((shape.air_weight(0.02, start, start + arc) - 0.5).abs() < 1e-14);
        // Half of this window is the bend.
        let w = shape.air_weight(0.02, start - arc, start + arc);
        assert!((w - 0.75).abs() < 1e-14);
        assert_eq!(shape.air_weight(0.02, 0.0, start), 1.0);
    }

    #[test]
    fn analytical_plan_positions_follow_the_straights_and_arcs() {
        let (length, depth, inner) = (3.0, 0.066, 0.05);
        let radius = inner + 0.5 * depth;
        let near = |found: ([f64; 2], f64), x: f64, z: f64, heading: f64| {
            assert!(
                (found.0[0] - x).abs() < 1e-12
                    && (found.0[1] - z).abs() < 1e-12
                    && (found.1 - heading).abs() < 1e-12,
                "{found:?}, expected ({x}, {z}) at {heading}"
            );
        };
        for preset in ShapePreset::ALL {
            let shape = CoilShape::preset(preset, length, depth, inner, AirInletSide::Outside);
            let n = preset.bends() as f64;
            // Each 90° corner moves the line by the radius both ways.
            let a = (length - n * FRAC_PI_2 * radius) / (n + 1.0);
            let (x, z) = match preset {
                ShapePreset::L => (a + radius, radius + a),
                ShapePreset::U => (0.0, 2.0 * radius + a),
                ShapePreset::G => (-radius, radius),
            };
            near(shape.plan_position(depth, length), x, z, n * FRAC_PI_2);
            near(shape.plan_position(depth, 0.5 * a), 0.5 * a, 0.0, 0.0);
            let half = 0.5_f64.sqrt() * radius;
            let middle = a + 0.5 * FRAC_PI_2 * radius;
            near(
                shape.plan_position(depth, middle),
                a + half,
                radius - half,
                0.5 * FRAC_PI_2,
            );
        }
    }

    #[test]
    fn analytical_plan_bounds_enclose_the_outer_face() {
        let (length, depth, inner) = (3.0, 0.066, 0.05);
        let outer = inner + depth;
        let radius = inner + 0.5 * depth;
        let near = |found: [[f64; 2]; 2], expected: [[f64; 2]; 2]| {
            for (a, b) in found.iter().flatten().zip(expected.iter().flatten()) {
                assert!((a - b).abs() < 1e-12, "{found:?}, expected {expected:?}");
            }
        };
        let half = 0.5 * depth;
        near(
            CoilShape::flat().plan_bounds(length, depth),
            [[0.0, -half], [length, half]],
        );
        let shape = CoilShape::preset(ShapePreset::U, length, depth, inner, AirInletSide::Outside);
        let faces = shape.straight_faces(length, depth);
        let a = (length - PI * radius) / 3.0;
        assert_eq!(faces.len(), 3);
        assert!(faces.iter().all(|[from, to]| (to - from - a).abs() < 1e-12));
        near(
            shape.plan_bounds(length, depth),
            [[0.0, -half], [a + outer, a + 2.0 * radius + half]],
        );
        // One 180° bend reaches furthest in x at its middle, inside the arc.
        let hairpin = CoilShape {
            air_inlet: AirInletSide::Outside,
            bends: vec![CoilBend {
                start_m: LengthM(1.0),
                angle_rad: PI,
                inner_radius_m: LengthM(inner),
                air_flow_factor: 1.0,
            }],
        };
        let end = 1.0 - (length - 1.0 - PI * radius);
        near(
            hairpin.plan_bounds(length, depth),
            [[end.min(0.0), -half], [1.0 + outer, 2.0 * radius + half]],
        );
    }

    #[test]
    fn analytical_bends_must_fit_in_order() {
        let mut shape = CoilShape::preset(ShapePreset::U, 1.0, 0.04, 0.05, AirInletSide::Outside);
        shape.validate(1.0, 0.04).unwrap();
        shape.bends.swap(0, 1);
        assert!(shape.validate(1.0, 0.04).is_err());
        let shape = CoilShape::preset(ShapePreset::U, 0.2, 0.04, 0.05, AirInletSide::Outside);
        assert!(shape.validate(0.2, 0.04).is_err());
    }
}
