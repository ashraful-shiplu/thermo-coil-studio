use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    model::{Project, RatingModel},
    positive,
};

use super::{
    Dataset, Evaluation, Observation, Prepared, Providers, Quantity, Tolerance, ValidationReport,
    checked_tolerances, identity, required, statistics::Moments,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Factor {
    PrescribedAirFilm,
    SerialRoundBendLoss,
}

impl Factor {
    pub const fn target(self) -> Quantity {
        match self {
            Self::PrescribedAirFilm => Quantity::HeatToAirW,
            Self::SerialRoundBendLoss => Quantity::TubePressureLossPa,
        }
    }

    fn baseline(self, p: &Project) -> Result<f64> {
        match self {
            Self::PrescribedAirFilm if p.setup.airside_model.is_prescribed() => {
                Ok(p.setup.air_film_w_m2k)
            }
            Self::SerialRoundBendLoss
                if p.setup.model == RatingModel::DrySinglePhase
                    && p.circuit_layout.is_none()
                    && p.air_face_map.is_none()
                    && (p.geometry.rows > 1 || p.geometry.tubes_per_row > 1)
                    && p.setup.bend_loss_k > 0.0 =>
            {
                Ok(p.setup.bend_loss_k)
            }
            _ => Err(Error::Unsupported(format!(
                "{self:?} does not apply to project {}",
                p.name
            ))),
        }
    }

    pub fn apply(self, p: &mut Project, factor: f64) -> Result<()> {
        positive("calibration multiplier", factor)?;
        let adjusted = self.baseline(p)? * factor;
        positive("adjusted calibration input", adjusted)?;
        match self {
            Self::PrescribedAirFilm => p.setup.air_film_w_m2k = adjusted,
            Self::SerialRoundBendLoss => p.setup.bend_loss_k = adjusted,
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibration {
    pub factor: Factor,
    pub lower: f64,
    pub upper: f64,
    pub bounds_basis: String,
    pub multiplier_tolerance: f64,
    pub uncertainty_weighted: bool,
    #[serde(default)]
    pub tolerances: Vec<Tolerance>,
}

#[derive(Debug, Serialize)]
pub struct Trial {
    pub multiplier: f64,
    /// SI RMSE, or dimensionless RMSE of the standardized residuals when weighted.
    pub objective_rmse: f64,
}

#[derive(Debug, Serialize)]
pub struct CalibrationReport {
    pub settings: Calibration,
    pub target: Quantity,
    pub baseline_multiplier: f64,
    pub fitted_multiplier: f64,
    pub at_bound: bool,
    pub effective_bracket_width: f64,
    pub trials: Vec<Trial>,
    pub calibration_baseline: ValidationReport,
    pub calibration_fitted: ValidationReport,
    pub independent_baseline: ValidationReport,
    pub independent_fitted: ValidationReport,
}

pub fn calibrate(
    training: &Dataset,
    independent: &Dataset,
    settings: &Calibration,
    mut resolve: impl FnMut(&Project) -> Result<Providers>,
    cancelled: &AtomicBool,
) -> Result<CalibrationReport> {
    training.validate()?;
    independent.validate()?;
    let bands = checked_tolerances(&settings.tolerances)?;
    let target = settings.factor.target();
    let observations = checked_fit(training, independent, settings)?;
    let training = Prepared::new(training, &mut resolve, cancelled)?;
    let mut trials = Vec::new();
    let outcome = minimize(settings, |scale| {
        let mut errors = Moments::default();
        for &(i, o) in &observations {
            let case = &training.dataset.cases[i];
            let mut p = case.project.clone();
            settings.factor.apply(&mut p, scale)?;
            let rating = training.run(i, &p).map_err(|e| match e {
                Error::Cancelled => e,
                other => Error::Numerical(format!(
                    "calibration test {} at multiplier {scale:.8}: {other}",
                    case.id
                )),
            })?;
            let estimate = target.prediction(&rating).ok_or_else(|| {
                Error::Numerical(format!("{} prediction unavailable", target.key()))
            })?;
            let uncertainty = if settings.uncertainty_weighted {
                o.standard_uncertainty.expect("checked")
            } else {
                1.0
            };
            let error = (estimate - o.measured) / uncertainty;
            if !error.is_finite() {
                return Err(Error::Numerical(format!(
                    "calibration residual is outside numeric range at test {}",
                    case.id
                )));
            }
            errors.add(error);
        }
        let score = errors.rmse().expect("calibration observations checked");
        trials.push(Trial {
            multiplier: scale,
            objective_rmse: score,
        });
        Ok(score)
    })?;
    // The independent campaign first enters the prediction path after the fit is fixed.
    let independent = Prepared::new(independent, resolve, cancelled)?;
    let fitted = Evaluation::Calibrated(settings.factor, outcome.multiplier);
    Ok(CalibrationReport {
        settings: settings.clone(),
        target,
        baseline_multiplier: 1.0,
        fitted_multiplier: outcome.multiplier,
        at_bound: (outcome.multiplier - settings.lower).min(settings.upper - outcome.multiplier)
            <= settings.multiplier_tolerance,
        effective_bracket_width: outcome.width,
        trials,
        calibration_baseline: training.report(Evaluation::Baseline, &bands)?,
        calibration_fitted: training.report(fitted, &bands)?,
        independent_baseline: independent.report(Evaluation::Baseline, &bands)?,
        independent_fitted: independent.report(fitted, &bands)?,
    })
}

fn checked_fit(
    training: &Dataset,
    independent: &Dataset,
    settings: &Calibration,
) -> Result<Vec<(usize, Observation)>> {
    if identity(&training.campaign.id) == identity(&independent.campaign.id)
        || training.campaign.evidence != independent.campaign.evidence
    {
        return Err(Error::Input("calibration and independent validation require distinct campaigns of the same evidence class".into()));
    }
    if identity(&training.campaign.source) == identity(&independent.campaign.source) {
        let records: std::collections::HashSet<_> = training
            .cases
            .iter()
            .map(|case| identity(&case.source_record))
            .collect();
        if independent
            .cases
            .iter()
            .any(|c| records.contains(&identity(&c.source_record)))
        {
            return Err(Error::Input(
                "a source record occurs in both campaigns".into(),
            ));
        }
    }
    required(
        "physical or metrological basis for multiplier bounds",
        &settings.bounds_basis,
    )?;
    positive("lower multiplier", settings.lower)?;
    positive("upper multiplier", settings.upper)?;
    positive("multiplier tolerance", settings.multiplier_tolerance)?;
    let width = settings.upper - settings.lower;
    if settings.lower > 1.0
        || settings.upper < 1.0
        || settings.multiplier_tolerance >= width / 8.0
        || settings.multiplier_tolerance < 1e-8 * settings.upper
    {
        return Err(Error::Input("bounds must enclose 1, and multiplier tolerance must be at least 1e-8 times the upper bound and below one eighth of the span".into()));
    }
    let collect = |dataset: &Dataset| -> Result<Vec<_>> {
        let mut points = Vec::new();
        for (i, case) in dataset.cases.iter().enumerate() {
            settings.factor.baseline(&case.project)?;
            for &o in &case.observations {
                if o.metric == settings.factor.target() {
                    points.push((i, o));
                }
            }
        }
        Ok(points)
    };
    let points = collect(training)?;
    if points.len() < 2
        || collect(independent)?.is_empty()
        || (settings.uncertainty_weighted
            && points.iter().any(|p| p.1.standard_uncertainty.is_none()))
    {
        return Err(Error::Input("fit needs two calibration targets, one independent target and standard uncertainties on every weighted calibration target".into()));
    }
    Ok(points)
}

struct Minimum {
    multiplier: f64,
    width: f64,
}

fn minimize(s: &Calibration, mut objective: impl FnMut(f64) -> Result<f64>) -> Result<Minimum> {
    // A coarse scan includes both bounds and the unity reference. Refine the
    // neighborhood of the best sampled point with reusable golden-section trials.
    let mut grid: Vec<_> = (0..=8)
        .map(|i| s.lower + (s.upper - s.lower) * (f64::from(i) / 8.0))
        .collect();
    grid[8] = s.upper;
    grid.push(1.0);
    grid.sort_unstable_by(f64::total_cmp);
    grid.dedup();
    let scores: Vec<_> = grid
        .iter()
        .copied()
        .map(&mut objective)
        .collect::<Result<_>>()?;
    let best = (0..grid.len())
        .min_by(|&a, &b| scores[a].total_cmp(&scores[b]))
        .expect("scan contains endpoints");
    let maximum = scores.iter().copied().fold(0.0, f64::max);
    if maximum - scores[best] <= maximum * 64.0 * f64::EPSILON {
        return Err(Error::Numerical(
            "calibration objective is flat across the supplied bounds".into(),
        ));
    }
    let mut choice = (grid[best], scores[best]);
    let mut left = grid[best.saturating_sub(1)];
    let mut right = grid[(best + 1).min(grid.len() - 1)];
    const GOLDEN: f64 = 0.618_033_988_749_894_9;
    let mut a = right - (right - left) * GOLDEN;
    let mut b = left + (right - left) * GOLDEN;
    let mut sample = |x| {
        let value = objective(x)?;
        if value < choice.1 {
            choice = (x, value);
        }
        Ok(value)
    };
    let mut ya = sample(a)?;
    let mut yb = sample(b)?;
    while right - left > s.multiplier_tolerance {
        if ya <= yb {
            (right, b, yb) = (b, a, ya);
            a = right - (right - left) * GOLDEN;
            ya = sample(a)?;
        } else {
            (left, a, ya) = (a, b, yb);
            b = left + (right - left) * GOLDEN;
            yb = sample(b)?;
        }
    }
    Ok(Minimum {
        multiplier: choice.0,
        width: right - left,
    })
}
