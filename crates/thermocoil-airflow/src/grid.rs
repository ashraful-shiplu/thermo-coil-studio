//! A Cartesian grid with one layer of ghost cells on every side.

use rayon::prelude::*;

/// Smaller grids are faster on one thread.
const PARALLEL_CELLS: usize = 6000;

/// Cells `1..=n` per axis are inside the box. The low face of cell `i` has the
/// same index as the cell, so face `n + 1` is the high wall.
#[derive(Debug, Clone)]
pub(crate) struct Grid {
    pub n: [usize; 3],
    pub stride: [usize; 3],
    pub len: usize,
    /// Cell widths (m). Ghost cells have no width.
    pub dx: [Vec<f64>; 3],
    /// Distance between the centres of cells `i - 1` and `i` (m).
    pub h: [Vec<f64>; 3],
    /// Position of the low face of cell `i` (m).
    pub low: [Vec<f64>; 3],
}

impl Grid {
    /// `planes` are the rising face positions of each axis, both walls included.
    pub fn new(planes: [Vec<f64>; 3]) -> Self {
        let n: [usize; 3] = std::array::from_fn(|d| planes[d].len() - 1);
        let stride = [1, n[0] + 2, (n[0] + 2) * (n[1] + 2)];
        let dx: [Vec<f64>; 3] = std::array::from_fn(|d| {
            let mut widths = vec![0.0; n[d] + 2];
            for i in 1..=n[d] {
                widths[i] = planes[d][i] - planes[d][i - 1];
            }
            widths
        });
        let h = std::array::from_fn(|d| {
            let mut gaps = vec![0.0; n[d] + 2];
            for i in 1..=n[d] + 1 {
                gaps[i] = 0.5 * (dx[d][i - 1] + dx[d][i]);
            }
            gaps
        });
        let low = std::array::from_fn(|d| {
            let mut low = vec![0.0; n[d] + 2];
            low[1..].copy_from_slice(&planes[d]);
            low
        });
        Self {
            n,
            stride,
            len: stride[2] * (n[2] + 2),
            dx,
            h,
            low,
        }
    }

    pub fn index(&self, at: [usize; 3]) -> usize {
        at[0] + at[1] * self.stride[1] + at[2] * self.stride[2]
    }

    /// The centre of a cell (m).
    pub fn centre(&self, at: [usize; 3]) -> [f64; 3] {
        std::array::from_fn(|d| self.low[d][at[d]] + 0.5 * self.dx[d][at[d]])
    }

    pub fn cells(&self) -> usize {
        self.n.iter().product()
    }

    /// Writes `value(index, [i, j, k])` to every inner cell of `out`, one
    /// horizontal layer per task. The result does not depend on the threads.
    pub fn fill<T: Send>(&self, out: &mut [T], value: impl Fn(usize, [usize; 3]) -> T + Sync) {
        let layer = self.stride[2];
        let write = |(k, out): (usize, &mut [T])| {
            if !(1..=self.n[2]).contains(&k) {
                return;
            }
            for j in 1..=self.n[1] {
                for i in 1..=self.n[0] {
                    let local = i + j * self.stride[1];
                    out[local] = value(local + k * layer, [i, j, k]);
                }
            }
        };
        if self.cells() < PARALLEL_CELLS {
            out.chunks_mut(layer).enumerate().for_each(write);
        } else {
            out.par_chunks_mut(layer).enumerate().for_each(write);
        }
    }

    /// Sum of `value` over the inner cells, in an order that does not depend
    /// on the threads.
    pub fn sum(&self, value: impl Fn(usize, [usize; 3]) -> f64 + Sync) -> f64 {
        let layer = |k: usize| {
            let mut sum = 0.0;
            for j in 1..=self.n[1] {
                for i in 1..=self.n[0] {
                    sum += value(self.index([i, j, k]), [i, j, k]);
                }
            }
            sum
        };
        if self.cells() < PARALLEL_CELLS {
            return (1..=self.n[2]).map(layer).sum();
        }
        let layers: Vec<f64> = (1..=self.n[2]).into_par_iter().map(layer).collect();
        layers.iter().sum()
    }
}

/// Rising face positions over `0..length` with every one of `keys` on a face
/// and no cell wider than `size`. Keys closer together than a third of a cell
/// share one face.
pub(crate) fn planes(length: f64, size: f64, keys: &[f64]) -> Vec<f64> {
    let gap = size / 3.0;
    let mut sorted: Vec<f64> = keys
        .iter()
        .copied()
        .filter(|k| *k > gap && *k < length - gap)
        .collect();
    sorted.sort_by(f64::total_cmp);
    let mut fixed = vec![0.0];
    for key in sorted {
        if key - fixed[fixed.len() - 1] > gap {
            fixed.push(key);
        }
    }
    fixed.push(length);
    let mut planes = vec![0.0];
    for pair in fixed.windows(2) {
        let cells = ((pair[1] - pair[0]) / size - 1e-9).ceil().max(1.0) as usize;
        for i in 1..=cells {
            planes.push(pair[0] + (pair[1] - pair[0]) * i as f64 / cells as f64);
        }
    }
    planes
}

/// The index of the face nearest to `position`, from 1 to `n + 1`.
pub(crate) fn nearest_face(grid: &Grid, axis: usize, position: f64) -> usize {
    (1..=grid.n[axis] + 1)
        .min_by(|a, b| {
            let off = |i: &usize| (grid.low[axis][*i] - position).abs();
            off(a).total_cmp(&off(b))
        })
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_planes_keep_keys_and_limit_the_cell_size() {
        let p = planes(1.0, 0.1, &[0.33, 0.34, 0.9999, 0.71]);
        assert_eq!((p[0], p[p.len() - 1]), (0.0, 1.0));
        assert!(
            p.windows(2)
                .all(|w| w[1] > w[0] && w[1] - w[0] < 0.1 + 1e-9)
        );
        assert!(p.contains(&0.33) && p.contains(&0.71) && !p.contains(&0.34));
        let grid = Grid::new([p.clone(), vec![0.0, 1.0], vec![0.0, 0.5, 1.0]]);
        assert_eq!(grid.cells(), 2 * (p.len() - 1));
        assert!((grid.sum(|_, at| grid.dx[0][at[0]]) - 2.0).abs() < 1e-12);
        assert_eq!(grid.low[0][nearest_face(&grid, 0, 0.35)], 0.33);
    }
}
