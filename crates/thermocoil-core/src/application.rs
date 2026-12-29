//! Engineering duty vocabulary used to select rating and airside models.
//!
//! An engineer chooses the coil family and its duty. The solver's selector
//! (`thermocoil_solver::selection`) maps that choice, the working fluid, the
//! bore, the mass flux and the inlet state onto the narrow validated rating
//! models in [`RatingModel`].

use serde::{Deserialize, Serialize};

use crate::model::RatingModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoilFamily {
    FinTube,
    Microchannel,
}

impl CoilFamily {
    pub const ALL: [Self; 2] = [Self::FinTube, Self::Microchannel];

    pub const fn label(self) -> &'static str {
        match self {
            Self::FinTube => "Fin-and-tube",
            Self::Microchannel => "Microchannel (MCHE)",
        }
    }

    pub const fn duties(self) -> &'static [Duty] {
        match self {
            Self::FinTube => &[Duty::Condenser, Duty::Evaporator, Duty::WaterCoil],
            Self::Microchannel => &[Duty::Condenser, Duty::Evaporator, Duty::WaterCoil],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Duty {
    Condenser,
    Evaporator,
    WaterCoil,
}

impl Duty {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Condenser => "Condenser",
            Self::Evaporator => "Evaporator",
            Self::WaterCoil => "Water coil",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Application {
    pub family: CoilFamily,
    pub duty: Duty,
}

impl Application {
    pub const fn new(family: CoilFamily, duty: Duty) -> Self {
        Self { family, duty }
    }

    pub fn label(self) -> String {
        format!(
            "{} {}",
            self.family.label(),
            self.duty.label().to_lowercase()
        )
    }

    /// The duty that an existing rating model represents.
    pub fn of_model(model: RatingModel) -> Self {
        let family = if model.is_microchannel() {
            CoilFamily::Microchannel
        } else {
            CoilFamily::FinTube
        };
        let duty = if model.condenser_fluid().is_some()
            || model == RatingModel::DryR134aCondensation
            || model.microchannel_condenser_fluid().is_some()
        {
            Duty::Condenser
        } else if model.boiling_fluid().is_some()
            || model.evaporator_fluid().is_some()
            || model.microchannel_evaporator_fluid().is_some()
        {
            Duty::Evaporator
        } else {
            Duty::WaterCoil
        };
        Self { family, duty }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_every_rating_model_maps_to_one_duty() {
        use RatingModel as M;
        for (model, family, duty) in [
            (M::DrySinglePhase, CoilFamily::FinTube, Duty::WaterCoil),
            (M::WetChilledWater, CoilFamily::FinTube, Duty::WaterCoil),
            (
                M::DryR134aCondensation,
                CoilFamily::FinTube,
                Duty::Condenser,
            ),
            (M::DryR410aCondenser, CoilFamily::FinTube, Duty::Condenser),
            (
                M::DryR32LowFlowCondenser,
                CoilFamily::FinTube,
                Duty::Condenser,
            ),
            (
                M::DryR134aEvaporation,
                CoilFamily::FinTube,
                Duty::Evaporator,
            ),
            (M::R32Evaporator, CoilFamily::FinTube, Duty::Evaporator),
            (
                M::DryMicrochannel,
                CoilFamily::Microchannel,
                Duty::WaterCoil,
            ),
            (
                M::R410aMicrochannelCondenser,
                CoilFamily::Microchannel,
                Duty::Condenser,
            ),
            (
                M::R32MicrochannelPreDryoutEvaporator,
                CoilFamily::Microchannel,
                Duty::Evaporator,
            ),
        ] {
            assert_eq!(Application::of_model(model), Application::new(family, duty));
        }
    }
}
