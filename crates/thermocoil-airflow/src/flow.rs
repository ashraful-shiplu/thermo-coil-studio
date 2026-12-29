//! Steady incompressible turbulent flow on a staggered grid.
//!
//! Pressures are divided by density (m²/s²). Velocity component `d` sits on
//! the low `d` faces of the cells. Convection uses the van Leer limiter as a
//! deferred correction to upwind differences, and pressure and velocity are
//! coupled by SIMPLEC (Van Doormaal and Raithby 1984, Numer. Heat Transfer 7,
//! 147–163). Turbulence is the standard k–ε model with wall functions (Launder
//! and Spalding 1974, Comput. Methods Appl. Mech. Eng. 3, 269–289), with the
//! production of Kato and Launder (1993), which stays near zero where the air
//! only accelerates or stagnates.

use crate::{Resistance, grid::Grid, pressure::Solver};

const C_MU: f64 = 0.09;
const C_1: f64 = 1.44;
const C_2: f64 = 1.92;
const SIGMA_K: f64 = 1.0;
const SIGMA_E: f64 = 1.3;
const KAPPA: f64 = 0.4187;
const WALL_E: f64 = 9.793;
/// Where the viscous sublayer meets the log law.
const Y_STAR: f64 = 11.225;
/// Largest eddy viscosity over molecular viscosity, against a failed start.
const MAX_RATIO: f64 = 2e4;

const VELOCITY_RELAXATION: f64 = 0.7;
const TURBULENCE_RELAXATION: f64 = 0.6;
const SWEEPS: usize = 3;
const PRESSURE_TOLERANCE: f64 = 0.05;
const PRESSURE_ITERATIONS: usize = 25;

/// What lies on a cell face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Face {
    Wall,
    Open,
    /// Air enters or leaves the box: a coil or a fan.
    Port,
}

/// A port face of one fluid cell.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Port {
    pub at: [usize; 3],
    pub cell: usize,
    pub axis: usize,
    /// 1 when the outside lies toward higher positions, otherwise −1.
    pub sign: f64,
    pub area: f64,
}

impl Port {
    pub fn new(grid: &Grid, at: [usize; 3], axis: usize, high: bool) -> Self {
        Self {
            at,
            cell: grid.index(at),
            axis,
            sign: if high { 1.0 } else { -1.0 },
            area: (0..3)
                .filter(|d| *d != axis)
                .map(|d| grid.dx[d][at[d]])
                .product(),
        }
    }

    /// Index of the face in the velocity component of its axis.
    pub fn face(&self, grid: &Grid) -> usize {
        if self.sign > 0.0 {
            self.cell + grid.stride[self.axis]
        } else {
            self.cell
        }
    }

    /// The cell behind the face, which holds its boundary values.
    pub fn outside(&self, grid: &Grid) -> usize {
        if self.sign > 0.0 {
            self.cell + grid.stride[self.axis]
        } else {
            self.cell - grid.stride[self.axis]
        }
    }

    /// The opposite face of the cell.
    fn inner(&self, grid: &Grid) -> usize {
        if self.sign > 0.0 {
            self.cell
        } else {
            self.cell + grid.stride[self.axis]
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CoilFace {
    pub port: Port,
    /// Developed coil area over the area of this face. On a step of an
    /// inclined slab, the slab normal's component along the face normal.
    pub stretch: f64,
    /// A step of an inclined slab, whose air crosses the slab along its
    /// normal rather than along the face normal.
    pub oblique: bool,
    /// Its pressure loss in [`Flow::losses`].
    pub loss: usize,
    /// Velocity out of the box (m/s).
    pub outward: f64,
    slope: f64,
}

impl CoilFace {
    pub fn new(port: Port, stretch: f64) -> Self {
        Self {
            port,
            stretch,
            oblique: false,
            loss: 0,
            outward: 0.0,
            slope: 0.0,
        }
    }

    /// A step of the staircase that stands for an inclined slab. `normal` is
    /// the slab normal's component along the face normal.
    pub fn oblique(port: Port, normal: f64) -> Self {
        Self {
            oblique: true,
            ..Self::new(port, normal)
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FanFace {
    pub port: Port,
    pub fan: usize,
    /// Share of the fan's flow through this face.
    pub share: f64,
}

#[derive(Debug, Clone, Copy, Default)]
struct Row {
    centre: f64,
    /// Low and high neighbours of each axis.
    near: [f64; 6],
    source: f64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Residual {
    pub mass: f64,
    pub momentum: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct Fields {
    pub u: [Vec<f64>; 3],
    pub p: Vec<f64>,
    pub k: Vec<f64>,
    pub e: Vec<f64>,
    pub eddy: Vec<f64>,
}

pub(crate) struct Flow {
    pub grid: Grid,
    pub fluid: Vec<bool>,
    pub faces: [Vec<Face>; 3],
    pub now: Fields,
    /// Velocity at the cell centres.
    pub centre: [Vec<f64>; 3],
    pub coils: Vec<CoilFace>,
    pub fans: Vec<FanFace>,
    /// Flow out of the box through each fan (m³/s).
    pub fan_out: Vec<f64>,
    /// Turbulence entering with a blowing fan: intensity and length (m).
    pub fan_turbulence: (f64, f64),
    pub coil_turbulence: (f64, f64),
    pub viscosity: f64,
    pub turbulent: bool,
    /// Axes whose walls have no friction, for two-dimensional checks.
    pub slip: [bool; 3],
    /// Kinematic coil losses over velocity. Without any, the coil velocity
    /// stays as set.
    pub losses: Vec<Resistance>,
    pub velocity_scale: f64,
    pub length_scale: f64,
    /// One more than the fan whose front holds a cell, or zero.
    in_front: Vec<u8>,
    /// Open faces around the front of each fan.
    approaches: Vec<Vec<Approach>>,
    rows: Vec<Row>,
    next: Vec<f64>,
    d: [Vec<f64>; 3],
    anchor: Vec<f64>,
    source: Vec<f64>,
    correction: Vec<f64>,
    solver: Solver,
}

/// Index, position, axis and the direction into the front of a fan.
type Approach = (usize, [usize; 3], usize, f64);

/// Limited second-order value less the upwind value on a face between `low`
/// and `high`, for a flux toward `high`.
#[inline]
fn limited(u: &[f64], faces: Option<&[Face]>, low: usize, high: usize, s: usize, flux: f64) -> f64 {
    let (from, to, far) = if flux >= 0.0 {
        (low, high, low.wrapping_sub(s))
    } else {
        (high, low, high + s)
    };
    if faces.is_some_and(|f| f[from] != Face::Open) {
        return 0.0;
    }
    let (ahead, behind) = (u[to] - u[from], u[from] - u[far]);
    if ahead * behind <= 0.0 {
        0.0
    } else {
        ahead * behind / (ahead + behind)
    }
}

impl Flow {
    /// `fluid` marks the cells with air. `baffle` blocks faces between them.
    pub fn new(
        grid: Grid,
        fluid: Vec<bool>,
        baffle: impl Fn(usize, usize) -> bool,
        coils: Vec<CoilFace>,
        fans: Vec<FanFace>,
        fan_count: usize,
    ) -> Self {
        let len = grid.len;
        let mut faces: [Vec<Face>; 3] = std::array::from_fn(|_| vec![Face::Wall; len]);
        for (d, faces) in faces.iter_mut().enumerate() {
            let s = grid.stride[d];
            for (c, face) in faces.iter_mut().enumerate().skip(s) {
                if fluid[c] && fluid[c - s] && !baffle(d, c) {
                    *face = Face::Open;
                }
            }
        }
        for port in coils
            .iter()
            .map(|c| &c.port)
            .chain(fans.iter().map(|f| &f.port))
        {
            faces[port.axis][port.face(&grid)] = Face::Port;
        }
        let zero = vec![0.0; len];
        let triple = || [zero.clone(), zero.clone(), zero.clone()];
        Self {
            solver: Solver::new(&grid),
            fluid,
            faces,
            now: Fields {
                u: triple(),
                p: zero.clone(),
                k: zero.clone(),
                e: vec![1.0; len],
                eddy: zero.clone(),
            },
            centre: triple(),
            coils,
            fans,
            fan_out: vec![0.0; fan_count],
            fan_turbulence: (0.1, 0.02),
            coil_turbulence: (0.1, 0.005),
            viscosity: 1.6e-5,
            turbulent: true,
            slip: [false; 3],
            losses: Vec::new(),
            velocity_scale: 1.0,
            length_scale: 1.0,
            in_front: vec![0; len],
            approaches: vec![Vec::new(); fan_count],
            rows: vec![Row::default(); len],
            next: zero.clone(),
            d: triple(),
            anchor: zero.clone(),
            source: zero.clone(),
            correction: zero,
            grid,
        }
    }

    /// Writes the port velocities and the turbulence carried in by them.
    fn set_ports(&mut self) {
        let (grid, now) = (&self.grid, &mut self.now);
        for (port, outward, (intensity, length)) in self
            .coils
            .iter()
            .map(|c| (c.port, c.outward, self.coil_turbulence))
            .chain(self.fans.iter().map(|f| {
                let outward = self.fan_out[f.fan] * f.share / f.port.area;
                (f.port, outward, self.fan_turbulence)
            }))
        {
            now.u[port.axis][port.face(grid)] = port.sign * outward;
            if self.turbulent && outward < 0.0 {
                let k = (1.5 * (intensity * outward).powi(2)).max(1e-8);
                let outside = port.outside(grid);
                now.k[outside] = k;
                now.e[outside] = C_MU.powf(0.75) * k.powf(1.5) / length;
            }
        }
    }

    fn set_centres(&mut self) {
        for d in 0..3 {
            let (grid, fluid, u) = (&self.grid, &self.fluid, &self.now.u[d]);
            let s = grid.stride[d];
            grid.fill(&mut self.centre[d], |c, _| {
                if fluid[c] {
                    0.5 * (u[c] + u[c + s])
                } else {
                    0.0
                }
            });
        }
    }

    /// Potential flow from the fans through a coil of even velocity.
    pub fn start(&mut self) {
        let out: f64 = self.fan_out.iter().sum();
        // An even velocity across the slab of an inclined coil.
        let normal = |c: &CoilFace| if c.oblique { c.stretch } else { 1.0 };
        let area: f64 = self.coils.iter().map(|c| c.port.area * normal(c)).sum();
        for coil in &mut self.coils {
            coil.outward = -out / area * normal(coil);
            coil.slope = 1e-3;
        }
        for d in 0..3 {
            let (grid, faces) = (&self.grid, &self.faces[d]);
            grid.fill(&mut self.d[d], |c, at| {
                if faces[c] == Face::Open {
                    1.0 / grid.h[d][at[d]]
                } else {
                    0.0
                }
            });
        }
        self.set_ports();
        self.correct(1e-6, 200);
        self.now.p.fill(0.0);
        let k = 1.5 * (0.05 * self.velocity_scale).powi(2);
        let e = C_MU.powf(0.75) * k.powf(1.5) / (0.05 * self.length_scale);
        if self.turbulent {
            for c in 0..self.grid.len {
                if self.fluid[c] {
                    self.now.k[c] = k;
                    self.now.e[c] = e;
                    self.now.eddy[c] = C_MU * k * k / e;
                }
            }
        }
        self.set_ports();
    }

    /// Restores mass conservation and returns its error before the correction
    /// over the flow through the box.
    fn correct(&mut self, tolerance: f64, limit: usize) -> f64 {
        let grid = &self.grid;
        self.anchor.fill(0.0);
        for coil in &self.coils {
            self.anchor[coil.port.cell] += coil.port.area * coil.slope;
        }
        let (d, anchor) = (&self.d, &self.anchor);
        let area = |axis: usize, at: [usize; 3]| {
            let (e, f) = ((axis + 1) % 3, (axis + 2) % 3);
            grid.dx[e][at[e]] * grid.dx[f][at[f]]
        };
        let position = |c: usize| {
            [
                c % grid.stride[1],
                c % grid.stride[2] / grid.stride[1],
                c / grid.stride[2],
            ]
        };
        self.solver.set(
            |axis, c| d[axis][c] * area(axis, position(c)),
            |c| anchor[c],
        );
        let (u, fluid) = (&self.now.u, &self.fluid);
        grid.fill(&mut self.source, |c, at| {
            if !fluid[c] {
                return 0.0;
            }
            (0..3)
                .map(|axis| area(axis, at) * (u[axis][c] - u[axis][c + grid.stride[axis]]))
                .sum()
        });
        let through: f64 = self
            .coils
            .iter()
            .map(|c| c.port.area * c.outward.abs())
            .sum::<f64>()
            + self.fan_out.iter().map(|q| q.abs()).sum::<f64>();
        let source = &self.source;
        let error = grid.sum(|c, _| source[c].abs()) / through.max(1e-30);
        self.solver
            .solve(&self.source, &mut self.correction, tolerance, limit);
        let correction = &self.correction;
        for axis in 0..3 {
            let (u, d) = (&self.now.u[axis], &self.d[axis]);
            let s = grid.stride[axis];
            self.next.copy_from_slice(u);
            grid.fill(&mut self.next, |c, _| {
                u[c] + d[c] * (correction[c - s] - correction[c])
            });
            std::mem::swap(&mut self.now.u[axis], &mut self.next);
        }
        for coil in &mut self.coils {
            coil.outward += coil.slope * correction[coil.port.cell];
        }
        for c in 0..grid.len {
            self.now.p[c] += correction[c];
        }
        error
    }

    /// Wall friction over tangential velocity (m/s) at distance `y` from it.
    fn wall_friction(&self, y: f64, k: f64) -> f64 {
        if self.turbulent {
            let star = C_MU.powf(0.25) * k.max(0.0).sqrt();
            let y_star = star * y / self.viscosity;
            if y_star > Y_STAR {
                return KAPPA * star / (WALL_E * y_star).ln();
            }
        }
        self.viscosity / y
    }

    fn momentum_row(&self, d: usize, c: usize, at: [usize; 3]) -> Row {
        let grid = &self.grid;
        if self.faces[d][c] != Face::Open {
            return Row::default();
        }
        let sd = grid.stride[d];
        let before = c - sd;
        let u = &self.now.u[d];
        let (low, high) = (grid.dx[d][at[d] - 1], grid.dx[d][at[d]]);
        let gap = grid.h[d][at[d]];
        let viscosity = |c: usize| self.viscosity + self.now.eddy[c];
        let mut row = Row::default();
        // Along the component: the fluxes sit at the two cell centres.
        let area = grid.dx[(d + 1) % 3][at[(d + 1) % 3]] * grid.dx[(d + 2) % 3][at[(d + 2) % 3]];
        for (side, cell, width, neighbour) in [(0, before, low, c - sd), (1, c, high, c + sd)] {
            let out = if side == 1 { 1.0 } else { -1.0 };
            let flux = 0.5 * (u[c] + u[neighbour]) * area;
            let diffusion = 2.0 * viscosity(cell) * area / width;
            row.near[2 * d + side] = diffusion + (-out * flux).max(0.0);
            let (a, b) = if side == 1 {
                (c, neighbour)
            } else {
                (neighbour, c)
            };
            row.source -= out * flux * limited(u, Some(&self.faces[d]), a, b, sd, flux);
        }
        for step in 1..3 {
            let e = (d + step) % 3;
            let f = 3 - d - e;
            let se = grid.stride[e];
            let across = &self.now.u[e];
            let width = grid.dx[f][at[f]];
            for side in 0..2 {
                let (out, shift, distance) = if side == 1 {
                    (1.0, se, grid.h[e][at[e] + 1])
                } else {
                    (-1.0, 0, grid.h[e][at[e]])
                };
                let (fa, fb) = (before + shift, c + shift);
                let (ka, kb) = (self.faces[e][fa], self.faces[e][fb]);
                let flux = 0.5 * (low * across[fa] + high * across[fb]) * width;
                let neighbour = if side == 1 { c + se } else { c - se };
                let mut coefficient = (-out * flux).max(0.0);
                if ka == Face::Wall && kb == Face::Wall {
                    if !self.slip[e] {
                        let k = 0.5 * (self.now.k[before] + self.now.k[c]);
                        let y = 0.5 * grid.dx[e][at[e]];
                        coefficient += self.wall_friction(y, k) * gap * width;
                    }
                } else if ka != Face::Port && kb != Face::Port {
                    let beyond = if side == 1 {
                        [before + se, c + se]
                    } else {
                        [before - se, c - se]
                    };
                    let mut edge = viscosity(before) + viscosity(c);
                    let mut count = 2.0;
                    for cell in beyond {
                        if self.fluid[cell] {
                            edge += viscosity(cell);
                            count += 1.0;
                        }
                    }
                    edge /= count;
                    coefficient += edge * gap * width / distance;
                    row.source += out * edge * width * (across[fb] - across[fa]);
                    let (a, b) = if side == 1 {
                        (c, neighbour)
                    } else {
                        (neighbour, c)
                    };
                    row.source -= out * flux * limited(u, Some(&self.faces[d]), a, b, se, flux);
                }
                row.near[2 * e + side] = coefficient;
            }
        }
        row.centre = row.near.iter().sum();
        row
    }

    fn neighbours(&self, row: &Row, values: &[f64], c: usize) -> f64 {
        let s = self.grid.stride;
        row.near[0] * values[c - s[0]]
            + row.near[1] * values[c + s[0]]
            + row.near[2] * values[c - s[1]]
            + row.near[3] * values[c + s[1]]
            + row.near[4] * values[c - s[2]]
            + row.near[5] * values[c + s[2]]
    }

    /// Advances one momentum component and returns its residual sums.
    fn momentum(&mut self, d: usize, old: &[f64]) -> (f64, f64, Vec<f64>) {
        let mut rows = std::mem::take(&mut self.rows);
        self.grid
            .fill(&mut rows, |c, at| self.momentum_row(d, c, at));
        self.rows = rows;
        let grid = &self.grid;
        let (rows, p, faces) = (&self.rows, &self.now.p, &self.faces[d]);
        let s = grid.stride[d];
        let area = |at: [usize; 3]| {
            let (e, f) = ((d + 1) % 3, (d + 2) % 3);
            grid.dx[e][at[e]] * grid.dx[f][at[f]]
        };
        // A slow rate keeps faces in still air from a vanishing coefficient.
        let rate = 0.05 * self.velocity_scale / self.length_scale;
        let inertia = |c: usize, at: [usize; 3]| {
            rows[c].centre * (1.0 / VELOCITY_RELAXATION - 1.0) + rate * area(at) * grid.h[d][at[d]]
        };
        let push = |c: usize, at: [usize; 3]| rows[c].source + (p[c - s] - p[c]) * area(at);
        let error = grid.sum(|c, at| {
            if faces[c] == Face::Open {
                (self.neighbours(&rows[c], old, c) + push(c, at) - rows[c].centre * old[c]).abs()
            } else {
                0.0
            }
        });
        let scale = grid.sum(|c, _| rows[c].centre * old[c].abs());
        let mut d_new = std::mem::take(&mut self.next);
        grid.fill(&mut d_new, |c, at| {
            if faces[c] == Face::Open {
                area(at) / inertia(c, at)
            } else {
                0.0
            }
        });
        let mut value = old.to_vec();
        let mut next = old.to_vec();
        for _ in 0..SWEEPS {
            grid.fill(&mut next, |c, at| {
                if faces[c] == Face::Open {
                    let m = inertia(c, at);
                    (self.neighbours(&rows[c], &value, c) + push(c, at) + m * old[c])
                        / (rows[c].centre + m)
                } else {
                    old[c]
                }
            });
            std::mem::swap(&mut value, &mut next);
        }
        self.next = std::mem::replace(&mut self.d[d], d_new);
        (error, scale, value)
    }

    /// Total pressure at the centre of a port's cell, with the velocity normal
    /// to the port only. The product of the two face velocities is the square
    /// whose transport matches the discrete momentum equations.
    fn normal_head(&self, port: &Port) -> f64 {
        let u = &self.now.u[port.axis];
        let square = u[port.face(&self.grid)] * u[port.inner(&self.grid)];
        self.now.p[port.cell] + 0.5 * square
    }

    /// The coil velocity follows from the pressure next to it.
    fn set_coils(&mut self) {
        if self.losses.is_empty() {
            for coil in &mut self.coils {
                coil.slope = 0.0;
            }
            return;
        }
        let floor = 1e-3 * self.velocity_scale;
        for index in 0..self.coils.len() {
            let coil = self.coils[index];
            let resistance = &self.losses[coil.loss];
            // A step of an inclined slab compares the static pressure next to
            // it: the fins turn the air to the slab normal, so the velocity
            // pressure there is that of the slab velocity, not of the face's.
            let head = if coil.oblique {
                self.now.p[coil.port.cell]
            } else {
                self.normal_head(&coil.port)
            };
            // Leaving air keeps its velocity pressure at the face. Entering
            // air starts at rest, and the box holds its velocity pressure.
            let leaving = head > 0.0;
            let loss = |v: f64| {
                let (r, slope) = resistance.at(v / coil.stretch);
                let (head, rise) = match (coil.oblique, leaving) {
                    (false, true) => (0.5 * v * v, v),
                    (true, false) => {
                        let normal = v / coil.stretch;
                        (0.5 * normal * normal, normal / coil.stretch)
                    }
                    _ => (0.0, 0.0),
                };
                (r + head, slope / coil.stretch + rise)
            };
            let target = head.abs();
            let mut v = coil.outward.abs().max(floor);
            for _ in 0..30 {
                let (r, slope) = loss(v);
                let next = (v + (target - r) / slope).max(0.2 * v);
                let done = (next - v).abs() < 1e-9 * next;
                v = next;
                if done || v < 1e-6 * floor {
                    break;
                }
            }
            let coil = &mut self.coils[index];
            coil.outward = if leaving { v } else { -v };
            coil.slope = 1.0 / loss(v.max(floor)).1;
        }
    }

    /// One coupled iteration.
    pub fn step(&mut self) -> Residual {
        self.set_coils();
        self.set_ports();
        let mut error = 0.0;
        let mut scale = 0.0;
        let mut moved: [Vec<f64>; 3] = Default::default();
        for d in 0..3 {
            let old = self.now.u[d].clone();
            let (e, s, value) = self.momentum(d, &old);
            error += e;
            scale += s;
            moved[d] = value;
        }
        self.now.u = moved;
        let mass = self.correct(PRESSURE_TOLERANCE, PRESSURE_ITERATIONS);
        self.set_ports();
        self.set_centres();
        if self.turbulent {
            self.turbulence();
        }
        Residual {
            mass,
            momentum: error / scale.max(1e-30),
        }
    }

    /// Strain rate times rotation rate (1/s²).
    fn strain_rotation(&self, c: usize, at: [usize; 3]) -> f64 {
        let grid = &self.grid;
        let mut g = [[0.0; 3]; 3];
        for e in 0..3 {
            let s = grid.stride[e];
            let width = grid.dx[e][at[e]];
            for d in 0..3 {
                if d == e {
                    g[d][e] = (self.now.u[d][c + s] - self.now.u[d][c]) / width;
                    continue;
                }
                let v = &self.centre[d];
                let face = |face: usize, other: usize, other_width: f64| match self.faces[e][face] {
                    Face::Open => (v[c] * other_width + v[other] * width) / (other_width + width),
                    Face::Wall if !self.slip[e] => 0.0,
                    _ => v[c],
                };
                let high = face(c + s, c + s, grid.dx[e][at[e] + 1]);
                let low = face(c, c - s, grid.dx[e][at[e] - 1]);
                g[d][e] = (high - low) / width;
            }
        }
        let (mut strain, mut rotation) = (0.0, 0.0);
        for d in 0..3 {
            for e in 0..3 {
                strain += 0.5 * (g[d][e] + g[e][d]).powi(2);
                rotation += 0.5 * (g[d][e] - g[e][d]).powi(2);
            }
        }
        (strain * rotation).sqrt()
    }

    /// Production of k and the dissipation of a cell that touches walls, as
    /// the mean of its log layers.
    fn wall_layer(&self, c: usize, at: [usize; 3]) -> Option<(f64, f64)> {
        let grid = &self.grid;
        let k = self.now.k[c].max(1e-12);
        let star = C_MU.powf(0.25) * k.sqrt();
        let (mut production, mut dissipation, mut walls) = (0.0, 0.0, 0.0);
        for e in 0..3 {
            if self.slip[e] {
                continue;
            }
            for face in [c, c + grid.stride[e]] {
                if self.faces[e][face] != Face::Wall {
                    continue;
                }
                let y = 0.5 * grid.dx[e][at[e]];
                let speed = (0..3)
                    .filter(|d| *d != e)
                    .map(|d| self.centre[d][c].powi(2))
                    .sum::<f64>()
                    .sqrt();
                let stress = self.wall_friction(y, k) * speed;
                production += stress * stress / (KAPPA * star * y);
                dissipation += star.powi(3) / (KAPPA * y);
                walls += 1.0;
            }
        }
        (walls > 0.0).then(|| (production / walls, dissipation / walls))
    }

    fn scalar_row(&self, sigma: f64, c: usize, at: [usize; 3]) -> Row {
        let grid = &self.grid;
        let mut row = Row::default();
        for d in 0..3 {
            let (e, f) = ((d + 1) % 3, (d + 2) % 3);
            let area = grid.dx[e][at[e]] * grid.dx[f][at[f]];
            let s = grid.stride[d];
            for (side, face, neighbour, distance, inward) in [
                (0, c, c - s, grid.h[d][at[d]], 1.0),
                (1, c + s, c + s, grid.h[d][at[d] + 1], -1.0),
            ] {
                let kind = self.faces[d][face];
                if kind == Face::Wall {
                    continue;
                }
                let mut coefficient = (inward * self.now.u[d][face] * area).max(0.0);
                if kind == Face::Open {
                    let eddy = 0.5 * (self.now.eddy[c] + self.now.eddy[neighbour]);
                    coefficient += (self.viscosity + eddy / sigma) * area / distance;
                }
                row.near[2 * d + side] = coefficient;
            }
        }
        row.centre = row.near.iter().sum();
        row
    }

    fn turbulence(&mut self) {
        let volume =
            |grid: &Grid, at: [usize; 3]| grid.dx[0][at[0]] * grid.dx[1][at[1]] * grid.dx[2][at[2]];
        // Production over eddy viscosity, or of the wall layer itself.
        let mut production = std::mem::take(&mut self.source);
        self.grid.fill(&mut production, |c, at| {
            if !self.fluid[c] {
                return 0.0;
            }
            self.wall_layer(c, at).map_or_else(
                || self.now.eddy[c] * self.strain_rotation(c, at),
                |(production, _)| production,
            )
        });
        for dissipation in [true, false] {
            let sigma = if dissipation { SIGMA_E } else { SIGMA_K };
            let mut rows = std::mem::take(&mut self.rows);
            self.grid.fill(&mut rows, |c, at| {
                if !self.fluid[c] {
                    return Row::default();
                }
                let v = volume(&self.grid, at);
                let (k, e) = (self.now.k[c].max(1e-12), self.now.e[c].max(1e-12));
                let wall = self.wall_layer(c, at);
                if dissipation && let Some((_, value)) = wall {
                    return Row {
                        centre: 1.0,
                        near: [0.0; 6],
                        source: value,
                    };
                }
                let mut row = self.scalar_row(sigma, c, at);
                if dissipation {
                    row.centre += C_2 * e / k * v;
                    row.source = C_1 * production[c] * e / k * v;
                } else {
                    row.centre += wall.map_or(e, |(_, e)| e) / k * v;
                    row.source = production[c] * v;
                }
                row
            });
            self.rows = rows;
            let old = if dissipation {
                &self.now.e
            } else {
                &self.now.k
            };
            let mut value = old.clone();
            let mut next = std::mem::take(&mut self.next);
            next.copy_from_slice(old);
            for _ in 0..SWEEPS {
                self.grid.fill(&mut next, |c, _| {
                    let row = &self.rows[c];
                    if row.centre <= 0.0 {
                        return old[c];
                    }
                    let m = row.centre * (1.0 / TURBULENCE_RELAXATION - 1.0);
                    ((self.neighbours(row, &value, c) + row.source + m * old[c]) / (row.centre + m))
                        .max(1e-12)
                });
                std::mem::swap(&mut value, &mut next);
            }
            self.next = next;
            if dissipation {
                self.now.e = value;
            } else {
                self.now.k = value;
            }
        }
        self.source = production;
        let mut eddy = std::mem::take(&mut self.next);
        eddy.fill(0.0);
        self.grid.fill(&mut eddy, |c, _| {
            if self.fluid[c] {
                (C_MU * self.now.k[c].powi(2) / self.now.e[c]).min(MAX_RATIO * self.viscosity)
            } else {
                0.0
            }
        });
        self.next = std::mem::replace(&mut self.now.eddy, eddy);
    }

    /// The mean total pressure of the air a drawing fan takes from the box, or
    /// the mean static pressure on the face of a blowing one (m²/s²).
    pub fn fan_pressure(&self, fan: usize) -> f64 {
        if self.fan_out[fan] >= 0.0 && !self.approaches[fan].is_empty() {
            return self.approach_pressure(fan);
        }
        self.fans
            .iter()
            .filter(|f| f.fan == fan)
            .map(|f| {
                let face = self.now.u[f.port.axis][f.port.face(&self.grid)];
                f.share * (self.normal_head(&f.port) - 0.5 * face * face)
            })
            .sum()
    }

    /// Total pressure carried into the cells in front of a fan, over its flow.
    /// The velocity is singular at the rim of the disc, so the balance is
    /// taken where the flow is still smooth.
    fn approach_pressure(&self, fan: usize) -> f64 {
        let grid = &self.grid;
        let now = &self.now;
        let (mut energy, mut flow) = (0.0, 0.0);
        for (face, at, d, inward) in &self.approaches[fan] {
            let s = grid.stride[*d];
            let (e, f) = ((d + 1) % 3, (d + 2) % 3);
            let (a, b) = (grid.dx[*d][at[*d] - 1], grid.dx[*d][at[*d]]);
            let across = |v: &[f64]| (v[face - s] * b + v[*face] * a) / (a + b);
            let normal = now.u[*d][*face];
            let head = across(&now.p)
                + 0.5
                    * (normal * normal
                        + across(&self.centre[e]).powi(2)
                        + across(&self.centre[f]).powi(2));
            let through = inward * normal * grid.dx[e][at[e]] * grid.dx[f][at[f]];
            energy += through * head;
            flow += through;
        }
        for coil in &self.coils {
            if self.in_front[coil.port.cell] == fan as u8 + 1 {
                let through = -coil.outward * coil.port.area;
                let head = if coil.oblique {
                    let normal = coil.outward / coil.stretch;
                    self.now.p[coil.port.cell] + 0.5 * normal * normal
                } else {
                    self.normal_head(&coil.port)
                };
                energy += through * head;
                flow += through;
            }
        }
        energy / flow
    }

    /// Marks the cells in front of each fan and lists the open faces around
    /// them. `owner` gives the fan whose front holds a cell.
    pub fn set_approaches(&mut self, owner: impl Fn([usize; 3]) -> Option<usize>) {
        let grid = &self.grid;
        let mut cells = Vec::new();
        for k in 1..=grid.n[2] {
            for j in 1..=grid.n[1] {
                for i in 1..=grid.n[0] {
                    let c = grid.index([i, j, k]);
                    if self.fluid[c]
                        && let Some(fan) = owner([i, j, k])
                    {
                        self.in_front[c] = fan as u8 + 1;
                        cells.push((c, [i, j, k], fan));
                    }
                }
            }
        }
        for (c, at, fan) in cells {
            for d in 0..3 {
                let s = grid.stride[d];
                let mut above = at;
                above[d] += 1;
                for (face, at, other, inward) in [(c, at, c - s, 1.0), (c + s, above, c + s, -1.0)]
                {
                    if self.faces[d][face] == Face::Open && self.in_front[other] != fan as u8 + 1 {
                        self.approaches[fan].push((face, at, d, inward));
                    }
                }
            }
        }
    }
}
