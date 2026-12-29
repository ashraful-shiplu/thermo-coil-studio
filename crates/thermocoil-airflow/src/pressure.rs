//! Conjugate gradients with a multigrid preconditioner for the seven-point
//! pressure-correction equation.
//!
//! Coarse levels join 2 × 2 × 2 cells and add their couplings, so each level
//! is again a seven-point equation, around solid cells too.

use crate::grid::Grid;

/// Piecewise-constant prolongation makes the joined couplings too stiff by up
/// to two in each coarsened direction (Braess 1995, Computing 55, 379–393).
const COARSE_STIFFNESS: f64 = 0.55;
const SMOOTHING: f64 = 0.8;
const SWEEPS: usize = 2;
const COARSEST_SWEEPS: usize = 40;

struct Level {
    grid: Grid,
    /// Coupling through the low face of each cell.
    low: [Vec<f64>; 3],
    /// Coupling to fixed pressure outside the box.
    anchor: Vec<f64>,
    diagonal: Vec<f64>,
    x: Vec<f64>,
    b: Vec<f64>,
    work: Vec<f64>,
}

impl Level {
    fn new(grid: Grid) -> Self {
        let zero = vec![0.0; grid.len];
        Self {
            low: [zero.clone(), zero.clone(), zero.clone()],
            anchor: zero.clone(),
            diagonal: zero.clone(),
            x: zero.clone(),
            b: zero.clone(),
            work: zero,
            grid,
        }
    }

    fn set_diagonal(&mut self) {
        let (grid, low, anchor) = (&self.grid, &self.low, &self.anchor);
        grid.fill(&mut self.diagonal, |c, _| {
            anchor[c]
                + (0..3)
                    .map(|d| low[d][c] + low[d][c + grid.stride[d]])
                    .sum::<f64>()
        });
    }

    fn neighbours(&self, x: &[f64], c: usize) -> f64 {
        let mut sum = 0.0;
        for d in 0..3 {
            let s = self.grid.stride[d];
            sum += self.low[d][c] * x[c - s] + self.low[d][c + s] * x[c + s];
        }
        sum
    }

    /// Damped Jacobi sweeps on `x`.
    fn smooth(&mut self, sweeps: usize) {
        for _ in 0..sweeps {
            let mut next = std::mem::take(&mut self.work);
            self.grid.fill(&mut next, |c, _| {
                if self.diagonal[c] > 0.0 {
                    let exact = (self.b[c] + self.neighbours(&self.x, c)) / self.diagonal[c];
                    self.x[c] + SMOOTHING * (exact - self.x[c])
                } else {
                    0.0
                }
            });
            self.work = std::mem::replace(&mut self.x, next);
        }
    }
}

/// Reusable storage for one grid.
pub(crate) struct Solver {
    levels: Vec<Level>,
    r: Vec<f64>,
    z: Vec<f64>,
    p: Vec<f64>,
    q: Vec<f64>,
}

impl Solver {
    pub fn new(grid: &Grid) -> Self {
        let mut levels = vec![Level::new(grid.clone())];
        loop {
            let fine = &levels[levels.len() - 1].grid;
            if fine.cells() <= 64 || fine.n.iter().all(|n| *n <= 2) {
                break;
            }
            let coarse = Grid::new(std::array::from_fn(|d| {
                let cells = fine.n[d].div_ceil(2);
                (0..=cells).map(|i| i as f64).collect()
            }));
            levels.push(Level::new(coarse));
        }
        let zero = vec![0.0; grid.len];
        Self {
            levels,
            r: zero.clone(),
            z: zero.clone(),
            p: zero.clone(),
            q: zero,
        }
    }

    /// Takes new couplings: `low(axis, cell)` through low faces and
    /// `anchor(cell)` to a fixed outside pressure.
    pub fn set(
        &mut self,
        low: impl Fn(usize, usize) -> f64 + Sync,
        anchor: impl Fn(usize) -> f64 + Sync,
    ) {
        let first = &mut self.levels[0];
        for d in 0..3 {
            first.grid.fill(&mut first.low[d], |c, _| low(d, c));
        }
        first.grid.fill(&mut first.anchor, |c, _| anchor(c));
        first.set_diagonal();
        for l in 1..self.levels.len() {
            let (fine, coarse) = self.levels.split_at_mut(l);
            let (fine, coarse) = (&fine[l - 1], &mut coarse[0]);
            for values in coarse.low.iter_mut().chain([&mut coarse.anchor]) {
                values.fill(0.0);
            }
            let [nx, ny, nz] = fine.grid.n;
            for k in 1..=nz {
                for j in 1..=ny {
                    for i in 1..=nx {
                        let at = [i, j, k];
                        let c = fine.grid.index(at);
                        let to = coarse.grid.index(at.map(|i| i.div_ceil(2)));
                        coarse.anchor[to] += fine.anchor[c];
                        for d in 0..3 {
                            // An odd cell starts a coarse cell.
                            if at[d] % 2 == 1 {
                                coarse.low[d][to] += COARSE_STIFFNESS * fine.low[d][c];
                            }
                        }
                    }
                }
            }
            coarse.set_diagonal();
        }
    }

    fn precondition(&mut self, level: usize) {
        if level + 1 == self.levels.len() {
            let last = &mut self.levels[level];
            last.x.fill(0.0);
            last.smooth(COARSEST_SWEEPS);
            return;
        }
        self.levels[level].x.fill(0.0);
        self.levels[level].smooth(SWEEPS);
        {
            let (fine, coarse) = self.levels.split_at_mut(level + 1);
            let (fine, coarse) = (&fine[level], &mut coarse[0]);
            coarse.b.fill(0.0);
            let [nx, ny, nz] = fine.grid.n;
            for k in 1..=nz {
                for j in 1..=ny {
                    for i in 1..=nx {
                        let c = fine.grid.index([i, j, k]);
                        if fine.diagonal[c] > 0.0 {
                            let to =
                                coarse
                                    .grid
                                    .index([i.div_ceil(2), j.div_ceil(2), k.div_ceil(2)]);
                            coarse.b[to] += fine.b[c] + fine.neighbours(&fine.x, c)
                                - fine.diagonal[c] * fine.x[c];
                        }
                    }
                }
            }
        }
        self.precondition(level + 1);
        {
            let (fine, coarse) = self.levels.split_at_mut(level + 1);
            let (fine, coarse) = (&mut fine[level], &coarse[0]);
            let mut x = std::mem::take(&mut fine.x);
            let layer = fine.grid.stride[2];
            let diagonal = &fine.diagonal;
            let mut add = std::mem::take(&mut fine.work);
            fine.grid.fill(&mut add, |c, at| {
                if diagonal[c] > 0.0 {
                    x[c] + coarse.x[coarse.grid.index(at.map(|i| i.div_ceil(2)))]
                } else {
                    0.0
                }
            });
            debug_assert_eq!(add.len() % layer, 0);
            std::mem::swap(&mut x, &mut add);
            fine.x = x;
            fine.work = add;
        }
        self.levels[level].smooth(SWEEPS);
    }

    fn dot(&self, a: &[f64], b: &[f64]) -> f64 {
        self.levels[0].grid.sum(|c, _| a[c] * b[c])
    }

    /// Solves for `x` from zero until the residual falls by `tolerance` or
    /// after `limit` iterations.
    pub fn solve(&mut self, b: &[f64], x: &mut [f64], tolerance: f64, limit: usize) -> usize {
        x.fill(0.0);
        let grid = self.levels[0].grid.clone();
        self.r.copy_from_slice(b);
        let start = self.dot(&self.r, &self.r).sqrt();
        if start == 0.0 {
            return 0;
        }
        let mut rz = 0.0;
        for iteration in 0..limit {
            self.levels[0].b.copy_from_slice(&self.r);
            self.precondition(0);
            self.z.copy_from_slice(&self.levels[0].x);
            let next = self.dot(&self.r, &self.z);
            let beta = if iteration == 0 { 0.0 } else { next / rz };
            rz = next;
            let mut p = std::mem::take(&mut self.q);
            grid.fill(&mut p, |c, _| self.z[c] + beta * self.p[c]);
            self.q = std::mem::replace(&mut self.p, p);
            let mut q = std::mem::take(&mut self.q);
            let first = &self.levels[0];
            grid.fill(&mut q, |c, _| {
                first.diagonal[c] * self.p[c] - first.neighbours(&self.p, c)
            });
            self.q = q;
            let alpha = rz / self.dot(&self.p, &self.q);
            if !alpha.is_finite() {
                return iteration;
            }
            let (p, q) = (&self.p, &self.q);
            let mut moved = std::mem::take(&mut self.z);
            grid.fill(&mut moved, |c, _| x[c] + alpha * p[c]);
            x.copy_from_slice(&moved);
            grid.fill(&mut moved, |c, _| self.r[c] - alpha * q[c]);
            self.r.copy_from_slice(&moved);
            self.z = moved;
            if self.dot(&self.r, &self.r).sqrt() <= tolerance * start {
                return iteration + 1;
            }
        }
        limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_pressure_solve_recovers_a_known_field_around_a_solid() {
        let line = |n: usize| (0..=n).map(|i| i as f64 / n as f64).collect::<Vec<_>>();
        let grid = Grid::new([line(37), line(24), line(18)]);
        let solid =
            |at: [usize; 3]| (12..20).contains(&at[0]) && (8..15).contains(&at[1]) && at[2] < 10;
        let inside = |at: [usize; 3]| (0..3).all(|d| (1..=grid.n[d]).contains(&at[d]));
        let of = |c: usize| {
            [
                c % grid.stride[1],
                c / grid.stride[1] % (grid.n[1] + 2),
                c / grid.stride[2],
            ]
        };
        let low = |d: usize, c: usize| {
            let (at, before) = (of(c), of(c - grid.stride[d]));
            let open = inside(at) && inside(before) && !solid(at) && !solid(before);
            if open { 1.0 + d as f64 } else { 0.0 }
        };
        let anchor = |c: usize| {
            if of(c)[0] == 1 && !solid(of(c)) {
                0.3
            } else {
                0.0
            }
        };
        let mut solver = Solver::new(&grid);
        solver.set(low, anchor);
        let mut exact = vec![0.0; grid.len];
        grid.fill(&mut exact, |_, at| {
            if solid(at) {
                0.0
            } else {
                (at[0] as f64 * 0.21).sin() + 0.1 * (at[1] * at[2]) as f64
            }
        });
        let first = &solver.levels[0];
        let mut b = vec![0.0; grid.len];
        grid.fill(&mut b, |c, _| {
            first.diagonal[c] * exact[c] - first.neighbours(&exact, c)
        });
        let mut x = vec![0.0; grid.len];
        let iterations = solver.solve(&b, &mut x, 1e-10, 200);
        let worst = x
            .iter()
            .zip(&exact)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        assert!(worst < 1e-6 && iterations < 40, "{worst} in {iterations}");
    }
}
