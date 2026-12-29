//! How closely the iterations of a finished rating closed.
//!
//! Most iterations that miss their tolerance stop the rating with an error.
//! Four can still end in a rating, each with its own warning: the cabinet
//! airflow, its exchange with the coil, and two pressure balances that meet a
//! step of a friction law.

use std::fmt;

use crate::{Rating, microchannel::PassRating};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolverStatus {
    /// Every iteration met its tolerance.
    Converged,
    /// A pressure balance was accepted on a wider tolerance, because a friction
    /// law steps at the balanced flow.
    WiderTolerance(Vec<&'static str>),
    /// The cabinet airflow left the face velocities and the duty approximate.
    NotConverged(Vec<&'static str>),
}

impl fmt::Display for SolverStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Converged => f.write_str("converged"),
            Self::WiderTolerance(open) => {
                write!(f, "converged on a wider tolerance: {}", open.join("; "))
            }
            Self::NotConverged(open) => write!(f, "not fully converged: {}", open.join("; ")),
        }
    }
}

impl Rating {
    /// How closely the iterations of this rating closed.
    pub fn solver_status(&self) -> SolverStatus {
        let mut open = Vec::new();
        if let Some(flow) = &self.cabinet_airflow {
            if !flow.converged {
                open.push("the cabinet airflow did not settle");
            }
            if !flow.outlet_settled {
                open.push(
                    "the coil outlet air still changed by more than 0.2% between the last two airflow solutions",
                );
            }
        }
        let airflow_settled = open.is_empty();
        if self.segment_balance.is_some_and(|balance| balance.stalled) {
            open.push(
                "the outlet pressures of the two segments agree within 0.01% of the pressure drop, not within 1 Pa",
            );
        }
        let second = self.coil_segments.iter().map(|s| &s.microchannel);
        if std::iter::once(&self.microchannel)
            .chain(second)
            .flatten()
            .flat_map(|core| &core.passes)
            .any(PassRating::stepped)
        {
            open.push(
                "the tube outlet pressures of a flat-tube pass agree within 1% of the tube pressure loss",
            );
        }
        if open.is_empty() {
            SolverStatus::Converged
        } else if airflow_settled {
            SolverStatus::WiderTolerance(open)
        } else {
            SolverStatus::NotConverged(open)
        }
    }
}

#[cfg(test)]
mod tests {
    use thermocoil_core::model::Project;
    use thermocoil_properties::{IdealMoistAir, WaterTable};

    use super::*;
    use crate::{SegmentBalance, rate};

    /// Analytical: the results are edited by hand, because no project is known
    /// that ends in these states.
    #[test]
    fn analytical_status_names_what_was_accepted_short_of_its_tolerance() {
        let project = Project::illustrative_microchannel();
        let mut rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
        assert_eq!(rating.solver_status(), SolverStatus::Converged);
        assert_eq!(rating.solver_status().to_string(), "converged");

        let balance = |stalled| SegmentBalance {
            outlet_pressure_spread_pa: 2.0,
            criterion_pa: 2.5,
            stalled,
            iterations: 9,
        };
        rating.segment_balance = Some(balance(false));
        assert_eq!(rating.solver_status(), SolverStatus::Converged);
        rating.segment_balance = Some(balance(true));
        let status = rating.solver_status();
        assert!(matches!(&status, SolverStatus::WiderTolerance(open) if open.len() == 1));
        assert!(
            status
                .to_string()
                .starts_with("converged on a wider tolerance: the outlet pressures")
        );

        let pass = &mut rating.microchannel.as_mut().unwrap().passes[0];
        let drop = pass.fluid_in.pressure_pa.0 - pass.mixed_out.pressure_pa.0;
        pass.outlet_pressure_spread_pa = 0.005 * drop;
        let status = rating.solver_status();
        assert!(matches!(&status, SolverStatus::WiderTolerance(open) if open.len() == 2));
        assert!(status.to_string().contains("; the tube outlet pressures"));
    }
}
