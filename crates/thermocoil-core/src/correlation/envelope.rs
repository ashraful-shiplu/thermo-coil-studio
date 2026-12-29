//! Published data ranges of empirical correlations.
//!
//! A correlation constructor lists its source data range as [`Limit`]s. With
//! [`Envelope::STRICT`] a value outside the range stops the calculation, as the
//! constructors always did. A recording envelope evaluates the same equation
//! and keeps the extremes of every quantity outside its range for the rating
//! report. Nonfinite values always stop the calculation.

use std::{cell::RefCell, fmt};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// One quantity checked against the source data range of a correlation.
/// The comparison uses the stored values. Reports multiply them by `scale`.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    pub quantity: &'static str,
    pub unit: &'static str,
    pub value: f64,
    /// Lowest value in the source data. Negative infinity when unbounded.
    pub low: f64,
    /// Highest value in the source data. Infinity when unbounded.
    pub high: f64,
    pub scale: f64,
}

impl Limit {
    pub const fn new(
        quantity: &'static str,
        unit: &'static str,
        value: f64,
        low: f64,
        high: f64,
    ) -> Self {
        Self::scaled(quantity, unit, 1.0, value, low, high)
    }

    /// A limit compared in SI units and reported after multiplying by `scale`.
    pub const fn scaled(
        quantity: &'static str,
        unit: &'static str,
        scale: f64,
        value: f64,
        low: f64,
        high: f64,
    ) -> Self {
        Self {
            quantity,
            unit,
            value,
            low,
            high,
            scale,
        }
    }

    /// A length in metres, reported in millimetres.
    pub const fn millimetres(quantity: &'static str, value: f64, low: f64, high: f64) -> Self {
        Self::scaled(quantity, "mm", 1000.0, value, low, high)
    }

    /// An absolute pressure in pascals, reported in kilopascals.
    pub const fn kilopascals(quantity: &'static str, value: f64, low: f64, high: f64) -> Self {
        Self::scaled(quantity, "kPa abs", 0.001, value, low, high)
    }

    /// Widens the range by unit-conversion rounding, for a value entered in
    /// millimetres or degrees that may equal a bound of the data.
    pub const fn rounded(mut self) -> Self {
        self.low -= 1e-9 * self.low.abs();
        self.high += 1e-9 * self.high.abs();
        self
    }

    pub fn holds(&self) -> bool {
        self.low <= self.value && self.value <= self.high
    }
}

/// The extremes of one quantity evaluated outside a correlation's source data.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Excursion {
    #[serde(deserialize_with = "crate::persist::text")]
    pub correlation: crate::persist::Text,
    #[serde(deserialize_with = "crate::persist::text")]
    pub quantity: crate::persist::Text,
    #[serde(deserialize_with = "crate::persist::text")]
    pub unit: crate::persist::Text,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_low: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_high: Option<f64>,
    pub minimum: f64,
    pub maximum: f64,
    pub evaluations: u64,
}

impl Excursion {
    /// The range of the source data, with its unit.
    pub fn published(&self) -> String {
        self.with_unit(match (self.published_low, self.published_high) {
            (Some(low), Some(high)) => format!("{}–{}", short(low), short(high)),
            (Some(low), None) => format!("at least {}", short(low)),
            (None, Some(high)) => format!("at most {}", short(high)),
            (None, None) => "unbounded".into(),
        })
    }

    /// The values outside that range, from the lowest to the highest.
    pub fn used(&self) -> String {
        self.with_unit(if self.minimum == self.maximum {
            short(self.minimum)
        } else {
            format!("{}–{}", short(self.minimum), short(self.maximum))
        })
    }

    fn with_unit(&self, range: String) -> String {
        if self.unit.is_empty() {
            range
        } else {
            format!("{range} {}", self.unit)
        }
    }
}

impl fmt::Display for Excursion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} {} outside the published {}",
            self.correlation,
            self.quantity,
            self.used(),
            self.published()
        )
    }
}

fn short(value: f64) -> String {
    let magnitude = value.abs();
    if magnitude >= 1000.0 {
        format!("{value:.0}")
    } else if magnitude >= 10.0 {
        format!("{value:.1}")
    } else if magnitude >= 0.1 || magnitude == 0.0 {
        format!("{value:.3}")
    } else {
        format!("{value:.3e}")
    }
}

/// Excursions collected during one rating, merged by correlation and quantity.
#[derive(Debug, Default, Clone)]
pub struct ExcursionLog {
    entries: Vec<Excursion>,
}

impl ExcursionLog {
    pub fn record(&mut self, correlation: &'static str, limit: &Limit) {
        let value = limit.value * limit.scale;
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.correlation == correlation && e.quantity == limit.quantity)
        {
            entry.minimum = entry.minimum.min(value);
            entry.maximum = entry.maximum.max(value);
            entry.evaluations += 1;
            return;
        }
        let bound = |b: f64| b.is_finite().then_some(b * limit.scale);
        self.entries.push(Excursion {
            correlation,
            quantity: limit.quantity,
            unit: limit.unit,
            published_low: bound(limit.low),
            published_high: bound(limit.high),
            minimum: value,
            maximum: value,
            evaluations: 1,
        });
    }

    /// Adds the excursions of another log, as when a rating repeats inner solutions.
    pub fn merge(&mut self, other: &[Excursion]) {
        for item in other {
            if let Some(entry) = self
                .entries
                .iter_mut()
                .find(|e| e.correlation == item.correlation && e.quantity == item.quantity)
            {
                entry.minimum = entry.minimum.min(item.minimum);
                entry.maximum = entry.maximum.max(item.maximum);
                entry.evaluations += item.evaluations;
            } else {
                self.entries.push(*item);
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[Excursion] {
        &self.entries
    }

    pub fn into_entries(self) -> Vec<Excursion> {
        self.entries
    }
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Strict,
    Record(&'a RefCell<ExcursionLog>),
    /// Evaluate outside the data range without recording. For trial states
    /// that a solver later checks and records once accepted.
    Quiet,
}

/// How a correlation treats values outside its source data.
#[derive(Clone, Copy)]
pub struct Envelope<'a>(Mode<'a>);

impl Envelope<'static> {
    pub const STRICT: Self = Self(Mode::Strict);
    pub const QUIET: Self = Self(Mode::Quiet);
}

impl<'a> Envelope<'a> {
    pub fn recording(log: &'a RefCell<ExcursionLog>) -> Self {
        Self(Mode::Record(log))
    }

    pub fn is_strict(self) -> bool {
        matches!(self.0, Mode::Strict)
    }

    /// The same envelope without recording, for solver trials.
    pub fn quiet(self) -> Envelope<'a> {
        match self.0 {
            Mode::Strict => self,
            _ => Envelope(Mode::Quiet),
        }
    }

    /// Accepts values inside every limit. Otherwise a strict envelope returns
    /// `message` as an unsupported-range error, and a recording envelope keeps
    /// the excursion and accepts the evaluation.
    pub fn check(
        self,
        correlation: &'static str,
        limits: &[Limit],
        message: impl FnOnce() -> String,
    ) -> Result<()> {
        if limits.iter().all(Limit::holds) {
            return Ok(());
        }
        if limits.iter().any(|limit| !limit.value.is_finite()) {
            return Err(Error::Unsupported(message()));
        }
        match self.0 {
            Mode::Strict => Err(Error::Unsupported(message())),
            Mode::Quiet => Ok(()),
            Mode::Record(log) => {
                let mut log = log.borrow_mut();
                for limit in limits.iter().filter(|limit| !limit.holds()) {
                    log.record(correlation, limit);
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_envelope_modes_reject_record_or_accept_excursions() {
        let limits = [
            Limit::millimetres("inside diameter", 0.0072, 0.008, 0.0088),
            Limit::new("mass flux", "kg/(m²·s)", 300.0, 100.0, 750.0),
        ];
        let message = || "outside".to_string();
        assert!(matches!(
            Envelope::STRICT.check("Shah", &limits, message),
            Err(Error::Unsupported(s)) if s == "outside"
        ));
        assert!(Envelope::QUIET.check("Shah", &limits, message).is_ok());
        let log = RefCell::new(ExcursionLog::default());
        let envelope = Envelope::recording(&log);
        envelope.check("Shah", &limits, message).unwrap();
        let mut wider = limits;
        wider[0].value = 0.0065;
        envelope.check("Shah", &wider, message).unwrap();
        let nonfinite = [Limit::new("Re", "", f64::NAN, 0.0, 1.0)];
        assert!(envelope.check("Shah", &nonfinite, message).is_err());
        let entries = log.into_inner().into_entries();
        assert_eq!(entries.len(), 1);
        let entry = entries[0];
        assert!((entry.minimum - 6.5).abs() < 1e-12 && (entry.maximum - 7.2).abs() < 1e-12);
        assert_eq!(entry.evaluations, 2);
        assert_eq!(
            entry.to_string(),
            "Shah: inside diameter 6.500–7.200 mm outside the published 8.000–8.800 mm"
        );
    }
}
