//! Traceable comparisons against measured or explicitly illustrative observations.

mod fit;
pub mod port;
mod statistics;

use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    model::{AirProperties, AirsideModel, FluidProperties, Project, RatingModel},
    nonnegative, positive,
};

use crate::{Control, Rating, rate_once};

pub use fit::{Calibration, CalibrationReport, Factor, calibrate};
pub use statistics::Summary;

pub const FORMAT: &str = "thermocoil-validation/1";
pub const MAX_CASES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Experimental,
    Illustrative,
    Analytical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonScope {
    Component,
    ReconstructedCoil,
    WholeCoil,
}

impl ComparisonScope {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Component => "Component comparison",
            Self::ReconstructedCoil => "Whole-coil reconstruction with assumptions",
            Self::WholeCoil => "Whole-coil comparison",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Campaign {
    /// Identifies a distinct data acquisition campaign, including across files.
    pub id: String,
    pub evidence: Evidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ComparisonScope>,
    pub source: String,
    pub protocol: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dataset {
    pub format: String,
    pub campaign: Campaign,
    pub cases: Vec<TestCase>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCase {
    pub id: String,
    pub source_record: String,
    pub regime: String,
    #[serde(default)]
    pub notes: String,
    pub project: Project,
    pub observations: Vec<Observation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub metric: Quantity,
    pub measured: f64,
    /// Standard uncertainty in the units of the measured quantity.
    #[serde(default)]
    pub standard_uncertainty: Option<f64>,
}

macro_rules! quantities {
    ($($variant:ident => $name:literal, $label:literal, $prediction:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum Quantity {
            $(#[serde(rename = $name)] $variant,)*
        }

        impl Quantity {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub const fn key(self) -> &'static str {
                match self { $(Self::$variant => $name,)* }
            }

            pub const fn label(self) -> &'static str {
                match self { $(Self::$variant => $label,)* }
            }

            pub fn prediction(self, rating: &Rating) -> Option<f64> {
                match self { $(Self::$variant => ($prediction)(rating),)* }
            }
        }

        impl std::str::FromStr for Quantity {
            type Err = Error;

            fn from_str(key: &str) -> Result<Self> {
                match key {
                    $($name => Ok(Self::$variant),)*
                    _ => Err(Error::Input(format!("unknown measurement quantity {key:?}"))),
                }
            }
        }
    };
}

quantities! {
    HeatToAirW => "heat_to_air_w", "Heat to air (W)", |r: &Rating| Some(r.heat_to_air_w);
    TubePressureLossPa => "tube_pressure_loss_pa", "Tube pressure loss (Pa)", |r: &Rating| Some(r.total_fluid_pressure_loss_pa);
    TubeStraightFrictionLossPa => "tube_straight_friction_loss_pa", "Tube straight friction loss (Pa)", |r: &Rating| {
        (r.circuits.is_none() && r.microchannel.is_none()).then_some(r.pressure.friction_pa)
    };
    TubeAccelerationPressureChangePa => "tube_acceleration_pressure_change_pa", "Tube acceleration pressure change (Pa)", |r: &Rating| {
        (r.circuits.is_none() && r.microchannel.is_none()).then_some(r.pressure.acceleration_pa)
    };
    AirPressureLossPa => "air_pressure_loss_pa", "Core air pressure loss (Pa)", |r: &Rating| r.air_pressure_loss_pa;
    FluidOutletTemperatureK => "fluid_outlet_temperature_k", "Fluid outlet temperature (K)", |r: &Rating| Some(r.fluid_out.temperature_k.0);
    FluidOutletPressurePaAbsolute => "fluid_outlet_pressure_pa_absolute", "Fluid outlet pressure (Pa absolute)", |r: &Rating| Some(r.fluid_out.pressure_pa.0);
    FluidOutletEnthalpyJKg => "fluid_outlet_enthalpy_j_kg", "Fluid outlet enthalpy (J/kg)", |r: &Rating| Some(r.fluid_out.enthalpy_j_kg.0);
    AirOutletTemperatureK => "air_outlet_temperature_k", "Air outlet temperature (K)", |r: &Rating| Some(r.air_out.temperature_k.0);
    AirOutletHumidityRatio => "air_outlet_humidity_ratio_kg_kgda", "Air outlet humidity ratio (kg/kg dry air)", |r: &Rating| Some(r.air_out.humidity_ratio_kg_kgda);
    CondensateKgS => "condensate_kg_s", "Condensate (kg/s)", |r: &Rating| {
        if r.inputs.setup.model == RatingModel::WetChilledWater {
            r.airside_condensation.as_ref().map(|c| c.transfer.condensate_kg_s)
        } else {
            Some(0.0)
        }
    };
    StraightTubeInventoryKg => "straight_tube_inventory_kg", "Straight-tube fluid inventory (kg)", |r: &Rating| Some(r.straight_tube_inventory_kg);
    TotalChargeKg => "total_charge_kg", "Whole-system charge (kg)", |_| None;
    SensibleHeatToAirW => "sensible_heat_to_air_w", "Sensible heat to air (W)", |r: &Rating| Some(r.sensible_heat_to_air_w);
    DryEffectiveAirFilm => "dry_effective_air_film_w_m2k", "Effective dry airside film (W/m²·K)", |r: &Rating| r.dry_effective_air_film_w_m2k;
    DryAirMassFlowKgS => "dry_air_mass_flow_kg_s", "Dry-air mass flow (kg/s)", |r: &Rating| Some(r.dry_air_mass_flow_kg_s());
    InletAirVolumeFlowM3S => "inlet_air_volume_flow_m3_s", "Inlet air volume flow (m³/s)", |r: &Rating| Some(r.inlet_air_volume_flow_m3_s());
}

impl Dataset {
    pub fn validate(&self) -> Result<()> {
        if self.format != FORMAT || !(1..=MAX_CASES).contains(&self.cases.len()) {
            return Err(Error::Input(format!(
                "a {FORMAT} dataset requires 1 to {MAX_CASES} tests"
            )));
        }
        required("campaign id", &self.campaign.id)?;
        required(
            "source citation or laboratory reference",
            &self.campaign.source,
        )?;
        required(
            "experimental or verification protocol",
            &self.campaign.protocol,
        )?;
        let mut ids = HashSet::new();
        let mut records = HashSet::new();
        for case in &self.cases {
            required("test id", &case.id)?;
            required("source record", &case.source_record)?;
            required("operating regime", &case.regime)?;
            if !ids.insert(identity(&case.id)) || !records.insert(identity(&case.source_record)) {
                return Err(Error::Input(format!(
                    "duplicate test or source record for {}",
                    case.id
                )));
            }
            case.project
                .validate_project()
                .map_err(|e| Error::Input(format!("test {} project: {e}", case.id)))?;
            if case.observations.is_empty() {
                return Err(Error::Input(format!(
                    "test {} has no observations",
                    case.id
                )));
            }
            let mut quantities = HashSet::new();
            for observed in &case.observations {
                if !quantities.insert(observed.metric) {
                    return Err(Error::Input(format!(
                        "test {} repeats {}",
                        case.id,
                        observed.metric.key()
                    )));
                }
                observed
                    .validate()
                    .map_err(|e| Error::Input(format!("test {}: {e}", case.id)))?;
            }
        }
        Ok(())
    }
}

impl Observation {
    fn validate(self) -> Result<()> {
        let label = self.metric.label();
        let x = self.measured;
        match self.metric {
            Quantity::FluidOutletTemperatureK
            | Quantity::AirOutletTemperatureK
            | Quantity::FluidOutletPressurePaAbsolute => positive(label, x)?,
            Quantity::CondensateKgS
            | Quantity::StraightTubeInventoryKg
            | Quantity::TotalChargeKg
            | Quantity::DryEffectiveAirFilm
            | Quantity::DryAirMassFlowKgS
            | Quantity::InletAirVolumeFlowM3S
            | Quantity::AirOutletHumidityRatio => nonnegative(label, x)?,
            _ => thermocoil_core::model::finite(label, x)?,
        }
        if let Some(uncertainty) = self.standard_uncertainty {
            positive("standard measurement uncertainty", uncertainty)?;
        }
        Ok(())
    }
}

fn required(name: &str, text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(Error::Input(format!("{name} is required")));
    }
    Ok(())
}

fn identity(text: &str) -> String {
    text.trim().to_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tolerance {
    pub metric: Quantity,
    pub absolute: f64,
    pub relative: f64,
    /// Below this measured magnitude, percentage errors are omitted.
    #[serde(default)]
    pub percentage_floor: f64,
}

#[derive(Debug, Serialize)]
pub struct ValidationReport {
    pub format: &'static str,
    pub software_version: &'static str,
    pub campaign: Campaign,
    pub tolerances: Vec<Tolerance>,
    pub tests: Vec<TestResult>,
    pub summary: Vec<Summary>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "analysis", content = "result", rename_all = "snake_case")]
pub enum Report {
    Validation(ValidationReport),
    Calibration(Box<CalibrationReport>),
    AirsideComparison(Box<AirsideComparison>),
}

impl Report {
    pub fn stages(&self) -> [Option<(&'static str, &ValidationReport)>; 4] {
        match self {
            Self::Validation(report) => [Some(("validation", report)), None, None, None],
            Self::Calibration(r) => [
                Some(("calibration_baseline", &r.calibration_baseline)),
                Some(("calibration_fitted", &r.calibration_fitted)),
                Some(("independent_baseline", &r.independent_baseline)),
                Some(("independent_fitted", &r.independent_fitted)),
            ],
            Self::AirsideComparison(r) => [
                Some(("baseline_airside", &r.baseline)),
                Some(("alternate_airside", &r.alternate)),
                None,
                None,
            ],
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AirsideComparison {
    pub alternate_model: AirsideModel,
    pub baseline: ValidationReport,
    pub alternate: ValidationReport,
}

#[derive(Debug, Serialize)]
pub struct TestResult {
    pub id: String,
    pub source_record: String,
    pub regime: String,
    pub notes: String,
    pub inputs: Project,
    pub model: &'static str,
    pub airside_model: &'static str,
    pub model_version: Option<&'static str>,
    pub fluid_provider_version: Option<String>,
    pub air_provider_version: Option<String>,
    pub failure: Option<String>,
    pub comparisons: Vec<Comparison>,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    #[serde(flatten)]
    pub observation: Observation,
    pub predicted: Option<f64>,
    pub error: Option<f64>,
    pub absolute_error: Option<f64>,
    pub relative_error: Option<f64>,
    pub in_tolerance: Option<bool>,
    pub in_standard_uncertainty: Option<bool>,
}

pub type Providers = (Box<dyn FluidProperties>, Box<dyn AirProperties>);

pub fn validate(
    dataset: &Dataset,
    tolerances: &[Tolerance],
    resolve: impl FnMut(&Project) -> Result<Providers>,
    cancelled: &AtomicBool,
) -> Result<ValidationReport> {
    dataset.validate()?;
    let bands = checked_tolerances(tolerances)?;
    Prepared::new(dataset, resolve, cancelled)?.report(Evaluation::Baseline, &bands)
}

pub fn compare_airside(
    dataset: &Dataset,
    tolerances: &[Tolerance],
    alternate_model: AirsideModel,
    resolve: impl FnMut(&Project) -> Result<Providers>,
    cancelled: &AtomicBool,
) -> Result<AirsideComparison> {
    dataset.validate()?;
    let bands = checked_tolerances(tolerances)?;
    if dataset
        .cases
        .iter()
        .all(|case| case.project.setup.airside_model == alternate_model)
    {
        return Err(Error::Input(
            "all tests already use the alternate airside model".into(),
        ));
    }
    let checks = Prepared::new(dataset, resolve, cancelled)?;
    Ok(AirsideComparison {
        alternate_model,
        baseline: checks.report(Evaluation::Baseline, &bands)?,
        alternate: checks.report(Evaluation::Airside(alternate_model), &bands)?,
    })
}

fn checked_tolerances(tolerances: &[Tolerance]) -> Result<BTreeMap<Quantity, Tolerance>> {
    let mut bands = BTreeMap::new();
    for &band in tolerances {
        nonnegative("absolute tolerance", band.absolute)?;
        nonnegative("relative tolerance", band.relative)?;
        nonnegative("percentage error floor", band.percentage_floor)?;
        if bands.insert(band.metric, band).is_some() {
            return Err(Error::Input(format!(
                "duplicate tolerance for {}",
                band.metric.key()
            )));
        }
    }
    Ok(bands)
}

struct Prepared<'a> {
    dataset: &'a Dataset,
    cases: Vec<Result<Providers>>,
    cancelled: &'a AtomicBool,
}

#[derive(Clone, Copy)]
enum Evaluation {
    Baseline,
    Calibrated(Factor, f64),
    Airside(AirsideModel),
}

impl<'a> Prepared<'a> {
    fn new(
        dataset: &'a Dataset,
        mut resolve: impl FnMut(&Project) -> Result<Providers>,
        cancelled: &'a AtomicBool,
    ) -> Result<Self> {
        let mut cases = Vec::with_capacity(dataset.cases.len());
        for case in &dataset.cases {
            check_cancel(cancelled)?;
            cases.push(resolve(&case.project));
        }
        Ok(Self {
            dataset,
            cases,
            cancelled,
        })
    }

    fn run(&self, index: usize, project: &Project) -> Result<Rating> {
        check_cancel(self.cancelled)?;
        let (fluid, air) = self.cases[index]
            .as_ref()
            .map_err(|err| Error::Property(err.to_string()))?;
        rate_once(
            project,
            fluid.as_ref(),
            air.as_ref(),
            Some(Control {
                cancelled: self.cancelled,
                progress: &|_| {},
            }),
        )
    }

    fn report(
        &self,
        evaluation: Evaluation,
        bands: &BTreeMap<Quantity, Tolerance>,
    ) -> Result<ValidationReport> {
        let mut tests = Vec::with_capacity(self.cases.len());
        for (i, case) in self.dataset.cases.iter().enumerate() {
            let mut inputs = case.project.clone();
            match evaluation {
                Evaluation::Baseline => {}
                Evaluation::Calibrated(factor, scale) => factor.apply(&mut inputs, scale)?,
                Evaluation::Airside(model) => inputs.setup.airside_model = model,
            }
            let rating = match self.run(i, &inputs) {
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                outcome => outcome,
            };
            let comparisons = case
                .observations
                .iter()
                .map(|&o| {
                    let predicted = rating
                        .as_ref()
                        .ok()
                        .and_then(|r| o.metric.prediction(r))
                        .filter(|p| p.is_finite());
                    statistics::compare(o, predicted, bands.get(&o.metric))
                })
                .collect::<Result<_>>()?;
            tests.push(TestResult {
                id: case.id.clone(),
                source_record: case.source_record.clone(),
                regime: case.regime.clone(),
                notes: case.notes.clone(),
                model: inputs.setup.model.label(),
                airside_model: inputs.setup.airside_model.label(),
                inputs,
                model_version: rating.as_ref().ok().map(|r| r.model_version),
                fluid_provider_version: rating
                    .as_ref()
                    .ok()
                    .map(|r| r.fluid_provider_version.clone()),
                air_provider_version: rating.as_ref().ok().map(|r| r.air_provider_version.clone()),
                failure: rating.err().map(|e| e.to_string()),
                comparisons,
            });
        }
        let summary = statistics::summarize(&tests);
        Ok(ValidationReport {
            format: FORMAT,
            software_version: env!("CARGO_PKG_VERSION"),
            campaign: self.dataset.campaign.clone(),
            tolerances: bands.values().copied().collect(),
            tests,
            summary,
        })
    }
}

fn check_cancel(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
