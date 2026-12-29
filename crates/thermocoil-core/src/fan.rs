use serde::{Deserialize, Serialize};

use crate::{Error, Result, nonnegative, positive};

pub const MAX_FAN_POINTS: usize = 128;
pub const MAX_FAN_SPEEDS: usize = 16;

/// The pressure that the fan curve reports, as defined by ISO 5801 and AMCA 210.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanPressure {
    /// Total pressure rise from the fan inlet to its outlet.
    #[default]
    Total,
    /// Total pressure rise less the velocity pressure at the fan outlet. The
    /// outlet velocity pressure is then lost, as at a free discharge.
    Static,
}

impl FanPressure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Total => "total",
            Self::Static => "static",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanPoint {
    pub volume_flow_m3_s: f64,
    /// Rise on the curve's pressure basis.
    #[serde(alias = "total_pressure_rise_pa")]
    pub pressure_rise_pa: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shaft_power_w: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanFlowWindow {
    pub minimum_m3_s: f64,
    pub maximum_m3_s: f64,
}

/// The fan curve at one of the speeds that are not being rated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanSpeed {
    pub speed_rpm: f64,
    pub points: Vec<FanPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanSystem {
    pub source: String,
    pub reference_air_density_kg_m3: f64,
    #[serde(default)]
    pub pressure_basis: FanPressure,
    /// Speed of `points`, the curve that sets the airflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_rpm: Option<f64>,
    pub points: Vec<FanPoint>,
    /// Curves kept for the fan's other speeds. They do not affect the rating.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_speeds: Vec<FanSpeed>,
    /// Non-coil total-pressure resistance, at the same reference gas density as the fan curve.
    /// With a static curve it excludes the velocity pressure at the fan outlet.
    #[serde(default)]
    pub external_resistance_pa_s2_m6: f64,
    /// Optional flow interval for searching within one admissible operating regime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_window: Option<FanFlowWindow>,
}

impl FanSystem {
    /// Every entered speed in rising order.
    pub fn speeds(&self) -> Vec<f64> {
        let mut speeds: Vec<f64> = self
            .speed_rpm
            .into_iter()
            .chain(self.other_speeds.iter().map(|s| s.speed_rpm))
            .collect();
        speeds.sort_by(f64::total_cmp);
        speeds
    }

    /// Rates the curve entered for `speed_rpm` and keeps the current one.
    /// Does nothing when the current curve has no speed or the new one is not entered.
    pub fn select_speed(&mut self, speed_rpm: f64) {
        let Some(current) = self.speed_rpm else {
            return;
        };
        if let Some(other) = self
            .other_speeds
            .iter_mut()
            .find(|s| s.speed_rpm == speed_rpm)
        {
            std::mem::swap(&mut other.points, &mut self.points);
            other.speed_rpm = current;
            self.speed_rpm = Some(speed_rpm);
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.source.trim().is_empty() {
            return Err(Error::Input(
                "a source for the fan curve is required".into(),
            ));
        }
        positive(
            "fan curve reference moist-air density",
            self.reference_air_density_kg_m3,
        )?;
        nonnegative(
            "external air system resistance",
            self.external_resistance_pa_s2_m6,
        )?;
        if let Some(window) = self.flow_window {
            nonnegative("fan search minimum inlet volume flow", window.minimum_m3_s)?;
            positive("fan search maximum inlet volume flow", window.maximum_m3_s)?;
            if window.minimum_m3_s >= window.maximum_m3_s {
                return Err(Error::Input(
                    "fan search flow window must have increasing bounds".into(),
                ));
            }
        }
        if self.other_speeds.len() >= MAX_FAN_SPEEDS {
            return Err(Error::Input(format!(
                "a fan can have at most {MAX_FAN_SPEEDS} speeds"
            )));
        }
        if !self.other_speeds.is_empty() && self.speed_rpm.is_none() {
            return Err(Error::Input(
                "a fan with several speeds needs the speed of the rated curve".into(),
            ));
        }
        let speeds = self.speeds();
        for speed in &speeds {
            positive("fan speed", *speed)?;
        }
        if let Some(pair) = speeds.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(Error::Input(format!(
                "the fan speed {} rpm is entered twice",
                pair[0]
            )));
        }
        // The other speeds may still be incomplete, but every number must be usable.
        for other in &self.other_speeds {
            if other.points.len() > MAX_FAN_POINTS {
                return Err(Error::Input(format!(
                    "fan curve requires 2–{MAX_FAN_POINTS} points"
                )));
            }
            validate_values(&other.points)?;
        }
        self.validate_rated_curve()
    }

    fn validate_rated_curve(&self) -> Result<()> {
        if !(2..=MAX_FAN_POINTS).contains(&self.points.len()) {
            return Err(Error::Input(format!(
                "fan curve requires 2–{MAX_FAN_POINTS} points"
            )));
        }
        validate_values(&self.points)?;
        positive("first fan pressure rise", self.points[0].pressure_rise_pa)?;
        if let Some(index) = self.points.windows(2).position(|pair| {
            pair[0].volume_flow_m3_s >= pair[1].volume_flow_m3_s
                || pair[0].pressure_rise_pa < pair[1].pressure_rise_pa
        }) {
            return Err(Error::Input(format!(
                "fan points require increasing volume flow and nonincreasing pressure rise: check point {} of the rated curve",
                index + 2
            )));
        }
        let powered = self
            .points
            .iter()
            .filter(|p| p.shaft_power_w.is_some())
            .count();
        if powered != 0 && powered != self.points.len() {
            return Err(Error::Input(
                "enter the fan shaft power at every point of the rated curve or at none".into(),
            ));
        }
        for point in &self.points {
            if let Some(power) = point.shaft_power_w {
                positive("fan shaft power", power)?;
                let air_power = point.volume_flow_m3_s * point.pressure_rise_pa;
                if air_power > power {
                    return Err(Error::Input(format!(
                        "the fan point at {:.4} m³/s and {:.1} Pa delivers {air_power:.0} W to the air from {power:.0} W of shaft power; check the units",
                        point.volume_flow_m3_s, point.pressure_rise_pa
                    )));
                }
            }
        }
        if powered != 0
            && let Some((flow, efficiency)) = impossible_interior_point(&self.points)
        {
            return Err(Error::Input(format!(
                "between the entered points the fan curve delivers {:.1}% of its shaft power to the air at {flow:.4} m³/s; air power cannot exceed shaft power, so check the pressure or the power points",
                100.0 * efficiency
            )));
        }
        Ok(())
    }
}

/// The flow inside an interval of the rated curve where the linearly
/// interpolated air power `Q·p(Q)` exceeds the interpolated shaft power
/// `P(Q)` the most, with the efficiency there. `None` when every interval
/// can be met.
///
/// On one interval `p = p₀ + s_p (Q − Q₀)` and `P = P₀ + s_P (Q − Q₀)`, so the
/// margin `P − Q·p = A t² + B t + C` with `t = Q − Q₀` has `A = −s_p ≥ 0` on a
/// nonincreasing curve. It is convex, so the entered points can both hold
/// while its least value between them, at `t* = −B / (2A)`, is negative.
pub fn impossible_interior_point(points: &[FanPoint]) -> Option<(f64, f64)> {
    points.windows(2).find_map(|pair| {
        let [a, b] = [pair[0], pair[1]];
        let (pa, pb) = (a.shaft_power_w?, b.shaft_power_w?);
        let width = b.volume_flow_m3_s - a.volume_flow_m3_s;
        let rise_slope = (b.pressure_rise_pa - a.pressure_rise_pa) / width;
        let power_slope = (pb - pa) / width;
        let curvature = -rise_slope;
        let linear = power_slope - a.pressure_rise_pa - rise_slope * a.volume_flow_m3_s;
        if curvature <= 0.0 {
            return None;
        }
        let t = -linear / (2.0 * curvature);
        if !(t > 0.0 && t < width) {
            return None;
        }
        let flow = a.volume_flow_m3_s + t;
        let rise = a.pressure_rise_pa + rise_slope * t;
        let power = pa + power_slope * t;
        let air = flow * rise;
        // A relative margin keeps a point that exactly meets 100% acceptable.
        (air > power * (1.0 + 1e-12)).then(|| (flow, air / power.max(f64::MIN_POSITIVE)))
    })
}

fn validate_values(points: &[FanPoint]) -> Result<()> {
    for point in points {
        nonnegative("fan inlet volume flow", point.volume_flow_m3_s)?;
        nonnegative("fan pressure rise", point.pressure_rise_pa)?;
        if let Some(power) = point.shaft_power_w {
            nonnegative("fan shaft power", power)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(flow: f64, rise: f64, power: Option<f64>) -> FanPoint {
        FanPoint {
            volume_flow_m3_s: flow,
            pressure_rise_pa: rise,
            shaft_power_w: power,
        }
    }

    fn two_speed() -> FanSystem {
        FanSystem {
            source: "Analytical check".into(),
            reference_air_density_kg_m3: 1.2,
            pressure_basis: FanPressure::Static,
            speed_rpm: Some(900.0),
            points: vec![point(1.0, 100.0, Some(300.0)), point(2.0, 0.0, Some(200.0))],
            other_speeds: vec![FanSpeed {
                speed_rpm: 1000.0,
                points: vec![point(1.2, 120.0, None), point(2.2, 0.0, None)],
            }],
            external_resistance_pa_s2_m6: 0.0,
            flow_window: None,
        }
    }

    #[test]
    fn analytical_single_total_curve_files_keep_their_meaning() {
        let old: FanSystem = serde_json::from_str(
            r#"{"source":"s","reference_air_density_kg_m3":1.2,"points":[
                {"volume_flow_m3_s":0.1,"total_pressure_rise_pa":50.0},
                {"volume_flow_m3_s":0.2,"total_pressure_rise_pa":10.0}]}"#,
        )
        .unwrap();
        assert_eq!(old.pressure_basis, FanPressure::Total);
        assert_eq!(
            (old.speed_rpm, old.points[0].pressure_rise_pa),
            (None, 50.0)
        );
        old.validate().unwrap();
        let text = serde_json::to_string(&two_speed()).unwrap();
        assert_eq!(
            serde_json::from_str::<FanSystem>(&text).unwrap(),
            two_speed()
        );
    }

    #[test]
    fn analytical_speed_selection_swaps_curves_without_losing_one() {
        let mut fan = two_speed();
        fan.validate().unwrap();
        fan.select_speed(1000.0);
        assert_eq!((fan.speed_rpm, fan.points.len()), (Some(1000.0), 2));
        assert_eq!(fan.points[0].volume_flow_m3_s, 1.2);
        assert_eq!(fan.other_speeds[0].speed_rpm, 900.0);
        assert_eq!(fan.speeds(), [900.0, 1000.0]);
        fan.select_speed(1234.0);
        assert_eq!(fan.speed_rpm, Some(1000.0));
        fan.select_speed(900.0);
        assert_eq!(fan, two_speed());
    }

    #[test]
    fn analytical_fan_power_interior_minimum() {
        // Both points of this curve hold (η = 0.90 and 0.83), yet linear rise
        // and power give η above 1 between them. By hand:
        // p = 61 − 240.909 t, P = 27 − 95.4545 t, t = Q − 0.40, so the margin
        // 240.909 t² − 60.091 t + 2.6 is least at t = 0.124717.
        let points = [point(0.40, 61.0, Some(27.0)), point(0.62, 8.0, Some(6.0))];
        let (flow, efficiency) = impossible_interior_point(&points).unwrap();
        let t = (21.0 / 0.22 + 61.0 + 0.4 * (-53.0 / 0.22)) / (2.0 * 53.0 / 0.22);
        assert!((flow - (0.40 + t)).abs() < 1e-12, "{flow}");
        assert!((flow - 0.524_717).abs() < 1e-6, "{flow}");
        let eta = |q: f64| {
            let s = (q - 0.40) / 0.22;
            q * (61.0 - 53.0 * s) / (27.0 - 21.0 * s)
        };
        assert!((efficiency - eta(flow)).abs() < 1e-12);
        // The operating point of the illustrative R32 coil with this fan lies
        // on the same interval.
        assert!((eta(0.509_677_0) - 1.0661).abs() < 1e-4);
        // The flow found is the least margin P − Q p over the interval.
        let margin = |q: f64| {
            let s = (q - 0.40) / 0.22;
            (27.0 - 21.0 * s) - q * (61.0 - 53.0 * s)
        };
        assert!(margin(flow) < 0.0 && margin(0.40) > 0.0 && margin(0.62) > 0.0);
        for n in 0..=1000 {
            let q = 0.40 + 0.22 * f64::from(n) / 1000.0;
            assert!(margin(q) >= margin(flow) - 1e-12, "{q}");
        }
        // A possible curve, and one whose margin is least outside the interval.
        assert!(
            impossible_interior_point(&[
                point(0.4, 61.0, Some(40.0)),
                point(0.62, 8.0, Some(20.0))
            ])
            .is_none()
        );
        assert!(
            impossible_interior_point(&[
                point(1.0, 100.0, Some(300.0)),
                point(2.0, 0.0, Some(200.0))
            ])
            .is_none()
        );
    }

    #[test]
    fn analytical_fan_inputs_explain_what_is_wrong() {
        let reason = |edit: fn(&mut FanSystem)| {
            let mut fan = two_speed();
            edit(&mut fan);
            fan.validate().unwrap_err().to_string()
        };
        assert!(reason(|f| f.other_speeds[0].speed_rpm = 900.0).contains("twice"));
        assert!(reason(|f| f.speed_rpm = None).contains("speed of the rated curve"));
        assert!(reason(|f| f.points[0].shaft_power_w = None).contains("every point"));
        // Flow entered in m³/h instead of m³/s gives an impossible efficiency.
        assert!(
            reason(|f| f
                .points
                .iter_mut()
                .for_each(|p| p.volume_flow_m3_s *= 3600.0))
            .contains("check the units")
        );
        // Each point holds, but the interpolated efficiency passes 100% between them.
        let interior = reason(|f| {
            f.points = vec![point(0.40, 61.0, Some(27.0)), point(0.62, 8.0, Some(6.0))];
        });
        assert!(
            interior.contains("between the entered points"),
            "{interior}"
        );
        // An unfinished curve at another speed does not block the rated one.
        let mut fan = two_speed();
        fan.other_speeds[0].points = vec![point(0.0, 0.0, None)];
        fan.validate().unwrap();
    }
}
