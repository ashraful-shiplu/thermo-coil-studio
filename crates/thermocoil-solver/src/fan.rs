use std::{cell::RefCell, sync::atomic::Ordering};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    fan::{FanPoint, FanPressure, FanSystem},
    units::MassFlowKgS,
};

use super::{
    AirProperties, AirsideModel, Control, Error, FluidProperties, Phase, Progress, Project,
    RatedGeometry, Rating, Result, RoundDerived, positive, rate_fixed, zones,
};

const PRESSURE_TOL_PA: f64 = 1e-4;
const MAX_EVALUATIONS: usize = 64;
/// Only for the first step: finned coils lie between laminar 1 and turbulent 2.
const INITIAL_LOSS_EXPONENT: f64 = 1.6;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FanOperatingPoint {
    pub volume_flow_m3_s: f64,
    pub dry_air_mass_flow_kg_s: f64,
    pub inlet_moist_air_density_kg_m3: f64,
    /// Whether the fan rise is its total or its static pressure.
    pub pressure_basis: FanPressure,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_rpm: Option<f64>,
    pub fan_pressure_rise_pa: f64,
    pub coil_total_pressure_loss_pa: f64,
    pub external_total_pressure_loss_pa: f64,
    pub pressure_residual_pa: f64,
    /// Interpolated on the curve and scaled with inlet density. Motor and drive
    /// losses are not included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shaft_power_w: Option<f64>,
    /// Air power on the pressure basis over shaft power.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fan_efficiency: Option<f64>,
    pub evaluations: usize,
}

pub(super) fn rate(
    system: &FanSystem,
    project: &Project,
    geometry: RoundDerived,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
) -> Result<Rating> {
    if control
        .as_ref()
        .is_some_and(|c| c.cancelled.load(Ordering::Relaxed))
    {
        return Err(Error::Cancelled);
    }
    let inlet = air.at_temperature(
        project.air.pressure_pa,
        project.air.dry_bulb_k,
        project.air.humidity,
    )?;
    let density = (1.0 + inlet.humidity_ratio_kg_kgda) / inlet.volume_m3_kgda;
    let density_scale = density / system.reference_air_density_kg_m3;
    positive("fan pressure density ratio", density_scale)?;
    let [min, max] = zones::volume_limits(project, geometry, air, inlet)?;
    let mut lower = min.max(system.points[0].volume_flow_m3_s);
    let mut upper = max.min(system.points[system.points.len() - 1].volume_flow_m3_s);
    if let Some(window) = system.flow_window {
        lower = lower.max(window.minimum_m3_s);
        upper = upper.min(window.maximum_m3_s);
    }
    if lower >= upper {
        return Err(Error::Unsupported(format!(
            "fan curve does not span a flow interval in the coil envelope of {min:.6}–{max:.6} m³/s after applying the search window"
        )));
    }

    let mut trial = project.clone();
    trial.fan_system = None;
    let wet = project.setup.airside_model == AirsideModel::WangWet;
    let condenser = project.setup.model.condenser_fluid().is_some();
    // Row zones take several ratings to divide the air. Each trial starts from
    // the division of the last one.
    let last = RefCell::default();
    let start = project.rows_differ().then_some(&last);
    let mut evaluations = 0;
    let fan_rise =
        |flow: f64| density_scale * on_curve(&system.points, flow, |p| p.pressure_rise_pa);
    let external_loss =
        |flow: f64| density_scale * system.external_resistance_pa_s2_m6 * flow.powi(2);
    let supply = |flow: f64| fan_rise(flow) - external_loss(flow);
    let (mut point, mut rating) = find_intersection(lower, upper, supply, |flow| {
        let mass = flow / inlet.volume_m3_kgda;
        positive("resolved dry-air mass flow", mass)?;
        trial.air.dry_air_mass_flow_kg_s = MassFlowKgS(mass);
        let result = rate_fixed(
            &trial,
            RatedGeometry::Round(geometry),
            fluid,
            air,
            control.as_ref().map(|c| Control {
                cancelled: c.cancelled,
                progress: &|_| {},
            }),
            start,
        ).map_err(|error| match error {
            Error::Unsupported(reason) if wet && ["row ", "circuit "].iter().any(|cell| reason.starts_with(cell)) => Error::Unsupported(format!(
                "wet fan trial at {flow:.6} m³/s failed: {reason}. Use a fan search flow window within the fully wet single-vapor rating domain"
            )),
            Error::Unsupported(reason) if condenser => Error::Unsupported(format!(
                "condenser fan trial at {flow:.6} m³/s failed: {reason}. Use a fan search flow window within the dry condenser rating domain"
            )),
            other => other,
        })?;
        if !condenser && result.fluid_in.phase != Phase::Liquid {
            return Err(Error::Unsupported(
                "fan/system rating requires liquid water".into(),
            ));
        }
        let coil = result
            .airside_performance
            .ok_or_else(|| {
                Error::Numerical("fan/system trial has no coil pressure prediction".into())
            })?
            .core_total_drop(geometry, result.air_in, result.air_out);
        let external = external_loss(flow);
        let fan = fan_rise(flow);
        let shaft_power_w = system
            .points
            .iter()
            .all(|p| p.shaft_power_w.is_some())
            .then(|| {
                density_scale * on_curve(&system.points, flow, |p| p.shaft_power_w.unwrap_or(0.0))
            });
        let residual = supply(flow) - coil;
        if !residual.is_finite() || coil <= 0.0 {
            return Err(Error::Numerical(
                "invalid total-pressure balance in fan/system trial".into(),
            ));
        }
        evaluations += 1;
        if let Some(c) = &control {
            (c.progress)(Progress {
                complete: evaluations,
                total: MAX_EVALUATIONS,
                trial: 0,
            });
        }
        Ok((
            coil,
            (
                FanOperatingPoint {
                    volume_flow_m3_s: flow,
                    dry_air_mass_flow_kg_s: mass,
                    inlet_moist_air_density_kg_m3: density,
                    pressure_basis: system.pressure_basis,
                    speed_rpm: system.speed_rpm,
                    fan_pressure_rise_pa: fan,
                    coil_total_pressure_loss_pa: coil,
                    external_total_pressure_loss_pa: external,
                    pressure_residual_pa: residual,
                    shaft_power_w,
                    fan_efficiency: shaft_power_w.map(|power| flow * fan / power),
                    evaluations: 0,
                },
                result,
            ),
        ))
    })?;
    if let Some(power) = point.shaft_power_w {
        check_efficiency(
            point.volume_flow_m3_s,
            point.fan_pressure_rise_pa,
            power,
            None,
        )?;
    }
    if point.fan_pressure_rise_pa > 0.01 * inlet.pressure_pa.0 {
        return Err(Error::Unsupported(
            "fan pressure rise exceeds 1% of inlet absolute air pressure".into(),
        ));
    }
    if let Some(c) = &control {
        if c.cancelled.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        (c.progress)(Progress {
            complete: MAX_EVALUATIONS,
            total: MAX_EVALUATIONS,
            trial: 0,
        });
    }
    point.evaluations = evaluations;
    rating.inputs = project.clone();
    rating.fan_operating_point = Some(point);
    Ok(rating)
}

/// Rejects an operating point where the interpolated curve gives the air more
/// power than the shaft. Both are scaled with the same density, so the check
/// holds at any density. Validation already rejects such a rated curve; this
/// guards the accepted point itself. `fan` numbers a cabinet fan from 0.
pub(super) fn check_efficiency(
    flow: f64,
    rise: f64,
    shaft_power: f64,
    fan: Option<usize>,
) -> Result<()> {
    let air_power = flow * rise;
    if air_power > shaft_power * (1.0 + 1e-9) {
        let which = fan.map_or_else(String::new, |n| format!(" {}", n + 1));
        return Err(Error::Unsupported(format!(
            "fan{which} at {flow:.4} m³/s would deliver {air_power:.1} W to the air from {shaft_power:.1} W of shaft power ({:.1}% efficiency). The fan curve is impossible there: check its pressure and power points",
            100.0 * air_power / shaft_power
        )));
    }
    Ok(())
}

/// A curve value at the reference density, linear between the entered points.
/// The end segments extend for a search that leaves the curve on its way.
pub(super) fn on_curve(points: &[FanPoint], flow: f64, value: impl Fn(&FanPoint) -> f64) -> f64 {
    let upper = points
        .partition_point(|point| point.volume_flow_m3_s < flow)
        .clamp(1, points.len() - 1);
    let (a, b) = (&points[upper - 1], &points[upper]);
    let fraction = (flow - a.volume_flow_m3_s) / (b.volume_flow_m3_s - a.volume_flow_m3_s);
    value(a) + fraction * (value(b) - value(a))
}

/// Finds the flow where the pressure left for the coil equals its loss.
///
/// `supply` is cheap and does not rise with flow. `evaluate` rates the coil, so
/// each trial solves the exact supply curve against a power law through the
/// losses already rated, and every rated trial narrows the bracket.
fn find_intersection<T>(
    lower: f64,
    upper: f64,
    supply: impl Fn(f64) -> f64,
    mut evaluate: impl FnMut(f64) -> Result<(f64, T)>,
) -> Result<T> {
    let (mut low, mut high) = (lower, upper);
    let (mut low_rated, mut high_rated) = (false, false);
    let mut exponent = INITIAL_LOSS_EXPONENT;
    let mut previous: Option<(f64, f64)> = None;
    let mut flow = lower.midpoint(upper);
    for _ in 0..MAX_EVALUATIONS {
        let (loss, result) = evaluate(flow)?;
        let residual = supply(flow) - loss;
        if residual.abs() <= PRESSURE_TOL_PA {
            return Ok(result);
        }
        // Keep only one trial mesh in memory.
        drop(result);
        if (residual > 0.0 && flow >= upper) || (residual < 0.0 && flow <= lower) {
            return Err(Error::Unsupported(format!(
                "no descending fan/system crossing at {lower:.6}–{upper:.6} m³/s: at {flow:.6} m³/s the fan pressure rise is {:.3} Pa {} the coil and external losses",
                residual.abs(),
                if residual > 0.0 { "above" } else { "below" }
            )));
        }
        if residual > 0.0 {
            (low, low_rated) = (flow, true);
        } else {
            (high, high_rated) = (flow, true);
        }
        if let Some((q, l)) = previous {
            let fitted = (loss / l).ln() / (flow / q).ln();
            if (0.5..=3.0).contains(&fitted) {
                exponent = fitted;
            }
        }
        previous = Some((flow, loss));
        let model = |q: f64| supply(q) - loss * (q / flow).powf(exponent);
        let next = if model(low) <= 0.0 {
            low
        } else if model(high) >= 0.0 {
            high
        } else {
            let (mut a, mut b) = (low, high);
            while a < a.midpoint(b) && a.midpoint(b) < b {
                let mid = a.midpoint(b);
                if model(mid) > 0.0 { a = mid } else { b = mid }
            }
            a.midpoint(b)
        };
        // A rated end is not the root, so the model misled: halve the bracket.
        flow = if (next <= low && low_rated) || (next >= high && high_rated) {
            low.midpoint(high)
        } else {
            next
        };
        if (flow <= low && low_rated) || (flow >= high && high_rated) {
            break;
        }
    }
    Err(Error::Numerical(format!(
        "fan/system pressure balance did not converge in {low:.9}–{high:.9} m³/s"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solve(
        lower: f64,
        upper: f64,
        supply: impl Fn(f64) -> f64,
        loss: impl Fn(f64) -> f64,
    ) -> (Result<f64>, Vec<f64>) {
        let mut flows = Vec::new();
        let root = find_intersection(lower, upper, supply, |q| {
            flows.push(q);
            Ok((loss(q), q))
        });
        (root, flows)
    }

    #[test]
    fn analytical_operating_point_never_exceeds_shaft_power() {
        // 0.5 m³/s at 30 Pa is 15 W of air power.
        check_efficiency(0.5, 30.0, 15.0, None).unwrap();
        let error = check_efficiency(0.5, 30.0, 14.0, Some(1))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("fan 2") && error.contains("107.1%"),
            "{error}"
        );
    }

    #[test]
    fn analytical_linear_fan_and_quadratic_loss_intersect() {
        // 100 - 20Q = 80Q² has the positive solution Q = 1.
        let fan = |q: f64| 100.0 - 20.0 * q;
        let loss = |q: f64| 80.0 * q * q;
        let (root, flows) = solve(0.0, 2.5, fan, loss);
        assert!((root.unwrap() - 1.0).abs() < 1e-6);
        assert!(flows.len() <= 4, "{flows:?}");
        for (lower, upper, side) in [(1.1, 2.0, "below"), (0.2, 0.9, "above")] {
            let error = solve(lower, upper, fan, loss).0.unwrap_err().to_string();
            assert!(error.contains("no descending") && error.contains(side));
        }
    }

    #[test]
    fn analytical_intersection_at_a_bracket_end_is_found() {
        let loss = |q: f64| 10.0 * q.powf(1.6);
        for root in [0.5, 2.0] {
            let found = solve(0.5, 2.0, |_| loss(root), loss).0.unwrap();
            assert!((found - root).abs() < 1e-4);
        }
    }

    #[test]
    fn analytical_kinked_curve_and_uneven_loss_still_converge() {
        // A nearly vertical segment and a loss that is no power law.
        let fan = |q: f64| {
            if q < 1.3 {
                120.0 - q
            } else {
                (118.7 - 4000.0 * (q - 1.3)).max(0.0)
            }
        };
        let loss = |q: f64| 3.0 * q + 9.0 * q.powi(3) + 5.0 * (6.0 * q).sin();
        let (root, flows) = solve(0.4, 3.0, fan, loss);
        let q = root.unwrap();
        assert!((fan(q) - loss(q)).abs() <= PRESSURE_TOL_PA);
        assert!(flows.len() < 20, "{}", flows.len());
    }
}
