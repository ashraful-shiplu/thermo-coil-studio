use super::{BranchRating, Error, Network, Result};

pub(super) fn solve(network: &mut Network<'_, '_>) -> Result<(Vec<f64>, u32)> {
    if network.shared.streams.len() == 1 {
        return Ok((vec![1.0], 0));
    }
    let initial = network.initial_fractions()?;
    let tolerance = network.balance_tol;
    let inlet_pressure = network.shared.inlet.pressure_pa.0;
    let network = std::cell::RefCell::new(network);
    // One unknown flow per supply stream. Equal stream pressures balance the
    // circuit outlets and both inlets of every tee.
    solve_fractions_prefetching(
        initial,
        inlet_pressure,
        Tolerance::exact(tolerance),
        |trial, pressures| {
            let mut network = network.borrow_mut();
            match trial {
                Trial::Split(fractions) => {
                    network.evaluate(fractions, None)?;
                    network.stream_pressures(pressures)
                }
                Trial::Column { base, fractions } => {
                    network.column_pressures(base, fractions, pressures)
                }
            }
        },
        |base, columns| network.borrow_mut().prefetch(base, columns),
    )
    .map(|balanced| (balanced.fractions, balanced.iterations))
}

/// A flow split to rate.
#[derive(Clone, Copy)]
enum Trial<'a> {
    /// A split that may be accepted.
    Split(&'a [f64]),
    /// The split `base` with one stream perturbed, which only sets a column of
    /// the Jacobian.
    Column {
        base: &'a [f64],
        fractions: &'a [f64],
    },
}

impl<'a> Trial<'a> {
    fn fractions(self) -> &'a [f64] {
        match self {
            Self::Split(fractions) | Self::Column { fractions, .. } => fractions,
        }
    }
}

/// An accepted flow split and how closely its outlet pressures agree.
#[derive(Debug, Clone)]
pub(crate) struct Balanced {
    pub fractions: Vec<f64>,
    pub iterations: u32,
    /// Highest less lowest outlet pressure of the accepted split (Pa).
    pub spread_pa: f64,
    /// The spread that the accepted split had to meet (Pa).
    pub criterion_pa: f64,
    /// Accepted on `stalled_share` of the drop, because no step narrowed the
    /// spread to the pressure tolerance.
    pub stalled: bool,
}

/// How close the outlet pressures of parallel streams must come.
#[derive(Clone, Copy)]
pub(crate) struct Tolerance {
    pub pressure_pa: f64,
    /// Share of the pressure drop accepted once no step brings the pressures
    /// closer. It is for friction laws that step between flow regimes, where an
    /// exact balance may not exist.
    pub stalled_share: f64,
}

impl Tolerance {
    pub(crate) const fn exact(pressure_pa: f64) -> Self {
        Self {
            pressure_pa,
            stalled_share: 0.0,
        }
    }
}

/// Flow perturbation of the Jacobian, and a wider one that averages over the
/// steps of a friction law.
const FLOW_STEP: f64 = 1e-4;
const WIDE_FLOW_STEP: f64 = 1e-2;

pub(crate) fn solve_fractions(
    fractions: Vec<f64>,
    inlet_pressure: f64,
    tolerance: Tolerance,
    evaluate: impl FnMut(&[f64], &mut [f64]) -> Result<()>,
) -> Result<(Vec<f64>, u32)> {
    solve_fractions_reporting(fractions, inlet_pressure, tolerance, evaluate)
        .map(|balanced| (balanced.fractions, balanced.iterations))
}

/// As [`solve_fractions`], with the spread achieved and the criterion met.
pub(crate) fn solve_fractions_reporting(
    fractions: Vec<f64>,
    inlet_pressure: f64,
    tolerance: Tolerance,
    mut evaluate: impl FnMut(&[f64], &mut [f64]) -> Result<()>,
) -> Result<Balanced> {
    solve_fractions_prefetching(
        fractions,
        inlet_pressure,
        tolerance,
        |trial, pressures| evaluate(trial.fractions(), pressures),
        |_, _| {},
    )
}

/// Newton balance of the outlet pressures. Before each finite-difference
/// Jacobian, `prefetch` receives the current split and every column's trial
/// point, so an evaluator can rate them together; `evaluate` then rates each
/// column in order. Only a split that `evaluate` rates in full is accepted.
fn solve_fractions_prefetching(
    mut fractions: Vec<f64>,
    inlet_pressure: f64,
    tolerance: Tolerance,
    mut evaluate: impl FnMut(Trial<'_>, &mut [f64]) -> Result<()>,
    mut prefetch: impl FnMut(&[f64], &[Vec<f64>]),
) -> Result<Balanced> {
    let mut evaluate_checked = |point: Trial<'_>, pressures: &mut [f64]| -> Result<()> {
        pressures.fill(f64::NAN);
        evaluate(point, pressures)?;
        if pressures.iter().any(|p| !p.is_finite() || *p <= 0.0) {
            return Err(Error::Numerical(
                "a flow-balancing trial returned an invalid absolute outlet pressure".into(),
            ));
        }
        Ok(())
    };
    let unknowns = fractions.len() - 1;
    if unknowns == 0 {
        return Ok(Balanced {
            fractions: vec![1.0],
            iterations: 0,
            spread_pa: 0.0,
            criterion_pa: tolerance.pressure_pa,
            stalled: false,
        });
    }
    let mut pressures = vec![0.0; fractions.len()];
    evaluate_checked(Trial::Split(&fractions), &mut pressures)?;
    let mut spread = span(pressures.iter().copied());
    let mut balanced = pressures.clone();
    let mut flow_step = FLOW_STEP;
    for iteration in 0..=20 {
        let drop = (inlet_pressure - balanced[unknowns]).abs();
        let exact = tolerance.pressure_pa + 1e-8 * drop;
        let stalled = tolerance.stalled_share * drop;
        // Copies of this iteration's spread and criteria.
        let accept = move |fractions: &[f64], stalled_on: bool| Balanced {
            fractions: fractions.to_vec(),
            iterations: iteration,
            spread_pa: spread,
            criterion_pa: if stalled_on { stalled } else { exact },
            stalled: stalled_on,
        };
        if spread <= exact {
            return Ok(accept(&fractions, false));
        }
        let close_enough = spread <= stalled;
        if iteration == 20 {
            if close_enough {
                return Ok(accept(&fractions, true));
            }
            break;
        }
        let residual = pressure_differences(&balanced);
        let mut jacobian = vec![vec![0.0; unknowns]; unknowns];
        let mut trial = fractions.clone();
        let step = |column: usize| (flow_step * fractions[column]).min(0.1 * fractions[unknowns]);
        let columns: Vec<Vec<f64>> = (0..unknowns)
            .map(|column| {
                let mut point = fractions.clone();
                point[column] += step(column);
                point[unknowns] -= step(column);
                point
            })
            .collect();
        prefetch(&fractions, &columns);
        for column in 0..unknowns {
            let step = step(column);
            let perturb = |point: &mut [f64], step| {
                point[column] = fractions[column] + step;
                point[unknowns] = fractions[unknowns] - step;
            };
            perturb(&mut trial, step);
            let base = &fractions[..];
            let column_trial = Trial::Column {
                base,
                fractions: &trial,
            };
            let signed_step = match evaluate_checked(column_trial, &mut pressures) {
                Ok(_) => step,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(_) => {
                    perturb(&mut trial, -step);
                    let column_trial = Trial::Column {
                        base,
                        fractions: &trial,
                    };
                    evaluate_checked(column_trial, &mut pressures)?;
                    -step
                }
            };
            for (row, next) in pressure_differences(&pressures).into_iter().enumerate() {
                jacobian[row][column] = (next - residual[row]) / signed_step;
            }
            perturb(&mut trial, 0.0);
        }
        let mut direction = linear_solve(jacobian, residual.into_iter().map(|r| -r).collect())?;
        direction.push(-direction.iter().sum::<f64>());
        let mut damping = fractions
            .iter()
            .zip(&direction)
            .filter(|(_, delta)| **delta < 0.0)
            .map(|(f, delta)| -0.8 * f / delta)
            .fold(1.0, f64::min);
        let mut accepted = false;
        // The last rejected trial's error, which names the limiting circuit.
        let mut blocked = None;
        for _ in 0..14 {
            for ((next, current), delta) in trial.iter_mut().zip(&fractions).zip(&direction) {
                *next = current + damping * delta;
            }
            trial[unknowns] = 1.0 - trial[..unknowns].iter().sum::<f64>();
            if trial.iter().all(|f| f.is_finite() && *f > 0.0) {
                match evaluate_checked(Trial::Split(&trial), &mut pressures) {
                    Ok(_) => {
                        let next = span(pressures.iter().copied());
                        if next < spread {
                            fractions.copy_from_slice(&trial);
                            balanced.copy_from_slice(&pressures);
                            spread = next;
                            accepted = true;
                            break;
                        }
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(error) => blocked = Some(error),
                }
            }
            damping *= 0.5;
        }
        if !accepted && tolerance.stalled_share > 0.0 {
            if flow_step < WIDE_FLOW_STEP {
                flow_step = WIDE_FLOW_STEP;
                continue;
            }
            if close_enough {
                return Ok(accept(&fractions, true));
            }
        }
        if !accepted {
            let reason = blocked.map_or_else(String::new, |error| {
                format!(". The last rejected flow split failed: {error}")
            });
            return Err(Error::Numerical(format!(
                "no admissible pressure-balancing step reduced the {spread:.3} Pa outlet spread{reason}"
            )));
        }
    }
    Err(Error::Numerical(format!(
        "parallel circuit balance did not converge. Outlet pressure spread is {spread:.3} Pa"
    )))
}

pub(super) fn pressure_spread(branches: &[BranchRating]) -> f64 {
    span(branches.iter().map(|b| b.fluid_out.pressure_pa.0))
}

pub(crate) fn span(values: impl Iterator<Item = f64>) -> f64 {
    let (lo, hi) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), pressure| {
        (lo.min(pressure), hi.max(pressure))
    });
    hi - lo
}

fn pressure_differences(pressures: &[f64]) -> Vec<f64> {
    let (reference, others) = pressures.split_last().expect("validated layout");
    others.iter().map(|pressure| pressure - reference).collect()
}

fn linear_solve(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> Result<Vec<f64>> {
    let scale = matrix.iter().flatten().map(|v| v.abs()).fold(0.0, f64::max);
    let n = rhs.len();
    for column in 0..n {
        let pivot = (column..n)
            .max_by(|&a, &b| matrix[a][column].abs().total_cmp(&matrix[b][column].abs()))
            .expect("nonempty pivot column");
        let value = matrix[pivot][column];
        if !value.is_finite() || value.abs() <= scale * 1e-12 {
            return Err(Error::Numerical(
                "parallel circuit pressure Jacobian is singular".into(),
            ));
        }
        matrix.swap(column, pivot);
        rhs.swap(column, pivot);
        let (upper, lower) = matrix.split_at_mut(column + 1);
        let pivot_row = &upper[column];
        for (i, row) in lower.iter_mut().enumerate() {
            let factor = row[column] / value;
            for (a, b) in row[column + 1..].iter_mut().zip(&pivot_row[column + 1..]) {
                *a -= factor * b;
            }
            rhs[column + 1 + i] -= factor * rhs[column];
        }
    }
    for i in (0..n).rev() {
        let off_diagonal = matrix[i][i + 1..]
            .iter()
            .zip(&rhs[i + 1..])
            .map(|(a, b)| a * b)
            .sum::<f64>();
        rhs[i] = (rhs[i] - off_diagonal) / matrix[i][i];
    }
    if rhs.iter().any(|x| !x.is_finite()) {
        return Err(Error::Numerical(
            "nonfinite circuit balancing direction".into(),
        ));
    }
    Ok(rhs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_balance_requires_every_trial_pressure_to_be_physical() {
        for invalid in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
            let result = solve_fractions(vec![0.5, 0.5], 1e5, Tolerance::exact(1e-4), |_, p| {
                p.copy_from_slice(&[invalid, 99_000.0]);
                Ok(())
            });
            assert!(matches!(result, Err(Error::Numerical(s)) if s.contains("absolute outlet")));
        }
        let mut trials = 0;
        let result = solve_fractions(vec![0.5, 0.5], 1e5, Tolerance::exact(1e-4), |f, p| {
            trials += 1;
            p[0] = 1e5 - 1e3 * f[0];
            if trials == 1 {
                p[1] = 1e5 - 0.5e3 * f[1];
            }
            Ok(())
        });
        assert!(matches!(result, Err(Error::Numerical(s)) if s.contains("absolute outlet")));
        assert_eq!(trials, 3);
    }

    #[test]
    fn analytical_balance_settles_at_a_step_of_the_friction_law() {
        // The loss of the first stream steps by 5 Pa at its balanced flow.
        let evaluate = |f: &[f64], p: &mut [f64]| {
            let step = if f[0] > 0.5 { 5.0 } else { 0.0 };
            p[0] = 1e5 - 2e3 * f[0] - step;
            p[1] = 1e5 - 2e3 * f[1] - 2.0;
            Ok(())
        };
        let exact = solve_fractions(vec![0.3, 0.7], 1e5, Tolerance::exact(1e-4), evaluate);
        assert!(exact.is_err());
        let tolerance = Tolerance {
            pressure_pa: 1e-4,
            stalled_share: 0.01,
        };
        let balanced = solve_fractions_reporting(vec![0.3, 0.7], 1e5, tolerance, evaluate).unwrap();
        let fractions = &balanced.fractions;
        assert!((fractions[0] - 0.5).abs() < 0.005, "{fractions:?}");
        // Accepted on the share of the drop, and it says so: the spread is
        // above the pressure tolerance but within 1% of the ~1 kPa drop.
        assert!(balanced.stalled);
        assert!(balanced.spread_pa > 1e-4 && balanced.spread_pa <= balanced.criterion_pa);
        let mut p = [0.0; 2];
        evaluate(fractions, &mut p).unwrap();
        assert!((balanced.spread_pa - (p[0] - p[1]).abs()).abs() < 1e-9);
        assert!((balanced.criterion_pa - 0.01 * (1e5 - p[1])).abs() < 1e-9);
        // A smooth law meets the pressure tolerance itself.
        let smooth = |f: &[f64], p: &mut [f64]| {
            p[0] = 1e5 - 2e3 * f[0];
            p[1] = 1e5 - 2e3 * f[1] - 2.0;
            Ok(())
        };
        let exact = solve_fractions_reporting(vec![0.3, 0.7], 1e5, tolerance, smooth).unwrap();
        assert!(!exact.stalled && exact.spread_pa <= exact.criterion_pa);
        assert!(exact.criterion_pa < 1e-4 + 1e-3);
    }
}
