//! Anderson acceleration of the air-row sweeps.
//!
//! A counterflow circuit layout couples every tube row to the air leaving the
//! row before it. Repeated sweeps settle linearly, and a coil with large
//! transfer units needs dozens. Anderson (1965), J. ACM 12, 547–560, combines
//! the last few sweeps so that their residuals cancel.

/// Earlier sweeps kept.
const DEPTH: usize = 4;

/// Memory for one interface state: two numbers in every kept vector.
pub(super) const STATE_BYTES: usize = 2 * size_of::<f64>() * (2 * DEPTH + 8);

/// The interface states of one lane and row: enthalpy (J/kg dry air) and
/// humidity ratio expressed as latent enthalpy, so both share one unit.
#[derive(Default)]
pub(super) struct Mixing {
    /// Changes of the residual and of the sweep result, newest last.
    history: Vec<(Vec<f64>, Vec<f64>)>,
    last: Option<(Vec<f64>, Vec<f64>)>,
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn difference(a: &[f64], b: &[f64]) -> Vec<f64> {
    a.iter().zip(b).map(|(a, b)| a - b).collect()
}

impl Mixing {
    pub(super) fn clear(&mut self) {
        self.history.clear();
        self.last = None;
    }

    /// The next sweep's start from a sweep that took `start` to `result`.
    /// `None` keeps `result`, as plain substitution does.
    pub(super) fn next(&mut self, start: &[f64], result: &[f64]) -> Option<Vec<f64>> {
        let residual = difference(result, start);
        if let Some((last_residual, last_result)) = self.last.take() {
            if self.history.len() == DEPTH {
                self.history.remove(0);
            }
            self.history.push((
                difference(&residual, &last_residual),
                difference(result, &last_result),
            ));
        }
        let weights = self.weights(&residual);
        self.last = Some((residual, result.to_vec()));
        let weights = weights?;
        let mut next = result.to_vec();
        for (weight, (_, change)) in weights.iter().zip(&self.history) {
            for (next, change) in next.iter_mut().zip(change) {
                *next -= weight * change;
            }
        }
        next.iter().all(|v| v.is_finite()).then_some(next)
    }

    /// Least-squares weights of the residual changes, by modified Gram–Schmidt
    /// from the newest. A nearly dependent change gets zero weight.
    fn weights(&self, residual: &[f64]) -> Option<Vec<f64>> {
        let n = self.history.len();
        if n == 0 {
            return None;
        }
        let mut basis: Vec<(usize, Vec<f64>)> = Vec::with_capacity(n);
        let mut upper = vec![[0.0; DEPTH]; n];
        for k in (0..n).rev() {
            let mut column = self.history[k].0.clone();
            let size = dot(&column, &column).sqrt();
            for (row, (_, q)) in basis.iter().enumerate() {
                let projection = dot(q, &column);
                upper[k][row] = projection;
                for (c, q) in column.iter_mut().zip(q) {
                    *c -= projection * q;
                }
            }
            let norm = dot(&column, &column).sqrt();
            if norm <= 1e-6 * size {
                continue;
            }
            upper[k][basis.len()] = norm;
            column.iter_mut().for_each(|c| *c /= norm);
            basis.push((k, column));
        }
        let mut weights = vec![0.0; n];
        for row in (0..basis.len()).rev() {
            let (k, q) = &basis[row];
            let mut right = dot(q, residual);
            for (later, _) in &basis[row + 1..] {
                right -= upper[*later][row] * weights[*later];
            }
            weights[*k] = right / upper[*k][row];
        }
        weights.iter().all(|w| w.is_finite()).then_some(weights)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_linear_coupling_settles_in_a_few_sweeps() {
        // x ← A x + b with a spectral radius of 0.9.
        let sweep = |x: &[f64]| {
            vec![
                0.9 * x[0] + 0.05 * x[1] + 1.0,
                0.6 * x[1] + 0.1 * x[2] - 2.0,
                -0.5 * x[2] + 0.2 * x[0] + 3.0,
            ]
        };
        let mut mixing = Mixing::default();
        let mut x = vec![0.0; 3];
        let mut sweeps = 0;
        loop {
            let g = sweep(&x);
            sweeps += 1;
            let change = difference(&g, &x)
                .iter()
                .fold(0.0_f64, |m, d| m.max(d.abs()));
            if change < 1e-9 {
                break;
            }
            assert!(sweeps < 12, "change {change} after {sweeps} sweeps");
            x = mixing.next(&x, &g).unwrap_or(g);
        }
    }

    #[test]
    fn analytical_settled_sweeps_keep_the_result() {
        let mut mixing = Mixing::default();
        assert!(mixing.next(&[1.0], &[1.0]).is_none());
        // A repeated state has no residual change to learn from.
        assert_eq!(mixing.next(&[1.0], &[1.0]), Some(vec![1.0]));
    }
}
