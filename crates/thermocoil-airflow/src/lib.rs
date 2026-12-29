//! Air flow inside a fan and coil cabinet.
//!
//! The box is the space between the coil and the fans. The coil is a wall that
//! passes air against its pressure loss, and each fan is a disc that moves an
//! even flow set by its curve. The result is the air velocity over the coil
//! face and the flow of every fan.
//!
//! The crate knows nothing about projects, properties or coil ratings. All
//! inputs are in SI units, and pressures are gauge pressures against the still
//! air outside.

#[cfg(test)]
mod checks;
mod field;
mod flow;
mod grid;
mod pressure;

use std::{f64::consts::PI, ops::Range};

pub use field::{Field, Slice, Streamline};
use flow::{CoilFace, Face, FanFace, Fields, Flow, Port};
use grid::{Grid, nearest_face, planes};

/// Iterations averaged before two states are compared.
const WINDOW: usize = 40;
/// Largest change of the coil velocities, over their mean, and of the fan
/// flows between two windows.
const TOLERANCE: f64 = 1e-3;
const MASS_TOLERANCE: f64 = 1e-3;
/// Windows in a row within the tolerance that settle a steady flow, and one
/// that keeps swinging a little about a steady mean, as behind a shroud edge.
const STEADY_WINDOWS: usize = 2;
const SWINGING_WINDOWS: usize = 5;
/// A flow that sheds eddies, as behind a box, settles on the mean of the later
/// half of its windows, once the two parts of that half agree this closely.
const EDDY_TOLERANCE: f64 = 2e-3;
const EDDY_WINDOWS: usize = 8;
/// Divisions of a face per axis for its overlap with a fan disc.
const SAMPLES: usize = 12;

/// Pressure loss over velocity, as power laws between entered points and
/// beyond them.
#[derive(Debug, Clone, PartialEq)]
pub struct Resistance {
    points: Vec<[f64; 2]>,
}

impl Resistance {
    /// `points` are rising `[velocity, loss]` pairs, all positive.
    pub fn new(points: Vec<[f64; 2]>) -> Option<Self> {
        let usable = points.len() >= 2
            && points.iter().flatten().all(|v| v.is_finite() && *v > 0.0)
            && points
                .windows(2)
                .all(|p| p[1][0] > p[0][0] && p[1][1] > p[0][1]);
        usable.then_some(Self { points })
    }

    /// Loss and its slope at a velocity of at least zero.
    pub fn at(&self, velocity: f64) -> (f64, f64) {
        let v = velocity.max(1e-9 * self.points[0][0]);
        let upper = self
            .points
            .partition_point(|p| p[0] < v)
            .clamp(1, self.points.len() - 1);
        let ([va, pa], [vb, pb]) = (self.points[upper - 1], self.points[upper]);
        let exponent = (pb / pa).ln() / (vb / va).ln();
        let loss = pa * (v / va).powf(exponent);
        (loss, exponent * loss / v)
    }

    fn scaled(&self, factor: f64) -> Self {
        Self {
            points: self.points.iter().map(|[v, p]| [*v, p * factor]).collect(),
        }
    }

    /// The loss of a face over its mean velocity when its parts, each with a
    /// share of the area, have losses of their own. All parts take the air
    /// from one pressure and pass it on to one, so the loss and the velocity
    /// pressure of each add up to the same value.
    pub fn side_by_side(parts: &[(f64, &Self)], density: f64) -> Option<Self> {
        let velocity_pressure = |v: f64| 0.5 * density * v * v;
        let velocity = |part: &Self, common: f64| {
            let (mut low, mut high) = (0.0_f64, (2.0 * common / density).sqrt());
            for _ in 0..60 {
                let v = low.midpoint(high);
                if part.at(v).0 + velocity_pressure(v) < common {
                    low = v;
                } else {
                    high = v;
                }
            }
            low.midpoint(high)
        };
        let mut common: Vec<f64> = parts
            .iter()
            .flat_map(|(_, part)| &part.points)
            .map(|[v, loss]| loss + velocity_pressure(*v))
            .collect();
        common.sort_by(f64::total_cmp);
        common.dedup_by(|next, last| *next < *last * (1.0 + 1e-6));
        let points = common.into_iter().map(|common| {
            let mean: f64 = parts
                .iter()
                .map(|(share, part)| share * velocity(part, common))
                .sum();
            [mean, common - velocity_pressure(mean)]
        });
        Self::new(points.collect())
    }
}

/// One wall of the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wall {
    /// 0 is X, 1 is Y and 2 is Z.
    pub axis: usize,
    /// The wall at the far end of the axis instead of at zero.
    pub high: bool,
}

impl Wall {
    /// The axes along the wall, in rising order.
    pub fn along(self) -> [usize; 2] {
        match self.axis {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        }
    }
}

/// A rectangle of coil on or parallel to a wall, in the two axes along the wall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoilPatch {
    pub wall: Wall,
    pub low: [f64; 2],
    pub high: [f64; 2],
    /// Developed coil area over the area on the wall.
    pub stretch: f64,
    /// Distance of the coil's inner face from the wall, equal for every patch.
    /// The coil fills the space behind it, the corners between two patches
    /// included. The box stays open above, below and beside the coil.
    pub depth: f64,
}

/// A flat coil slab inclined about the X axis, one side of a V. It spans the
/// box along X, and the box lies above it. The grid holds it as a staircase of
/// cell faces; each step passes the air that crosses its share of the slab
/// along the slab normal, so the loss acts on the slab velocity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoilSlab {
    /// Y and Z of the lower and the upper edge of the slab's inner face.
    pub lower: [f64; 2],
    pub upper: [f64; 2],
}

impl CoilSlab {
    /// Length of the inner face from the lower to the upper edge.
    pub fn length(&self) -> f64 {
        (self.upper[0] - self.lower[0]).hypot(self.upper[1] - self.lower[1])
    }

    /// Unit vector up the slab, and the unit normal into the box, in Y and Z.
    fn directions(&self) -> ([f64; 2], [f64; 2]) {
        let length = self.length();
        let up = [
            (self.upper[0] - self.lower[0]) / length,
            (self.upper[1] - self.lower[1]) / length,
        ];
        // The normal with an upward part.
        let normal = if up[0] >= 0.0 {
            [-up[1], up[0]]
        } else {
            [up[1], -up[0]]
        };
        (up, normal)
    }

    /// Whether a point in Y and Z lies below the slab's inner face.
    fn below(&self, point: [f64; 2]) -> bool {
        let (_, normal) = self.directions();
        (point[0] - self.lower[0]) * normal[0] + (point[1] - self.lower[1]) * normal[1] < 0.0
    }

    /// Distance of a point in Y and Z along the slab from its lower edge.
    fn along(&self, point: [f64; 2]) -> f64 {
        let (up, _) = self.directions();
        (point[0] - self.lower[0]) * up[0] + (point[1] - self.lower[1]) * up[1]
    }

    /// Distances of both ends of a step along the slab, the lower first.
    fn step(&self, grid: &Grid, port: &Port) -> [f64; 2] {
        let (at, d) = (port.at, port.axis);
        let e = 3 - d;
        let plane = grid.low[d][at[d] + usize::from(port.sign > 0.0)];
        let ends = [grid.low[e][at[e]], grid.low[e][at[e]] + grid.dx[e][at[e]]].map(|across| {
            let mut end = [0.0; 2];
            end[d - 1] = plane;
            end[e - 1] = across;
            self.along(end)
        });
        [ends[0].min(ends[1]), ends[0].max(ends[1])]
    }
}

/// A part of a coil patch or slab with a pressure loss of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct CoilStretch {
    /// The patch, or the slab, numbered after the patches.
    pub patch: usize,
    /// Both ends in the first axis along the patch's wall, or along X on a slab.
    pub from: f64,
    pub to: f64,
    pub resistance: Resistance,
}

/// A coil patch on the grid.
struct Bank {
    wall: Wall,
    /// Grid plane of the inner face, and its exact position.
    plane: usize,
    position: f64,
    /// Cells that the patch covers along the wall.
    cells: [Range<usize>; 2],
    /// Cells between the inner faces along the first axis of the wall.
    between: [usize; 2],
}

impl Bank {
    fn new(grid: &Grid, size: [f64; 3], coil: &CoilPatch) -> Self {
        let axis = coil.wall.axis;
        let along = coil.wall.along();
        let position = if coil.wall.high {
            size[axis] - coil.depth
        } else {
            coil.depth
        };
        let first = along[0];
        Self {
            wall: coil.wall,
            plane: nearest_face(grid, axis, position),
            position,
            cells: std::array::from_fn(|n| {
                nearest_face(grid, along[n], coil.low[n])
                    ..nearest_face(grid, along[n], coil.high[n])
            }),
            between: [
                nearest_face(grid, first, coil.depth),
                nearest_face(grid, first, size[first] - coil.depth) - 1,
            ],
        }
    }

    /// Whether the coil fills a cell between its inner face and the wall.
    fn fills(&self, at: [usize; 3]) -> bool {
        let [a, b] = self.wall.along();
        let behind = if self.wall.high {
            at[self.wall.axis] >= self.plane
        } else {
            at[self.wall.axis] < self.plane
        };
        let [low, high] = self.between;
        behind
            && self.cells[0].contains(&at[a].min(high).max(low))
            && self.cells[1].contains(&at[b])
    }

    /// Whether a solid reaches from the coil's inner face into the box.
    fn touched_by(&self, solid: &[[f64; 3]; 2]) -> bool {
        const TOUCH: f64 = 1e-6;
        let [low, high] = [solid[0][self.wall.axis], solid[1][self.wall.axis]];
        if self.wall.high {
            high >= self.position - TOUCH && low < self.position - TOUCH
        } else {
            low <= self.position + TOUCH && high > self.position + TOUCH
        }
    }
}

/// A fan in a wall, in the two axes along the wall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanPatch {
    pub wall: Wall,
    pub centre: [f64; 2],
    pub radius: f64,
    pub hub_radius: f64,
    /// How far the shroud reaches from the wall into the box.
    pub depth: f64,
    /// Expected flow at the density in the box, for the start and, without a
    /// fan law, for the result.
    pub flow: f64,
    /// Tangential velocity times radius of the air a blowing fan delivers
    /// (m²/s), positive for a turn from the first to the second wall axis.
    pub swirl: f64,
}

/// The pressure that a fan holds (Pa) at its own flow and the total flow of
/// all fans, which a resistance they share carries. A drawing fan holds the
/// total pressure in front of it that far below the outside air. A blowing fan
/// holds the static pressure behind it that far above.
pub type FanLaw<'a> = &'a (dyn Fn(f64, f64) -> f64 + Sync);

pub struct Case<'a> {
    /// Inside width, depth and height.
    pub size: [f64; 3],
    pub cell_size: f64,
    /// Solid boxes by their low and high corners. One thinner than a third of
    /// a cell becomes a plate without thickness, which also covers a coil or
    /// fan that it lies on.
    pub solids: Vec<[[f64; 3]; 2]>,
    pub coils: Vec<CoilPatch>,
    /// Inclined slabs, numbered after the patches in the results.
    pub slabs: Vec<CoilSlab>,
    pub fans: Vec<FanPatch>,
    /// The fans draw air through the coil into the box. Otherwise they blow.
    pub draws: bool,
    pub density: f64,
    pub dynamic_viscosity: f64,
    /// Coil loss (Pa) over its face velocity, at the density in the box.
    pub resistance: Resistance,
    /// Where the coil has another loss.
    pub stretches: Vec<CoilStretch>,
    pub fan_law: Option<FanLaw<'a>>,
    pub max_iterations: usize,
}

/// The air velocity through one piece of the coil.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoilVelocity {
    pub patch: usize,
    /// Corners in the two axes along the patch's wall, or, on a slab, along X
    /// and up the slab from its lower edge.
    pub low: [f64; 2],
    pub high: [f64; 2],
    /// On the developed coil face, positive in the direction the fans drive.
    pub velocity: f64,
    /// Its pressure loss in [`Airflow::losses`].
    pub loss: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanFlow {
    pub flow: f64,
    /// Pressure the cabinet asks of the fan at this flow (Pa), on the basis of
    /// the fan law.
    pub pressure: f64,
}

/// A state to continue from in a case with the same box.
#[derive(Clone)]
pub struct State {
    planes: [Vec<f64>; 3],
    fields: Fields,
    coils: Vec<f64>,
    fans: Vec<f64>,
}

pub struct Airflow {
    pub coil: Vec<CoilVelocity>,
    /// Pressure losses (Pa) over face velocity: that of the case, those of its
    /// stretches, and those of faces that the end of a stretch divides.
    pub losses: Vec<Resistance>,
    /// Low and high corner of each coil patch on the grid, which may differ
    /// from the entered ones by part of a cell, then of each slab.
    pub patches: Vec<[[f64; 2]; 2]>,
    pub fans: Vec<FanFlow>,
    pub cells: usize,
    pub iterations: usize,
    pub converged: bool,
    /// Last change of the coil velocities between windows, over their mean.
    pub change: f64,
    pub mass_error: f64,
    pub momentum_error: f64,
    pub state: State,
    /// Velocity and gauge pressure of the last iteration in every cell.
    pub field: Field,
    grid: Grid,
    centre: [Vec<f64>; 3],
    fluid: Vec<bool>,
}

impl Airflow {
    /// Air velocity (m/s) at a point in the box. `None` inside a solid.
    pub fn velocity(&self, point: [f64; 3]) -> Option<[f64; 3]> {
        let at = std::array::from_fn(|d| {
            self.grid.low[d][1..=self.grid.n[d]]
                .partition_point(|low| *low <= point[d])
                .max(1)
        });
        let c = self.grid.index(at);
        self.fluid[c].then(|| std::array::from_fn(|d| self.centre[d][c]))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// No air can pass from the coil to the fans, or an input is unusable.
    Blocked,
    Diverged,
}

/// Share of the rectangle `low..high` that lies in the ring of a fan.
fn ring_share(fan: &FanPatch, low: [f64; 2], high: [f64; 2]) -> f64 {
    let mut inside = 0;
    for i in 0..SAMPLES {
        for j in 0..SAMPLES {
            let at = |d: usize, n: usize| {
                low[d] + (high[d] - low[d]) * (n as f64 + 0.5) / SAMPLES as f64 - fan.centre[d]
            };
            let r = at(0, i).hypot(at(1, j));
            if r <= fan.radius && r >= fan.hub_radius {
                inside += 1;
            }
        }
    }
    f64::from(inside) / (SAMPLES * SAMPLES) as f64
}

/// Gives every coil face its loss, and returns the losses that they refer to.
fn set_losses(
    case: &Case<'_>,
    grid: &Grid,
    patches: &[usize],
    coils: &mut [CoilFace],
) -> Option<Vec<Resistance>> {
    /// Least part of a face, relative, that counts.
    const PART: f64 = 1e-6;
    let mut losses = vec![case.resistance.clone()];
    losses.extend(case.stretches.iter().map(|s| s.resistance.clone()));
    // The parts of the faces in one grid column, and their common loss.
    let mut divided: Vec<(Vec<(f64, usize)>, usize)> = Vec::new();
    for (face, &patch) in coils.iter_mut().zip(patches) {
        if case.stretches.iter().all(|s| s.patch != patch) {
            continue;
        }
        let (axis, entered) = match case.coils.get(patch) {
            Some(coil) => (coil.wall.along()[0], [coil.low[0], coil.high[0]]),
            None => (0, [0.0, case.size[0]]),
        };
        // The ends of a stretch move onto the grid with those of the patch.
        let [first, last] = entered.map(|x| grid.low[axis][nearest_face(grid, axis, x)]);
        let on_grid =
            |x: f64| first + (x - entered[0]) * (last - first) / (entered[1] - entered[0]);
        let n = face.port.at[axis];
        let (low, width) = (grid.low[axis][n], grid.dx[axis][n]);
        let mut parts = Vec::new();
        for (index, stretch) in case.stretches.iter().enumerate() {
            let (from, to) = (on_grid(stretch.from), on_grid(stretch.to));
            let share = (to.min(low + width) - from.max(low)) / width;
            if stretch.patch == patch && share > PART {
                parts.push((share, index + 1));
            }
        }
        let rest = 1.0 - parts.iter().map(|(share, _)| share).sum::<f64>();
        if rest > PART {
            parts.push((rest, 0));
        }
        face.loss = if let [(_, only)] = parts[..] {
            only
        } else if let Some((_, known)) = divided.iter().find(|(known, _)| *known == parts) {
            *known
        } else {
            let beside: Vec<_> = parts.iter().map(|(s, loss)| (*s, &losses[*loss])).collect();
            let common = Resistance::side_by_side(&beside, case.density)?;
            losses.push(common);
            divided.push((parts, losses.len() - 1));
            losses.len() - 1
        };
    }
    Some(losses)
}

/// The box of a case on its grid.
struct Built {
    flow: Flow,
    /// The patch of every coil face.
    patches: Vec<usize>,
    losses: Vec<Resistance>,
    planes: [Vec<f64>; 3],
}

fn build(case: &Case<'_>) -> Option<Built> {
    let mut keys: [Vec<f64>; 3] = Default::default();
    for solid in &case.solids {
        for (d, keys) in keys.iter_mut().enumerate() {
            keys.extend([solid[0][d], solid[1][d]]);
        }
    }
    for coil in &case.coils {
        for (n, d) in coil.wall.along().into_iter().enumerate() {
            keys[d].extend([coil.low[n], coil.high[n]]);
        }
        let axis = coil.wall.axis;
        keys[axis].push(if coil.wall.high {
            case.size[axis] - coil.depth
        } else {
            coil.depth
        });
    }
    let inner = |fan: &FanPatch| {
        let axis = fan.wall.axis;
        if fan.wall.high {
            case.size[axis] - fan.depth
        } else {
            fan.depth
        }
    };
    for fan in &case.fans {
        keys[fan.wall.axis].push(inner(fan));
    }
    let planes: [Vec<f64>; 3] =
        std::array::from_fn(|d| planes(case.size[d], case.cell_size, &keys[d]));
    let grid = Grid::new(planes.clone());
    let mut fluid = vec![false; grid.len];
    let each = |visit: &mut dyn FnMut([usize; 3])| {
        for k in 1..=grid.n[2] {
            for j in 1..=grid.n[1] {
                for i in 1..=grid.n[0] {
                    visit([i, j, k]);
                }
            }
        }
    };
    each(&mut |at| fluid[grid.index(at)] = true);
    let mut plates: Vec<(usize, usize, [[usize; 2]; 3])> = Vec::new();
    for solid in &case.solids {
        let span: [[usize; 2]; 3] = std::array::from_fn(|d| {
            [
                nearest_face(&grid, d, solid[0][d]),
                nearest_face(&grid, d, solid[1][d]),
            ]
        });
        let thin: Vec<usize> = (0..3).filter(|d| span[*d][0] == span[*d][1]).collect();
        match thin[..] {
            [] => each(&mut |at| {
                if (0..3).all(|d| (span[d][0]..span[d][1]).contains(&at[d])) {
                    fluid[grid.index(at)] = false;
                }
            }),
            [axis] => plates.push((axis, span[axis][0], span)),
            _ => {}
        }
    }
    let banks: Vec<Bank> = case
        .coils
        .iter()
        .map(|coil| Bank::new(&grid, case.size, coil))
        .collect();
    each(&mut |at| {
        if banks.iter().any(|bank| bank.fills(at)) {
            fluid[grid.index(at)] = false;
        }
    });
    // One more than the slab whose outside holds a cell, or zero.
    let mut under = vec![0_usize; grid.len];
    each(&mut |at| {
        let c = grid.index(at);
        let centre = grid.centre(at);
        if let Some(slab) = case
            .slabs
            .iter()
            .position(|s| s.below([centre[1], centre[2]]))
            && fluid[c]
        {
            fluid[c] = false;
            under[c] = slab + 1;
        }
    });
    // Whether a plate lies on the low face of cell `at` along `d`. The cell
    // beyond the high wall is valid too.
    let plated = |d: usize, at: [usize; 3]| {
        plates.iter().any(|(axis, face, span)| {
            *axis == d
                && at[d] == *face
                && (0..3).all(|e| e == d || (span[e][0]..span[e][1]).contains(&at[e]))
        })
    };
    // A shroud inside the box shuts off the cylinder behind its rim.
    let rim = |fan: &FanPatch| nearest_face(&grid, fan.wall.axis, inner(fan));
    let behind = |fan: &FanPatch, at: [usize; 3]| {
        let (axis, rim) = (fan.wall.axis, rim(fan));
        let [a, b] = fan.wall.along();
        let centre = grid.centre(at);
        let outside = if fan.wall.high {
            at[axis] >= rim
        } else {
            at[axis] < rim
        };
        outside && (centre[a] - fan.centre[0]).hypot(centre[b] - fan.centre[1]) < fan.radius
    };
    each(&mut |at| {
        if case.fans.iter().any(|fan| behind(fan, at)) {
            fluid[grid.index(at)] = false;
        }
    });
    let mut fans = Vec::new();
    for (index, fan) in case.fans.iter().enumerate() {
        let (axis, rim) = (fan.wall.axis, rim(fan));
        let [a, b] = fan.wall.along();
        let flush = rim == 1 || rim == grid.n[axis] + 1;
        let first = fans.len();
        let mut total = 0.0;
        for j in 1..=grid.n[b] {
            for i in 1..=grid.n[a] {
                let mut at = [0; 3];
                (at[a], at[b]) = (i, j);
                at[axis] = if fan.wall.high { rim - 1 } else { rim };
                let mut outside = at;
                outside[axis] = if fan.wall.high { rim } else { rim - 1 };
                let disc = if fan.wall.high { outside } else { at };
                if !fluid[grid.index(at)] || !(flush || behind(fan, outside)) || plated(axis, disc)
                {
                    continue;
                }
                let low = [grid.low[a][i], grid.low[b][j]];
                let high = [low[0] + grid.dx[a][i], low[1] + grid.dx[b][j]];
                let port = Port::new(&grid, at, axis, fan.wall.high);
                let share = ring_share(fan, low, high) * port.area;
                if share > 0.0 {
                    total += share;
                    fans.push(FanFace {
                        port,
                        fan: index,
                        share,
                    });
                }
            }
        }
        // A disc that is mostly covered cannot pass its flow.
        let ring = PI * (fan.radius.powi(2) - fan.hub_radius.powi(2));
        if total < 0.5 * ring {
            return None;
        }
        fans[first..].iter_mut().for_each(|f| f.share /= total);
    }
    let mut coils = Vec::new();
    let mut patches = Vec::new();
    for (index, (coil, bank)) in case.coils.iter().zip(&banks).enumerate() {
        let axis = coil.wall.axis;
        let [a, b] = coil.wall.along();
        let closed: Vec<[Range<usize>; 2]> = case
            .solids
            .iter()
            .filter(|solid| bank.touched_by(solid))
            .map(|solid| {
                [a, b].map(|d| {
                    nearest_face(&grid, d, solid[0][d])..nearest_face(&grid, d, solid[1][d])
                })
            })
            .collect();
        for j in bank.cells[1].clone() {
            for i in bank.cells[0].clone() {
                let mut at = [0; 3];
                (at[a], at[b]) = (i, j);
                at[axis] = bank.plane - usize::from(coil.wall.high);
                let mut face = at;
                face[axis] = bank.plane;
                let free = fluid[grid.index(at)]
                    && !plated(axis, face)
                    && !closed
                        .iter()
                        .any(|c| c[0].contains(&i) && c[1].contains(&j));
                if free {
                    coils.push(CoilFace::new(
                        Port::new(&grid, at, axis, coil.wall.high),
                        coil.stretch,
                    ));
                    patches.push(index);
                }
            }
        }
    }
    // The steps of each slab: faces between the air and the cells under it.
    each(&mut |at| {
        if !fluid[grid.index(at)] {
            return;
        }
        for d in [1, 2] {
            for high in [false, true] {
                let mut next = at;
                next[d] = if high { at[d] + 1 } else { at[d] - 1 };
                let slab = under[grid.index(next)];
                let mut face = at;
                face[d] = next[d].max(at[d]);
                if slab == 0 || plated(d, face) {
                    continue;
                }
                let (_, normal) = case.slabs[slab - 1].directions();
                coils.push(CoilFace::oblique(
                    Port::new(&grid, at, d, high),
                    normal[d - 1].abs(),
                ));
                patches.push(case.coils.len() + slab - 1);
            }
        }
    });
    // The staircase stops about half a cell short of each end of a slab. Its
    // steps share the whole slab, so the mean slab velocity carries the flow.
    for (index, slab) in case.slabs.iter().enumerate() {
        let patch = case.coils.len() + index;
        let held: f64 = coils
            .iter()
            .zip(&patches)
            .filter(|(_, p)| **p == patch)
            .map(|(c, _)| c.port.area * c.stretch)
            .sum();
        if held > 0.0 {
            let factor = case.size[0] * slab.length() / held;
            for (coil, _) in coils.iter_mut().zip(&patches).filter(|(_, p)| **p == patch) {
                coil.stretch *= factor;
            }
        }
    }
    if coils.is_empty() || fans.is_empty() {
        return None;
    }
    let losses = set_losses(case, &grid, &patches, &mut coils)?;
    let position = |c: usize| {
        [
            c % grid.stride[1],
            c % grid.stride[2] / grid.stride[1],
            c / grid.stride[2],
        ]
    };
    let baffle = |d: usize, c: usize| plated(d, position(c));
    let mut flow = Flow::new(grid.clone(), fluid, baffle, coils, fans, case.fans.len());
    if !connected(&flow) {
        return None;
    }
    flow.viscosity = case.dynamic_viscosity / case.density;
    flow.losses = losses
        .iter()
        .map(|loss| loss.scaled(1.0 / case.density))
        .collect();
    let fan = &case.fans[0];
    flow.fan_turbulence = (0.1, 0.07 * (fan.radius - fan.hub_radius));
    flow.length_scale = case.size.iter().copied().fold(f64::INFINITY, f64::min);
    set_swirl(case, &mut flow);
    if case.draws {
        let grid = flow.grid.clone();
        flow.set_approaches(|at| front(case, &grid, at));
    }
    Some(Built {
        flow,
        patches,
        losses,
        planes,
    })
}

/// The fan with the cell in front of its rim: within half a radius of the disc,
/// and nearer to this fan than to another one in the same wall.
fn front(case: &Case<'_>, grid: &Grid, at: [usize; 3]) -> Option<usize> {
    let centre = grid.centre(at);
    let mut nearest: Option<(usize, f64)> = None;
    for (index, fan) in case.fans.iter().enumerate() {
        let axis = fan.wall.axis;
        let rim = if fan.wall.high {
            nearest_face(grid, axis, case.size[axis] - fan.depth)
        } else {
            nearest_face(grid, axis, fan.depth)
        };
        let rim = grid.low[axis][rim];
        let away = if fan.wall.high {
            rim - centre[axis]
        } else {
            centre[axis] - rim
        };
        let [a, b] = fan.wall.along();
        let side = (centre[a] - fan.centre[0])
            .abs()
            .max((centre[b] - fan.centre[1]).abs());
        let reach = (0.5 * fan.radius).max(2.0 * case.cell_size);
        if away > 0.0
            && away < reach
            && side < fan.radius + reach
            && nearest.is_none_or(|(_, other)| side < other)
        {
            nearest = Some((index, side));
        }
    }
    nearest.map(|(index, _)| index)
}

/// Whether air can pass from the coil to every fan. Closed pockets, which hold
/// no port, become solid for the pressure equation by having no open face.
fn connected(flow: &Flow) -> bool {
    let grid = &flow.grid;
    let mut seen = vec![false; grid.len];
    let mut stack: Vec<usize> = flow.coils.iter().map(|c| c.port.cell).collect();
    while let Some(c) = stack.pop() {
        if std::mem::replace(&mut seen[c], true) {
            continue;
        }
        for d in 0..3 {
            let s = grid.stride[d];
            for (face, next) in [(c, c - s), (c + s, c + s)] {
                if flow.faces[d][face] == Face::Open && !seen[next] {
                    stack.push(next);
                }
            }
        }
    }
    flow.fans.iter().all(|f| seen[f.port.cell])
}

/// Gives the air behind a blowing fan its tangential velocity.
fn set_swirl(case: &Case<'_>, flow: &mut Flow) {
    if case.draws {
        return;
    }
    let grid = flow.grid.clone();
    for face in &flow.fans {
        let fan = &case.fans[face.fan];
        if fan.swirl == 0.0 {
            continue;
        }
        let along = fan.wall.along();
        let outside = face.port.outside(&grid);
        for (n, d) in along.into_iter().enumerate() {
            for (cell, at) in [
                (outside, face.port.at[d]),
                (outside + grid.stride[d], face.port.at[d] + 1),
            ] {
                let mut point = grid.centre(face.port.at);
                point[d] = grid.low[d][at];
                let r = [
                    point[along[0]] - fan.centre[0],
                    point[along[1]] - fan.centre[1],
                ];
                let square = (r[0] * r[0] + r[1] * r[1]).max(fan.hub_radius.max(1e-3).powi(2));
                let turn = if n == 0 { -r[1] } else { r[0] };
                flow.now.u[d][cell] = fan.swirl * turn / square;
            }
        }
    }
}

fn average(windows: &[Vec<f64>]) -> Vec<f64> {
    let share = (windows.len() as f64).recip();
    (0..windows[0].len())
        .map(|n| share * windows.iter().map(|w| w[n]).sum::<f64>())
        .collect()
}

/// Root mean square difference of the coil velocities over their mean, or the
/// largest change of a fan flow when that is more. Coil velocities come first
/// in a window, then the flow and the pressure of each fan.
fn difference(new: &[f64], old: &[f64], areas: &[f64]) -> f64 {
    let (mut through, mut square) = (0.0, 0.0);
    for ((a, b), area) in new.iter().zip(old).zip(areas) {
        through += area * a.abs();
        square += area * (a - b).powi(2);
    }
    let total: f64 = areas.iter().sum();
    let fans = new[areas.len()..]
        .chunks(2)
        .zip(old[areas.len()..].chunks(2))
        .map(|(a, b)| (a[0] / b[0] - 1.0).abs());
    fans.fold((square * total).sqrt() / through, f64::max)
}

/// Solves the air flow. `progress` receives the iteration and the last change
/// between windows, and stops the solution by returning `false`.
pub fn solve(
    case: &Case<'_>,
    start: Option<&State>,
    progress: &mut dyn FnMut(usize, f64) -> bool,
) -> Result<Airflow, Failure> {
    let Built {
        mut flow,
        patches,
        losses,
        planes,
    } = build(case).ok_or(Failure::Blocked)?;
    let direction = if case.draws { 1.0 } else { -1.0 };
    let mut fans: Vec<f64> = case.fans.iter().map(|f| f.flow).collect();
    if fans.iter().any(|q| !(q.is_finite() && *q > 0.0)) {
        return Err(Failure::Blocked);
    }
    flow.velocity_scale = case
        .fans
        .iter()
        .map(|f| f.flow / (PI * (f.radius.powi(2) - f.hub_radius.powi(2))))
        .fold(0.0, f64::max);
    let usable = start.filter(|s| {
        s.planes == planes && s.coils.len() == flow.coils.len() && s.fans.len() == fans.len()
    });
    if let Some(state) = usable {
        flow.now = state.fields.clone();
        for (coil, outward) in flow.coils.iter_mut().zip(&state.coils) {
            coil.outward = *outward;
        }
        if case.fan_law.is_some() {
            fans.copy_from_slice(&state.fans);
        }
        set_swirl(case, &mut flow);
        flow.fan_out = fans.iter().map(|q| direction * q).collect();
    } else {
        flow.fan_out = fans.iter().map(|q| direction * q).collect();
        flow.start();
    }
    let areas: Vec<f64> = flow.coils.iter().map(|c| c.port.area).collect();
    let count = flow.coils.len();
    let mut sum = vec![0.0; count + 2 * fans.len()];
    let mut windows: Vec<Vec<f64>> = Vec::new();
    let mut averaged = None;
    let (mut within, mut steady) = (0, 0);
    let mut settled = false;
    let mut change = f64::INFINITY;
    let (mut mass, mut momentum) = (0.0, 0.0);
    let mut iterations = 0;
    while iterations < case.max_iterations {
        let residual = flow.step();
        iterations += 1;
        (mass, momentum) = (residual.mass, residual.momentum);
        if !(mass.is_finite() && momentum.is_finite()) {
            return Err(Failure::Diverged);
        }
        // Every fan of this iteration sees the total of the last one.
        let total: f64 = fans.iter().sum();
        for (n, flow_rate) in fans.iter_mut().enumerate() {
            let asked = -direction * case.density * flow.fan_pressure(n);
            if let Some(law) = case.fan_law
                && iterations > 10
            {
                // Losses grow with about the square of the flow. The total
                // moves with this fan's own flow.
                let q = *flow_rate;
                let step = 1e-3 * q;
                let slope = 2.0 * asked.abs().max(1.0) / q
                    - (law(q + step, total + step) - law(q, total)) / step;
                let moved = 0.2 * (law(q, total) - asked) / slope;
                *flow_rate = q + moved.clamp(-0.05 * q, 0.05 * q);
                flow.fan_out[n] = direction * *flow_rate;
            }
            sum[count + 2 * n] += *flow_rate;
            sum[count + 2 * n + 1] += asked;
        }
        for (sum, coil) in sum.iter_mut().zip(&flow.coils) {
            *sum += coil.outward;
        }
        if iterations % WINDOW == 0 {
            sum.iter_mut().for_each(|v| *v /= WINDOW as f64);
            if let Some(last) = windows.last() {
                change = difference(&sum, last, &areas);
            }
            windows.push(std::mem::replace(
                &mut sum,
                vec![0.0; count + 2 * fans.len()],
            ));
            within = if change < TOLERANCE { within + 1 } else { 0 };
            steady = if within > 0 && mass < MASS_TOLERANCE {
                steady + 1
            } else {
                0
            };
            settled = steady == STEADY_WINDOWS || within == SWINGING_WINDOWS;
            if !settled && windows.len() >= EDDY_WINDOWS && windows.len().is_multiple_of(4) {
                let late = &windows[windows.len() / 2..];
                let (early, late) = late.split_at(late.len() / 2);
                let (early, late) = (average(early), average(late));
                let apart = difference(&late, &early, &areas);
                if apart < EDDY_TOLERANCE {
                    change = apart;
                    averaged = Some(average(&[early, late]));
                    settled = true;
                }
            }
            if settled {
                break;
            }
        }
        if !progress(iterations, change) {
            return Err(Failure::Cancelled);
        }
    }
    let means = match averaged {
        Some(means) => means,
        // The mean of an unsettled flow is better than its last window.
        None if !settled && windows.len() >= EDDY_WINDOWS => average(&windows[windows.len() / 2..]),
        None => windows.pop().ok_or(Failure::Diverged)?,
    };
    // Where the steps of each slab begin and end along it. The steps are
    // spread over the whole slab, as their flow is.
    let mut reach = vec![[f64::INFINITY, f64::NEG_INFINITY]; case.slabs.len()];
    for (coil, patch) in flow.coils.iter().zip(&patches) {
        if let Some(n) = patch.checked_sub(case.coils.len()) {
            let [s, t] = case.slabs[n].step(&flow.grid, &coil.port);
            reach[n] = [reach[n][0].min(s), reach[n][1].max(t)];
        }
    }
    let coil = flow
        .coils
        .iter()
        .zip(&means)
        .zip(&patches)
        .map(|((coil, outward), patch)| {
            let (grid, at) = (&flow.grid, coil.port.at);
            let span = |d: usize| [grid.low[d][at[d]], grid.low[d][at[d]] + grid.dx[d][at[d]]];
            let [low, high] = match case.coils.get(*patch) {
                Some(wall) => {
                    let [a, b] = wall.wall.along();
                    let [a, b] = [span(a), span(b)];
                    [[a[0], b[0]], [a[1], b[1]]]
                }
                None => {
                    let n = *patch - case.coils.len();
                    let slab = &case.slabs[n];
                    let [first, last] = reach[n];
                    let [s, t] = slab
                        .step(grid, &coil.port)
                        .map(|s| slab.length() * (s - first) / (last - first));
                    let x = span(0);
                    [[x[0], s], [x[1], t]]
                }
            };
            CoilVelocity {
                patch: *patch,
                low,
                high,
                velocity: -direction * outward / coil.stretch,
                loss: coil.loss,
            }
        })
        .collect();
    let patches = case
        .coils
        .iter()
        .map(|patch| {
            let along = patch.wall.along();
            [patch.low, patch.high].map(|corner| {
                std::array::from_fn(|n| {
                    let face = nearest_face(&flow.grid, along[n], corner[n]);
                    flow.grid.low[along[n]][face]
                })
            })
        })
        .chain(
            case.slabs
                .iter()
                .map(|slab| [[0.0, 0.0], [case.size[0], slab.length()]]),
        )
        .collect();
    let field = Field::new(
        &flow.grid,
        &flow.fluid,
        &flow.centre,
        &flow.now.p,
        case.density,
    );
    Ok(Airflow {
        field,
        coil,
        losses,
        patches,
        fans: (0..fans.len())
            .map(|n| FanFlow {
                flow: means[count + 2 * n],
                pressure: means[count + 2 * n + 1],
            })
            .collect(),
        cells: flow.fluid.iter().filter(|f| **f).count(),
        iterations,
        converged: settled,
        change,
        mass_error: mass,
        momentum_error: momentum,
        state: State {
            planes,
            coils: flow.coils.iter().map(|c| c.outward).collect(),
            fans,
            fields: flow.now,
        },
        grid: flow.grid,
        centre: flow.centre,
        fluid: flow.fluid,
    })
}
