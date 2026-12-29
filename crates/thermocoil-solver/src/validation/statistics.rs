use std::collections::BTreeMap;

use serde::Serialize;
use thermocoil_core::{Error, Result};

use super::{Comparison, Observation, Quantity, TestResult, Tolerance};

#[derive(Debug, Serialize)]
pub struct Summary {
    pub metric: Quantity,
    /// None denotes all tests, with no grouping by regime or model.
    pub regime: Option<String>,
    pub model: Option<String>,
    pub available: usize,
    pub total: usize,
    pub bias: Option<f64>,
    pub mae: Option<f64>,
    pub rmse: Option<f64>,
    pub maximum_absolute_error: Option<f64>,
    pub percentage_count: usize,
    pub mape_percent: Option<f64>,
    pub tolerance_count: usize,
    pub within_tolerance: usize,
    pub within_tolerance_percent: Option<f64>,
    pub uncertainty_count: usize,
    pub within_standard_uncertainty: usize,
}

pub(super) fn compare(
    o: Observation,
    prediction: Option<f64>,
    band: Option<&Tolerance>,
) -> Result<Comparison> {
    let residual = prediction.map(|p| p - o.measured);
    if residual.is_some_and(|e| !e.is_finite()) {
        return Err(Error::Numerical(format!(
            "{} residual is outside numeric range",
            o.metric.key()
        )));
    }
    let magnitude = o.measured.abs();
    let relative_error = residual
        .filter(|_| magnitude > band.map_or(0.0, |b| b.percentage_floor))
        .map(|error| error / magnitude)
        .filter(|r| r.abs() <= f64::MAX / 100.0);
    let absolute_error = residual.map(f64::abs);
    Ok(Comparison {
        observation: o,
        predicted: prediction,
        error: residual,
        absolute_error,
        relative_error,
        in_tolerance: absolute_error
            .zip(band)
            .map(|(error, b)| error <= b.absolute + b.relative * magnitude),
        in_standard_uncertainty: absolute_error
            .zip(o.standard_uncertainty)
            .map(|(error, u)| error <= u),
    })
}

// Normalize before summing so valid SI residuals never overflow a sum of squares.
#[derive(Default)]
pub(super) struct Moments {
    count: usize,
    scale: f64,
    sum: f64,
    absolute: f64,
    squares: f64,
}

impl Moments {
    pub(super) fn add(&mut self, value: f64) {
        self.count += 1;
        let magnitude = value.abs();
        if magnitude > self.scale {
            let factor = self.scale / magnitude;
            self.sum *= factor;
            self.absolute *= factor;
            self.squares *= factor * factor;
            self.scale = magnitude;
        }
        if self.scale > 0.0 {
            let scaled = value / self.scale;
            self.sum += scaled;
            self.absolute += scaled.abs();
            self.squares += scaled * scaled;
        }
    }

    fn mean(&self, sum: f64) -> Option<f64> {
        (self.count != 0).then(|| (sum / self.count as f64).clamp(-1.0, 1.0) * self.scale)
    }

    pub(super) fn rmse(&self) -> Option<f64> {
        (self.count != 0).then(|| (self.squares / self.count as f64).min(1.0).sqrt() * self.scale)
    }

    pub(super) fn count(&self) -> usize {
        self.count
    }

    pub(super) fn bias(&self) -> Option<f64> {
        self.mean(self.sum)
    }

    pub(super) fn mae(&self) -> Option<f64> {
        self.mean(self.absolute)
    }
}

#[derive(Default)]
struct Group {
    total: usize,
    error: Moments,
    relative: Moments,
    tolerance: [usize; 2],
    uncertainty: [usize; 2],
}

impl Group {
    fn add(&mut self, c: &Comparison) {
        self.total += 1;
        if let Some(error) = c.error {
            self.error.add(error);
        }
        if let Some(relative) = c.relative_error {
            self.relative.add(relative);
        }
        if let Some(pass) = c.in_tolerance {
            self.tolerance[usize::from(pass)] += 1;
        }
        if let Some(pass) = c.in_standard_uncertainty {
            self.uncertainty[usize::from(pass)] += 1;
        }
    }

    fn finish(self, (metric, scope): (Quantity, Option<(String, String)>)) -> Summary {
        let (regime, model) =
            scope.map_or((None, None), |(regime, model)| (Some(regime), Some(model)));
        let tolerance_count = self.tolerance.iter().sum::<usize>();
        Summary {
            metric,
            regime,
            model,
            available: self.error.count,
            total: self.total,
            bias: self.error.mean(self.error.sum),
            mae: self.error.mean(self.error.absolute),
            rmse: self.error.rmse(),
            maximum_absolute_error: (self.error.count > 0).then_some(self.error.scale),
            percentage_count: self.relative.count,
            mape_percent: self
                .relative
                .mean(self.relative.absolute)
                .map(|value| value * 100.0),
            tolerance_count,
            within_tolerance: self.tolerance[1],
            within_tolerance_percent: (tolerance_count > 0)
                .then(|| 100.0 * self.tolerance[1] as f64 / tolerance_count as f64),
            uncertainty_count: self.uncertainty.iter().sum(),
            within_standard_uncertainty: self.uncertainty[1],
        }
    }
}

pub(super) fn summarize(tests: &[TestResult]) -> Vec<Summary> {
    let mut groups = BTreeMap::<_, Group>::new();
    for test in tests {
        let model = format!(
            "{} / {}",
            test.model_version.unwrap_or(test.model),
            test.airside_model
        );
        for c in &test.comparisons {
            groups
                .entry((c.observation.metric, None))
                .or_default()
                .add(c);
            groups
                .entry((
                    c.observation.metric,
                    Some((test.regime.clone(), model.clone())),
                ))
                .or_default()
                .add(c);
        }
    }
    groups
        .into_iter()
        .map(|(key, group)| group.finish(key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_moments_do_not_overflow_extreme_residuals() {
        let mut moments = Moments::default();
        moments.add(f64::MAX);
        moments.add(-f64::MAX);
        assert_eq!(moments.mean(moments.sum), Some(0.0));
        assert_eq!(moments.mean(moments.absolute), Some(f64::MAX));
        assert_eq!(moments.rmse(), Some(f64::MAX));
    }
}
