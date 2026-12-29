//! The cabinet around a coil and its fans, for the calculated face airflow.
//!
//! The cabinet is the box of air between the coil and the fans. Its axes start
//! at the inside corner between the back, the left side and the floor: X runs
//! along the back to the right, Y from the back to the front, and Z up. Left and
//! right are as seen from behind the coil, facing the front. The tubes are
//! horizontal.
//!
//! A flat coil stands in the back wall with its `x = 0` end on the left. An L
//! coil covers the back and the right side, a U coil the left side, the back
//! and the right side, and a G coil also part of the front. The inner face of
//! a bent coil lies `coil_margin_m` inside the cabinet walls that it covers, so
//! the fans and the top panel can reach over the coil. The bends and that margin
//! set the inside width of a U coil, and the inside width and depth of a G coil.

use std::f64::consts::FRAC_PI_2;

use serde::{Deserialize, Serialize};

use crate::{
    Error, Result, nonnegative, positive,
    shape::{AirInletSide, CoilShape},
    units::LengthM,
};

pub const MAX_CABINET_FANS: usize = 12;
pub const MAX_CABINET_BOXES: usize = 32;
/// Gap allowed between an entered size and the size set by the coil bends.
const FIT_M: f64 = 0.002;
/// Margin of a new cabinet around a bent coil, and the largest one.
const USUAL_MARGIN_M: f64 = 0.025;
const MAX_MARGIN_M: f64 = 0.5;

fn zero() -> LengthM {
    LengthM(0.0)
}

fn is_zero(length: &LengthM) -> bool {
    length.0 == 0.0
}

/// Where the fans are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanPosition {
    /// In the front panel, facing the coil in the back.
    #[default]
    Front,
    /// In the top panel.
    Top,
}

impl FanPosition {
    pub const ALL: [Self; 2] = [Self::Front, Self::Top];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Front => "In front of the coil",
            Self::Top => "On top",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AirDirection {
    /// The fans draw air through the coil into the cabinet.
    #[default]
    Draw,
    /// The fans blow air into the cabinet and out through the coil.
    Blow,
}

impl AirDirection {
    pub const ALL: [Self; 2] = [Self::Draw, Self::Blow];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Draw => "Draw through coil",
            Self::Blow => "Blow through coil",
        }
    }

    /// The side of the bends that the air enters.
    pub const fn inlet_side(self) -> AirInletSide {
        match self {
            Self::Draw => AirInletSide::Outside,
            Self::Blow => AirInletSide::Inside,
        }
    }
}

/// Cell size of the airflow grid.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AirflowGrid {
    Coarse,
    #[default]
    Normal,
    Fine,
}

impl AirflowGrid {
    pub const ALL: [Self; 3] = [Self::Coarse, Self::Normal, Self::Fine];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Coarse => "Coarse",
            Self::Normal => "Normal",
            Self::Fine => "Fine",
        }
    }

    /// Cells aimed for in an empty cabinet.
    pub const fn cells(self) -> f64 {
        match self {
            Self::Coarse => 12_000.0,
            Self::Normal => 45_000.0,
            Self::Fine => 160_000.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CabinetFan {
    /// Distance of the fan centre from the left side.
    pub from_left_m: LengthM,
    /// Distance of the fan centre from the floor for a fan in front, or from
    /// the back for a fan on top.
    pub across_m: LengthM,
}

/// The fan ring and blades, equal for every fan.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shroud {
    /// Inside diameter of the fan opening.
    pub opening_diameter_m: LengthM,
    pub hub_diameter_m: LengthM,
    /// How far the ring reaches from the panel into the cabinet. Zero for a
    /// ring outside the cabinet or flush with the panel.
    #[serde(default = "zero")]
    pub depth_inside_m: LengthM,
    /// Rounding of the edge where air enters the ring. `None` when the fan
    /// curve was measured with this ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inlet_radius_m: Option<LengthM>,
}

impl Shroud {
    /// One plain opening that suits a panel, for the engineer to edit.
    pub fn for_panel([a, b]: [f64; 2]) -> Self {
        let diameter = (0.8 * a.min(b) * 100.0).round() / 100.0;
        Self {
            opening_diameter_m: LengthM(diameter),
            hub_diameter_m: LengthM((0.25 * diameter * 100.0).round() / 100.0),
            depth_inside_m: LengthM(0.0),
            inlet_radius_m: None,
        }
    }

    /// Entrance loss over the velocity pressure in the fan ring, beyond that
    /// of the well-rounded inlet a fan is tested with. Pipe entrance values
    /// of Crane Technical Paper 410 for a flush rounded inlet.
    pub fn extra_inlet_loss(&self) -> f64 {
        const TABLE: [[f64; 2]; 6] = [
            [0.0, 0.5],
            [0.02, 0.28],
            [0.04, 0.24],
            [0.06, 0.15],
            [0.10, 0.09],
            [0.15, 0.04],
        ];
        let Some(radius) = self.inlet_radius_m else {
            return 0.0;
        };
        let ratio = radius.0 / self.opening_diameter_m.0;
        let last = TABLE[TABLE.len() - 1];
        let loss = TABLE
            .windows(2)
            .find(|pair| ratio <= pair[1][0])
            .map_or(last[1], |pair| {
                let [[ra, ka], [rb, kb]] = [pair[0], pair[1]];
                ka + (kb - ka) * (ratio - ra) / (rb - ra)
            });
        loss - last[1]
    }

    /// Area between the hub and the ring.
    pub fn ring_area_m2(&self) -> f64 {
        0.5 * FRAC_PI_2 * (self.opening_diameter_m.0.powi(2) - self.hub_diameter_m.0.powi(2))
    }

    /// Full area of the opening, the fan outlet area of ISO 5801.
    pub fn opening_area_m2(&self) -> f64 {
        0.5 * FRAC_PI_2 * self.opening_diameter_m.0.powi(2)
    }
}

/// A solid box in the cabinet, such as a compressor or an electrical box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CabinetBox {
    pub name: String,
    pub from_left_m: LengthM,
    pub from_back_m: LengthM,
    pub from_floor_m: LengthM,
    pub width_m: LengthM,
    pub depth_m: LengthM,
    pub height_m: LengthM,
}

impl CabinetBox {
    pub fn corners(&self) -> [[f64; 3]; 2] {
        let low = [self.from_left_m.0, self.from_back_m.0, self.from_floor_m.0];
        let size = [self.width_m.0, self.depth_m.0, self.height_m.0];
        [low, std::array::from_fn(|d| low[d] + size[d])]
    }
}

/// A known coil pressure drop, which replaces the calculated one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownCoilDrop {
    pub pressure_drop_pa: f64,
    /// Inlet volume flow over the coil face area at that drop.
    pub face_velocity_m_s: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cabinet {
    /// Inside dimensions.
    pub width_m: LengthM,
    pub depth_m: LengthM,
    pub height_m: LengthM,
    /// Distance of a flat coil from the left side. Bends place a bent coil.
    #[serde(default = "zero")]
    pub coil_from_left_m: LengthM,
    pub coil_from_floor_m: LengthM,
    /// Distance from the inner face of a bent coil out to the cabinet wall, on
    /// each side with coil. A flat coil stands in the back wall.
    #[serde(default = "zero", skip_serializing_if = "is_zero")]
    pub coil_margin_m: LengthM,
    #[serde(default)]
    pub fan_position: FanPosition,
    #[serde(default)]
    pub air_direction: AirDirection,
    pub shroud: Shroud,
    pub fans: Vec<CabinetFan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<CabinetBox>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_coil_drop: Option<KnownCoilDrop>,
    #[serde(default)]
    pub grid: AirflowGrid,
}

/// A vertical side of the cabinet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Back,
    Right,
    Front,
}

impl Side {
    const ORDER: [Self; 4] = [Self::Left, Self::Back, Self::Right, Self::Front];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "left side",
            Self::Back => "back",
            Self::Right => "right side",
            Self::Front => "front",
        }
    }
}

/// The part of the coil on one side of the cabinet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoilRun {
    /// The coil segment of the run: 0, or 1 for the second segment.
    pub segment: usize,
    /// Height of the run's lower edge above the first segment's (m).
    pub raise_m: f64,
    pub side: Side,
    /// Position of both ends along the side: X on the back and front, Y on the
    /// left and right. The first belongs to the lower developed position, so
    /// the pair may fall.
    pub along_m: [f64; 2],
    /// Developed positions of both ends, from the coil's `x = 0` end.
    pub developed_m: [f64; 2],
}

/// How a second coil segment, equal to the first, stands in the cabinet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CoilPair {
    /// A flat segment in the back wall beyond the first, `gap_m` from its end.
    Beside { gap_m: f64 },
    /// A flat segment in the back wall above the first, `gap_m` above its top.
    Stacked { gap_m: f64 },
    /// Two L or U coils whose open sides face each other, with `gap_m`
    /// between the ends of their legs. Two L coils (`L ⅃` in plan) cover the
    /// left side, the back and the right side, the first segment on the left.
    /// Two U coils (`⊂ ⊃`) also cover the front: the first runs from the
    /// front over the left side to the back, the second from the back over
    /// the right side to the front.
    Facing { gap_m: f64 },
    /// Two flat slabs whose lower edges stand on the floor at the apex of a
    /// V, under fans on top. The cabinet is the space between the slabs'
    /// inner faces: as wide as the coil is long, as deep as the inner faces
    /// are apart at their upper edges, and at least as high as those edges.
    /// The first segment leans toward the back, the second toward the front.
    /// `apex_gap_m` lies between the lower edges of the inner faces, over a
    /// closed drain pan.
    V {
        included_angle_rad: f64,
        apex_gap_m: f64,
    },
}

/// The inner face of one slab of a V: Y and Z of its lower and upper edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VSlab {
    pub lower: [f64; 2],
    pub upper: [f64; 2],
}

/// The coil dimensions that place it in the cabinet.
#[derive(Debug, Clone, Copy)]
pub struct CoilSize<'a> {
    pub length_m: f64,
    /// Height of one segment.
    pub height_m: f64,
    pub depth_m: f64,
    pub shape: Option<&'a CoilShape>,
    /// A second, equal segment.
    pub pair: Option<CoilPair>,
}

impl CoilSize<'_> {
    /// Height of the coil, both segments of a stack included.
    pub fn total_height_m(&self) -> f64 {
        match (self.shape, self.pair) {
            (None, Some(CoilPair::Stacked { gap_m })) => 2.0 * self.height_m + gap_m,
            _ => match self.v() {
                Some((half, _)) => self.height_m * half.cos(),
                None => self.height_m,
            },
        }
    }

    /// Half the included angle and the apex gap of two flat slabs in a V.
    pub fn v(&self) -> Option<(f64, f64)> {
        match (self.shape, self.pair) {
            (
                None,
                Some(CoilPair::V {
                    included_angle_rad,
                    apex_gap_m,
                }),
            ) => Some((0.5 * included_angle_rad, apex_gap_m)),
            _ => None,
        }
    }

    /// Distance between the upper edges of the inner faces of a V.
    fn v_width(&self) -> Option<f64> {
        self.v()
            .map(|(half, gap)| gap + 2.0 * self.height_m * half.sin())
    }

    /// The inner faces of the two slabs of a V, the back one first.
    pub fn v_slabs(&self) -> Option<[VSlab; 2]> {
        let (half, gap) = self.v()?;
        let (out, up) = (self.height_m * half.sin(), self.height_m * half.cos());
        Some([
            VSlab {
                lower: [out, 0.0],
                upper: [0.0, up],
            },
            VSlab {
                lower: [out + gap, 0.0],
                upper: [2.0 * out + gap, up],
            },
        ])
    }

    /// The gap between two bent segments that face each other.
    fn facing_gap(&self) -> Option<f64> {
        match (self.shape, self.pair) {
            (Some(_), Some(CoilPair::Facing { gap_m })) => Some(gap_m),
            _ => None,
        }
    }
}

impl Cabinet {
    /// A cabinet that fits around a coil, with one fan for the engineer to edit.
    pub fn around(coil: CoilSize<'_>, position: FanPosition) -> Self {
        // A V stands under fans on top.
        let position = if coil.v().is_some() {
            FanPosition::Top
        } else {
            position
        };
        let mut cabinet = Self {
            width_m: LengthM(coil.length_m),
            depth_m: LengthM(match position {
                FanPosition::Front => 0.35,
                FanPosition::Top => 0.6,
            }),
            height_m: LengthM(coil.total_height_m()),
            coil_from_left_m: LengthM(0.0),
            coil_from_floor_m: LengthM(0.0),
            coil_margin_m: LengthM(USUAL_MARGIN_M),
            fan_position: position,
            air_direction: coil
                .shape
                .map_or(AirDirection::Draw, |shape| match shape.air_inlet {
                    AirInletSide::Outside => AirDirection::Draw,
                    AirInletSide::Inside => AirDirection::Blow,
                }),
            shroud: Shroud::for_panel([0.0; 2]),
            fans: Vec::new(),
            boxes: Vec::new(),
            known_coil_drop: None,
            grid: AirflowGrid::Normal,
        };
        if let Ok(reach) = coil_reach(coil) {
            let [left, back, right, front] = cabinet.margins(coil);
            cabinet.width_m.0 = reach[0] + left + right;
            cabinet.depth_m.0 = cabinet.depth_m.0.max(reach[1]) + back + front;
        }
        cabinet.fit(coil);
        let [a, b] = cabinet.panel();
        cabinet.shroud = Shroud::for_panel([a, b]);
        cabinet.fans.push(CabinetFan {
            from_left_m: LengthM(0.5 * a),
            across_m: LengthM(0.5 * b),
        });
        cabinet
    }

    /// Distance of the coil's inner face from the left side, the back, the right
    /// side and the front. Zero on a side without coil, and for a flat coil.
    pub fn margins(&self, coil: CoilSize<'_>) -> [f64; 4] {
        let mut covered = [false; 4];
        if let Some(shape) = coil.shape
            && let Ok(firsts) = bent_first_sides(coil)
        {
            for first in firsts {
                for n in 0..=shape.bends.len() {
                    covered[(first + n) % 4] = true;
                }
            }
        }
        covered.map(|side| if side { self.coil_margin_m.0 } else { 0.0 })
    }

    /// Moves the walls to another margin. The coil, the fans and the boxes keep
    /// their places relative to each other.
    pub fn set_margin(&mut self, margin: LengthM, coil: CoilSize<'_>) {
        let before = self.margins(coil);
        self.coil_margin_m = margin;
        let after = self.margins(coil);
        let [left, back, right, front] = std::array::from_fn(|side| after[side] - before[side]);
        self.width_m.0 += left + right;
        self.depth_m.0 += back + front;
        for fan in &mut self.fans {
            fan.from_left_m.0 += left;
            if self.fan_position == FanPosition::Top {
                fan.across_m.0 += back;
            }
        }
        for solid in &mut self.boxes {
            solid.from_left_m.0 += left;
            solid.from_back_m.0 += back;
        }
    }

    /// Inside width and depth that bends at both ends of a side fix, with the
    /// margin around the coil.
    pub fn fixed_size(&self, coil: CoilSize<'_>) -> Result<[Option<f64>; 2]> {
        if let Some(width) = coil.v_width() {
            return Ok([Some(coil.length_m), Some(width)]);
        }
        let (first, lengths) = run_lengths(coil)?;
        let margins = 2.0 * self.coil_margin_m.0;
        if let Some(gap) = coil.facing_gap() {
            // The legs of both segments and the gap fill the back wall; the
            // middle sides of two U coils fill the left and right sides.
            let last = lengths.len() - 1;
            return Ok([
                Some(lengths[0] + lengths[last] + gap + margins),
                (last == 2).then(|| lengths[1] + margins),
            ]);
        }
        let between = |side: usize| {
            side.checked_sub(first)
                .filter(|n| *n > 0 && n + 1 < lengths.len())
                .map(|n| lengths[n] + margins)
        };
        Ok([between(1), between(2)])
    }

    /// Takes the inside width and depth that the coil bends fix, unless the
    /// entered ones already fit.
    pub fn fit(&mut self, coil: CoilSize<'_>) {
        let Ok([width, depth]) = self.fixed_size(coil) else {
            return;
        };
        for (entered, fixed) in [(&mut self.width_m, width), (&mut self.depth_m, depth)] {
            if let Some(fixed) = fixed.filter(|fixed| (entered.0 - fixed).abs() > FIT_M) {
                entered.0 = fixed;
            }
        }
    }

    /// Width and depth or height of the panel that holds the fans.
    pub fn panel(&self) -> [f64; 2] {
        match self.fan_position {
            FanPosition::Front => [self.width_m.0, self.height_m.0],
            FanPosition::Top => [self.width_m.0, self.depth_m.0],
        }
    }

    pub fn size(&self) -> [f64; 3] {
        [self.width_m.0, self.depth_m.0, self.height_m.0]
    }

    /// The parts of the coil on each side of the cabinet, from its `x = 0` end.
    pub fn coil_runs(&self, coil: CoilSize<'_>) -> Result<Vec<CoilRun>> {
        let Some(shape) = coil.shape else {
            let from = self.coil_from_left_m.0;
            let run = |segment: usize, start: f64, raise_m: f64| CoilRun {
                segment,
                raise_m,
                side: Side::Back,
                along_m: [start, start + coil.length_m],
                developed_m: [0.0, coil.length_m],
            };
            let mut runs = vec![run(0, from, 0.0)];
            match coil.pair {
                Some(CoilPair::Beside { gap_m }) => {
                    runs.push(run(1, from + coil.length_m + gap_m, 0.0));
                }
                Some(CoilPair::Stacked { gap_m }) => {
                    runs.push(run(1, from, coil.height_m + gap_m));
                }
                // The slabs lean toward the back and the front.
                Some(CoilPair::V { .. }) => {
                    runs.push(CoilRun {
                        side: Side::Front,
                        ..run(1, from, 0.0)
                    });
                }
                Some(CoilPair::Facing { .. }) | None => {}
            }
            return Ok(runs);
        };
        let firsts = bent_first_sides(coil)?;
        let faces = shape.straight_faces(coil.length_m, coil.depth_m);
        let radius = |bend: usize| shape.bends[bend].inner_radius_m.0;
        let half_arc = |bend: usize| 0.5 * CoilShape::arc_m(&shape.bends[bend], coil.depth_m);
        // The corners between the inner faces.
        let [left, back, right, front] = self.margins(coil);
        let (right, front) = (self.width_m.0 - right, self.depth_m.0 - front);
        Ok(firsts
            .into_iter()
            .enumerate()
            .flat_map(|(segment, first)| {
                faces
                    .iter()
                    .enumerate()
                    .map(move |(n, face)| (segment, first, n, face))
            })
            .map(|(segment, first, n, face)| {
                let straight = face[1] - face[0];
                let before = (n > 0).then(|| (radius(n - 1), half_arc(n - 1)));
                let after = (n + 1 < faces.len()).then(|| (radius(n), half_arc(n)));
                // The run reaches into both corners, along the tube path.
                let length = straight + before.map_or(0.0, |b| b.0) + after.map_or(0.0, |a| a.0);
                let side = Side::ORDER[(first + n) % 4];
                // Where the path meets the corner behind or ahead of the run.
                let (start, end) = match side {
                    Side::Left => (front, back),
                    Side::Back => (left, right),
                    Side::Right => (back, front),
                    Side::Front => (right, left),
                };
                let direction = f64::signum(end - start);
                let along_m = if before.is_some() {
                    [start, start + direction * length]
                } else {
                    [end - direction * length, end]
                };
                CoilRun {
                    segment,
                    raise_m: 0.0,
                    side,
                    along_m,
                    developed_m: [
                        face[0] - before.map_or(0.0, |b| b.1),
                        face[1] + after.map_or(0.0, |a| a.1),
                    ],
                }
            })
            .collect())
    }

    pub fn validate(&self, coil: CoilSize<'_>) -> Result<()> {
        let error = |text: String| Err(Error::Input(text));
        positive("cabinet inside width", self.width_m.0)?;
        positive("cabinet inside depth", self.depth_m.0)?;
        positive("cabinet inside height", self.height_m.0)?;
        nonnegative("coil distance from the left side", self.coil_from_left_m.0)?;
        nonnegative("coil distance from the floor", self.coil_from_floor_m.0)?;
        nonnegative("space around the coil", self.coil_margin_m.0)?;
        if self.coil_margin_m.0 > MAX_MARGIN_M {
            return error(format!(
                "the space around the coil may be at most {MAX_MARGIN_M} m"
            ));
        }
        positive("coil length", coil.length_m)?;
        positive("coil height", coil.height_m)?;
        if coil.v().is_some() {
            if self.fan_position != FanPosition::Top {
                return error("a V coil in a cabinet needs the fans on top".into());
            }
            if self.coil_from_floor_m.0 > FIT_M {
                return error(
                    "the lower edges of a V stand on the cabinet floor. Set the coil's distance from the floor to zero".into(),
                );
            }
        }
        if self.coil_from_floor_m.0 + coil.total_height_m() > self.height_m.0 + FIT_M {
            return error(format!(
                "the cabinet is {:.3} m high inside, but the coil reaches {:.3} m above its floor",
                self.height_m.0,
                self.coil_from_floor_m.0 + coil.total_height_m()
            ));
        }
        let [width, depth] = self.fixed_size(coil)?;
        for (name, entered, fixed) in [
            ("width", self.width_m.0, width),
            ("depth", self.depth_m.0, depth),
        ] {
            if let Some(fixed) = fixed
                && (entered - fixed).abs() > FIT_M
            {
                return error(format!(
                    "the inside {name} of the cabinet must be {fixed:.3} m, the distance between the coil's inner faces and the space around the coil"
                ));
            }
        }
        let [mut reach_x, mut reach_y] = coil_reach(coil)?;
        let [left, back, right, front] = self.margins(coil);
        reach_x += left + right;
        reach_y += back + front;
        let from_left = if coil.shape.is_none() {
            self.coil_from_left_m.0
        } else {
            0.0
        };
        if from_left + reach_x > self.width_m.0 + FIT_M || reach_y > self.depth_m.0 + FIT_M {
            return error(format!(
                "the coil needs an inside width of at least {:.3} m and an inside depth of at least {reach_y:.3} m",
                from_left + reach_x
            ));
        }
        if let Some(shape) = coil.shape {
            if shape.air_inlet != self.air_direction.inlet_side() {
                return error(match self.air_direction {
                    AirDirection::Draw => {
                        "fans that draw through a bent coil need the air inlet on the outside of the bends".into()
                    }
                    AirDirection::Blow => {
                        "fans that blow through a bent coil need the air inlet on the inside of the bends".into()
                    }
                });
            }
            if !shape.uniform_air() {
                return error(
                    "set every bend air flow factor to 1: the cabinet airflow is calculated".into(),
                );
            }
        }
        self.validate_fans(coil)?;
        if self.boxes.len() > MAX_CABINET_BOXES {
            return error(format!(
                "a cabinet can hold at most {MAX_CABINET_BOXES} boxes"
            ));
        }
        let size = self.size();
        for (index, solid) in self.boxes.iter().enumerate() {
            let [low, high] = solid.corners();
            let inside = (0..3).all(|d| {
                low[d].is_finite()
                    && high[d].is_finite()
                    && low[d] >= 0.0
                    && high[d] > low[d]
                    && high[d] <= size[d] + FIT_M
            });
            if !inside {
                return error(format!(
                    "box {} ({}) must have a size and lie inside the cabinet",
                    index + 1,
                    solid.name
                ));
            }
            if let Some(side) = self.hidden_behind(low, high, coil)? {
                return error(format!(
                    "box {} ({}) lies inside the coil. Let it reach more than {:.3} m from the {}",
                    index + 1,
                    solid.name,
                    self.coil_margin_m.0,
                    side.label()
                ));
            }
        }
        if let Some(known) = self.known_coil_drop {
            positive("known coil pressure drop", known.pressure_drop_pa)?;
            positive(
                "face velocity of the known coil pressure drop",
                known.face_velocity_m_s,
            )?;
        }
        Ok(())
    }

    /// The side whose coil hides a box completely.
    fn hidden_behind(
        &self,
        low: [f64; 3],
        high: [f64; 3],
        coil: CoilSize<'_>,
    ) -> Result<Option<Side>> {
        const TOUCH_M: f64 = 1e-6;
        let margins = self.margins(coil);
        let floor = self.coil_from_floor_m.0;
        Ok(self
            .coil_runs(coil)?
            .iter()
            .find(|run| {
                let bottom = floor + run.raise_m;
                let beside = low[2] < bottom + coil.height_m && high[2] > bottom;
                let margin = margins[run.side as usize];
                let axis = usize::from(matches!(run.side, Side::Left | Side::Right));
                let [a, b] = run.along_m;
                let beside = beside && low[axis] < a.max(b) && high[axis] > a.min(b);
                let behind = match run.side {
                    Side::Left => high[0] <= margin + TOUCH_M,
                    Side::Back => high[1] <= margin + TOUCH_M,
                    Side::Right => low[0] >= self.width_m.0 - margin - TOUCH_M,
                    Side::Front => low[1] >= self.depth_m.0 - margin - TOUCH_M,
                };
                margin > 0.0 && beside && behind
            })
            .map(|run| run.side))
    }

    /// Whether a fan on top reaches over the coil where the coil stands higher
    /// than the edge of the shroud, so that the coil covers part of the opening.
    pub fn coil_covers_fan(&self, coil: CoilSize<'_>) -> bool {
        let edge = self.height_m.0 - self.shroud.depth_inside_m.0;
        // The upper edges of a V meet the walls, outside every fan opening.
        if coil.v().is_some() {
            return false;
        }
        if self.fan_position != FanPosition::Top
            || self.coil_from_floor_m.0 + coil.total_height_m() <= edge - FIT_M
        {
            return false;
        }
        let margins = self.margins(coil);
        let radius = 0.5 * self.shroud.opening_diameter_m.0;
        let Ok(runs) = self.coil_runs(coil) else {
            return false;
        };
        self.fans.iter().any(|fan| {
            let [x, y] = [fan.from_left_m.0, fan.across_m.0];
            runs.iter().any(|run| {
                if self.coil_from_floor_m.0 + run.raise_m + coil.height_m <= edge - FIT_M {
                    return false;
                }
                let margin = margins[run.side as usize];
                let (gap, along) = match run.side {
                    Side::Left => (x - margin, y),
                    Side::Back => (y - margin, x),
                    Side::Right => (self.width_m.0 - margin - x, y),
                    Side::Front => (self.depth_m.0 - margin - y, x),
                };
                let [a, b] = run.along_m;
                // The part of the coil that is nearest to the fan centre.
                let aside = along - along.clamp(a.min(b), a.max(b));
                gap.hypot(aside) < radius - FIT_M
            })
        })
    }

    fn validate_fans(&self, coil: CoilSize<'_>) -> Result<()> {
        let error = |text: String| Err(Error::Input(text));
        if self.fans.is_empty() || self.fans.len() > MAX_CABINET_FANS {
            return error(format!("a cabinet needs 1–{MAX_CABINET_FANS} fans"));
        }
        let shroud = &self.shroud;
        positive("fan opening diameter", shroud.opening_diameter_m.0)?;
        nonnegative("fan hub diameter", shroud.hub_diameter_m.0)?;
        nonnegative("shroud depth inside the cabinet", shroud.depth_inside_m.0)?;
        if let Some(radius) = shroud.inlet_radius_m {
            nonnegative("shroud inlet radius", radius.0)?;
        }
        if shroud.hub_diameter_m.0 >= 0.9 * shroud.opening_diameter_m.0 {
            return error("the fan hub must be smaller than 90% of the fan opening".into());
        }
        let room = match self.fan_position {
            FanPosition::Front => self.depth_m.0,
            FanPosition::Top => self.height_m.0,
        };
        if shroud.depth_inside_m.0 > 0.7 * room {
            return error(format!(
                "the shroud may reach at most 70% of the {room:.3} m behind its panel into the cabinet"
            ));
        }
        let radius = 0.5 * shroud.opening_diameter_m.0;
        let panel = self.panel();
        for (index, fan) in self.fans.iter().enumerate() {
            let at = [fan.from_left_m.0, fan.across_m.0];
            if !(0..2).all(|d| at[d] - radius >= -FIT_M && at[d] + radius <= panel[d] + FIT_M) {
                let mut text = format!(
                    "fan {} with its {:.3} m opening does not fit in the {:.3} × {:.3} m panel",
                    index + 1,
                    2.0 * radius,
                    panel[0],
                    panel[1]
                );
                let fixed = self.fixed_size(coil)?;
                let short = (0..2)
                    .filter(|d| {
                        fixed[*d].is_some() && (*d == 0 || self.fan_position == FanPosition::Top)
                    })
                    .map(|d| 2.0 * radius - panel[d])
                    .fold(0.0, f64::max);
                if short > 0.0 {
                    let needed = (1000.0 * (self.coil_margin_m.0 + 0.5 * short) - 1e-6).ceil();
                    text += &format!(
                        ". Set the space around the coil to at least {needed:.0} mm, or use a smaller fan"
                    );
                }
                return error(text);
            }
            for (other, second) in self.fans.iter().enumerate().skip(index + 1) {
                let gap = (at[0] - second.from_left_m.0).hypot(at[1] - second.across_m.0);
                if gap < 2.0 * radius - FIT_M {
                    return error(format!("fans {} and {} overlap", index + 1, other + 1));
                }
            }
            if self.fan_position == FanPosition::Front {
                let covered = self.coil_runs(coil)?.iter().any(|run| {
                    run.side == Side::Front
                        && at[0] + radius > run.along_m[0].min(run.along_m[1]) + FIT_M
                });
                if covered {
                    return error(format!(
                        "fan {} overlaps the part of the coil in the front",
                        index + 1
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The first side that the coil covers, as an index of [`Side::ORDER`].
fn first_side(shape: &CoilShape) -> Result<usize> {
    if shape
        .bends
        .iter()
        .any(|bend| (bend.angle_rad - FRAC_PI_2).abs() > 0.01)
        || !(1..=3).contains(&shape.bends.len())
    {
        return Err(Error::Unsupported(
            "the cabinet airflow covers flat coils and coils with one to three 90° bends".into(),
        ));
    }
    Ok(usize::from(shape.bends.len() == 1))
}

/// The first side of each bent segment, as an index of [`Side::ORDER`] that
/// later sides count on from, round the cabinet.
fn bent_first_sides(coil: CoilSize<'_>) -> Result<Vec<usize>> {
    let Some(shape) = coil.shape else {
        return Ok(Vec::new());
    };
    if coil.facing_gap().is_none() {
        return Ok(vec![first_side(shape)?]);
    }
    let right = shape
        .bends
        .iter()
        .all(|bend| (bend.angle_rad - FRAC_PI_2).abs() <= 0.01);
    match shape.bends.len() {
        // L ⅃: left side and back, then back and right side.
        1 if right => Ok(vec![0, 1]),
        // ⊂ ⊃: front, left side and back, then back, right side and front.
        2 if right => Ok(vec![3, 1]),
        _ => Err(Error::Unsupported(
            "the cabinet airflow covers facing segments that are two L or two U coils with 90° bends"
                .into(),
        )),
    }
}

/// Length of each side that one segment covers, its corners included.
fn run_lengths(coil: CoilSize<'_>) -> Result<(usize, Vec<f64>)> {
    let Some(shape) = coil.shape else {
        return Ok((1, vec![coil.length_m]));
    };
    let first = bent_first_sides(coil)?[0];
    let faces = shape.straight_faces(coil.length_m, coil.depth_m);
    let radius = |bend: usize| shape.bends[bend].inner_radius_m.0;
    let lengths = faces
        .iter()
        .enumerate()
        .map(|(n, face)| {
            let before = if n > 0 { radius(n - 1) } else { 0.0 };
            let after = if n + 1 < faces.len() { radius(n) } else { 0.0 };
            face[1] - face[0] + before + after
        })
        .collect();
    Ok((first, lengths))
}

/// Smallest inside width and depth that hold the coil.
fn coil_reach(coil: CoilSize<'_>) -> Result<[f64; 2]> {
    if let Some(width) = coil.v_width() {
        return Ok([coil.length_m, width]);
    }
    let (first, lengths) = run_lengths(coil)?;
    if let Some(gap) = coil.facing_gap() {
        let last = lengths.len() - 1;
        let across = if last == 2 {
            lengths[1]
        } else {
            lengths[0].max(lengths[1])
        };
        return Ok([lengths[0] + lengths[last] + gap, across]);
    }
    let mut reach = [0.0_f64; 2];
    for (n, length) in lengths.iter().enumerate() {
        let axis = usize::from((first + n).is_multiple_of(2));
        reach[axis] = reach[axis].max(*length);
    }
    if let (None, Some(CoilPair::Beside { gap_m })) = (coil.shape, coil.pair) {
        reach[0] = 2.0 * coil.length_m + gap_m;
    }
    Ok(reach)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::ShapePreset;

    fn bent(preset: ShapePreset) -> CoilShape {
        CoilShape::preset(preset, 3.0, 0.05, 0.1, AirInletSide::Outside)
    }

    fn size(shape: Option<&CoilShape>) -> CoilSize<'_> {
        CoilSize {
            length_m: 3.0,
            height_m: 1.0,
            depth_m: 0.05,
            shape,
            pair: None,
        }
    }

    #[test]
    fn analytical_facing_pairs_cover_their_sides_and_meet_across_the_gap() {
        let gap = 0.04;
        for (preset, sides) in [
            (
                ShapePreset::L,
                &[
                    (0, Side::Left),
                    (0, Side::Back),
                    (1, Side::Back),
                    (1, Side::Right),
                ][..],
            ),
            (
                ShapePreset::U,
                &[
                    (0, Side::Front),
                    (0, Side::Left),
                    (0, Side::Back),
                    (1, Side::Back),
                    (1, Side::Right),
                    (1, Side::Front),
                ],
            ),
        ] {
            let shape = bent(preset);
            let coil = CoilSize {
                pair: Some(CoilPair::Facing { gap_m: gap }),
                ..size(Some(&shape))
            };
            let cabinet = Cabinet::around(coil, FanPosition::Top);
            cabinet.validate(coil).unwrap();
            let runs = cabinet.coil_runs(coil).unwrap();
            let found: Vec<_> = runs.iter().map(|r| (r.segment, r.side)).collect();
            assert_eq!(found, sides, "{preset:?}");
            // The legs on the back leave the gap between their ends.
            let back: Vec<_> = runs.iter().filter(|r| r.side == Side::Back).collect();
            let ends = [
                back[0].along_m[0].max(back[0].along_m[1]),
                back[1].along_m[0].min(back[1].along_m[1]),
            ];
            assert!(
                (ends[1] - ends[0] - gap).abs() < 1e-12,
                "{preset:?} {ends:?}"
            );
            for segment in 0..2 {
                let own: Vec<_> = runs.iter().filter(|r| r.segment == segment).collect();
                assert_eq!(own[0].developed_m[0], 0.0);
                assert!((own[own.len() - 1].developed_m[1] - 3.0).abs() < 1e-12);
            }
            let covered = cabinet.margins(coil).iter().filter(|m| **m > 0.0).count();
            assert_eq!(covered, if preset == ShapePreset::L { 3 } else { 4 });
        }
        let shape = bent(ShapePreset::G);
        let coil = CoilSize {
            pair: Some(CoilPair::Facing { gap_m: gap }),
            ..size(Some(&shape))
        };
        assert!(
            Cabinet::around(coil, FanPosition::Top)
                .validate(coil)
                .is_err()
        );
    }

    #[test]
    fn analytical_v_fixes_the_cabinet_between_the_inner_faces() {
        // A 1 m slab at 30° from upright rises 0.866 m and leans out 0.5 m.
        let v = CoilSize {
            pair: Some(CoilPair::V {
                included_angle_rad: 60_f64.to_radians(),
                apex_gap_m: 0.1,
            }),
            ..size(None)
        };
        let mut cabinet = Cabinet::around(v, FanPosition::Front);
        assert_eq!(cabinet.fan_position, FanPosition::Top);
        assert!((cabinet.width_m.0 - 3.0).abs() < 1e-12);
        assert!((cabinet.depth_m.0 - 1.1).abs() < 1e-12);
        assert!((cabinet.height_m.0 - 0.75_f64.sqrt()).abs() < 1e-12);
        cabinet.validate(v).unwrap();
        let [back, front] = v.v_slabs().unwrap();
        assert!((back.lower[0] - 0.5).abs() < 1e-12 && back.upper[0] == 0.0);
        assert!((front.lower[0] - 0.6).abs() < 1e-12 && (front.upper[0] - 1.1).abs() < 1e-12);
        let runs = cabinet.coil_runs(v).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!((runs[0].side, runs[1].side), (Side::Back, Side::Front));
        assert!(!cabinet.coil_covers_fan(v));
        // A space above the V is allowed; fans in front and a raised V are not.
        cabinet.height_m.0 += 0.2;
        cabinet.validate(v).unwrap();
        cabinet.coil_from_floor_m.0 = 0.1;
        assert!(cabinet.validate(v).is_err());
        cabinet.coil_from_floor_m.0 = 0.0;
        cabinet.fan_position = FanPosition::Front;
        assert!(cabinet.validate(v).is_err());
    }

    #[test]
    fn analytical_flat_pairs_stand_beside_or_above_the_first() {
        let beside = CoilSize {
            pair: Some(CoilPair::Beside { gap_m: 0.1 }),
            ..size(None)
        };
        let cabinet = Cabinet::around(beside, FanPosition::Top);
        assert!((cabinet.width_m.0 - 6.1).abs() < 1e-12);
        cabinet.validate(beside).unwrap();
        let runs = cabinet.coil_runs(beside).unwrap();
        assert_eq!(runs[1].along_m, [3.1, 6.1]);
        let stacked = CoilSize {
            pair: Some(CoilPair::Stacked { gap_m: 0.05 }),
            ..size(None)
        };
        let cabinet = Cabinet::around(stacked, FanPosition::Front);
        assert!((cabinet.height_m.0 - 2.05).abs() < 1e-12);
        let runs = cabinet.coil_runs(stacked).unwrap();
        assert_eq!((runs[1].segment, runs[1].raise_m), (1, 1.05));
        assert_eq!(runs[0].along_m, runs[1].along_m);
    }

    #[test]
    fn analytical_runs_cover_the_developed_coil_in_order() {
        for (preset, sides) in [
            (None, &[Side::Back][..]),
            (Some(ShapePreset::L), &[Side::Back, Side::Right]),
            (Some(ShapePreset::U), &[Side::Left, Side::Back, Side::Right]),
            (Some(ShapePreset::G), &Side::ORDER),
        ] {
            let shape = preset.map(bent);
            let coil = size(shape.as_ref());
            let cabinet = Cabinet::around(coil, FanPosition::Top);
            cabinet.validate(coil).unwrap();
            let runs = cabinet.coil_runs(coil).unwrap();
            assert_eq!(runs.iter().map(|r| r.side).collect::<Vec<_>>(), sides);
            assert_eq!(runs[0].developed_m[0], 0.0);
            assert!((runs[runs.len() - 1].developed_m[1] - 3.0).abs() < 1e-12);
            let limits = cabinet.size();
            for pair in runs.windows(2) {
                assert!((pair[0].developed_m[1] - pair[1].developed_m[0]).abs() < 1e-12);
            }
            for run in &runs {
                let side = match run.side {
                    Side::Back | Side::Front => limits[0],
                    _ => limits[1],
                };
                let start = match run.side {
                    Side::Back | Side::Front => cabinet.margins(coil)[0],
                    _ => cabinet.margins(coil)[1],
                };
                let inside = start - 1e-12..side + 1e-12;
                assert!(run.along_m.iter().all(|a| inside.contains(a)));
                // An arc is longer than the two wall lengths only on a deep coil.
                let stretch = (run.developed_m[1] - run.developed_m[0])
                    / (run.along_m[1] - run.along_m[0]).abs();
                assert!((0.9..1.1).contains(&stretch), "{stretch}");
            }
        }
    }

    #[test]
    fn analytical_bends_fix_the_cabinet_between_them() {
        let shape = bent(ShapePreset::U);
        let coil = size(Some(&shape));
        let mut cabinet = Cabinet::around(coil, FanPosition::Top);
        let face = shape.straight_faces(3.0, 0.05)[1];
        // Two bend radii, and the usual margin on both sides.
        assert!((cabinet.width_m.0 - (face[1] - face[0] + 0.2 + 0.05)).abs() < 1e-12);
        cabinet.width_m.0 += 0.1;
        assert!(
            cabinet
                .validate(coil)
                .unwrap_err()
                .to_string()
                .contains("inner faces")
        );
        cabinet.fit(coil);
        cabinet.validate(coil).unwrap();
        cabinet.air_direction = AirDirection::Blow;
        assert!(
            cabinet
                .validate(coil)
                .unwrap_err()
                .to_string()
                .contains("inside of the bends")
        );
    }

    #[test]
    fn analytical_margin_moves_the_walls_and_lets_a_fan_reach_over_the_coil() {
        let shape = bent(ShapePreset::G);
        let coil = size(Some(&shape));
        let mut cabinet = Cabinet::around(coil, FanPosition::Top);
        cabinet.set_margin(LengthM(0.0), coil);
        cabinet.validate(coil).unwrap();
        let (flush, runs) = (cabinet.clone(), cabinet.coil_runs(coil).unwrap());
        // An opening 50 mm wider than the space between the inner faces.
        let [width, depth] = cabinet.panel();
        cabinet.shroud.opening_diameter_m.0 = depth.min(width) + 0.05;
        let reason = cabinet.validate(coil).unwrap_err().to_string();
        assert!(reason.contains("at least 25 mm"), "{reason}");
        cabinet.set_margin(LengthM(0.025), coil);
        cabinet.validate(coil).unwrap();
        assert!((cabinet.width_m.0 - width - 0.05).abs() < 1e-12);
        assert!((cabinet.depth_m.0 - depth - 0.05).abs() < 1e-12);
        for (a, b) in runs.iter().zip(cabinet.coil_runs(coil).unwrap()) {
            assert_eq!(a.developed_m, b.developed_m);
            for (a, b) in a.along_m.iter().zip(b.along_m) {
                assert!((b - a - 0.025).abs() < 1e-12);
            }
        }
        // The coil is as high as the cabinet, until the cabinet is raised.
        assert!(cabinet.coil_covers_fan(coil));
        cabinet.height_m.0 += 0.2;
        assert!(!cabinet.coil_covers_fan(coil));
        cabinet.shroud.depth_inside_m.0 = 0.21;
        assert!(cabinet.coil_covers_fan(coil));
        cabinet.boxes.push(CabinetBox {
            name: "Plate".into(),
            from_left_m: LengthM(0.1),
            from_back_m: LengthM(0.0),
            from_floor_m: LengthM(0.0),
            width_m: LengthM(0.2),
            depth_m: LengthM(0.002),
            height_m: LengthM(0.3),
        });
        let reason = cabinet.validate(coil).unwrap_err().to_string();
        assert!(reason.contains("inside the coil"), "{reason}");
        cabinet.boxes[0].from_back_m.0 = 0.025;
        cabinet.validate(coil).unwrap();
        // Files without the margin keep the coil on the walls.
        let text = serde_json::to_string(&flush).unwrap();
        assert!(!text.contains("coil_margin_m"));
        let read: Cabinet = serde_json::from_str(&text).unwrap();
        assert_eq!(read.coil_margin_m, LengthM(0.0));
        read.validate(coil).unwrap();
    }

    #[test]
    fn illustrative_fan_and_box_positions_are_checked() {
        let coil = size(None);
        let start = Cabinet::around(coil, FanPosition::Front);
        let reason = |edit: &dyn Fn(&mut Cabinet)| {
            let mut cabinet = start.clone();
            edit(&mut cabinet);
            cabinet.validate(coil).unwrap_err().to_string()
        };
        assert!(reason(&|c| c.fans[0].from_left_m.0 = 0.1).contains("does not fit"));
        assert!(reason(&|c| c.fans.push(c.fans[0])).contains("overlap"));
        assert!(reason(&|c| c.shroud.depth_inside_m.0 = 0.5).contains("70%"));
        assert!(reason(&|c| c.height_m.0 = 0.8).contains("coil reaches"));
        assert!(
            reason(&|c| c.boxes.push(CabinetBox {
                name: "Compressor".into(),
                from_left_m: LengthM(2.9),
                from_back_m: LengthM(0.1),
                from_floor_m: LengthM(0.0),
                width_m: LengthM(0.3),
                depth_m: LengthM(0.3),
                height_m: LengthM(0.4),
            }))
            .contains("inside the cabinet")
        );
        let text = serde_json::to_string(&start).unwrap();
        assert_eq!(serde_json::from_str::<Cabinet>(&text).unwrap(), start);
    }

    #[test]
    fn analytical_inlet_loss_is_relative_to_a_rounded_inlet() {
        let mut shroud = Shroud {
            opening_diameter_m: LengthM(0.7),
            hub_diameter_m: LengthM(0.2),
            depth_inside_m: LengthM(0.0),
            inlet_radius_m: None,
        };
        assert_eq!(shroud.extra_inlet_loss(), 0.0);
        for (radius, loss) in [(0.0, 0.46), (0.035, 0.155), (0.105, 0.0), (0.3, 0.0)] {
            shroud.inlet_radius_m = Some(LengthM(radius));
            assert!((shroud.extra_inlet_loss() - loss).abs() < 1e-12, "{radius}");
        }
    }
}
