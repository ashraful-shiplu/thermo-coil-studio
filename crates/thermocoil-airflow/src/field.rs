//! The solved flow for drawings: values at the cell centres, sampled between
//! them, cut on a plane and traced along streamlines in that plane.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::grid::Grid;

/// Velocity along X, Y and Z (m/s) and static gauge pressure against the still
/// air outside (Pa) in every cell, as solved.
/// It is written with a project's saved results, so the cabinet sections
/// draw again when the project opens. A field read back is checked first.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "Stored", into = "Stored")]
pub struct Field {
    /// Face positions of each axis, both walls included (m).
    planes: [Vec<f64>; 3],
    /// Centre positions of the cells of each axis (m).
    centres: [Vec<f64>; 3],
    /// X fastest, then Y. `None` inside a solid.
    cells: Vec<Option<[f32; 4]>>,
}

/// The face positions and cell values that a field is written as.
#[derive(Serialize, Deserialize)]
struct Stored {
    planes: [Vec<f64>; 3],
    cells: Vec<Option<[f32; 4]>>,
}

impl From<Field> for Stored {
    fn from(field: Field) -> Self {
        Self {
            planes: field.planes,
            cells: field.cells,
        }
    }
}

impl TryFrom<Stored> for Field {
    type Error = String;

    fn try_from(stored: Stored) -> Result<Self, String> {
        for faces in &stored.planes {
            let rising = faces.windows(2).all(|w| w[0] < w[1]);
            if faces.len() < 2 || !rising || faces.iter().any(|v| !v.is_finite()) {
                return Err("the airflow field has faces that do not rise along an axis".into());
            }
        }
        let count: usize = stored.planes.iter().map(|f| f.len() - 1).product();
        if stored.cells.len() != count {
            return Err(format!(
                "the airflow field has {} cells, not {count}",
                stored.cells.len()
            ));
        }
        if stored
            .cells
            .iter()
            .flatten()
            .flatten()
            .any(|v| !v.is_finite())
        {
            return Err("the airflow field has a value that is not a number".into());
        }
        Ok(Self::from_cells(stored.planes, stored.cells))
    }
}

impl fmt::Debug for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Field")
            .field("cells", &self.counts())
            .field("size", &self.size())
            .finish()
    }
}

impl Field {
    pub(crate) fn new(
        grid: &Grid,
        fluid: &[bool],
        velocity: &[Vec<f64>; 3],
        pressure: &[f64],
        density: f64,
    ) -> Self {
        let mut cells = Vec::with_capacity(grid.cells());
        for k in 1..=grid.n[2] {
            for j in 1..=grid.n[1] {
                for i in 1..=grid.n[0] {
                    let c = grid.index([i, j, k]);
                    cells.push(fluid[c].then(|| {
                        [
                            velocity[0][c] as f32,
                            velocity[1][c] as f32,
                            velocity[2][c] as f32,
                            (density * pressure[c]) as f32,
                        ]
                    }));
                }
            }
        }
        Self::from_cells(
            std::array::from_fn(|d| grid.low[d][1..=grid.n[d] + 1].to_vec()),
            cells,
        )
    }

    /// A field from face positions and cell values, X fastest.
    pub fn from_cells(planes: [Vec<f64>; 3], cells: Vec<Option<[f32; 4]>>) -> Self {
        let centres =
            std::array::from_fn(|d| planes[d].windows(2).map(|w| 0.5 * (w[0] + w[1])).collect());
        let field = Self {
            planes,
            centres,
            cells,
        };
        assert_eq!(field.cells.len(), field.counts().iter().product::<usize>());
        field
    }

    /// Cells along each axis.
    pub fn counts(&self) -> [usize; 3] {
        std::array::from_fn(|d| self.centres[d].len())
    }

    /// Inside width, depth and height (m).
    pub fn size(&self) -> [f64; 3] {
        std::array::from_fn(|d| self.planes[d][self.planes[d].len() - 1])
    }

    pub fn planes(&self) -> &[Vec<f64>; 3] {
        &self.planes
    }

    fn cell(&self, at: [usize; 3]) -> Option<[f32; 4]> {
        let [nx, ny, _] = self.counts();
        self.cells[at[0] + nx * (at[1] + ny * at[2])]
    }

    /// Velocity and pressure at a point, interpolated linearly between the
    /// centres of the air cells around it. `None` inside a solid. Between the
    /// outermost centres and a wall the value of the outer cell holds.
    pub fn sample(&self, point: [f64; 3]) -> Option<[f64; 4]> {
        let containing: [usize; 3] = std::array::from_fn(|d| {
            let faces = &self.planes[d];
            faces[1..faces.len() - 1].partition_point(|face| *face <= point[d])
        });
        let own = self.cell(containing)?;
        // The lower of the two centres around the point, and the share of the
        // upper one.
        let bracket: [(usize, f64); 3] = std::array::from_fn(|d| {
            let centres = &self.centres[d];
            if centres.len() < 2 {
                return (0, 0.0);
            }
            let low = centres
                .partition_point(|c| *c <= point[d])
                .saturating_sub(1)
                .min(centres.len() - 2);
            let share = (point[d] - centres[low]) / (centres[low + 1] - centres[low]);
            (low, share.clamp(0.0, 1.0))
        });
        let (mut sum, mut weights) = ([0.0; 4], 0.0);
        for corner in 0..8 {
            let mut at = [0; 3];
            let mut weight = 1.0;
            for d in 0..3 {
                let upper = corner >> d & 1 == 1;
                let (low, share) = bracket[d];
                at[d] = (low + usize::from(upper)).min(self.centres[d].len() - 1);
                weight *= if upper { share } else { 1.0 - share };
            }
            if weight == 0.0 {
                continue;
            }
            if let Some(value) = self.cell(at) {
                for (s, v) in sum.iter_mut().zip(value) {
                    *s += weight * f64::from(v);
                }
                weights += weight;
            }
        }
        Some(if weights > 1e-9 {
            sum.map(|s| s / weights)
        } else {
            own.map(f64::from)
        })
    }

    /// A plane across axis `normal` at `position`, sampled at most `step`
    /// apart. The drawing's axes are the other two in rising order, except
    /// that height is always up.
    pub fn slice(&self, normal: usize, position: f64, step: f64) -> Slice {
        let axes = match normal {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        };
        let size = self.size();
        let extent = axes.map(|d| size[d]);
        let points = extent.map(|e| ((e / step).ceil() as usize).max(1) + 1);
        let mut values = Vec::with_capacity(points[0] * points[1]);
        for j in 0..points[1] {
            for i in 0..points[0] {
                let mut point = [0.0; 3];
                point[axes[0]] = extent[0] * i as f64 / (points[0] - 1) as f64;
                point[axes[1]] = extent[1] * j as f64 / (points[1] - 1) as f64;
                point[normal] = position.clamp(0.0, size[normal]);
                values.push(self.sample(point).map(|v| {
                    [
                        v[axes[0]] as f32,
                        v[axes[1]] as f32,
                        v[normal] as f32,
                        v[3] as f32,
                    ]
                }));
            }
        }
        Slice {
            axes: [axes[0], axes[1], normal],
            position,
            size: extent,
            points,
            values,
        }
    }
}

/// Velocity and pressure on a plane of the box, at evenly spaced points that
/// include its edges.
#[derive(Debug, Clone)]
pub struct Slice {
    /// Box axes to the right and up in the drawing, and the one across it.
    pub axes: [usize; 3],
    pub position: f64,
    pub size: [f64; 2],
    pub points: [usize; 2],
    /// Velocity to the right, up and across the plane (m/s) and gauge static
    /// pressure (Pa), the right-hand axis varying fastest. `None` in a solid.
    pub values: Vec<Option<[f32; 4]>>,
}

/// A streamline in a plane, as points in the drawing's axes (m).
pub type Streamline = Vec<[f64; 2]>;

impl Slice {
    fn spacing(&self) -> [f64; 2] {
        std::array::from_fn(|n| self.size[n] / (self.points[n] - 1).max(1) as f64)
    }

    /// The value at a point of the plane, interpolated between the samples.
    /// `None` outside the plane or where the nearest sample lies in a solid.
    pub fn at(&self, point: [f64; 2]) -> Option<[f64; 4]> {
        let spacing = self.spacing();
        let mut low = [0; 2];
        let mut share = [0.0; 2];
        for n in 0..2 {
            if !(0.0..=self.size[n]).contains(&point[n]) {
                return None;
            }
            let place = point[n] / spacing[n];
            low[n] = (place as usize).min(self.points[n].saturating_sub(2));
            share[n] = (place - low[n] as f64).clamp(0.0, 1.0);
        }
        let value = |i: usize, j: usize| {
            let i = i.min(self.points[0] - 1);
            let j = j.min(self.points[1] - 1);
            self.values[j * self.points[0] + i]
        };
        let nearest = [0, 1].map(|n| low[n] + usize::from(share[n] > 0.5));
        value(nearest[0], nearest[1])?;
        let (mut sum, mut weights) = ([0.0; 4], 0.0);
        for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let weight = (if di == 1 { share[0] } else { 1.0 - share[0] })
                * (if dj == 1 { share[1] } else { 1.0 - share[1] });
            if let Some(v) = value(low[0] + di, low[1] + dj) {
                for (s, v) in sum.iter_mut().zip(v) {
                    *s += weight * f64::from(v);
                }
                weights += weight;
            }
        }
        (weights > 1e-12).then(|| sum.map(|s| s / weights))
    }

    /// Streamlines of the velocity in the plane, about `separation` apart,
    /// started from an even grid of seeds and followed both ways. A line
    /// stops at a solid, at the edge, where the air in the plane almost stops,
    /// when it comes within half the separation of another line, or when it
    /// closes on itself.
    pub fn streamlines(&self, separation: f64) -> Vec<Streamline> {
        let spacing = self.spacing();
        let step = 0.25 * spacing[0].min(spacing[1]).min(0.2 * separation);
        let slowest = 1e-3 * self.typical_speed();
        let test = 0.5 * separation;
        let mut taken = Taken::new(self.size, test);
        let direction = |p: [f64; 2]| -> Option<[f64; 2]> {
            let v = self.at(p)?;
            let speed = v[0].hypot(v[1]);
            (speed > slowest).then(|| [v[0] / speed, v[1] / speed])
        };
        let mut lines = Vec::new();
        let seeds = self
            .size
            .map(|s| ((s / separation).floor() as usize).max(1));
        let max_steps = (4.0 * (self.size[0] + self.size[1]) / step) as usize;
        for sj in 0..seeds[1] {
            for si in 0..seeds[0] {
                let seed = [
                    self.size[0] * (si as f64 + 0.5) / seeds[0] as f64,
                    self.size[1] * (sj as f64 + 0.5) / seeds[1] as f64,
                ];
                let id = lines.len() + 1;
                if taken.near(seed, 0.99 * separation, id) || direction(seed).is_none() {
                    continue;
                }
                let mut halves: [Vec<[f64; 2]>; 2] = [Vec::new(), Vec::new()];
                let mut closed = false;
                for (half, sign) in halves.iter_mut().zip([1.0, -1.0]) {
                    if closed {
                        break;
                    }
                    let mut p = seed;
                    let mut travelled = 0.0;
                    for _ in 0..max_steps {
                        // Midpoint (second-order Runge–Kutta) step.
                        let Some(a) = direction(p) else { break };
                        let mid = [
                            p[0] + 0.5 * sign * step * a[0],
                            p[1] + 0.5 * sign * step * a[1],
                        ];
                        let Some(b) = direction(mid) else { break };
                        let next = [p[0] + sign * step * b[0], p[1] + sign * step * b[1]];
                        if self.at(next).is_none() || taken.near(next, test, id) {
                            break;
                        }
                        travelled += step;
                        // Back at the seed after a loop: a closed line.
                        closed = travelled > 2.0 * separation
                            && (next[0] - seed[0]).hypot(next[1] - seed[1]) < step;
                        p = if closed { seed } else { next };
                        half.push(p);
                        if closed {
                            break;
                        }
                    }
                }
                let [forward, backward] = halves;
                let mut line: Vec<[f64; 2]> = backward.into_iter().rev().collect();
                line.push(seed);
                line.extend(forward);
                let length = step * (line.len() - 1) as f64;
                if length < 0.5 * separation {
                    continue;
                }
                for p in &line {
                    taken.add(*p, id);
                }
                lines.push(line);
            }
        }
        lines
    }

    /// Mean speed in the plane over the samples in air.
    fn typical_speed(&self) -> f64 {
        let (sum, count) = self.values.iter().flatten().fold((0.0, 0.0), |(s, n), v| {
            (s + f64::from(v[0]).hypot(f64::from(v[1])), n + 1.0)
        });
        if count > 0.0 { sum / count } else { 0.0 }
    }
}

/// Points of the finished streamlines in square bins, for distance tests.
struct Taken {
    bin: f64,
    counts: [usize; 2],
    points: Vec<Vec<(usize, [f64; 2])>>,
}

impl Taken {
    fn new(size: [f64; 2], bin: f64) -> Self {
        let counts = size.map(|s| ((s / bin).ceil() as usize).max(1));
        Self {
            bin,
            counts,
            points: vec![Vec::new(); counts[0] * counts[1]],
        }
    }

    fn place(&self, p: [f64; 2]) -> [usize; 2] {
        std::array::from_fn(|n| ((p[n] / self.bin).max(0.0) as usize).min(self.counts[n] - 1))
    }

    fn add(&mut self, p: [f64; 2], line: usize) {
        let [i, j] = self.place(p);
        self.points[j * self.counts[0] + i].push((line, p));
    }

    /// Whether a point of another line than `own` lies within `radius`.
    fn near(&self, p: [f64; 2], radius: f64, own: usize) -> bool {
        let reach = (radius / self.bin).ceil() as usize;
        let [ci, cj] = self.place(p);
        for j in cj.saturating_sub(reach)..=(cj + reach).min(self.counts[1] - 1) {
            for i in ci.saturating_sub(reach)..=(ci + reach).min(self.counts[0] - 1) {
                let close = self.points[j * self.counts[0] + i]
                    .iter()
                    .any(|(line, q)| *line != own && (p[0] - q[0]).hypot(p[1] - q[1]) < radius);
                if close {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(length: f64, n: usize) -> Vec<f64> {
        (0..=n).map(|i| length * i as f64 / n as f64).collect()
    }

    /// A field whose values are `value` at the cell centres.
    fn field(n: [usize; 3], value: impl Fn([f64; 3]) -> Option<[f32; 4]>) -> Field {
        let planes = [line(1.0, n[0]), line(0.8, n[1]), line(0.6, n[2])];
        let centre = |d: usize, i: usize| 0.5 * (planes[d][i] + planes[d][i + 1]);
        let mut cells = Vec::new();
        for k in 0..n[2] {
            for j in 0..n[1] {
                for i in 0..n[0] {
                    cells.push(value([centre(0, i), centre(1, j), centre(2, k)]));
                }
            }
        }
        Field::from_cells(planes, cells)
    }

    #[test]
    fn analytical_a_stored_field_reads_back_and_a_damaged_one_is_refused() {
        let f = field([3, 2, 2], |p| {
            (p[0] < 0.6).then_some([p[0] as f32, 0.5, -0.25, 3.0])
        });
        let stored = Stored::from(f.clone());
        let back = Field::try_from(stored).unwrap();
        assert_eq!(back.counts(), f.counts());
        assert_eq!(back.cells, f.cells);
        assert_eq!(back.centres, f.centres);

        let short = Stored {
            planes: f.planes.clone(),
            cells: f.cells[1..].to_vec(),
        };
        assert!(
            Field::try_from(short)
                .unwrap_err()
                .contains("11 cells, not 12")
        );
        let mut falling = Stored::from(f.clone());
        falling.planes[1] = vec![0.0, 0.5, 0.4];
        assert!(Field::try_from(falling).is_err());
        let mut flat = Stored::from(f.clone());
        flat.planes[2] = vec![0.0];
        assert!(Field::try_from(flat).is_err());
        let mut infinite = Stored::from(f);
        infinite.cells[0] = Some([f32::INFINITY, 0.0, 0.0, 0.0]);
        assert!(Field::try_from(infinite).is_err());
    }

    #[test]
    fn analytical_sampling_reproduces_a_linear_field_between_centres() {
        let linear = |p: [f64; 3]| {
            [
                1.0 + 2.0 * p[0] - p[1],
                0.5 * p[2],
                -3.0 + p[0] + p[1] + p[2],
                -12.0 + 4.0 * p[2],
            ]
        };
        let f = field([10, 8, 6], |p| Some(linear(p).map(|v| v as f32)));
        for point in [[0.37, 0.41, 0.22], [0.06, 0.06, 0.06], [0.93, 0.7, 0.53]] {
            let got = f.sample(point).unwrap();
            for (a, b) in got.iter().zip(linear(point)) {
                assert!((a - b).abs() < 1e-5, "{point:?}: {got:?}");
            }
        }
        // Between the outermost centre and the wall the outer cell holds.
        let edge = f.sample([0.0, 0.3, 0.3]).unwrap();
        let centre = f.sample([0.05, 0.3, 0.3]).unwrap();
        assert!((edge[0] - centre[0]).abs() < 1e-6);
    }

    #[test]
    fn analytical_solids_are_left_out_of_samples_and_slices() {
        // A solid block where x > 0.5 and z < 0.3; the air carries u = 1.
        let f = field([10, 8, 6], |p| {
            (p[0] < 0.5 || p[2] > 0.3).then_some([1.0, 0.0, 0.0, -5.0])
        });
        assert!(f.sample([0.75, 0.4, 0.1]).is_none());
        // Next to the block only air cells count, so the value stays exact.
        let near = f.sample([0.49, 0.4, 0.29]).unwrap();
        assert!((near[0] - 1.0).abs() < 1e-12 && (near[3] + 5.0).abs() < 1e-12);
        let cut = f.slice(1, 0.4, 0.05);
        assert_eq!(cut.axes, [0, 2, 1]);
        assert_eq!(cut.points, [21, 13]);
        assert!(cut.at([0.8, 0.1]).is_none());
        assert!(cut.at([0.2, 0.1]).is_some());
    }

    /// A slice whose in-plane velocity is `velocity(point)`.
    fn plane(velocity: impl Fn([f64; 2]) -> [f64; 2]) -> Slice {
        let points = [81, 81];
        let size = [2.0, 2.0];
        let mut values = Vec::new();
        for j in 0..points[1] {
            for i in 0..points[0] {
                let p = [
                    size[0] * i as f64 / 80.0 - 1.0,
                    size[1] * j as f64 / 80.0 - 1.0,
                ];
                let v = velocity(p);
                values.push(Some([v[0] as f32, v[1] as f32, 0.0, 0.0]));
            }
        }
        Slice {
            axes: [0, 1, 2],
            position: 0.0,
            size,
            points,
            values,
        }
    }

    #[test]
    fn analytical_streamlines_of_a_uniform_flow_are_straight_and_spaced() {
        let lines = plane(|_| [2.0, 0.0]).streamlines(0.2);
        assert!(lines.len() >= 9, "{}", lines.len());
        let mut heights: Vec<f64> = lines
            .iter()
            .map(|line| {
                let y = line[0][1];
                assert!(line.iter().all(|p| (p[1] - y).abs() < 1e-9));
                // Each reaches across the plane.
                assert!(line[0][0] < 0.02 && line[line.len() - 1][0] > 1.98);
                y
            })
            .collect();
        heights.sort_by(f64::total_cmp);
        assert!(heights.windows(2).all(|w| w[1] - w[0] > 0.099));
    }

    #[test]
    fn analytical_streamlines_of_a_solid_rotation_are_closed_circles() {
        // u = (−y, x) about the middle of the plane.
        let lines = plane(|p| [-p[1], p[0]]).streamlines(0.25);
        let mut closed = 0;
        for line in &lines {
            let radius = |p: &[f64; 2]| (p[0] - 1.0).hypot(p[1] - 1.0);
            let r = radius(&line[0]);
            let worst = line
                .iter()
                .map(|p| (radius(p) / r - 1.0).abs())
                .fold(0.0, f64::max);
            assert!(worst < 2e-3, "radius {r} drifts by {worst}");
            // Every circle that fits in the plane closes.
            if r < 0.95 {
                let (first, last) = (line[0], line[line.len() - 1]);
                assert!((first[0] - last[0]).hypot(first[1] - last[1]) < 0.01);
                closed += 1;
            }
        }
        assert!(closed >= 2, "{closed} closed of {}", lines.len());
    }
}
