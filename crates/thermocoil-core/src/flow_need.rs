//! The refrigerant flow that a condensing tube needs for its film correlation.

use std::fmt;

/// A condensing tube path and the lowest mass flux that its film correlation
/// covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlowNeed {
    /// That lowest flux over the path's: above one when the path carries too
    /// little.
    pub ratio: f64,
    /// Mass flux of the path (kg/(m²·s)).
    pub mass_flux: f64,
    pub bore_m: f64,
    /// The vapor is too slow for Shah's Regime I at the dew point.
    pub slow_vapor: bool,
    /// The circuit, and whether this is the second path to its Y-joint. Absent
    /// for a coil of one serial path.
    pub path: Option<(u32, bool)>,
    /// The segment of a two-segment coil.
    pub segment: Option<u32>,
    /// Refrigerant flows of the whole coil (kg/s): the one it has, and one at
    /// which it was found to rate.
    pub coil: Option<[f64; 2]>,
}

impl FlowNeed {
    pub fn is_short(&self) -> bool {
        self.ratio > 1.0
    }

    /// The path that needs the larger increase of its flow. Slow vapor in either
    /// one counts, because its limit depends on pressure in another way.
    pub fn larger(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(Self {
                slow_vapor: a.slow_vapor || b.slow_vapor,
                ..if b.ratio > a.ratio { b } else { a }
            }),
            (a, b) => a.or(b),
        }
    }
}

impl fmt::Display for FlowNeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "The refrigerant flow is too low to rate condensation in smooth tubes. Raise the total fluid mass flow",
        )?;
        if let Some([now, rates]) = self.coil {
            write!(
                f,
                " from {} to about {} kg/s",
                significant(now, 4),
                significant(rates, 3)
            )?;
        }
        f.write_str(if self.path.is_some() {
            ", or use fewer parallel circuits or a smaller bore. "
        } else {
            ", or use a smaller bore. "
        })?;
        f.write_str("Where the refrigerant condenses, ")?;
        match self.path {
            None => f.write_str("the tube")?,
            Some((circuit, false)) => write!(f, "circuit {}", circuit + 1)?,
            Some((circuit, true)) => write!(f, "path 2 of circuit {}", circuit + 1)?,
        }
        if let Some(segment) = self.segment {
            write!(f, " in segment {}", segment + 1)?;
        }
        write!(
            f,
            " carries {:.1} kg/(m²·s), and the Shah correlation needs {:.1} kg/(m²·s) in its {:.2} mm bore.",
            (10.0 * self.mass_flux).floor() / 10.0,
            (10.0 * self.ratio * self.mass_flux).ceil() / 10.0,
            1000.0 * self.bore_m,
        )
    }
}

/// Decimal places that show a positive value to `digits` significant digits.
fn decimals(value: f64, digits: i32) -> i32 {
    (digits - 1 - value.log10().floor() as i32).max(0)
}

/// A positive value rounded up to `digits` significant digits.
pub fn round_up(value: f64, digits: i32) -> f64 {
    let scale = 10_f64.powi(decimals(value, digits));
    (value * scale).ceil() / scale
}

/// A positive value to `digits` significant digits, without trailing zeros.
fn significant(value: f64, digits: i32) -> String {
    let text = format!("{value:.*}", decimals(value, digits) as usize);
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn illustrative_flow_need_names_the_path_and_the_coil_flow() {
        let need = FlowNeed {
            ratio: 1.5,
            mass_flux: 122.13,
            bore_m: 0.00744,
            slow_vapor: true,
            path: Some((2, true)),
            segment: Some(1),
            coil: Some([0.021_637_873_9, 0.0680]),
        };
        assert!(need.is_short());
        assert_eq!(
            need.to_string(),
            "The refrigerant flow is too low to rate condensation in smooth tubes. Raise the total fluid mass flow from 0.02164 to about 0.068 kg/s, or use fewer parallel circuits or a smaller bore. Where the refrigerant condenses, path 2 of circuit 3 in segment 2 carries 122.1 kg/(m²·s), and the Shah correlation needs 183.2 kg/(m²·s) in its 7.44 mm bore."
        );
        let serial = FlowNeed {
            path: None,
            segment: None,
            coil: None,
            ..need
        };
        assert_eq!(
            serial.to_string(),
            "The refrigerant flow is too low to rate condensation in smooth tubes. Raise the total fluid mass flow, or use a smaller bore. Where the refrigerant condenses, the tube carries 122.1 kg/(m²·s), and the Shah correlation needs 183.2 kg/(m²·s) in its 7.44 mm bore."
        );
        let other = FlowNeed {
            ratio: 1.6,
            slow_vapor: false,
            ..serial
        };
        let slow = FlowNeed {
            slow_vapor: true,
            ..other
        };
        assert_eq!(FlowNeed::larger(Some(need), Some(other)), Some(slow));
        assert_eq!(FlowNeed::larger(None, Some(need)), Some(need));
    }

    #[test]
    fn analytical_flow_rounding_goes_up_and_reads_back() {
        for (value, up, text) in [
            (0.051_81, 0.0519, "0.0519"),
            (0.0518, 0.0518, "0.0518"),
            (0.999_1, 1.0, "1"),
            (12.31, 12.4, "12.4"),
            (1234.2, 1235.0, "1235"),
        ] {
            let rounded = round_up(value, 3);
            assert_eq!(rounded, up);
            assert!(rounded >= value);
            assert_eq!(significant(rounded, 3), text);
            assert_eq!(text.parse::<f64>().unwrap(), rounded);
        }
    }
}
