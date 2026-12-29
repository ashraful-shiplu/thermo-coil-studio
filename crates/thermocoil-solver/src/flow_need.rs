//! Condensers that receive less refrigerant than their tubes' film correlation
//! covers.

use thermocoil_core::{Error, FlowNeed, Result, flow_need::round_up};

use super::Rating;

/// Ratings allowed to find a flow at which a refused coil rates.
const MAX_RATINGS: usize = 8;
/// The ratio that the search aims for: half a percent more flow than the coil
/// needs, before rounding up.
const AIM: f64 = 0.995;
/// The largest ratio of a flow to name. The margin covers the small change of a
/// cabinet's airflow with the heat of the coil.
const MARGIN: f64 = 0.998;
/// The search ends once the coil has at most 2% more flow than it needs.
const CLOSE: f64 = 0.98;
/// Significant digits of the flow that a refusal names.
const DIGITS: i32 = 3;

/// Passes a rating on unless one of its condensing tubes carries less
/// refrigerant than its film correlation covers. `flow` is the refrigerant flow
/// of the whole coil (kg/s). With `rate_at`, which rates the coil at another
/// flow, the refusal names one at which the coil rates.
pub(super) fn check(
    rated: Result<Rating>,
    flow: f64,
    rate_at: Option<&dyn Fn(f64) -> Result<Rating>>,
) -> Result<Rating> {
    let need = match rated {
        Ok(rating) => match rating.flow_need.filter(FlowNeed::is_short) {
            Some(need) => need,
            None => return Ok(rating),
        },
        Err(Error::FlowTooLow(need)) if need.coil.is_none() => need,
        Err(error) => return Err(error),
    };
    let found = match rate_at {
        Some(rate_at) => rated_flow(flow, need.ratio, |flow| match rate_at(flow) {
            Ok(rating) => Ok(rating.flow_need.map(|need| need.ratio)),
            Err(Error::FlowTooLow(need)) => Ok(Some(need.ratio)),
            Err(error) => Err(error),
        })?,
        None => None,
    };
    Err(Error::FlowTooLow(FlowNeed {
        coil: found.map(|found| [flow, found]),
        ..need
    }))
}

/// A flow at which a coil condenses and rates whose weakest path needs `ratio`
/// times its share of `flow`. The split between parallel paths changes with the
/// flow, so each trial corrects the estimate of the one before. `ratio_at` gives
/// the ratio at a trial flow, at most one where the coil rates and none where
/// nothing condenses. None without such a flow, as for a coil too short for its
/// bore, or when a trial fails for another reason.
fn rated_flow(
    flow: f64,
    ratio: f64,
    mut ratio_at: impl FnMut(f64) -> Result<Option<f64>>,
) -> Result<Option<f64>> {
    let mut found: Option<f64> = None;
    let (mut x, mut y) = (flow.ln(), ratio.ln());
    // The ratio of one path falls as its flow rises.
    let mut slope = -1.0;
    for _ in 0..MAX_RATINGS {
        let trial = round_up((x + (AIM.ln() - y) / slope).exp(), DIGITS);
        if found == Some(trial) {
            break;
        }
        let ratio = match ratio_at(trial) {
            Ok(Some(ratio)) => ratio,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Ok(None) | Err(_) => break,
        };
        if ratio <= MARGIN {
            found = Some(found.map_or(trial, |least| trial.min(least)));
            if ratio >= CLOSE {
                break;
            }
        }
        let next = (trial.ln(), ratio.ln());
        slope = ((next.1 - y) / (next.0 - x)).clamp(-2.0, -0.5);
        (x, y) = next;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The found flow and the trials spent, for a coil whose weakest path needs
    /// `ratio(flow)` times its flow.
    fn search(flow: f64, ratio: impl Fn(f64) -> f64) -> (Option<f64>, usize) {
        let mut trials = 0;
        let found = rated_flow(flow, ratio(flow), |trial| {
            trials += 1;
            Ok(Some(ratio(trial)))
        });
        (found.unwrap(), trials)
    }

    #[test]
    fn analytical_flow_search_ends_just_above_the_lowest_flow() {
        for lowest in [0.004_321, 0.0518, 1.234] {
            for exponent in [0.7, 1.0, 1.4] {
                for share in [0.05, 0.3, 0.7, 0.95, 0.999] {
                    let ratio = |flow: f64| (lowest / flow).powf(exponent);
                    let (found, trials) = search(share * lowest, ratio);
                    let found = found.unwrap();
                    assert!(
                        (lowest..=1.03 * lowest).contains(&found),
                        "{found} for {lowest}, exponent {exponent}, share {share}"
                    );
                    // Three digits, so the named flow is the one that was rated.
                    assert_eq!(found, round_up(found, DIGITS));
                    assert!(trials <= 5, "{trials} trials");
                }
            }
        }
    }

    #[test]
    fn analytical_flow_search_names_no_flow_that_did_not_rate() {
        // The first trial fails for another reason.
        let failed = rated_flow(0.01, 2.0, |_| {
            Err(Error::Numerical("another reason".into()))
        });
        assert_eq!(failed.unwrap(), None);
        // The coil never rates.
        assert_eq!(search(0.01, |_| 1.5).0, None);
        // Nothing condenses at the higher flow.
        assert_eq!(rated_flow(0.01, 2.0, |_| Ok(None)).unwrap(), None);
        let stopped = rated_flow(0.01, 2.0, |_| Err(Error::Cancelled));
        assert!(matches!(stopped, Err(Error::Cancelled)));
    }
}
