mod nsga;
mod sampling;

use std::{
    collections::HashSet,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    correlation::{Excursion, ExcursionLog},
    fabrication::{BuiltCore, CostEstimate, CostModel, Fabrication, Manufacturing},
    model::{AirProperties, AirsideModel, FluidProperties, Project},
};

use crate::{
    Control, EXTRAPOLATION_WARNING, Rating, SUPPLIED_FILM_NOTES, rate_once, rating_storage,
    selection::{calculate_film, calculated_film},
    threads::{CoreShare, cores},
};

pub use sampling::{Axis, Domain, Level, MAX_CASES, POPULATION, Sampling, Variable};

const VERSION: &str = "thermocoil-study/1";
/// How often a study shows itself to its caller while no design ends.
const PULSE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudySpec {
    pub sampling: Sampling,
    pub axes: Vec<Axis>,
    #[serde(default)]
    pub objectives: Vec<Objective>,
    #[serde(default)]
    pub constraints: Vec<Constraint>,
    #[serde(default)]
    pub manufacturing: Manufacturing,
    #[serde(default)]
    pub cost: Option<CostModel>,
    #[serde(default)]
    pub verification: Option<Verification>,
    /// Keeps the air film stored in the project in every design, also where
    /// automatic selection calculated it. Without this, such a film is
    /// calculated for each design. A measured film is kept either way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_air_film: bool,
    /// What the study is and where its inputs come from, for the reader.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

impl StudySpec {
    /// Illustrative factors and rates for the built-in dry hot-water coil.
    pub fn illustrative() -> Self {
        use thermocoil_core::fabrication::{ChargeBasis, MaterialPrice, ProcessCharge};
        let source = "Illustrative input for software verification. No supplier quotation.";
        Self {
            sampling: Sampling::Factorial,
            axes: [
                (Variable::LengthM, vec![0.45, 0.55, 0.65, 0.75, 0.85]),
                (Variable::ParallelCircuits, vec![1.0, 2.0, 3.0, 4.0]),
            ]
            .into_iter()
            .map(|(variable, values)| Axis {
                variable,
                domain: Domain::Levels {
                    values: values.into_iter().map(Level::Number).collect(),
                },
            })
            .collect(),
            objectives: vec![
                Objective {
                    metric: Metric::TotalCost,
                    goal: Goal::Minimize,
                },
                Objective {
                    metric: Metric::HeatToAirW,
                    goal: Goal::Maximize,
                },
            ],
            constraints: vec![
                Constraint {
                    metric: Metric::HeatToAirW,
                    min: Some(3_400.0),
                    max: None,
                },
                Constraint {
                    metric: Metric::FluidPressureLossPa,
                    min: None,
                    max: Some(65_000.0),
                },
            ],
            manufacturing: Manufacturing {
                max_length_m: Some(0.85),
                min_wall_m: Some(0.0007),
                min_fin_gap_m: Some(0.0015),
                min_return_radius_m: Some(0.010),
                available_axial_clearance_m: Some(0.019),
                ..Default::default()
            },
            cost: Some(CostModel {
                currency: "USD".into(),
                scrap_fraction: 0.05,
                materials: [("c12200", 11.0), ("aa3003-o", 3.0)]
                    .into_iter()
                    .map(|(id, rate)| MaterialPrice {
                        material_id: id.into(),
                        price_per_kg: rate,
                        source: source.into(),
                    })
                    .collect(),
                charges: [
                    ("Assembly", ChargeBasis::Coil, 6.0),
                    ("Return bend work", ChargeBasis::RoundReturn, 0.33),
                ]
                .into_iter()
                .map(|(name, basis, rate)| ProcessCharge {
                    name: name.into(),
                    basis,
                    rate,
                    source: source.into(),
                })
                .collect(),
            }),
            verification: Some(Verification {
                segments_per_leg: 64,
                shortlist: 12,
            }),
            keep_air_film: false,
            notes: source.into(),
        }
    }
}

impl StudySpec {
    /// Checks the study against a baseline project that is ready to rate, and
    /// returns the number of designs it evaluates.
    pub fn case_count(&self, project: &Project) -> Result<usize> {
        let points = self.check(project)?;
        Ok(self.total(&points))
    }

    /// Designs to rate in all.
    fn total(&self, first: &[Vec<Level>]) -> usize {
        match self.sampling {
            Sampling::Nsga2 {
                population,
                generations,
                ..
            } => population * generations,
            _ => first.len(),
        }
    }

    fn search(&self) -> Option<nsga::Search<'_>> {
        let Sampling::Nsga2 {
            population,
            generations,
            seed,
        } = self.sampling
        else {
            return None;
        };
        Some(nsga::Search {
            axes: &self.axes,
            objectives: &self.objectives,
            constraints: &self.constraints,
            population,
            generations,
            seed,
        })
    }

    /// The generation of a design of a genetic search, counted from 1.
    pub fn generation(&self, id: usize) -> Option<usize> {
        self.search().filter(|_| id > 0).map(|s| s.generation(id))
    }

    /// Every design known from the rated `cases`: all of them for a fixed
    /// sample, and the generations so far for a genetic search.
    fn points(&self, first: Vec<Vec<Level>>, cases: &[Case]) -> Vec<Vec<Level>> {
        match self.search() {
            Some(search) => search.points(first, cases),
            None => first,
        }
    }

    fn check(&self, project: &Project) -> Result<Vec<Vec<Level>>> {
        let cores = BuiltCore::of(project)?;
        self.manufacturing.validate()?;
        if let Some(cost) = &self.cost {
            cost.validate()?;
            cost.estimate_coil(&cores)?;
        }
        let mut metrics = HashSet::new();
        for objective in &self.objectives {
            if !metrics.insert(objective.metric) {
                return Err(Error::Input("duplicate objective metric".into()));
            }
        }
        for limit in &self.constraints {
            if limit.min.is_none() && limit.max.is_none()
                || limit
                    .min
                    .into_iter()
                    .chain(limit.max)
                    .any(|x| !x.is_finite())
                || limit.min.zip(limit.max).is_some_and(|(lo, hi)| lo > hi)
            {
                return Err(Error::Input(format!(
                    "invalid limits for {}",
                    limit.metric.label()
                )));
            }
        }
        if self
            .objectives
            .iter()
            .map(|x| x.metric)
            .chain(self.constraints.iter().map(|x| x.metric))
            .any(|m| m == Metric::TotalCost)
            && self.cost.is_none()
        {
            return Err(Error::Input(
                "a cost objective or constraint requires explicit prices".into(),
            ));
        }
        if matches!(self.sampling, Sampling::Nsga2 { .. }) && self.objectives.is_empty() {
            return Err(Error::Input(
                "a genetic search needs at least one result to maximize or minimize".into(),
            ));
        }
        if !self.objectives.is_empty() {
            let verify = self.verification.ok_or_else(|| {
                Error::Input("optimization requires a verification mesh and shortlist".into())
            })?;
            if verify.segments_per_leg <= project.setup.segments_per_leg
                || !(1..=32).contains(&verify.shortlist)
            {
                return Err(Error::Input(
                    "verify with a finer mesh and shortlist 1–32 candidates".into(),
                ));
            }
        }
        sampling::build(project, &self.axes, self.sampling)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    HeatToAirW,
    CoolingDutyW,
    FluidPressureLossPa,
    AirPressureLossPa,
    InventoryKg,
    MetalMassKg,
    CoreVolumeM3,
    TotalCost,
    OutletSuperheatK,
    OutletSubcoolingK,
    MaxPassFlowCv,
    AirVolumeFlowM3S,
    FaceVelocityVariation,
    LowestSegmentSuperheatK,
    LowestSegmentSubcoolingK,
}

impl Metric {
    pub const ALL: [Self; 15] = [
        Self::HeatToAirW,
        Self::CoolingDutyW,
        Self::FluidPressureLossPa,
        Self::AirPressureLossPa,
        Self::OutletSubcoolingK,
        Self::OutletSuperheatK,
        Self::LowestSegmentSubcoolingK,
        Self::LowestSegmentSuperheatK,
        Self::MetalMassKg,
        Self::InventoryKg,
        Self::CoreVolumeM3,
        Self::TotalCost,
        Self::MaxPassFlowCv,
        Self::AirVolumeFlowM3S,
        Self::FaceVelocityVariation,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::HeatToAirW => "Heat to air (W)",
            Self::CoolingDutyW => "Heat removed from air (W)",
            Self::FluidPressureLossPa => "Tube pressure loss (Pa)",
            Self::AirPressureLossPa => "Air pressure loss (Pa)",
            Self::InventoryKg => "Straight-tube fluid inventory (kg)",
            Self::MetalMassKg => "Straight core metal mass (kg)",
            Self::CoreVolumeM3 => "Core envelope volume (m³)",
            Self::TotalCost => "Estimated cost",
            Self::OutletSuperheatK => "Outlet superheat (K)",
            Self::OutletSubcoolingK => "Outlet subcooling (K)",
            Self::MaxPassFlowCv => "Maximum pass flow CV (fraction)",
            Self::AirVolumeFlowM3S => "Inlet air volume flow (m³/s)",
            Self::FaceVelocityVariation => "Face velocity variation (fraction)",
            Self::LowestSegmentSuperheatK => "Lowest segment outlet superheat (K)",
            Self::LowestSegmentSubcoolingK => "Lowest segment outlet subcooling (K)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goal {
    Minimize,
    Maximize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Objective {
    pub metric: Metric,
    pub goal: Goal,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Constraint {
    pub metric: Metric,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub segments_per_leg: u32,
    pub shortlist: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Feasible,
    Infeasible,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RatedMetrics {
    pub model_version: String,
    pub heat_to_air_w: f64,
    pub fluid_pressure_loss_pa: f64,
    pub air_pressure_loss_pa: Option<f64>,
    pub inventory_kg: f64,
    pub outlet_superheat_k: Option<f64>,
    pub outlet_subcooling_k: Option<f64>,
    /// The lower outlet superheat of the two segments, or the coil's own.
    /// `None` when a segment outlet is not superheated vapor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowest_segment_superheat_k: Option<f64>,
    /// The lower outlet subcooling of the two segments, or the coil's own.
    /// `None` when a segment outlet is not subcooled liquid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowest_segment_subcooling_k: Option<f64>,
    /// The largest of every pass of every segment.
    pub max_pass_flow_cv: Option<f64>,
    /// At the inlet air state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_volume_flow_m3_s: Option<f64>,
    /// Standard deviation over the mean of a calculated cabinet airflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face_velocity_variation: Option<f64>,
    pub fluid_outlet_pressure_pa_absolute: f64,
    pub fluid_outlet_temperature_k: f64,
    pub air_outlet_temperature_k: f64,
    pub energy_residual_w: f64,
    pub momentum_residual_pa: f64,
    pub warnings: Vec<String>,
    /// Correlations this candidate evaluated outside their source data, which
    /// its extrapolation warning refers to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extrapolations: Vec<Excursion>,
}

impl From<Rating> for RatedMetrics {
    fn from(r: Rating) -> Self {
        // The least over the segments, available only when both have it.
        let lowest = |coil: Option<f64>, part: fn(&crate::CoilSegmentRating) -> Option<f64>| {
            if r.coil_segments.is_empty() {
                return coil;
            }
            r.coil_segments
                .iter()
                .map(part)
                .try_fold(f64::INFINITY, |least, x| Some(least.min(x?)))
        };
        let lowest_segment_superheat_k =
            lowest(r.fluid_out_superheat_k, |s| s.fluid_out_superheat_k);
        let lowest_segment_subcooling_k =
            lowest(r.fluid_out_subcooling_k, |s| s.fluid_out_subcooling_k);
        let max_pass_flow_cv = r
            .microchannel
            .iter()
            .chain(
                r.coil_segments
                    .iter()
                    .filter_map(|s| s.microchannel.as_ref()),
            )
            .flat_map(|m| &m.passes)
            .map(|p| p.flow_coefficient_of_variation)
            .max_by(f64::total_cmp);
        Self {
            lowest_segment_superheat_k,
            lowest_segment_subcooling_k,
            model_version: r.model_version.into(),
            heat_to_air_w: r.heat_to_air_w,
            fluid_pressure_loss_pa: r.total_fluid_pressure_loss_pa,
            air_pressure_loss_pa: r.air_pressure_loss_pa,
            inventory_kg: r.straight_tube_inventory_kg,
            outlet_superheat_k: r.fluid_out_superheat_k,
            outlet_subcooling_k: r.fluid_out_subcooling_k,
            air_volume_flow_m3_s: Some(r.inlet_air_volume_flow_m3_s()),
            face_velocity_variation: r.cabinet_airflow.as_ref().map(|a| a.velocity_variation),
            max_pass_flow_cv,
            fluid_outlet_pressure_pa_absolute: r.fluid_out.pressure_pa.0,
            fluid_outlet_temperature_k: r.fluid_out.temperature_k.0,
            air_outlet_temperature_k: r.air_out.temperature_k.0,
            energy_residual_w: r.energy_residual_w,
            momentum_residual_pa: r.momentum_residual_pa,
            warnings: r.warnings.into_iter().map(str::to_owned).collect(),
            extrapolations: r.extrapolations,
        }
    }
}

/// What a study says about the air film that it calculates for a design.
fn film_note(model: AirsideModel) -> String {
    format!(
        "Air film calculated for this design by {} at inlet air.",
        model.label()
    )
}

impl RatedMetrics {
    /// Adds what the rating does not know about an air film that the study
    /// calculated and gave it as a number: the correlation, and where that was
    /// evaluated outside its source data.
    fn add_calculated_film(&mut self, model: AirsideModel, outside: &[Excursion]) {
        let note = film_note(model);
        match self
            .warnings
            .iter_mut()
            .find(|note| SUPPLIED_FILM_NOTES.contains(&note.as_str()))
        {
            Some(supplied) => *supplied = format!("{note} Air pressure loss is unavailable."),
            None => self.warnings.insert(0, note),
        }
        if outside.is_empty() {
            return;
        }
        let mut log = ExcursionLog::default();
        log.merge(outside);
        log.merge(&self.extrapolations);
        self.extrapolations = log.into_entries();
        if !self.warnings.iter().any(|w| w == EXTRAPOLATION_WARNING) {
            self.warnings.push(EXTRAPOLATION_WARNING.into());
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Case {
    /// Candidate IDs are one-based. Zero identifies the unchanged baseline.
    pub id: usize,
    pub levels: Vec<Level>,
    pub segments_per_leg: u32,
    pub status: Status,
    pub reasons: Vec<String>,
    /// The whole coil: both segments of a coil that has two.
    pub fabrication: Option<Fabrication>,
    /// Each segment of a coil that has two; empty for a single coil.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segment_fabrication: Vec<Fabrication>,
    /// The air film that the study calculated for this design, also where the
    /// manufacturing limits stop it. `None` in a study that calculates none,
    /// and for a design whose film cannot be calculated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_film_w_m2k: Option<f64>,
    pub cost: Option<CostEstimate>,
    pub rating: Option<RatedMetrics>,
}

impl Case {
    pub fn metric(&self, metric: Metric) -> Option<f64> {
        let value = match metric {
            Metric::MetalMassKg => self.fabrication?.metal_mass_kg(),
            Metric::CoreVolumeM3 if self.segment_fabrication.is_empty() => {
                self.fabrication?.core_volume_m3()
            }
            Metric::CoreVolumeM3 => self
                .segment_fabrication
                .iter()
                .map(|f| f.core_volume_m3())
                .sum(),
            Metric::TotalCost => self.cost.as_ref()?.total,
            other => {
                let r = self.rating.as_ref()?;
                match other {
                    Metric::HeatToAirW => r.heat_to_air_w,
                    Metric::CoolingDutyW => -r.heat_to_air_w,
                    Metric::FluidPressureLossPa => r.fluid_pressure_loss_pa,
                    Metric::AirPressureLossPa => r.air_pressure_loss_pa?,
                    Metric::InventoryKg => r.inventory_kg,
                    Metric::OutletSuperheatK => r.outlet_superheat_k?,
                    Metric::OutletSubcoolingK => r.outlet_subcooling_k?,
                    Metric::LowestSegmentSuperheatK => r.lowest_segment_superheat_k?,
                    Metric::LowestSegmentSubcoolingK => r.lowest_segment_subcooling_k?,
                    Metric::MaxPassFlowCv => r.max_pass_flow_cv?,
                    Metric::AirVolumeFlowM3S => r.air_volume_flow_m3_s?,
                    Metric::FaceVelocityVariation => r.face_velocity_variation?,
                    _ => unreachable!("geometry and price handled above"),
                }
            }
        };
        value.is_finite().then_some(value)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sensitivity {
    pub variable: Variable,
    pub metric: Metric,
    pub derivative_per_si_unit: Option<f64>,
    pub elasticity: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StudyReport {
    pub format: String,
    pub software_version: String,
    pub fluid_provider_version: String,
    pub air_provider_version: String,
    pub project: Project,
    pub spec: StudySpec,
    /// The correlation with which the study calculates the air film of each
    /// design. `None` where every design has the film stored in the project, or
    /// where the project names a correlation for its rating.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_film_model: Option<AirsideModel>,
    pub candidate_count: usize,
    pub baseline: Option<Case>,
    pub cases: Vec<Case>,
    /// Results that wait for an earlier design: they take their turn in
    /// `cases`, or in `verified` once every design is rated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ahead: Vec<Case>,
    pub verified: Vec<Case>,
    pub verified_front: Vec<usize>,
    pub sensitivity: Vec<Sensitivity>,
    pub complete: bool,
}

impl StudyReport {
    /// Every rated design. Those that wait for an earlier one come last.
    pub fn designs(&self) -> impl Iterator<Item = &Case> {
        let screening = self.cases.len() < self.candidate_count;
        let ahead = self.ahead.iter().filter(move |_| screening);
        self.cases.iter().chain(ahead)
    }

    /// The number of designs rated and confirmed so far.
    pub fn result_count(&self) -> usize {
        self.cases.len() + self.ahead.len() + self.verified.len()
    }

    /// Restore any rated candidate at the baseline axial mesh.
    pub fn candidate_project(&self, id: usize) -> Result<Project> {
        let mut project = self.rebuild(id)?;
        project.notes.push_str(&format!(
            "\nStudy design {id} from baseline project “{}”.{}",
            self.project.name,
            self.film_note()
        ));
        project.name = format!("Study design {id}");
        project.validate_run()?;
        Ok(project)
    }

    fn rebuild(&self, id: usize) -> Result<Project> {
        let original = self
            .designs()
            .find(|r| r.id == id)
            .ok_or_else(|| Error::Input("the study has no such case ID".into()))?;
        let first = sampling::build(&self.project, &self.spec.axes, self.spec.sampling)?;
        let regenerated = self.spec.points(first, &self.cases);
        if regenerated
            .get(id - 1)
            .is_none_or(|levels| !same_levels(levels, &original.levels))
        {
            return Err(Error::Input(
                "the design levels do not match the study".into(),
            ));
        }
        let mut project = sampling::apply(&self.project, &self.spec.axes, &regenerated[id - 1])?;
        if self.air_film_model.is_some() {
            project.setup.air_film_w_m2k = original.air_film_w_m2k.ok_or_else(|| {
                Error::Input("the study calculated no air film for this design".into())
            })?;
        }
        Ok(project)
    }

    /// The origin of the air film of a restored design, for its notes.
    fn film_note(&self) -> String {
        self.air_film_model
            .map_or_else(String::new, |model| format!(" {}", film_note(model)))
    }

    /// Restore a recommended project at its verified axial mesh.
    pub fn recommended_project(&self, id: usize) -> Result<Project> {
        if !self.complete || !self.verified_front.contains(&id) {
            return Err(Error::Input(
                "select a fully verified recommendation".into(),
            ));
        }
        if !self
            .verified
            .iter()
            .any(|c| c.id == id && c.status == Status::Feasible && c.rating.is_some())
        {
            return Err(Error::Input(
                "the recommendation is missing a feasible verification rating".into(),
            ));
        }
        let mut project = self.rebuild(id)?;
        project.setup.segments_per_leg = self
            .spec
            .verification
            .ok_or_else(|| Error::Input("missing verification mesh".into()))?
            .segments_per_leg;
        project.notes.push_str(&format!(
            "\nVerified study case {id} from baseline project “{}”.{}",
            self.project.name,
            self.film_note()
        ));
        project.name = format!("Verified design case {id}");
        project.validate_run()?;
        Ok(project)
    }
}

pub struct StudyControl<'a> {
    pub cancelled: &'a AtomicBool,
    pub workers: usize,
    pub budget_mib: u32,
    /// Counts each design as soon as it is rated.
    pub rated: Option<&'a AtomicUsize>,
}

pub struct Study<'a> {
    project: &'a Project,
    spec: &'a StudySpec,
    /// The fixed sample, or the first generation of a genetic search.
    points: Vec<Vec<Level>>,
    total: usize,
    fluid: &'a dyn FluidProperties,
    air: &'a dyn AirProperties,
    /// Calculates the air film of each design. `None` where the ratings use
    /// the film or the correlation of the project.
    film: Option<DesignFilm<'a>>,
}

/// The correlation that gave the open project its air film, and the air
/// properties with which it is evaluated.
#[derive(Clone, Copy)]
struct DesignFilm<'a> {
    model: AirsideModel,
    air: &'a dyn AirProperties,
}

impl<'a> Study<'a> {
    /// Checks the study against the open project. `fluid` and `air` are the
    /// property providers that the project names.
    ///
    /// Where automatic selection calculated the air film that the project
    /// stores, the study calculates the film of every design from the same
    /// correlation. See [`Self::with_film_air`] for the air properties.
    pub fn prepare(
        project: &'a Project,
        spec: &'a StudySpec,
        fluid: &'a dyn FluidProperties,
        air: &'a dyn AirProperties,
    ) -> Result<Self> {
        project.validate_run()?;
        if fluid.provider_id() != project.fluid.backend || air.provider_id() != project.air.backend
        {
            return Err(Error::Input(
                "property providers do not match the baseline project".into(),
            ));
        }
        let points = spec.check(project)?;
        Ok(Self {
            project,
            spec,
            total: spec.total(&points),
            points,
            fluid,
            air,
            film: None,
        }
        .with_film_air(air))
    }

    /// Takes the air properties with which automatic selection calculates air
    /// films, where they differ from those of the project. Only with them does
    /// the study recognize a calculated film, and rate each design with the
    /// film that automatic selection would give it.
    pub fn with_film_air(mut self, air: &'a dyn AirProperties) -> Self {
        let model = if self.spec.keep_air_film {
            None
        } else {
            calculated_film(self.project, air)
        };
        self.film = model.map(|model| DesignFilm { model, air });
        self
    }

    /// The correlation with which the study calculates the air film of each
    /// design, if it calculates any.
    pub fn air_film_model(&self) -> Option<AirsideModel> {
        self.film.map(|film| film.model)
    }

    pub fn empty_report(&self) -> StudyReport {
        StudyReport {
            format: VERSION.into(),
            software_version: env!("CARGO_PKG_VERSION").into(),
            fluid_provider_version: self.fluid.version().into(),
            air_provider_version: self.air.version().into(),
            project: self.project.clone(),
            spec: self.spec.clone(),
            air_film_model: self.air_film_model(),
            candidate_count: self.total,
            baseline: None,
            cases: Vec::new(),
            ahead: Vec::new(),
            verified: Vec::new(),
            verified_front: Vec::new(),
            sensitivity: Vec::new(),
            complete: false,
        }
    }

    /// Rates the designs that `report` lacks and confirms the best of them.
    ///
    /// `completed` sees the study before its first new design, after every
    /// design that `report` gains and about once a second in between, so that
    /// a caller that saves the study can try again. An error from it ends the
    /// study. However the study ends, `report` keeps every design that was
    /// rated and can be continued.
    pub fn run(
        &self,
        report: &mut StudyReport,
        control: &StudyControl<'_>,
        mut completed: impl FnMut(&StudyReport) -> Result<()>,
    ) -> Result<()> {
        self.validate_report(report)?;
        if !(1..=64).contains(&control.workers) || control.budget_mib == 0 {
            return Err(Error::Input(
                "the study requires 1–64 workers and a positive mesh budget".into(),
            ));
        }
        cancel(control)?;
        if report.complete {
            return Ok(());
        }
        let budget = u64::from(control.budget_mib) * 1_048_576;
        let mesh = self.project.setup.segments_per_leg;
        if report.baseline.is_none() {
            let baseline =
                self.prepare_case(0, Vec::new(), Ok(self.project.clone()), mesh, budget)?;
            report.baseline = Some(self.evaluate(baseline, control.cancelled)?);
        }
        completed(report)?;
        // `control.workers` limits the designs rated at once. The cabinet
        // airflow of each also runs on the pool, on every core.
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(control.workers.max(cores()))
            .build()
            .map_err(|e| Error::Numerical(format!("cannot start study workers: {e}")))?;
        let mut points = self.spec.points(self.points.clone(), &report.cases);
        while report.cases.len() < self.total {
            cancel(control)?;
            // A genetic search knows its next generation once the last is rated.
            if report.cases.len() == points.len() {
                points = self.spec.points(self.points.clone(), &report.cases);
                if report.cases.len() == points.len() {
                    return Err(Error::Numerical(
                        "the genetic search produced no new generation".into(),
                    ));
                }
            }
            let missing: Vec<usize> = (report.cases.len() + 1..=points.len())
                .filter(|id| !report.ahead.iter().any(|case| case.id == *id))
                .collect();
            // Earlier results that a genetic search may repeat.
            let earlier = if self.spec.search().is_some() {
                report.cases.clone()
            } else {
                Vec::new()
            };
            let known = &points;
            let baseline = report.baseline.clone();
            self.stream(
                &pool,
                control,
                budget,
                missing.len(),
                |k| {
                    let (id, point) = (missing[k], &known[missing[k] - 1]);
                    if let Some(job) = self.repeat(id, point, &earlier) {
                        return Ok(job);
                    }
                    let project = self.design(point);
                    // The open design among the candidates is the baseline.
                    if let (Ok(project), Some(baseline)) = (&project, &baseline)
                        && project == self.project
                    {
                        return Ok(Job::known(id, point, baseline));
                    }
                    self.prepare_case(id, point.clone(), project, mesh, budget)
                },
                true,
                |case| {
                    report.ahead.extend(case);
                    while let Some(case) = in_turn(&mut report.ahead, report.cases.len() + 1) {
                        report.cases.push(case);
                    }
                    completed(report)
                },
            )?;
        }
        let finalists = self.finalists(&report.cases);
        if report
            .verified
            .iter()
            .map(|r| r.id)
            .ne(finalists.iter().take(report.verified.len()).map(|r| r.id))
        {
            return Err(Error::Input(
                "checkpoint verification order does not match the shortlist".into(),
            ));
        }
        if let Some(settings) = self.spec.verification {
            cancel(control)?;
            let turns: Vec<usize> = finalists.iter().map(|row| row.id).collect();
            let missing: Vec<usize> = turns[report.verified.len()..]
                .iter()
                .copied()
                .filter(|id| !report.ahead.iter().any(|case| case.id == *id))
                .collect();
            self.stream(
                &pool,
                control,
                budget,
                missing.len(),
                |k| {
                    let point = &points[missing[k] - 1];
                    self.prepare_case(
                        missing[k],
                        point.clone(),
                        self.design(point),
                        settings.segments_per_leg,
                        budget,
                    )
                },
                false,
                |case| {
                    report.ahead.extend(case);
                    while let Some(case) = turns
                        .get(report.verified.len())
                        .and_then(|id| in_turn(&mut report.ahead, *id))
                    {
                        report.verified.push(case);
                    }
                    completed(report)
                },
            )?;
        }
        let best = ranked(&report.verified, &self.spec.objectives);
        report.verified_front = non_dominated(&best).into_iter().map(|x| x.id).collect();
        report.sensitivity = self.sensitivity(report);
        report.complete = true;
        completed(report)
    }

    /// Rates `count` designs. A worker starts the next design as soon as it is
    /// free and the memory budget allows, so one slow rating does not hold up
    /// the others. The designs being rated share every core, so a few designs
    /// are each rated on several. `keep` takes each design as it ends, in any
    /// order, and `None` now and then while none does. A stop ends the ratings
    /// under way. After an error no design starts, but those being rated
    /// finish and are kept too.
    #[allow(clippy::too_many_arguments)]
    fn stream(
        &self,
        pool: &rayon::ThreadPool,
        control: &StudyControl<'_>,
        budget: u64,
        count: usize,
        mut prepare: impl FnMut(usize) -> Result<Job>,
        counted: bool,
        mut keep: impl FnMut(Option<Case>) -> Result<()>,
    ) -> Result<()> {
        let share = CoreShare::new();
        let (tx, rx) = mpsc::channel::<(u64, Result<Case>)>();
        pool.in_place_scope(|scope| {
            let (mut next, mut ended) = (0, 0);
            let (mut running, mut in_use) = (0_usize, 0_u64);
            let mut failure = None;
            let mut waiting: Option<Job> = None;
            loop {
                // Start designs while there are free workers and memory.
                while failure.is_none()
                    && !control.cancelled.load(Ordering::Relaxed)
                    && running < control.workers
                {
                    let job = match waiting.take() {
                        Some(job) => job,
                        None if next < count => {
                            next += 1;
                            match prepare(next - 1) {
                                Ok(job) => job,
                                Err(error) => {
                                    failure = Some(error);
                                    break;
                                }
                            }
                        }
                        None => break,
                    };
                    let bytes = job.bytes;
                    if running > 0 && in_use + bytes > budget {
                        waiting = Some(job);
                        break;
                    }
                    (running, in_use) = (running + 1, in_use + bytes);
                    let (tx, share) = (tx.clone(), share.clone());
                    scope.spawn(move |_| {
                        let row = share.rate(|| self.evaluate(job, control.cancelled));
                        if counted
                            && row.is_ok()
                            && let Some(rated) = control.rated
                        {
                            rated.fetch_add(1, Ordering::Relaxed);
                        }
                        let _ = tx.send((bytes, row));
                    });
                }
                if running == 0 {
                    break;
                }
                // `evaluate` returns even when a rating crashes. A design that
                // did not would leave the study waiting here for ever.
                let kept = match rx.recv_timeout(PULSE) {
                    Ok((bytes, row)) => {
                        (running, in_use) = (running - 1, in_use - bytes);
                        match row {
                            Ok(case) => {
                                ended += 1;
                                keep(Some(case))
                            }
                            Err(Error::Cancelled) => Ok(()),
                            Err(error) => Err(error),
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => keep(None),
                    Err(RecvTimeoutError::Disconnected) => {
                        unreachable!("this thread can send too")
                    }
                };
                if let Err(error) = kept {
                    failure.get_or_insert(error);
                }
            }
            match failure {
                Some(error) => Err(error),
                None if ended < count => Err(Error::Cancelled),
                None => Ok(()),
            }
        })
    }

    fn validate_report(&self, r: &StudyReport) -> Result<()> {
        // A genetic search is replayed from the saved results.
        let points = self.spec.points(self.points.clone(), &r.cases);
        if r.format != VERSION
            || r.software_version != env!("CARGO_PKG_VERSION")
            || r.fluid_provider_version != self.fluid.version()
            || r.air_provider_version != self.air.version()
            || &r.project != self.project
            || &r.spec != self.spec
            || r.air_film_model != self.air_film_model()
            || r.candidate_count != self.total
            || r.cases.len() > points.len()
            || (r.baseline.is_none() && !r.cases.is_empty())
            || r.baseline.as_ref().is_some_and(|row| {
                row.id != 0
                    || !row.levels.is_empty()
                    || row.segments_per_leg != self.project.setup.segments_per_leg
            })
            || r.cases.iter().enumerate().any(|(i, row)| {
                row.id != i + 1
                    || row.segments_per_leg != self.project.setup.segments_per_leg
                    || !same_levels(&row.levels, &points[i])
            })
            || !r.verified.is_empty()
                && (r.cases.len() != self.total
                    || self.spec.verification.is_none_or(|v| {
                        r.verified.len() > v.shortlist
                            || r.verified
                                .iter()
                                .any(|row| row.segments_per_leg != v.segments_per_leg)
                    }))
            || (r.complete && (r.baseline.is_none() || r.cases.len() != self.total))
            || (!r.complete && (!r.verified_front.is_empty() || !r.sensitivity.is_empty()))
        {
            return Err(Error::Input(
                "checkpoint does not match this study, project or property providers".into(),
            ));
        }
        if !r.verified.is_empty() || r.complete {
            let finalists = self.finalists(&r.cases);
            let actual = r.verified.iter();
            if (r.complete && finalists.len() != actual.len())
                || actual
                    .clone()
                    .zip(&finalists)
                    .any(|(a, b)| a.id != b.id || !same_levels(&a.levels, &b.case.levels))
                || actual.len() > finalists.len()
            {
                return Err(Error::Input(
                    "checkpoint verification rows do not match the shortlist".into(),
                ));
            }
            if r.complete {
                let ranked = ranked(&r.verified, &self.spec.objectives);
                if non_dominated(&ranked)
                    .into_iter()
                    .map(|r| r.id)
                    .ne(r.verified_front.iter().copied())
                {
                    return Err(Error::Input(
                        "checkpoint recommendations do not match the verification results".into(),
                    ));
                }
            }
        }
        if !r.ahead.is_empty() && !self.waits_its_turn(r, &points) {
            return Err(Error::Input(
                "checkpoint results ahead of their turn do not match this study".into(),
            ));
        }
        Ok(())
    }

    /// Whether every result in `ahead` belongs to the part under way, the
    /// ratings or the confirmations, and to a later turn than the next.
    fn waits_its_turn(&self, r: &StudyReport, points: &[Vec<Level>]) -> bool {
        let (mesh, later): (_, Vec<usize>) = if r.cases.len() < self.total {
            let mesh = self.project.setup.segments_per_leg;
            (mesh, (r.cases.len() + 2..=points.len()).collect())
        } else {
            let mesh = self.spec.verification.map_or(0, |v| v.segments_per_leg);
            let finalists = self.finalists(&r.cases);
            let later = finalists.iter().skip(r.verified.len() + 1);
            (mesh, later.map(|row| row.id).collect())
        };
        let mut seen = HashSet::new();
        r.baseline.is_some()
            && r.ahead.iter().all(|row| {
                later.contains(&row.id)
                    && seen.insert(row.id)
                    && row.segments_per_leg == mesh
                    && same_levels(&row.levels, &points[row.id - 1])
            })
    }

    /// A design of a genetic search that was rated before keeps that result.
    fn repeat(&self, id: usize, levels: &[Level], cases: &[Case]) -> Option<Job> {
        self.spec.search()?;
        let earlier = cases.iter().find(|c| same_levels(&c.levels, levels))?;
        Some(Job::known(id, levels, earlier))
    }

    /// The open project with the values of one design.
    fn design(&self, levels: &[Level]) -> Result<Project> {
        contain_crash(|| sampling::apply(self.project, &self.spec.axes, levels))
    }

    fn prepare_case(
        &self,
        id: usize,
        levels: Vec<Level>,
        project: Result<Project>,
        mesh: u32,
        budget: u64,
    ) -> Result<Job> {
        let mut case = Case {
            id,
            levels,
            segments_per_leg: mesh,
            status: Status::Failed,
            reasons: vec![],
            fabrication: None,
            segment_fabrication: vec![],
            air_film_w_m2k: None,
            cost: None,
            rating: None,
        };
        let candidate: Result<Option<(Project, Vec<Excursion>, u64)>> = contain_crash(|| {
            let mut project = project?;
            project.setup.segments_per_leg = mesh;
            let geometry = project.validate_run()?;
            let film = self
                .film
                .map(|film| calculate_film(&mut project, film.model, film.air));
            if let Some(Ok(_)) = film {
                case.air_film_w_m2k = Some(project.setup.air_film_w_m2k);
            }
            // Each segment is a core of its own.
            let cores = BuiltCore::of(&project)?;
            case.fabrication = Some(Fabrication::total(&cores));
            if cores.len() > 1 {
                case.segment_fabrication = cores.iter().map(|core| core.fabrication).collect();
            }
            case.reasons = self.spec.manufacturing.coil_violations(&cores);
            case.cost = self
                .spec
                .cost
                .as_ref()
                .map(|m| m.estimate_coil(&cores))
                .transpose()?;
            if !case.reasons.is_empty() {
                case.status = Status::Infeasible;
                return Ok(None);
            }
            let film_outside = film.transpose()?.unwrap_or_default();
            let bytes = rating_storage(&project, geometry, mesh)? as u64;
            Ok(Some((project, film_outside, bytes)))
        });
        match candidate {
            Ok(Some((project, film_outside, bytes))) => {
                if bytes > budget {
                    return Err(Error::Input(format!(
                        "case {id} exceeds the study mesh budget at {mesh} cells per leg; increase the study budget to at least {} MiB",
                        bytes.div_ceil(1_048_576)
                    )));
                }
                Ok(Job {
                    case,
                    project: Some(project),
                    film_outside,
                    bytes,
                })
            }
            Ok(None) => Ok(Job::ended(case)),
            Err(e) => {
                case.reasons.push(e.to_string());
                Ok(Job::ended(case))
            }
        }
    }

    /// Rates one design. An error or a crash fails this design and no other;
    /// only a stop is returned as an error.
    fn evaluate(&self, job: Job, cancelled: &AtomicBool) -> Result<Case> {
        let Job {
            mut case,
            project,
            film_outside,
            ..
        } = job;
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let Some(project) = project else {
            return Ok(case);
        };
        match contain_crash(|| self.rated(case.clone(), &project, &film_outside, cancelled)) {
            Ok(rated) => Ok(rated),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(e) => {
                case.reasons.push(e.to_string());
                Ok(case)
            }
        }
    }

    /// `case` with its rating, checked against the limits. `film_outside` is
    /// where its calculated air film lies outside the source data.
    fn rated(
        &self,
        mut case: Case,
        project: &Project,
        film_outside: &[Excursion],
        cancelled: &AtomicBool,
    ) -> Result<Case> {
        let rating = rate_once(
            project,
            self.fluid,
            self.air,
            Some(Control {
                cancelled,
                progress: &|_| {},
            }),
        )?;
        let mut rating = RatedMetrics::from(rating);
        if let Some(film) = self.film {
            rating.add_calculated_film(film.model, film_outside);
        }
        case.rating = Some(rating);
        for bound in &self.spec.constraints {
            match case.metric(bound.metric) {
                Some(x)
                    if bound.min.is_some_and(|lo| x < lo) || bound.max.is_some_and(|hi| x > hi) =>
                {
                    case.reasons.push(format!(
                        "{} = {x:.8} outside limits {:?} to {:?}",
                        bound.metric.label(),
                        bound.min,
                        bound.max
                    ));
                }
                None => case.reasons.push(format!(
                    "required metric unavailable: {}",
                    bound.metric.label()
                )),
                _ => {}
            }
        }
        for objective in &self.spec.objectives {
            if case.metric(objective.metric).is_none()
                && !self
                    .spec
                    .constraints
                    .iter()
                    .any(|c| c.metric == objective.metric)
            {
                case.reasons.push(format!(
                    "objective metric unavailable: {}",
                    objective.metric.label()
                ));
            }
        }
        case.status = if case.reasons.is_empty() {
            Status::Feasible
        } else {
            Status::Infeasible
        };
        Ok(case)
    }

    fn finalists<'b>(&self, cases: &'b [Case]) -> Vec<Ranked<'b>> {
        let Some(verify) = self
            .spec
            .verification
            .filter(|_| !self.spec.objectives.is_empty())
        else {
            return Vec::new();
        };
        let all = ranked(cases, &self.spec.objectives);
        let front = non_dominated(&all);
        let mut selected: Vec<Ranked<'b>> = Vec::new();
        // Different levels can build the same coil, such as circuit length
        // ratios that round to the same whole hairpins. It is confirmed once.
        let mut built: Vec<Option<Project>> = Vec::new();
        let mut add = |c: &Ranked<'b>| {
            if selected.len() == verify.shortlist
                || selected
                    .iter()
                    .any(|prior| prior.case.levels == c.case.levels)
            {
                return;
            }
            let project = sampling::apply(self.project, &self.spec.axes, &c.case.levels).ok();
            if project.is_some() && built.contains(&project) {
                return;
            }
            built.push(project);
            selected.push(c.clone());
        };
        for i in 0..self.spec.objectives.len() {
            if let Some(best) = front
                .iter()
                .min_by(|a, b| a.values[i].total_cmp(&b.values[i]))
            {
                add(best);
            }
        }
        for row in front {
            add(row);
        }
        for row in &all {
            add(row);
        }
        selected
    }

    fn sensitivity(&self, report: &StudyReport) -> Vec<Sensitivity> {
        if self.spec.sampling != Sampling::LocalSensitivity {
            return Vec::new();
        }
        let base = &self.points[0];
        let mut metrics: Vec<_> = self.spec.objectives.iter().map(|o| o.metric).collect();
        if metrics.is_empty() {
            metrics.push(Metric::HeatToAirW);
        }
        let mut sensitivities = Vec::new();
        for (i, axis) in self.spec.axes.iter().enumerate() {
            let left = &report.cases[1 + 2 * i];
            let right = &report.cases[2 + 2 * i];
            let (Level::Number(lo), Level::Number(hi), Level::Number(x0)) =
                (left.levels[i], right.levels[i], base[i])
            else {
                unreachable!()
            };
            for &metric in &metrics {
                let derivative = left
                    .metric(metric)
                    .zip(right.metric(metric))
                    .map(|(a, b)| (b - a) / (hi - lo))
                    .filter(|v| v.is_finite());
                let elasticity = derivative
                    .zip(report.cases[0].metric(metric))
                    .and_then(|(s, y)| (y != 0.0).then(|| s * (x0 / y)))
                    .filter(|v| v.is_finite());
                sensitivities.push(Sensitivity {
                    variable: axis.variable,
                    metric,
                    derivative_per_si_unit: derivative,
                    elasticity,
                });
            }
        }
        sensitivities
    }
}

struct Job {
    case: Case,
    project: Option<Project>,
    film_outside: Vec<Excursion>,
    bytes: u64,
}

impl Job {
    /// A design that needs no rating.
    fn ended(case: Case) -> Self {
        Self {
            case,
            project: None,
            film_outside: Vec::new(),
            bytes: 0,
        }
    }

    /// Design `id` with the result of the same design rated before.
    fn known(id: usize, levels: &[Level], rated: &Case) -> Self {
        Self::ended(Case {
            id,
            levels: levels.to_vec(),
            ..rated.clone()
        })
    }
}

/// Runs one step of a design. A crash in it, a panic, becomes an error, so it
/// fails that design and the study goes on.
///
/// No half-finished value is used afterwards: the step's own ones are dropped,
/// and the property providers that designs share set each state anew before
/// they read it.
fn contain_crash<T>(step: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(step)).unwrap_or_else(|crash| {
        let message = crash
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| crash.downcast_ref::<&str>().copied())
            .unwrap_or("no message");
        Err(Error::Numerical(format!(
            "a program error stopped this design: {message}"
        )))
    })
}

/// Takes design `id` out of the results that wait for their turn.
fn in_turn(ahead: &mut Vec<Case>, id: usize) -> Option<Case> {
    let at = ahead.iter().position(|case| case.id == id)?;
    Some(ahead.remove(at))
}

fn cancel(control: &StudyControl<'_>) -> Result<()> {
    if control.cancelled.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn same_levels(a: &[Level], b: &[Level]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (Level::Number(a), Level::Number(b)) => {
                (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs())
            }
            _ => a == b,
        })
}

#[derive(Clone)]
struct Ranked<'a> {
    id: usize,
    case: &'a Case,
    values: Vec<f64>,
}

fn ranked<'a>(cases: &'a [Case], objectives: &[Objective]) -> Vec<Ranked<'a>> {
    if objectives.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<_> = cases
        .iter()
        .filter(|c| c.status == Status::Feasible && c.rating.is_some())
        .filter_map(|case| {
            let values = objectives
                .iter()
                .map(|o| {
                    case.metric(o.metric).map(|x| {
                        if x == 0.0 {
                            0.0
                        } else if o.goal == Goal::Maximize {
                            -x
                        } else {
                            x
                        }
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Ranked {
                id: case.id,
                case,
                values,
            })
        })
        .collect();
    found.sort_by(|a, b| {
        a.values
            .iter()
            .zip(&b.values)
            .map(|(a, b)| a.total_cmp(b))
            .find(|x| !x.is_eq())
            .unwrap_or_else(|| a.id.cmp(&b.id))
    });
    found
}

fn non_dominated<'a, 'b>(all: &'b [Ranked<'a>]) -> Vec<&'b Ranked<'a>> {
    let mut front: Vec<&Ranked<'a>> = Vec::new();
    for row in all {
        if !front.iter().any(|prior| {
            let pairs = prior.values.iter().zip(&row.values);
            pairs.clone().all(|(a, b)| a <= b) && pairs.into_iter().any(|(a, b)| a < b)
        }) {
            front.push(row);
        }
    }
    front
}

#[cfg(test)]
mod tests {
    use thermocoil_properties::{IdealMoistAir, WaterTable};

    use super::*;

    #[test]
    fn analytical_a_crash_becomes_the_reason_that_a_design_failed() {
        let text = |message: &str| {
            format!("Numerical failure: a program error stopped this design: {message}")
        };
        let reason = |crash: fn()| {
            contain_crash(|| {
                crash();
                Ok(())
            })
            .unwrap_err()
            .to_string()
        };
        // A panic carries fixed text, formatted text or any other value.
        assert_eq!(reason(|| panic!("fixed")), text("fixed"));
        assert_eq!(
            reason(|| {
                let cells = std::hint::black_box(vec![0_u8; 3]);
                std::hint::black_box(cells[3]);
            }),
            text("index out of bounds: the len is 3 but the index is 3")
        );
        assert_eq!(reason(|| std::panic::panic_any(7)), text("no message"));
        // Results and ordinary errors pass through.
        assert_eq!(contain_crash(|| Ok(7)).unwrap(), 7);
        assert!(matches!(
            contain_crash(|| Err::<(), _>(Error::Cancelled)),
            Err(Error::Cancelled)
        ));

        // A design that crashes while it is built fails without a rating.
        let (project, spec) = (Project::illustrative(), StudySpec::illustrative());
        let study = Study::prepare(&project, &spec, &WaterTable, &IdealMoistAir).unwrap();
        let built = contain_crash(|| panic!("in the layout"));
        let job = study
            .prepare_case(1, Vec::new(), built, 16, 1 << 30)
            .unwrap();
        let case = study.evaluate(job, &AtomicBool::new(false)).unwrap();
        assert_eq!((case.status, &case.rating), (Status::Failed, &None));
        assert_eq!(case.reasons, [text("in the layout")]);
    }
}
