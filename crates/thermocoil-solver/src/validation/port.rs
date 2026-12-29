//! Matched terminal-pressure, quality and film comparisons for multiport tests.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    correlation::condensing_port::{
        JIGE_FRICTION_ID, JIGE_KOYAMA_FILM_ID, PORT_FILM_ID, PORT_FRICTION_ID,
        PORT_VAPOR_QUALITY_RANGE,
    },
    model::{CondenserFluid, FluidProperties, fraction},
    positive,
    units::PressurePa,
};

use super::{Campaign, ComparisonScope, MAX_CASES, identity, required, statistics::Moments};
use crate::port_condensation::{
    MAX_PORT_SECTION_CELLS, PortCondensationInput, PortSectionInput, PortSectionState,
    SECTION_ACCELERATION, SECTION_MODEL, SectionMode, rectangular_port_flow_area, solve_section,
};

pub const FORMAT: &str = "thermocoil-port-validation/1";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortDataset {
    pub format: String,
    pub campaign: Campaign,
    pub cases: Vec<PortCase>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortCase {
    pub id: String,
    pub source_record: String,
    #[serde(default)]
    pub notes: String,
    pub fluid: CondenserFluid,
    pub ports: u32,
    pub total_mass_flow_kg_s: f64,
    pub hydraulic_diameter_m: f64,
    pub aspect_ratio: f64,
    pub roughness_m: f64,
    pub inlet_pressure_pa_absolute: PressurePa,
    pub inlet_vapor_mass_quality: f64,
    pub zones: Vec<CoolingZone>,
    #[serde(default)]
    pub evaluate_jige_koyama: bool,
    pub observed: PortObservations,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoolingZone {
    pub length_m: f64,
    pub cells: usize,
    /// Per unit internal wetted area of all identical ports in the zone.
    pub internal_heat_flux_w_m2: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortObservations {
    pub outlet_pressure_pa_absolute: Measurement,
    pub outlet_vapor_mass_quality: Measurement,
    pub outlet_quality_basis: OutletQualityBasis,
    pub effective_film_w_m2k: Option<Measurement>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    pub value: f64,
    pub standard_uncertainty: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutletQualityBasis {
    Independent,
    DerivedFromPrescribedHeat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    PressureLossPa,
    OutletVaporMassQuality,
    OutletVaporMassQualityDerivedFromPrescribedHeat,
    #[serde(rename = "kim_mudawar_effective_film_w_m2k")]
    KimMudawarEffectiveFilmWM2K,
    #[serde(rename = "jige_koyama_effective_film_w_m2k")]
    JigeKoyamaEffectiveFilmWM2K,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub metric: Metric,
    pub observed: Measurement,
    pub predicted: Option<f64>,
    pub error: Option<f64>,
    pub within_standard_uncertainty: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub fluid: CondenserFluid,
    pub metric: Metric,
    pub available: usize,
    pub total: usize,
    pub observed_outside_model_range: usize,
    pub bias: Option<f64>,
    pub mae: Option<f64>,
    pub rmse: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct PortReport<'a> {
    pub format: &'static str,
    pub model: &'static str,
    pub friction_correlation: &'static str,
    pub acceleration_model: &'static str,
    pub film_correlation: &'static str,
    pub alternate_film_correlation: &'static str,
    pub dataset: &'a PortDataset,
    pub cases: Vec<PortCaseReport<'a>>,
    pub summary: Vec<Summary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub friction_comparison: Option<FrictionComparisonSummary>,
}

#[derive(Debug, Serialize)]
pub struct PortCaseReport<'a> {
    pub id: &'a str,
    pub provider_version: String,
    pub observed_outlet_outside_model_range: bool,
    pub prediction: Option<PortPrediction>,
    pub failure: Option<String>,
    pub comparisons: Vec<Comparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jige_friction: Option<JigeFrictionCase>,
}

#[derive(Debug, Serialize)]
pub struct JigeFrictionCase {
    pub prediction: Option<PortHydraulicPrediction>,
    pub failure: Option<String>,
    pub comparisons: [Comparison; 2],
}

#[derive(Debug, Serialize)]
pub struct FrictionComparisonSummary {
    pub candidate_correlation: &'static str,
    pub paired: Vec<PairedSummary>,
}

#[derive(Debug, Serialize)]
pub struct PairedSummary {
    pub fluid: CondenserFluid,
    pub metric: Metric,
    pub total: usize,
    pub available_pairs: usize,
    pub observed_outside_model_range: usize,
    pub kim_mudawar: ErrorSummary,
    pub jige_inoue_koyama: ErrorSummary,
}

#[derive(Debug, Serialize)]
pub struct ErrorSummary {
    pub bias: Option<f64>,
    pub mae: Option<f64>,
    pub rmse: Option<f64>,
}

impl From<Moments> for ErrorSummary {
    fn from(errors: Moments) -> Self {
        Self {
            bias: errors.bias(),
            mae: errors.mae(),
            rmse: errors.rmse(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PortHydraulicPrediction {
    pub outlet: PortSectionState,
    pub mass_flux_kg_m2s: f64,
    pub internal_heat_transfer_area_m2: f64,
    pub heat_removed_w: f64,
    pub energy_residual_w: f64,
    pub friction_loss_pa: f64,
    pub acceleration_loss_pa: f64,
    pub pressure_loss_pa: f64,
    pub momentum_residual_pa: f64,
    pub zone_outlets: Vec<PortSectionState>,
}

#[derive(Debug, Serialize)]
pub struct PortPrediction {
    pub outlet: PortSectionState,
    pub mass_flux_kg_m2s: f64,
    pub internal_heat_transfer_area_m2: f64,
    /// Total heat for the specimen, prescribed by the zone inputs.
    pub heat_removed_w: f64,
    pub energy_residual_w: f64,
    pub friction_loss_pa: f64,
    pub acceleration_loss_pa: f64,
    pub pressure_loss_pa: f64,
    pub momentum_residual_pa: f64,
    pub kim_mudawar_effective_film_w_m2k: f64,
    pub jige_koyama_effective_film_w_m2k: Option<f64>,
    pub jige_koyama_unavailable: Option<String>,
    pub zone_outlets: Vec<PortSectionState>,
}

impl PortDataset {
    pub fn validate(&self) -> Result<()> {
        if self.format != FORMAT || !(1..=MAX_CASES).contains(&self.cases.len()) {
            return Err(Error::Input(format!(
                "a {FORMAT} dataset requires 1 to {MAX_CASES} cases"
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
        if self
            .campaign
            .scope
            .is_some_and(|scope| scope != ComparisonScope::Component)
        {
            return Err(Error::Input(
                "matched port tests have component scope".into(),
            ));
        }
        let mut ids = HashSet::new();
        let mut records = HashSet::new();
        for case in &self.cases {
            required("test id", &case.id)?;
            required("source record", &case.source_record)?;
            if !ids.insert(identity(&case.id)) || !records.insert(identity(&case.source_record)) {
                return Err(Error::Input(format!(
                    "duplicate test or source record for {}",
                    case.id
                )));
            }
            case.validate()
                .map_err(|error| Error::Input(format!("test {}: {error}", case.id)))?;
        }
        Ok(())
    }
}

impl PortCase {
    fn validate(&self) -> Result<()> {
        if self.fluid == CondenserFluid::R134a || self.ports == 0 {
            return Err(Error::Input(
                "a port test needs R32 or R410A and at least one port".into(),
            ));
        }
        positive("total refrigerant mass flow", self.total_mass_flow_kg_s)?;
        positive("port hydraulic diameter", self.hydraulic_diameter_m)?;
        positive("port aspect ratio", self.aspect_ratio)?;
        thermocoil_core::nonnegative("roughness", self.roughness_m)?;
        positive("inlet absolute pressure", self.inlet_pressure_pa_absolute.0)?;
        fraction("inlet vapor mass quality", self.inlet_vapor_mass_quality)?;
        let measured = &self.observed;
        positive(
            "observed outlet absolute pressure",
            measured.outlet_pressure_pa_absolute.value,
        )?;
        fraction(
            "observed outlet vapor mass quality",
            measured.outlet_vapor_mass_quality.value,
        )?;
        for point in [
            Some(measured.outlet_pressure_pa_absolute),
            Some(measured.outlet_vapor_mass_quality),
            measured.effective_film_w_m2k,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(uncertainty) = point.standard_uncertainty {
                positive("standard measurement uncertainty", uncertainty)?;
            }
        }
        if let Some(film) = measured.effective_film_w_m2k {
            positive("observed effective film", film.value)?;
        }
        let mut cells = 0;
        for zone in &self.zones {
            positive("cooling zone length", zone.length_m)?;
            positive(
                "internal condensation heat flux",
                zone.internal_heat_flux_w_m2,
            )?;
            if zone.cells == 0 {
                return Err(Error::Input(
                    "every cooling zone requires at least one cell".into(),
                ));
            }
            cells = usize::saturating_add(cells, zone.cells);
        }
        if !(1..=MAX_PORT_SECTION_CELLS).contains(&cells) {
            return Err(Error::Input(format!(
                "cooling zones require 1 to {MAX_PORT_SECTION_CELLS} cells in total"
            )));
        }
        Ok(())
    }
}

pub fn compare_port_sections<'a, 'p>(
    dataset: &'a PortDataset,
    provider_for: impl Fn(CondenserFluid) -> &'p dyn FluidProperties,
) -> Result<PortReport<'a>> {
    compare_port_sections_with_options(dataset, provider_for, PortComparisonOptions::default())
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PortComparisonOptions {
    /// Independently march the same specimen and compare hydraulic endpoints.
    pub compare_jige_friction: bool,
}

#[derive(Default)]
struct PairedGroup {
    total: usize,
    observed_outside_model_range: usize,
    baseline: Moments,
    candidate: Moments,
}

pub fn compare_port_sections_with_options<'a, 'p>(
    dataset: &'a PortDataset,
    provider_for: impl Fn(CondenserFluid) -> &'p dyn FluidProperties,
    options: PortComparisonOptions,
) -> Result<PortReport<'a>> {
    dataset.validate()?;
    let mut cases = Vec::with_capacity(dataset.cases.len());
    let mut groups = BTreeMap::<_, (usize, usize, Moments)>::new();
    let mut paired = BTreeMap::<_, PairedGroup>::new();
    for case in &dataset.cases {
        let provider = provider_for(case.fluid);
        let (prediction, failure) = match predict(case, provider) {
            Ok(value) => (Some(value), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let comparisons = compare(case, prediction.as_ref());
        let (lo, hi) = case.fluid.pressure_limits();
        let observed_outside = !(lo..=hi)
            .contains(&case.observed.outlet_pressure_pa_absolute.value)
            || !PORT_VAPOR_QUALITY_RANGE.contains(&case.observed.outlet_vapor_mass_quality.value);
        for row in &comparisons {
            let (total, outside, errors) = groups.entry((case.fluid, row.metric)).or_default();
            *total += 1;
            if observed_outside {
                *outside += 1;
            } else if let Some(error) = row.error {
                errors.add(error);
            }
        }
        let jige_friction = options.compare_jige_friction.then(|| {
            let (prediction, failure) =
                match predict_sections(case, provider, SectionMode::CampaignJigeFriction) {
                    Ok((hydraulics, _)) => (Some(hydraulics), None),
                    Err(error) => (None, Some(error.to_string())),
                };
            let candidate_rows = compare_hydraulics(
                case,
                prediction.as_ref().map(|p| (p.pressure_loss_pa, p.outlet)),
            );
            for (baseline, candidate) in comparisons.iter().zip(&candidate_rows) {
                let group = paired.entry((case.fluid, candidate.metric)).or_default();
                group.total += 1;
                if observed_outside {
                    group.observed_outside_model_range += 1;
                } else if let (Some(baseline), Some(candidate)) = (baseline.error, candidate.error)
                {
                    group.baseline.add(baseline);
                    group.candidate.add(candidate);
                }
            }
            JigeFrictionCase {
                prediction,
                failure,
                comparisons: candidate_rows,
            }
        });
        cases.push(PortCaseReport {
            id: &case.id,
            provider_version: provider.version().to_owned(),
            observed_outlet_outside_model_range: observed_outside,
            prediction,
            failure,
            comparisons,
            jige_friction,
        });
    }
    let summary = groups
        .into_iter()
        .map(
            |((fluid, metric), (total, observed_outside_model_range, errors))| Summary {
                fluid,
                metric,
                available: errors.count(),
                total,
                observed_outside_model_range,
                bias: errors.bias(),
                mae: errors.mae(),
                rmse: errors.rmse(),
            },
        )
        .collect();
    Ok(PortReport {
        format: "thermocoil-port-validation-report/1",
        model: SECTION_MODEL,
        friction_correlation: PORT_FRICTION_ID,
        acceleration_model: SECTION_ACCELERATION,
        film_correlation: PORT_FILM_ID,
        alternate_film_correlation: JIGE_KOYAMA_FILM_ID,
        dataset,
        cases,
        summary,
        friction_comparison: options
            .compare_jige_friction
            .then(|| FrictionComparisonSummary {
                candidate_correlation: JIGE_FRICTION_ID,
                paired: paired
                    .into_iter()
                    .map(|((fluid, metric), group)| PairedSummary {
                        fluid,
                        metric,
                        total: group.total,
                        available_pairs: group.baseline.count(),
                        observed_outside_model_range: group.observed_outside_model_range,
                        kim_mudawar: group.baseline.into(),
                        jige_inoue_koyama: group.candidate.into(),
                    })
                    .collect(),
            }),
    })
}

fn predict(case: &PortCase, provider: &dyn FluidProperties) -> Result<PortPrediction> {
    let (hydraulics, films) = predict_sections(case, provider, SectionMode::CampaignBaseline)?;
    let Some(films) = films else {
        return Err(Error::Numerical(
            "campaign film calculation is missing".into(),
        ));
    };
    Ok(PortPrediction {
        outlet: hydraulics.outlet,
        mass_flux_kg_m2s: hydraulics.mass_flux_kg_m2s,
        internal_heat_transfer_area_m2: hydraulics.internal_heat_transfer_area_m2,
        heat_removed_w: hydraulics.heat_removed_w,
        energy_residual_w: hydraulics.energy_residual_w,
        friction_loss_pa: hydraulics.friction_loss_pa,
        acceleration_loss_pa: hydraulics.acceleration_loss_pa,
        pressure_loss_pa: hydraulics.pressure_loss_pa,
        momentum_residual_pa: hydraulics.momentum_residual_pa,
        kim_mudawar_effective_film_w_m2k: films.kim_mudawar,
        jige_koyama_effective_film_w_m2k: films.jige_koyama,
        jige_koyama_unavailable: films.jige_unavailable,
        zone_outlets: hydraulics.zone_outlets,
    })
}

struct CampaignFilms {
    kim_mudawar: f64,
    jige_koyama: Option<f64>,
    jige_unavailable: Option<String>,
}

fn predict_sections(
    case: &PortCase,
    provider: &dyn FluidProperties,
    mode: SectionMode,
) -> Result<(PortHydraulicPrediction, Option<CampaignFilms>)> {
    let compute_film = matches!(mode, SectionMode::CampaignBaseline);
    let ports = f64::from(case.ports);
    let flow_area = rectangular_port_flow_area(case.hydraulic_diameter_m, case.aspect_ratio);
    let mut inlet = PortCondensationInput {
        fluid: case.fluid,
        pressure_pa_absolute: case.inlet_pressure_pa_absolute,
        vapor_mass_quality: case.inlet_vapor_mass_quality,
        mass_flux_kg_m2s: case.total_mass_flow_kg_s / (flow_area * ports),
        hydraulic_diameter_m: case.hydraulic_diameter_m,
        aspect_ratio: case.aspect_ratio,
        roughness_m: case.roughness_m,
    };
    let mut initial = None;
    let mut zone_outlets = Vec::with_capacity(case.zones.len());
    let (mut area, mut heat, mut friction) = (0.0, 0.0, 0.0);
    let (mut kim_delta_area, mut jige_delta_area) = (0.0, 0.0);
    let mut jige_unavailable = None;
    for (index, zone) in case.zones.iter().enumerate() {
        let input = PortSectionInput {
            inlet,
            length_m: zone.length_m,
            cells: zone.cells,
            internal_heat_flux_w_m2: zone.internal_heat_flux_w_m2,
            include_jige_koyama_film: compute_film
                && case.evaluate_jige_koyama
                && jige_unavailable.is_none(),
        };
        let section = solve_section(input, provider, mode)
            .map_err(|error| Error::Numerical(format!("cooling zone {}: {error}", index + 1)))?;
        if let Some(error) = section.wall_film_error {
            jige_unavailable = Some(format!("cooling zone {}: {error}", index + 1));
        }
        initial.get_or_insert(section.inlet);
        inlet.pressure_pa_absolute = section.outlet.pressure_pa_absolute;
        inlet.vapor_mass_quality = section.outlet.vapor_mass_quality;
        zone_outlets.push(section.outlet);
        area += section.internal_area_m2 * ports;
        heat += section.heat_removed_w * ports;
        friction += section.friction_loss_pa;
        if let Some(film) = section.kim_film {
            kim_delta_area += section.heat_removed_w * ports / film;
        }
        if let Some(film) = section.jige_film {
            jige_delta_area += section.heat_removed_w * ports / film;
        }
    }
    let (Some(initial), Some(&outlet)) = (initial, zone_outlets.last()) else {
        return Err(Error::Input(
            "a matched port test requires a cooling zone".into(),
        ));
    };
    let pressure_loss = initial.pressure_pa_absolute.0 - outlet.pressure_pa_absolute.0;
    let acceleration = outlet.momentum_flux_pa - initial.momentum_flux_pa;
    let energy =
        case.total_mass_flow_kg_s * (initial.enthalpy_j_kg.0 - outlet.enthalpy_j_kg.0) - heat;
    positive("modeled specimen wetted area", area)?;
    positive("modeled specimen heat removal", heat)?;
    let hydraulics = PortHydraulicPrediction {
        outlet,
        mass_flux_kg_m2s: inlet.mass_flux_kg_m2s,
        internal_heat_transfer_area_m2: area,
        heat_removed_w: heat,
        energy_residual_w: energy,
        friction_loss_pa: friction,
        acceleration_loss_pa: acceleration,
        pressure_loss_pa: pressure_loss,
        momentum_residual_pa: pressure_loss - friction - acceleration,
        zone_outlets,
    };
    if !compute_film {
        return Ok((hydraulics, None));
    }
    let kim_mudawar = heat / kim_delta_area;
    positive("effective Kim–Mudawar film", kim_mudawar)?;
    let jige_koyama = if case.evaluate_jige_koyama && jige_unavailable.is_none() {
        let film = heat / jige_delta_area;
        positive("effective Jige–Koyama film", film)?;
        Some(film)
    } else {
        None
    };
    Ok((
        hydraulics,
        Some(CampaignFilms {
            kim_mudawar,
            jige_koyama,
            jige_unavailable,
        }),
    ))
}

fn comparison(metric: Metric, observed: Measurement, predicted: Option<f64>) -> Comparison {
    let error = predicted.map(|value| value - observed.value);
    Comparison {
        metric,
        observed,
        predicted,
        error,
        within_standard_uncertainty: error
            .zip(observed.standard_uncertainty)
            .map(|(error, uncertainty)| error.abs() <= uncertainty),
    }
}

fn compare_hydraulics(
    case: &PortCase,
    predicted: Option<(f64, PortSectionState)>,
) -> [Comparison; 2] {
    let observed = &case.observed;
    let quality_metric = match observed.outlet_quality_basis {
        OutletQualityBasis::Independent => Metric::OutletVaporMassQuality,
        OutletQualityBasis::DerivedFromPrescribedHeat => {
            Metric::OutletVaporMassQualityDerivedFromPrescribedHeat
        }
    };
    [
        comparison(
            Metric::PressureLossPa,
            Measurement {
                value: case.inlet_pressure_pa_absolute.0
                    - observed.outlet_pressure_pa_absolute.value,
                ..observed.outlet_pressure_pa_absolute
            },
            predicted.map(|(loss, _)| loss),
        ),
        comparison(
            quality_metric,
            observed.outlet_vapor_mass_quality,
            predicted.map(|(_, outlet)| outlet.vapor_mass_quality),
        ),
    ]
}

fn compare(case: &PortCase, predicted: Option<&PortPrediction>) -> Vec<Comparison> {
    let mut rows = Vec::with_capacity(4);
    rows.extend(compare_hydraulics(
        case,
        predicted.map(|p| (p.pressure_loss_pa, p.outlet)),
    ));
    if let Some(film) = case.observed.effective_film_w_m2k {
        rows.push(comparison(
            Metric::KimMudawarEffectiveFilmWM2K,
            film,
            predicted.map(|p| p.kim_mudawar_effective_film_w_m2k),
        ));
        if case.evaluate_jige_koyama {
            rows.push(comparison(
                Metric::JigeKoyamaEffectiveFilmWM2K,
                film,
                predicted.and_then(|p| p.jige_koyama_effective_film_w_m2k),
            ));
        }
    }
    rows
}
