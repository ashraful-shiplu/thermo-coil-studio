//! Duty-based selection of the rating and airside models.
//!
//! The engineer chooses a coil family and a duty. The selector then picks the
//! rating model whose published envelope covers the working fluid, bore,
//! per-circuit mass flux and absolute inlet pressure, and the airside
//! correlation whose envelope covers the fin geometry and inlet air.
//!
//! With [`Applicability::Published`](thermocoil_core::model::Applicability::Published) it never widens an envelope: when nothing
//! applies it states which input lies outside which range. With the default
//! [`Applicability::Extended`](thermocoil_core::model::Applicability::Extended) it picks the nearest published model instead, by
//! the logarithmic distance of bore and mass flux from each envelope, and the
//! rating records every correlation evaluated outside its data. Structural
//! limits, such as the inlet quality a partial-path model starts from, still
//! apply. Where a one-click change resolves a conflict the selector offers it.
//!
//! The selector depends only on the core types and the air property trait, so
//! the UI, the CLI and tests share one implementation.

use std::{cell::RefCell, ops::RangeInclusive};

use serde::Serialize;
use thermocoil_core::{
    Error,
    application::{Application, CoilFamily, Duty},
    cabinet::FanPosition,
    correlation::{
        Excursion, ExcursionLog,
        grooved::{self, GroovedBore},
    },
    geometry::Arrangement,
    microchannel::MicrochannelCore,
    model::{
        AirBackend, AirProperties, AirState, AirsideModel, Applicability, CondenserFluid,
        FluidBackend, FluidInput, Project, RatingModel,
    },
    units::{MassFlowKgS, PressurePa, TemperatureK},
};

use crate::{AirsidePerformance, LouverPerformance, airside, louver, zones};

const REFRIGERANTS: [CondenserFluid; 3] = [
    CondenserFluid::R134a,
    CondenserFluid::R32,
    CondenserFluid::R410a,
];

/// How the airside film is obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AirFilmMode {
    /// Use the published correlation whose envelope covers the coil.
    #[default]
    Automatic,
    /// Use the film entered by the engineer.
    Entered,
}

/// The airside film that the rating will use.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum AirFilm {
    /// The solver calculates the film from the named correlation, in every
    /// face lane when the air differs over the face. It also predicts the
    /// core static pressure change where
    /// [`Project::predicts_air_pressure_loss`] holds.
    Predicted {
        model: AirsideModel,
        film_w_m2k: f64,
    },
    /// The named dry-surface correlation evaluated at inlet air, used as the
    /// sensible film on a dehumidifying surface with the Lewis relation.
    DrySurfaceEstimate {
        model: AirsideModel,
        film_w_m2k: f64,
    },
    /// The named dry correlation evaluated at inlet air and applied as the
    /// specified film of a face with even air, where the model has no
    /// matching pressure drop.
    Calculated {
        model: AirsideModel,
        film_w_m2k: f64,
    },
    /// The film entered by the engineer.
    Entered { film_w_m2k: f64 },
}

impl AirFilm {
    pub const fn film_w_m2k(self) -> f64 {
        match self {
            Self::Predicted { film_w_m2k, .. }
            | Self::DrySurfaceEstimate { film_w_m2k, .. }
            | Self::Calculated { film_w_m2k, .. }
            | Self::Entered { film_w_m2k } => film_w_m2k,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Predicted { model, .. } => format!("Predicted · {}", model.label()),
            Self::DrySurfaceEstimate { model, .. } => {
                format!("Estimated for a wet surface · {}", model.label())
            }
            Self::Calculated { model, .. } => {
                format!("Calculated at inlet air · {}", model.label())
            }
            Self::Entered { .. } => "Entered by the engineer".into(),
        }
    }
}

/// A one-click change that resolves an [`Issue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "fix", content = "fluid", rename_all = "snake_case")]
pub enum Fix {
    UseUniformInletAir,
    UseSpecifiedAirflow,
    UseRefrigerant(CondenserFluid),
    UseWater,
    UseIdealHeaders,
    ClearAirFouling,
}

impl Fix {
    pub fn label(self) -> String {
        match self {
            Self::UseUniformInletAir => "Use uniform inlet air".into(),
            Self::UseSpecifiedAirflow => "Use the specified airflow instead of the fan".into(),
            Self::UseRefrigerant(fluid) => format!("Use {}", fluid.name()),
            Self::UseWater => "Use water".into(),
            Self::UseIdealHeaders => "Use ideal headers without connector losses".into(),
            Self::ClearAirFouling => "Set air fouling to zero".into(),
        }
    }

    pub fn apply(self, project: &mut Project) {
        match self {
            Self::UseUniformInletAir => {
                project.air_face_map = None;
                project.cabinet = None;
            }
            Self::UseSpecifiedAirflow => project.fan_system = None,
            Self::UseRefrigerant(fluid) => {
                project.fluid.name = fluid.name().into();
                if project.fluid.backend != FluidBackend::CoolProp {
                    project.fluid.backend = fluid.table_backend();
                }
            }
            Self::UseWater => {
                project.fluid.name = "Water".into();
                if project.fluid.backend != FluidBackend::CoolProp {
                    project.fluid.backend = FluidBackend::WaterTable;
                }
            }
            Self::UseIdealHeaders => {
                if let Some(core) = &mut project.microchannel {
                    core.distributed_headers = None;
                    for tube in core.passes.iter_mut().flat_map(|pass| &mut pass.tubes) {
                        tube.entry_loss_k = 0.0;
                    }
                }
            }
            Self::ClearAirFouling => project.setup.air_fouling_m2k_w = 0.0,
        }
    }
}

/// A reason the rating cannot run yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Issue {
    pub message: String,
    pub fixes: Vec<Fix>,
}

impl Issue {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            fixes: Vec::new(),
        }
    }

    fn with(message: impl Into<String>, fixes: impl IntoIterator<Item = Fix>) -> Self {
        Self {
            message: message.into(),
            fixes: fixes.into_iter().collect(),
        }
    }
}

/// The models chosen for one duty, with plain-language reasons.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Selection {
    pub application: Application,
    pub model: RatingModel,
    pub airside_model: AirsideModel,
    pub air_film: AirFilm,
    pub dehumidifying: bool,
    pub fluid_backend: FluidBackend,
    pub air_backend: AirBackend,
    /// What was selected and why, with the governing sources.
    pub notes: Vec<String>,
    /// Blocking problems. The rating runs only when this is empty.
    pub issues: Vec<Issue>,
}

impl Selection {
    pub fn is_ready(&self) -> bool {
        self.issues.is_empty()
    }
}

/// Selects models for `application` without changing `project`.
pub fn select(
    project: &Project,
    application: Application,
    mode: AirFilmMode,
    air: &dyn AirProperties,
) -> Selection {
    configure(&mut project.clone(), application, mode, air)
}

/// Whether automatic selection would rate `project` just as it is stored: with
/// the same models, property providers and air film, and nothing left to enter.
///
/// A correlation that the project names and the film that [`configure`] writes
/// from that correlation count as the same film.
pub fn agrees_with(
    project: &Project,
    application: Application,
    mode: AirFilmMode,
    air: &dyn AirProperties,
) -> bool {
    let mut chosen = project.clone();
    let selection = configure(&mut chosen, application, mode, air);
    let stored = project.setup.airside_model;
    let same_film = match selection.air_film {
        AirFilm::Predicted { model, .. }
        | AirFilm::DrySurfaceEstimate { model, .. }
        | AirFilm::Calculated { model, .. } => model == stored,
        AirFilm::Entered { .. } => stored.is_prescribed(),
    };
    let same_loss = chosen.predicts_air_pressure_loss() == project.predicts_air_pressure_loss();
    // The film is compared above. A rating resolves the mass flow of an entered
    // volume flow by itself.
    chosen.setup.airside_model = stored;
    chosen.setup.air_film_w_m2k = project.setup.air_film_w_m2k;
    chosen.air.dry_air_mass_flow_kg_s = project.air.dry_air_mass_flow_kg_s;
    selection.is_ready() && same_film && same_loss && chosen == *project
}

/// The air film mode with which automatic selection leaves `project` as it is
/// stored, also where it has issues with it. `None` where both modes would
/// change the project.
///
/// A project read from a file can go on with automatic selection in that mode:
/// it is still rated as it was saved. A film that the engineer entered gives
/// [`AirFilmMode::Entered`], so that a later edit does not replace it. The mass
/// flow of an entered volume flow may differ, because a rating resolves it by
/// itself.
pub fn unchanged(
    project: &Project,
    application: Application,
    air: &dyn AirProperties,
) -> Option<AirFilmMode> {
    [AirFilmMode::Automatic, AirFilmMode::Entered]
        .into_iter()
        .find(|mode| {
            kept_film(project, application, *mode, air).is_some_and(|film| {
                let entered = matches!(film, AirFilm::Entered { film_w_m2k } if film_w_m2k > 0.0);
                entered == (*mode == AirFilmMode::Entered)
            })
        })
}

/// The air film of `project` where automatic selection leaves the project as
/// it is stored, apart from the mass flow of an entered volume flow.
fn kept_film(
    project: &Project,
    application: Application,
    mode: AirFilmMode,
    air: &dyn AirProperties,
) -> Option<AirFilm> {
    let mut chosen = project.clone();
    let film = configure(&mut chosen, application, mode, air).air_film;
    chosen.air.dry_air_mass_flow_kg_s = project.air.dry_air_mass_flow_kg_s;
    (chosen == *project).then_some(film)
}

/// The dry correlation from which automatic selection calculated the film that
/// `project` stores as a number, as it does with even air for wet coils,
/// fouled fins and films without a friction equation. `None` for a film that
/// was entered or measured, and for a project that names its correlation.
///
/// `air` must be the provider that automatic selection uses.
pub fn calculated_film(project: &Project, air: &dyn AirProperties) -> Option<AirsideModel> {
    if !project.setup.airside_model.is_prescribed() {
        return None;
    }
    let application = Application::of_model(project.setup.model);
    match kept_film(project, application, AirFilmMode::Automatic, air)? {
        AirFilm::DrySurfaceEstimate { model, .. } | AirFilm::Calculated { model, .. } => {
            Some(model)
        }
        AirFilm::Predicted { .. } | AirFilm::Entered { .. } => None,
    }
}

/// Writes to the specified film of `project` what the dry correlation `model`
/// gives for its geometry, airflow and inlet air. This is the film of
/// [`configure`] wherever that chooses the same correlation.
///
/// Outside the source data, an extended rating evaluates the correlation and
/// this returns where. With published ranges it is an error.
pub(crate) fn calculate_film(
    project: &mut Project,
    model: AirsideModel,
    air: &dyn AirProperties,
) -> thermocoil_core::Result<Vec<Excursion>> {
    use thermocoil_core::correlation::Envelope;
    // The rating keeps the film as a number, so only the trial names the model.
    let mut trial = project.clone();
    trial.resolve_air_flow(air)?;
    trial.setup.airside_model = model;
    let inlet = air.at_temperature(
        trial.air.pressure_pa,
        trial.air.dry_bulb_k,
        trial.air.humidity,
    )?;
    let outside = RefCell::new(ExcursionLog::default());
    let envelope = match trial.setup.applicability {
        Applicability::Published => Envelope::STRICT,
        Applicability::Extended => Envelope::recording(&outside),
    };
    let film = named_film(&trial, air, inlet, envelope)?;
    write_film(project, film);
    Ok(outside.into_inner().into_entries())
}

/// The film of the dry correlation that `project` names, at the inlet air and
/// the stored dry-air mass flow through all its tube rows.
fn named_film(
    project: &Project,
    air: &dyn AirProperties,
    inlet: AirState,
    envelope: thermocoil_core::correlation::Envelope,
) -> thermocoil_core::Result<f64> {
    let model = project.setup.airside_model;
    let mass = project.air.dry_air_mass_flow_kg_s.0;
    if project.setup.model.is_microchannel() {
        let core = project.active_microchannel()?;
        let fin = core.louver_fin.as_ref().ok_or_else(|| {
            Error::Unsupported("a calculated flat-tube air film requires louvered fins".into())
        })?;
        let d = core.derive()?;
        return if model == AirsideModel::ChangWangLouverDry {
            louver::chang_wang_film(fin, core, d, air, inlet, mass, envelope)
                .map(|film| film.film_w_m2k)
        } else {
            louver::predict(fin, core, d, air, inlet, mass, None).map(|p| p.film_w_m2k)
        };
    }
    let bank = zones::banks(project)?.swap_remove(0);
    let project = &bank;
    let d = project.derive_geometry()?;
    if model == AirsideModel::FinChannel {
        return airside::channel(project, d, air, inlet, envelope).map(|c| c.film_w_m2k);
    }
    // One row has no stagger.
    if project.geometry.rows > 1 && project.geometry.arrangement != Arrangement::Staggered {
        return Err(Error::Unsupported(format!(
            "the air film correlation {} covers staggered tube banks only",
            model.label()
        )));
    }
    if airside::one_louvered_row(project) {
        return airside::louver_film(project, d, air, inlet, mass, envelope)
            .map(|film| film.film_w_m2k);
    }
    airside::predict(project, d, air, inlet, inlet.temperature_k, envelope)?
        .map(|p| p.film_w_m2k)
        .ok_or_else(|| Error::Unsupported(format!("{} gives no air film", model.label())))
}

/// Repeats [`configure`] after an edit.
///
/// A film that the `previous` automatic selection calculated or predicted
/// belongs to the coil before the edit. When no correlation applies any more,
/// it is cleared so that it is not taken for an entered one.
pub fn reconfigure(
    project: &mut Project,
    application: Application,
    mode: AirFilmMode,
    air: &dyn AirProperties,
    previous: Option<&Selection>,
) -> Selection {
    let selection = configure(project, application, mode, air);
    let entered = |s: &Selection| matches!(s.air_film, AirFilm::Entered { .. });
    if mode == AirFilmMode::Automatic
        && entered(&selection)
        && previous.is_some_and(|s| !entered(s))
    {
        project.setup.air_film_w_m2k = 0.0;
        return configure(project, application, mode, air);
    }
    selection
}

/// Selects models for `application` and writes them to `project`.
///
/// The project's rating model, airside model, dehumidification switch and
/// property backends are set. With an automatic film on a wet surface the
/// estimated film is written to the specified film. Geometry, flows and inlet
/// states are never changed. A microchannel duty adds an empty flat-tube core
/// when the project has none.
pub fn configure(
    project: &mut Project,
    application: Application,
    mode: AirFilmMode,
    air: &dyn AirProperties,
) -> Selection {
    let mut s = Selection {
        application,
        model: project.setup.model,
        airside_model: AirsideModel::Prescribed,
        air_film: AirFilm::Entered {
            film_w_m2k: project.setup.air_film_w_m2k,
        },
        dehumidifying: false,
        fluid_backend: project.fluid.backend,
        air_backend: project.air.backend,
        notes: Vec::new(),
        issues: Vec::new(),
    };
    if application.family == CoilFamily::Microchannel && project.microchannel.is_none() {
        project.microchannel = Some(MicrochannelCore::blank());
        s.notes.push(
            "Added an empty flat-tube core. Enter its dimensions and passes in Geometry.".into(),
        );
    }
    if project.fan_system.is_none() {
        match project.air_mass_from_volume(air) {
            Ok(Some(mass)) => {
                project.air.dry_air_mass_flow_kg_s = mass;
                s.notes.push(format!(
                    "Airflow: {:.4} m³/s at the inlet state is {:.4} kg/s of dry air.",
                    project.air.volume_flow_m3_s.unwrap_or_default(),
                    mass.0
                ));
            }
            Ok(None) => {}
            Err(error) => s.issues.push(Issue::new(plain(error))),
        }
    }
    let inlet_air = air
        .at_temperature(
            project.air.pressure_pa,
            project.air.dry_bulb_k,
            project.air.humidity,
        )
        .ok();
    match (application.family, application.duty) {
        (CoilFamily::FinTube, Duty::Condenser) => fin_tube_condenser(project, &mut s),
        (CoilFamily::FinTube, Duty::Evaporator) => fin_tube_evaporator(project, &mut s),
        (CoilFamily::FinTube, Duty::WaterCoil) => fin_tube_water(project, inlet_air, &mut s),
        (CoilFamily::Microchannel, Duty::Condenser) => flat_refrigerant(project, &mut s, false),
        (CoilFamily::Microchannel, Duty::Evaporator) => flat_refrigerant(project, &mut s, true),
        (CoilFamily::Microchannel, Duty::WaterCoil) => flat_water(project, inlet_air, &mut s),
    }
    project.setup.model = s.model;
    project.setup.dehumidifying = s.dehumidifying;
    project.fluid.backend = s.fluid_backend;
    project.air.backend = s.air_backend;
    let wet = s.dehumidifying || s.model == RatingModel::WetChilledWater;
    if !wet && project.setup.wet_mass_transfer.take().is_some() {
        s.notes
            .push("Removed the wet Lewis factor because this duty has a dry surface.".into());
    }
    // A fan curve sets the airflow during the rating, so the film is chosen
    // at an airflow taken from the curve, not at the stored one.
    let stored = (
        project.air.dry_air_mass_flow_kg_s,
        project.air.volume_flow_m3_s,
    );
    if let Some(mass) = fan_probe_mass(project, inlet_air) {
        project.air.dry_air_mass_flow_kg_s = mass;
        project.air.volume_flow_m3_s = None;
    }
    s.air_film = if application.family == CoilFamily::Microchannel {
        flat_air_film(project, mode, air, inlet_air, &mut s)
    } else {
        round_air_film(project, mode, air, inlet_air, wet, &mut s)
    };
    (
        project.air.dry_air_mass_flow_kg_s,
        project.air.volume_flow_m3_s,
    ) = stored;
    s.airside_model = project.setup.airside_model;
    check_fan(project, &mut s);
    check_cabinet(project, air, inlet_air, &mut s);
    if s.issues.is_empty()
        && let Err(error) = project.validate_run()
    {
        s.issues.push(Issue::new(plain(error)));
    }
    s
}

/// Writes a calculated film to the specified film. A stored value that differs
/// by rounding only stays. The mathematics library of another computer can
/// round differently, and a project from there must remain equal to the one
/// that was rated and saved.
fn write_film(project: &mut Project, film_w_m2k: f64) {
    let stored = &mut project.setup.air_film_w_m2k;
    let same = (*stored - film_w_m2k).abs() <= 1e-9 * film_w_m2k;
    if !same {
        *stored = film_w_m2k;
    }
}

fn plain(error: Error) -> String {
    match error {
        Error::Input(text)
        | Error::Unsupported(text)
        | Error::Property(text)
        | Error::Numerical(text) => text,
        Error::FlowTooLow(need) => need.to_string(),
        Error::Cancelled => "Cancelled".into(),
    }
}

fn refrigerant(project: &Project) -> Option<CondenserFluid> {
    REFRIGERANTS
        .into_iter()
        .find(|fluid| project.fluid.name.eq_ignore_ascii_case(fluid.name()))
}

fn is_water(project: &Project) -> bool {
    project.fluid.name.eq_ignore_ascii_case("Water")
}

pub(crate) const fn inlet_pressure(state: FluidInput) -> PressurePa {
    match state {
        FluidInput::Pt { pressure_pa, .. }
        | FluidInput::Ph { pressure_pa, .. }
        | FluidInput::Ps { pressure_pa, .. }
        | FluidInput::Pq { pressure_pa, .. } => pressure_pa,
    }
}

/// The number of parallel refrigerant or liquid circuits.
fn circuit_count(project: &Project) -> usize {
    project
        .circuit_layout
        .as_ref()
        .map_or(1, |layout| layout.branches.len().max(1))
}

/// Mass flux in one round tube when the flow divides equally between the
/// circuits, when the inputs allow it. The rating solves the actual split.
fn round_mass_flux(project: &Project) -> Option<f64> {
    let d = project.geometry.inside_diameter_m.0;
    let m = project.fluid.mass_flow_kg_s.0;
    let n = circuit_count(project) as f64;
    if !(d > 0.0 && m > 0.0) {
        return None;
    }
    // Impossible grooves are reported by the geometry check.
    let area = match GroovedBore::of(&project.geometry) {
        Ok(Some(bore)) => bore.flow_area_m2,
        _ => std::f64::consts::FRAC_PI_4 * d * d,
    };
    Some(m / (n * area))
}

fn kpa(pressure: f64) -> f64 {
    pressure / 1000.0
}

/// One implemented tube-side envelope.
struct Envelope {
    model: RatingModel,
    bore_m: RangeInclusive<f64>,
    mass_flux: RangeInclusive<f64>,
    pressure_pa: RangeInclusive<f64>,
    /// Inlet vapor quality accepted for a pressure–quality inlet.
    quality: RangeInclusive<f64>,
    /// Whether the model marches every phase zone from inlet to outlet.
    whole_path: bool,
    source: &'static str,
}

/// How far `value` lies outside `range`, in natural-log units. Zero inside.
fn log_distance(value: f64, range: &RangeInclusive<f64>) -> f64 {
    if value < *range.start() {
        (range.start() / value).ln()
    } else if value > *range.end() {
        (value / range.end()).ln()
    } else {
        0.0
    }
}

impl Envelope {
    fn describe(&self) -> String {
        let quality = if self.quality == (0.0..=1.0) {
            String::new()
        } else {
            format!(
                ", inlet quality {:.2}–{:.2}",
                self.quality.start(),
                self.quality.end()
            )
        };
        format!(
            "{}: {:.1}–{:.1} mm bore, {:.0}–{:.0} kg/(m²·s), {:.0}–{:.0} kPa absolute{quality} ({})",
            self.model.label(),
            self.bore_m.start() * 1000.0,
            self.bore_m.end() * 1000.0,
            self.mass_flux.start(),
            self.mass_flux.end(),
            kpa(*self.pressure_pa.start()),
            kpa(*self.pressure_pa.end()),
            self.source,
        )
    }

    /// Whether the model can start from this inlet. This is a structural
    /// limit of partial-path models, not a data range.
    fn accepts_inlet(&self, state: FluidInput) -> bool {
        match state {
            FluidInput::Pq { molar_quality, .. } => self.quality.contains(&molar_quality),
            _ => true,
        }
    }

    fn covers(&self, d: f64, g: f64, state: FluidInput) -> bool {
        self.bore_m.contains(&d) && self.mass_flux.contains(&g) && self.accepts_inlet(state)
    }

    /// Logarithmic distance of bore and mass flux from the published data.
    fn distance(&self, d: f64, g: f64) -> f64 {
        log_distance(d, &self.bore_m) + log_distance(g, &self.mass_flux)
    }
}

const ANY_QUALITY: RangeInclusive<f64> = 0.0..=1.0;

fn circuit_phrase(project: &Project) -> String {
    match circuit_count(project) {
        1 => "in one serial circuit".into(),
        n => format!("in each of {n} parallel circuits with an equal split"),
    }
}

/// Choose the first envelope covering bore, per-circuit mass flux and inlet
/// quality, then check pressure. In an extended rating, when no whole-path
/// model covers the inputs, choose the nearest one that accepts the inlet.
fn pick_envelope(
    project: &Project,
    fluid: CondenserFluid,
    envelopes: &[Envelope],
    s: &mut Selection,
) {
    let d = project.geometry.inside_diameter_m.0;
    let extended = project.setup.applicability.is_extended();
    let Some(g) = round_mass_flux(project) else {
        s.model = envelopes[0].model;
        s.issues.push(Issue::new(
            "Enter the tube inside diameter in Geometry and the refrigerant mass flow in Tube fluid.",
        ));
        return;
    };
    let circuits = circuit_phrase(project);
    let state = project.fluid.state;
    // An extended rating prefers a whole-path model outside its data to a
    // partial one inside it, which would stop before the coil outlet.
    let partial_allowed = !extended
        || !envelopes
            .iter()
            .any(|e| e.whole_path && e.accepts_inlet(state));
    let covering = envelopes
        .iter()
        .find(|e| e.covers(d, g, state) && (e.whole_path || partial_allowed));
    let nearest = || {
        let accepted = |whole: bool| {
            envelopes
                .iter()
                .filter(move |e| e.whole_path == whole && e.accepts_inlet(state))
                .min_by(|a, b| a.distance(d, g).total_cmp(&b.distance(d, g)))
        };
        accepted(true).or_else(|| accepted(false))
    };
    let fallback = if extended && covering.is_none() {
        nearest()
    } else {
        None
    };
    let envelope = match (covering, fallback) {
        (Some(envelope), _) => {
            s.notes.push(format!(
                "Tube side: {} selected for a {:.2} mm bore at {g:.0} kg/(m²·s) {circuits}. Source: {}.",
                envelope.model.label(),
                d * 1000.0,
                envelope.source
            ));
            envelope
        }
        (None, Some(envelope)) => {
            s.notes.push(format!(
                "Tube side: no published whole-path data cover a {:.2} mm bore at {g:.0} kg/(m²·s) {circuits}. {} is the nearest model ({}), and it is applied with the same physics outside its data. Every correlation evaluated beyond its source range is listed with the results.",
                d * 1000.0,
                envelope.model.label(),
                envelope.describe()
            ));
            envelope
        }
        (None, None) => {
            s.model = envelopes[0].model;
            let supported: Vec<_> = envelopes.iter().map(Envelope::describe).collect();
            let quality = match state {
                FluidInput::Pq { molar_quality, .. } => {
                    format!(" and inlet quality {molar_quality:.2}")
                }
                _ => String::new(),
            };
            let advice = if extended {
                ""
            } else {
                " Allow extrapolation in Simulation setup to rate it with the nearest model."
            };
            s.issues.push(Issue::new(format!(
                "No published tube-side model covers a {:.2} mm bore at {g:.0} kg/(m²·s){quality} {circuits}. Published envelopes: {}.{advice}",
                d * 1000.0,
                supported.join("; ")
            )));
            return;
        }
    };
    s.model = envelope.model;
    if !envelope.whole_path {
        s.notes.push(format!(
            "Partial path: no whole-path model accepts this inlet, so {} rates the saturated section only. It stops with a diagnostic if the refrigerant leaves vapor quality {:.2}–{:.2}.",
            envelope.model.label(),
            envelope.quality.start(),
            envelope.quality.end()
        ));
        if !matches!(state, FluidInput::Pq { .. } | FluidInput::Ph { .. }) {
            s.issues.push(Issue::new(format!(
                "{} needs a pressure–quality or pressure–enthalpy inlet inside the dome.",
                envelope.model.label()
            )));
        }
    }
    let p = inlet_pressure(state).0;
    if envelope.pressure_pa.contains(&p) {
        return;
    }
    let coolprop = s.fluid_backend == FluidBackend::CoolProp
        || project.fluid.backend == FluidBackend::CoolProp;
    if extended && coolprop {
        let (low, high) = crate::evaporation::pressure_window(
            (*envelope.pressure_pa.start(), *envelope.pressure_pa.end()),
            fluid,
            thermocoil_core::correlation::Envelope::QUIET,
        );
        if (low..=high).contains(&p) {
            s.notes.push(format!(
                "Inlet pressure {:.0} kPa absolute lies outside the {:.0}–{:.0} kPa absolute data of {}. Native CoolProp supplies the properties, so the rating extrapolates the films and records it.",
                kpa(p),
                kpa(*envelope.pressure_pa.start()),
                kpa(*envelope.pressure_pa.end()),
                envelope.model.label()
            ));
        } else {
            s.issues.push(Issue::new(format!(
                "Inlet pressure {:.0} kPa absolute is outside {:.0}–{:.0} kPa absolute, where the saturated {} models hold (100 kPa to 90 % of the critical pressure). Enter absolute, not gauge, pressure.",
                kpa(p),
                kpa(low),
                kpa(high),
                fluid.name()
            )));
        }
        return;
    }
    let advice = if extended {
        " The embedded property tables cover only this range. Select native CoolProp for other pressures."
    } else {
        ""
    };
    s.issues.push(Issue::new(format!(
        "Inlet pressure {:.0} kPa absolute is outside {:.0}–{:.0} kPa absolute for {}. Enter absolute, not gauge, pressure.{advice}",
        kpa(p),
        kpa(*envelope.pressure_pa.start()),
        kpa(*envelope.pressure_pa.end()),
        envelope.model.label()
    )));
}

fn refrigerant_inlet_checks(project: &Project, s: &mut Selection) {
    if matches!(project.fluid.state, FluidInput::Ps { .. }) {
        s.issues.push(Issue::new(
            "Specify the refrigerant inlet as absolute pressure with temperature, enthalpy or vapor quality.",
        ));
    }
    if circuit_count(project) > 1 {
        let headers = if project.geometry.headers.is_some() {
            "The sized headers give each circuit its own inlet pressure."
        } else {
            "The headers are ideal and lose no pressure."
        };
        s.notes.push(format!("Parallel circuits: the solver splits the refrigerant until all circuits end at one outlet pressure, then mixes the outlets adiabatically. {headers} Hairpin bends, U-joints and Y-joints use the loss coefficients of the simulation setup."));
    }
}

fn wrong_refrigerant(s: &mut Selection, fluids: &[CondenserFluid], duty: &str) {
    let names: Vec<_> = fluids.iter().map(|f| f.name()).collect();
    s.issues.push(Issue::with(
        format!(
            "{duty} ratings cover {}. Choose one of them as the tube fluid.",
            names.join(", ")
        ),
        fluids.iter().map(|&f| Fix::UseRefrigerant(f)),
    ));
}

fn table_or_coolprop(project: &Project, table: FluidBackend) -> FluidBackend {
    if project.fluid.backend == FluidBackend::CoolProp {
        FluidBackend::CoolProp
    } else {
        table
    }
}

/// The published range of one grooved-tube film for `fluid`.
fn grooved_envelope(model: RatingModel, fluid: CondenserFluid, evaporating: bool) -> Envelope {
    let (bore_m, mass_flux, reduced, source) = if evaporating {
        (
            0.002_11..=0.011_98,
            48.0..=859.0,
            grooved::BOILING_REDUCED_PRESSURE,
            "Kedzierski and Lin (2022) grooved-tube boiling, Choi, Kedzierski and Domanski (1999) friction",
        )
    } else {
        (
            0.0088..=0.0090,
            57.0..=552.0,
            grooved::CONDENSING_REDUCED_PRESSURE,
            "Kedzierski and Goncalves (1999) grooved-tube condensation, Choi, Kedzierski and Domanski (1999) friction",
        )
    };
    let critical = crate::evaporation::critical_pressure_pa(fluid);
    Envelope {
        model,
        bore_m,
        mass_flux,
        pressure_pa: reduced.0 * critical..=reduced.1 * critical,
        quality: ANY_QUALITY,
        whole_path: true,
        source,
    }
}

fn fin_tube_condenser(project: &Project, s: &mut Selection) {
    refrigerant_inlet_checks(project, s);
    let Some(fluid) = refrigerant(project) else {
        s.model = RatingModel::DryR134aCondenser;
        wrong_refrigerant(s, &REFRIGERANTS, "Condenser");
        return;
    };
    s.fluid_backend = table_or_coolprop(project, fluid.table_backend());
    let (standard_model, low_flow_model, standard_bore, max_flux) = match fluid {
        CondenserFluid::R134a => (
            RatingModel::DryR134aCondenser,
            RatingModel::DryR134aLowFlowCondenser,
            0.007..=0.011,
            750.0,
        ),
        CondenserFluid::R32 => (
            RatingModel::DryR32Condenser,
            RatingModel::DryR32LowFlowCondenser,
            0.008..=0.0088,
            600.0,
        ),
        CondenserFluid::R410a => (
            RatingModel::DryR410aCondenser,
            RatingModel::DryR410aLowFlowCondenser,
            0.008..=0.0088,
            750.0,
        ),
    };
    let (low, high) = fluid.pressure_limits();
    if project.geometry.grooves.is_some() {
        let mut envelope = grooved_envelope(standard_model, fluid, false);
        if s.fluid_backend != FluidBackend::CoolProp {
            // The embedded table is narrower than the film data.
            envelope.pressure_pa = low..=high;
        }
        pick_envelope(project, fluid, &[envelope], s);
        s.notes.push("Whole path in inner-grooved tubes: superheated vapor, condensation and subcooled liquid are marched along every circuit. Enter a pressure–temperature inlet for superheated vapor.".into());
        return;
    }
    let mut envelopes = vec![
        Envelope {
            model: standard_model,
            bore_m: standard_bore,
            mass_flux: 100.0..=max_flux,
            pressure_pa: low..=high,
            quality: ANY_QUALITY,
            whole_path: true,
            source: "Shah (2009) horizontal condensation, Müller-Steinhagen and Heck (1986) friction",
        },
        Envelope {
            model: low_flow_model,
            bore_m: 0.0058..=0.0060,
            mass_flux: if fluid == CondenserFluid::R134a {
                35.0..=50.0
            } else {
                20.0..=40.0
            },
            pressure_pa: if fluid == CondenserFluid::R134a {
                900_000.0..=1_150_000.0
            } else {
                low..=high
            },
            quality: ANY_QUALITY,
            whole_path: true,
            source: "Shah (2022) low-flow small-tube condensation",
        },
    ];
    if fluid == CondenserFluid::R134a {
        envelopes.push(Envelope {
            model: RatingModel::DryR134aStratifiedCondenser,
            bore_m: 0.0083..=0.0085,
            mass_flux: 54.0..=55.0,
            pressure_pa: 970_000.0..=1_060_000.0,
            quality: 0.10..=0.90,
            whole_path: false,
            source: "Shah (2022) stratified condensation",
        });
    }
    pick_envelope(project, fluid, &envelopes, s);
    if s.model != RatingModel::DryR134aStratifiedCondenser {
        s.notes.push("Whole path: superheated vapor, condensation and subcooled liquid are marched along every circuit. Enter a pressure–temperature inlet for superheated vapor.".into());
    }
    let relative_roughness = project.geometry.roughness_m.0
        / project.geometry.inside_diameter_m.0.max(f64::MIN_POSITIVE);
    if relative_roughness > 0.001 {
        s.issues.push(Issue::new(format!(
            "Condenser friction needs relative roughness at most 0.001. The tube is {relative_roughness:.4}."
        )));
    }
}

fn fin_tube_evaporator(project: &Project, s: &mut Selection) {
    refrigerant_inlet_checks(project, s);
    let Some(fluid) = refrigerant(project) else {
        s.model = RatingModel::R410aEvaporator;
        wrong_refrigerant(
            s,
            &[
                CondenserFluid::R410a,
                CondenserFluid::R32,
                CondenserFluid::R134a,
            ],
            "Evaporator",
        );
        return;
    };
    let fin = project.geometry.fin.as_ref();
    if project.geometry.grooves.is_some() {
        s.fluid_backend = FluidBackend::CoolProp;
        let model = match fluid {
            CondenserFluid::R134a => RatingModel::DryR134aEvaporator,
            CondenserFluid::R32 => RatingModel::R32Evaporator,
            CondenserFluid::R410a => RatingModel::R410aEvaporator,
        };
        pick_envelope(project, fluid, &[grooved_envelope(model, fluid, true)], s);
        s.notes.push("Whole path in inner-grooved tubes: subcooled or two-phase inlet, boiling and superheated vapor along every circuit. Native CoolProp supplies the properties.".into());
    } else if fluid == CondenserFluid::R134a {
        pick_envelope(
            project,
            fluid,
            &[
                Envelope {
                    model: RatingModel::DryR134aEvaporator,
                    bore_m: 0.013..=0.014,
                    mass_flux: 300.0..=425.0,
                    pressure_pa: 350_000.0..=600_000.0,
                    quality: 0.60..=1.0,
                    whole_path: true,
                    source: "Wojtan, Ursenbacher and Thome (2005) annular, dryout and mist films",
                },
                Envelope {
                    model: RatingModel::DryR134aEvaporation,
                    bore_m: 0.006..=0.014,
                    mass_flux: 300.0..=500.0,
                    pressure_pa: 350_000.0..=600_000.0,
                    quality: 0.05..=0.60,
                    whole_path: false,
                    source: "Shah (2022) saturated boiling",
                },
            ],
            s,
        );
        s.fluid_backend = table_or_coolprop(
            project,
            if s.model == RatingModel::DryR134aEvaporation {
                FluidBackend::R134aSaturationTable
            } else {
                FluidBackend::R134aEvaporatorTable
            },
        );
        if s.model == RatingModel::DryR134aEvaporator {
            s.notes.push("The R134a evaporator starts at vapor quality 0.60 and runs through dryout to superheated vapor. A low-quality inlet from an expansion valve is outside it. The air side is rated dry and stops if the surface reaches the air dew point.".into());
        }
    } else {
        s.fluid_backend = FluidBackend::CoolProp;
        let (full, section) = if fluid == CondenserFluid::R32 {
            (RatingModel::R32Evaporator, RatingModel::DryR32Evaporation)
        } else {
            (
                RatingModel::R410aEvaporator,
                RatingModel::DryR410aEvaporation,
            )
        };
        pick_envelope(
            project,
            fluid,
            &[
                Envelope {
                    model: full,
                    bore_m: 0.0042..=0.006,
                    mass_flux: 200.0..=350.0,
                    pressure_pa: 900_000.0..=1_200_000.0,
                    quality: ANY_QUALITY,
                    whole_path: true,
                    source: "Shah (2022) pre-dryout boiling, Wojtan et al. (2005) dryout and mist",
                },
                Envelope {
                    model: section,
                    bore_m: 0.0042..=0.007,
                    mass_flux: 200.0..=400.0,
                    pressure_pa: 900_000.0..=1_200_000.0,
                    quality: 0.05..=0.60,
                    whole_path: false,
                    source: "Shah (2022) saturated boiling",
                },
            ],
            s,
        );
        if s.model == full {
            s.notes.push("Whole path: subcooled or two-phase inlet, boiling, dryout and superheated vapor along every circuit. Native CoolProp supplies the properties.".into());
        }
    }
    if !project.supports_dehumidifying(s.model) {
        return;
    }
    let herringbone = fin.is_some_and(|f| f.herringbone.is_some());
    let fouled = fin.is_some() && project.setup.air_fouling_m2k_w != 0.0;
    if herringbone || fouled {
        s.notes.push(format!(
            "Air-side condensation is off because {}. The rating stops if the surface reaches the air dew point.",
            if herringbone {
                "herringbone fins have no wet-surface model"
            } else {
                "wet fins require zero air fouling"
            }
        ));
    } else {
        s.dehumidifying = true;
        s.air_backend = AirBackend::IdealMoistAir;
        s.notes.push("Air-side condensation is resolved locally with the Lewis relation and the ASHRAE ideal humid-air model.".into());
    }
}

fn fin_tube_water(project: &Project, inlet_air: Option<AirState>, s: &mut Selection) {
    if !is_water(project) {
        s.model = RatingModel::DrySinglePhase;
        if project.fluid.backend == FluidBackend::CoolProp && refrigerant(project).is_none() {
            s.notes.push(format!(
                "Single-phase {} from native CoolProp, rated with a dry air side. Wet-coil rating needs water.",
                project.fluid.name
            ));
        } else {
            s.issues.push(Issue::with(
                "Water-coil ratings need water, or another single-phase liquid from native CoolProp, as the tube fluid.",
                [Fix::UseWater],
            ));
        }
        return;
    }
    s.fluid_backend = table_or_coolprop(project, FluidBackend::WaterTable);
    let water_k = match project.fluid.state {
        FluidInput::Pt { temperature_k, .. } => Some(temperature_k),
        FluidInput::Ph { .. } => None,
        FluidInput::Ps { .. } | FluidInput::Pq { .. } => {
            s.issues.push(Issue::new(
                "Specify the water inlet as absolute pressure and temperature.",
            ));
            None
        }
    };
    let dew = inlet_air.and_then(|a| a.dew_point_k);
    let wet = matches!((water_k, dew), (Some(w), Some(d)) if w.0 < d.0);
    if !wet {
        s.model = RatingModel::DrySinglePhase;
        s.notes.push(match (water_k, dew) {
            (Some(w), Some(d)) => format!(
                "Dry coil: inlet water {:.1} °C is above the air dew point {:.1} °C. Every cell still checks its surface against the dew point.",
                w.celsius(),
                d.celsius()
            ),
            _ => "Rated dry. Enter a pressure–temperature water inlet so the dew-point comparison can select a wet coil.".into(),
        });
        return;
    }
    s.model = RatingModel::WetChilledWater;
    s.air_backend = AirBackend::IdealMoistAir;
    if let (Some(w), Some(d)) = (water_k, dew) {
        s.notes.push(format!(
            "Dehumidifying coil: inlet water {:.1} °C is below the air dew point {:.1} °C. Dry and wet surface regions are resolved locally with the Lewis relation.",
            w.celsius(),
            d.celsius()
        ));
    }
    if project.geometry.fin.is_some() && project.setup.air_fouling_m2k_w != 0.0 {
        s.issues.push(Issue::with(
            "Wet plate fins need clean surfaces. Distributed fin fouling is not modelled.",
            [Fix::ClearAirFouling],
        ));
    }
}

fn flat_refrigerant(project: &Project, s: &mut Selection, boiling: bool) {
    let supported = [CondenserFluid::R410a, CondenserFluid::R32];
    let fluid = refrigerant(project).filter(|f| supported.contains(f));
    let r32 = fluid == Some(CondenserFluid::R32);
    s.model = match (boiling, r32) {
        (true, true) => RatingModel::R32MicrochannelPreDryoutEvaporator,
        (true, false) => RatingModel::R410aMicrochannelPreDryoutEvaporator,
        (false, true) => RatingModel::R32MicrochannelCondenser,
        (false, false) => RatingModel::R410aMicrochannelCondenser,
    };
    let Some(fluid) = fluid else {
        wrong_refrigerant(
            s,
            &supported,
            if boiling {
                "Microchannel evaporator"
            } else {
                "Microchannel condenser"
            },
        );
        return;
    };
    s.fluid_backend = if boiling {
        FluidBackend::CoolProp
    } else {
        table_or_coolprop(project, fluid.table_backend())
    };
    let core = project.microchannel.as_ref();
    let saturated_inlet = matches!(
        project.fluid.state,
        FluidInput::Pq { .. } | FluidInput::Ph { .. }
    );
    let wet_data = core.is_some_and(|c| c.wet_airside.is_some())
        || project.setup.airside_model == AirsideModel::KimBullardLouverWet;
    if boiling && saturated_inlet && wet_data {
        s.model = if r32 {
            RatingModel::R32MicrochannelBoilingSection
        } else {
            RatingModel::R410aMicrochannelBoilingSection
        };
        s.dehumidifying = true;
        s.air_backend = AirBackend::IdealMoistAir;
        s.notes.push("Partial path with air-side condensation: wet-surface data are entered, so the saturated boiling section with local dehumidification is rated. It stops at predicted dryout or quality 0.92.".into());
    }
    if matches!(project.fluid.state, FluidInput::Ps { .. }) {
        s.issues.push(Issue::new(
            "Specify the refrigerant inlet as absolute pressure with temperature, enthalpy or vapor quality.",
        ));
    }
    let p = inlet_pressure(project.fluid.state).0;
    let range = if boiling {
        900_000.0..=1_200_000.0
    } else {
        2_000_000.0..=3_000_000.0
    };
    if !range.contains(&p) {
        s.issues.push(Issue::new(format!(
            "Inlet pressure {:.0} kPa absolute is outside {:.0}–{:.0} kPa absolute for {}. Enter absolute, not gauge, pressure.",
            kpa(p),
            kpa(*range.start()),
            kpa(*range.end()),
            s.model.label()
        )));
    }
    if let Some(core) = &project.microchannel
        && (core.distributed_headers.is_some()
            || core
                .passes
                .iter()
                .flat_map(|pass| &pass.tubes)
                .any(|tube| tube.entry_loss_k != 0.0))
    {
        s.issues.push(Issue::with(
            "Refrigerant microchannel ratings use ideal mixing headers with zero connector losses.",
            [Fix::UseIdealHeaders],
        ));
    }
    if project.circuit_layout.is_some() {
        s.notes.push("Round-tube circuit layouts are ignored for the flat-tube core; it uses its own pass layout.".into());
    }
    s.notes.push(if s.dehumidifying {
        "Kim and Mudawar (2013) saturated boiling film and friction in rectangular ports.".into()
    } else if boiling {
        "Kim and Mudawar (2013) pre-dryout boiling film and friction in rectangular ports, with a subcooled entry. The path stops with a diagnostic at predicted dryout or quality 0.92. Superheat is not modelled for flat-tube evaporators. Air-side condensation needs entered wet-surface data (Geometry › flat-tube airside).".into()
    } else {
        "Whole path: superheated vapor, Kim and Mudawar (2013) condensation and subcooled liquid in rectangular ports, ideal headers, alternating passes.".into()
    });
}

fn flat_water(project: &Project, inlet_air: Option<AirState>, s: &mut Selection) {
    s.model = RatingModel::DryMicrochannel;
    if let Some(fluid) = refrigerant(project) {
        s.fluid_backend = table_or_coolprop(project, fluid.table_backend());
        s.notes.push(format!(
            "Liquid coil with subcooled {}: the refrigerant must stay liquid at every state.",
            fluid.name()
        ));
    } else if is_water(project) {
        s.fluid_backend = table_or_coolprop(project, FluidBackend::WaterTable);
    } else {
        s.issues.push(Issue::with(
            "Microchannel liquid coils need water or subcooled R134a, R32 or R410A.",
            [Fix::UseWater],
        ));
        return;
    }
    s.notes.push("Dry liquid microchannel: Shah and London (1978) developed laminar rectangular-port film and friction, ideal headers unless distributed headers are entered.".into());
    if let (FluidInput::Pt { temperature_k, .. }, Some(dew)) =
        (project.fluid.state, inlet_air.and_then(|a| a.dew_point_k))
        && temperature_k.0 < dew.0
    {
        s.issues.push(Issue::new(format!(
            "Microchannel water coils are rated dry only. Inlet water {:.1} °C is below the air dew point {:.1} °C, so the surface would condense.",
            temperature_k.celsius(),
            dew.celsius()
        )));
    }
}

fn entered_film(project: &mut Project, s: &mut Selection, reason: &str) -> AirFilm {
    project.setup.airside_model = AirsideModel::Prescribed;
    let film = project.setup.air_film_w_m2k;
    s.notes.push(format!("Air film: {reason}"));
    if !(film.is_finite() && film > 0.0) {
        s.issues.push(Issue::new(
            "Enter the air film coefficient measured or supplied for this fin pack.",
        ));
    }
    AirFilm::Entered { film_w_m2k: film }
}

/// A dry air film calculated from the coil geometry at the inlet air state.
struct RoundFilm {
    model: AirsideModel,
    film_w_m2k: f64,
    /// The calculation inputs, for the selection notes.
    detail: String,
}

/// Calculates the dry air film from geometry and airflow, or says why none
/// can be calculated. Single-row and staggered plain banks, and staggered
/// herringbone banks of two or more rows, use the Wang correlations where
/// their published data cover the coil.
/// Other flat plain-fin banks use the parallel-plate fin channel in an
/// extended rating. Louvered and slit fins use their own correlations.
///
/// Where the tube rows end at different places, one correlation has to cover
/// every stretch between two row ends with the rows that are there. The film
/// given is that of all rows at the mean face velocity.
fn round_film(
    project: &Project,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Result<RoundFilm, String> {
    let g = &project.geometry;
    let Some(fin) = g.fin.as_ref() else {
        return Err("bare tube banks have no implemented air film correlation.".into());
    };
    if fin.enhanced.is_some() {
        return Err(
            "louvered and bridge fins use the characterized film entered for the fin pack.".into(),
        );
    }
    let banks = zones::banks(project).map_err(plain)?;
    if fin.is_interrupted() {
        let mut films = Vec::with_capacity(banks.len());
        for (stretch, bank) in banks.iter().enumerate() {
            let named = |reason| in_stretch(bank, stretch, reason);
            films.push(cut_fin(bank, air, inlet).map_err(named)?);
        }
        return Ok(films.swap_remove(0));
    }
    let films: Result<Vec<_>, _> = banks
        .iter()
        .enumerate()
        .map(|(stretch, bank)| {
            let named = |reason: Option<String>| reason.map(|r| in_stretch(bank, stretch, r));
            wang_film(bank, air, inlet).map_err(named)
        })
        .collect();
    let outside = match films {
        Ok(mut films) => return Ok(films.swap_remove(0)),
        Err(outside) => outside,
    };
    if fin.herringbone.is_some() {
        return Err(outside.unwrap_or_else(|| {
            "herringbone fins are covered only on staggered banks of two or more rows.".into()
        }));
    }
    if !project.setup.applicability.is_extended() {
        return Err(format!(
            "{} Allow extrapolation to calculate the plain-fin channel film instead.",
            outside.unwrap_or_else(|| {
                "the Wang plain-fin correlations cover single rows and staggered banks.".into()
            })
        ));
    }
    // Derive with the channel model so the collar diameter blocks the flow,
    // exactly as in the rating.
    let mut trial = banks[0].clone();
    trial.setup.airside_model = AirsideModel::FinChannel;
    let d = trial.derive_geometry().map_err(plain)?;
    let c = airside::channel(
        &trial,
        d,
        air,
        inlet,
        thermocoil_core::correlation::Envelope::QUIET,
    )
    .map_err(plain)?;
    let why = match outside {
        Some(reason) => format!(" The Wang correlation does not apply: {reason}"),
        None => " The Wang correlations cover single rows and staggered banks only.".into(),
    };
    Ok(RoundFilm {
        model: AirsideModel::FinChannel,
        film_w_m2k: c.film_w_m2k,
        detail: format!(
            "fin spacing {:.2} mm, hydraulic diameter 2s = {:.2} mm, face velocity {:.2} m/s, channel velocity {:.2} m/s, Re_Dh {:.0}, x* {:.4}, Nu {:.2}. The fins are treated as continuous plates. This leaves out how the tubes disturb the air, so the film can be too high, mostly below 2 m/s face velocity, or too low, mostly in faster air and with fins 4 mm or more apart.{why}",
            c.clear_fin_spacing_m * 1000.0,
            c.hydraulic_diameter_m * 1000.0,
            c.face_velocity_m_s,
            c.channel_velocity_m_s,
            c.reynolds_hydraulic,
            c.axial_coordinate,
            c.nusselt
        ),
    })
}

/// Names a stretch behind the first row end in the reason why a correlation
/// does not cover it.
fn in_stretch(bank: &Project, stretch: usize, reason: String) -> String {
    let rows = bank.geometry.rows;
    match stretch {
        0 => reason,
        _ => format!(
            "along a stretch with {rows} tube {}, {reason}",
            if rows == 1 { "row" } else { "rows" }
        ),
    }
}

/// The film of a plain or herringbone bank by the Wang correlations. The error
/// says why the bank is outside their data, or nothing where they do not cover
/// such banks at all.
fn wang_film(
    bank: &Project,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Result<RoundFilm, Option<String>> {
    let g = &bank.geometry;
    let waves = g.fin.as_ref().is_some_and(|fin| fin.herringbone.is_some());
    if waves && g.rows < 2 {
        return Err(Some(
            "herringbone fins are covered only on staggered banks of two or more rows.".into(),
        ));
    }
    if g.rows >= 2 && g.arrangement != Arrangement::Staggered {
        return Err(None);
    }
    let model = if waves {
        AirsideModel::WangHerringboneDry
    } else {
        AirsideModel::WangDry
    };
    let p = probe_round(bank, model, air, inlet, inlet.temperature_k).map_err(Some)?;
    Ok(RoundFilm {
        model,
        film_w_m2k: p.film_w_m2k,
        detail: format!(
            "collar Re {:.0}, hydraulic diameter {:.2} mm, core mass flux {:.2} kg/(m²·s)",
            p.reynolds_collar,
            p.hydraulic_diameter_m * 1000.0,
            p.inlet_moist_air_mass_flux_kg_m2s
        ),
    })
}

/// Louvered banks of two or more rows use the Wang louver film and friction,
/// and one louvered row a film only. Slit fins of a known slit width on
/// collars of 6.8 mm and larger use the Wang slit film and friction. Other
/// slit fins use the plain-fin film with a measured gain and the friction of
/// 5 mm tubes. An extended rating evaluates them outside their data and says
/// so.
fn cut_fin(
    project: &Project,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Result<RoundFilm, String> {
    use thermocoil_core::correlation::Envelope;
    let g = &project.geometry;
    let extended = project.setup.applicability.is_extended();
    let slits = g.fin.as_ref().and_then(|fin| fin.slit);
    if g.rows >= 2 && g.arrangement != Arrangement::Staggered {
        return Err("the louvered and slit fin correlations cover staggered banks only.".into());
    }
    let mut trial = project.clone();
    // Any calculated film blocks the airflow with the fin collars.
    trial.setup.airside_model = AirsideModel::WangLouverDry;
    let d = trial.derive_geometry().map_err(plain)?;
    let large = d.airside_tube_diameter_m >= airside::WANG_SLIT_COLLAR_MIN_M;
    let model = match slits {
        None => AirsideModel::WangLouverDry,
        Some(slits) if large && slits.width_m.is_some() => AirsideModel::WangSlitDry,
        Some(_) => AirsideModel::NasutaSlitDry,
    };
    trial.setup.airside_model = model;
    if model == AirsideModel::NasutaSlitDry && !extended {
        return Err(if large {
            "the slit-fin correlation for this tube size needs the slit width along the airflow. Enter it with the fin dimensions, or allow extrapolation to use an estimate."
        } else {
            "the slit-fin film is an estimate from a few measured coils, not a published correlation. Allow extrapolation to use it."
        }
        .into());
    }
    let evaluate = |envelope| -> Result<(f64, f64), String> {
        if slits.is_none() && g.rows == 1 {
            let mass = project.air.dry_air_mass_flow_kg_s.0;
            airside::louver_film(&trial, d, air, inlet, mass, envelope)
                .map(|film| (film.film_w_m2k, film.reynolds_collar))
                .map_err(plain)
        } else {
            airside::predict(&trial, d, air, inlet, inlet.temperature_k, envelope)
                .map_err(plain)?
                .map(|p| (p.film_w_m2k, p.reynolds_collar))
                .ok_or_else(|| "no prediction".into())
        }
    };
    let (film_w_m2k, re, outside) = match evaluate(Envelope::STRICT) {
        Ok((film, re)) => (film, re, String::new()),
        Err(reason) if extended => {
            let (film, re) = evaluate(Envelope::QUIET)?;
            (film, re, format!(". Extrapolated: {reason}"))
        }
        Err(reason) => return Err(reason),
    };
    let doubt = match model {
        AirsideModel::NasutaSlitDry => format!(
            ". Treat it as an estimate: the plain-fin film times 1.5, where measured slit coils reached 1.1–1.6{}",
            if large {
                ". Enter the slit width along the airflow to use the correlation of Wang, Lee and Sheu (2001), measured on tubes of about this size"
            } else {
                ""
            }
        ),
        AirsideModel::WangSlitDry => {
            let step = airside::slit_step(&trial, d).map_err(plain)?;
            regime_doubt(step, re, airside::WANG_SLIT_RE_STEP)
        }
        _ => {
            let step = airside::louver_step(&trial, d).map_err(plain)?;
            regime_doubt(step, re, 1000.0)
        }
    };
    Ok(RoundFilm {
        model,
        film_w_m2k,
        detail: format!("collar Re {re:.0}{outside}{doubt}"),
    })
}

/// A note for a film near the collar Reynolds number `at`, where a correlation
/// changes its equation. `step` is the ratio of the two films there.
fn regime_doubt(step: Option<f64>, re: f64, at: f64) -> String {
    match step {
        Some(step) if (0.7 * at..1.4 * at).contains(&re) && (step - 1.0).abs() > 0.15 => format!(
            ". Less certain here: the equations for collar Re below and above {at:.0} differ by {:.0}% on this coil where they meet",
            100.0 * (step - 1.0).abs()
        ),
        _ => String::new(),
    }
}

fn probe_round(
    project: &Project,
    candidate: AirsideModel,
    air: &dyn AirProperties,
    inlet: AirState,
    coolant: TemperatureK,
) -> Result<AirsidePerformance, String> {
    let mut trial = project.clone();
    trial.setup.airside_model = candidate;
    let d = trial.derive_geometry().map_err(plain)?;
    airside::predict(
        &trial,
        d,
        air,
        inlet,
        coolant,
        thermocoil_core::correlation::Envelope::STRICT,
    )
    .map_err(plain)?
    .ok_or_else(|| "no prediction".into())
}

/// The published wet correlations of plain fins on a staggered bank, used only
/// inside their four-row test envelope (Wang, Hsieh and Lin 1997; Pirompugd et
/// al. 2007).
fn wet_correlation(
    project: &mut Project,
    air: &dyn AirProperties,
    inlet: Option<AirState>,
    s: &mut Selection,
) -> Option<AirFilm> {
    let FluidInput::Pt { temperature_k, .. } = project.fluid.state else {
        return None;
    };
    let g = &project.geometry;
    let plain_fins = g.fin.as_ref().is_some_and(|fin| {
        !fin.is_interrupted() && fin.herringbone.is_none() && fin.enhanced.is_none()
    });
    if !plain_fins
        || g.arrangement != Arrangement::Staggered
        || project.setup.air_fouling_m2k_w != 0.0
        || project.circuit_layout.is_some()
        || project.setup.wet_mass_transfer.is_some()
    {
        return None;
    }
    // The test envelope holds along every stretch between two row ends.
    let inlet = inlet?;
    let performances: Result<Vec<_>, _> = zones::banks(project)
        .ok()?
        .iter()
        .map(|bank| probe_round(bank, AirsideModel::WangWet, air, inlet, temperature_k))
        .collect();
    let performance = performances.ok()?[0];
    if project.setup.airside_model == AirsideModel::PirompugdPartlyWet {
        s.notes.push(if project.nonuniform_air() {
            format!(
                "Air film: {} inside its four-row test envelope. Each face lane's sensible and mass films are solved with that lane's own inlet state, face mass flux and wet area. Air pressure drop is not predicted.",
                AirsideModel::PirompugdPartlyWet.label()
            )
        } else {
            format!(
                "Air film: {} inside its four-row test envelope. The sensible and mass films are solved with the bank wet area. Air pressure drop is not predicted.",
                AirsideModel::PirompugdPartlyWet.label()
            )
        });
        return Some(AirFilm::Predicted {
            model: AirsideModel::PirompugdPartlyWet,
            film_w_m2k: f64::NAN,
        });
    }
    project.setup.airside_model = AirsideModel::WangWet;
    s.notes.push(format!(
        "Air film {:.1} W/(m²·K) predicted by {} at collar Re {:.0}, inside its four-row test envelope. The rating requires fully wet contact on every cell.",
        performance.film_w_m2k,
        AirsideModel::WangWet.label(),
        performance.reynolds_collar
    ));
    Some(AirFilm::Predicted {
        model: AirsideModel::WangWet,
        film_w_m2k: performance.film_w_m2k,
    })
}

/// Whether a rating with even air over the face keeps `model` as its airside
/// model, rather than its film at the inlet air as the prescribed film. The
/// two give the same film there. Where the air differs over the face, and with
/// the fans of a cabinet, every model is kept, so that each face lane uses the
/// film of its own air.
fn predicted_film_applies(project: &Project, model: AirsideModel, rating: RatingModel) -> bool {
    if project.has_face_lanes() {
        return true;
    }
    let clean = project.setup.air_fouling_m2k_w == 0.0;
    match model {
        AirsideModel::WangHerringboneDry => {
            clean
                && project.geometry.envelope.is_none()
                && project.circuit_layout.is_none()
                && (rating == RatingModel::DrySinglePhase
                    || matches!(
                        rating,
                        RatingModel::DryR134aCondenser
                            | RatingModel::DryR32Condenser
                            | RatingModel::DryR410aCondenser
                    ))
        }
        // One louvered row has no friction equation, so only its film is used.
        AirsideModel::WangLouverDry => clean && project.geometry.rows >= 2,
        _ => clean,
    }
}

fn round_air_film(
    project: &mut Project,
    mode: AirFilmMode,
    air: &dyn AirProperties,
    inlet: Option<AirState>,
    wet: bool,
    s: &mut Selection,
) -> AirFilm {
    if mode == AirFilmMode::Entered {
        return entered_film(project, s, "entered by the engineer.");
    }
    if s.model == RatingModel::WetChilledWater
        && let Some(film) = wet_correlation(project, air, inlet, s)
    {
        return film;
    }
    let calculated = inlet
        .ok_or_else(|| "the inlet air state is incomplete.".to_string())
        .and_then(|inlet| round_film(project, air, inlet))
        .and_then(|film| {
            if wet && film.model == AirsideModel::WangHerringboneDry {
                Err("herringbone fins have no wet-surface model.".into())
            } else {
                Ok(film)
            }
        });
    let film = match calculated {
        Ok(found) => found,
        Err(reason) => {
            return entered_film(
                project,
                s,
                &format!("enter it, because no automatic correlation applies: {reason}"),
            );
        }
    };
    let recalculated = match (project.has_mapped_air(), project.rows_differ()) {
        (true, false) => "Each face lane recalculates it at its own inlet air and face mass flux",
        (true, true) => {
            "Each face lane recalculates it at its own inlet air, face mass flux and number of tube rows"
        }
        (false, _) => {
            "Each stretch between two row ends recalculates it at its own face velocity and number of tube rows"
        }
    };
    if wet && project.has_face_lanes() && project.setup.air_fouling_m2k_w == 0.0 {
        // Each face lane evaluates the dry correlation at its own air.
        project.setup.airside_model = film.model;
        write_film(project, film.film_w_m2k);
        s.notes.push(format!(
            "Air film {:.1} W/(m²·K) from {} at the nominal inlet ({}). {recalculated} and applies it as the sensible film on the wet surface, as in the Threlkeld and AHRI 410 wet-coil methods. Air pressure drop is not predicted for wet surfaces.",
            film.film_w_m2k,
            film.model.label(),
            film.detail
        ));
        return AirFilm::DrySurfaceEstimate {
            model: film.model,
            film_w_m2k: film.film_w_m2k,
        };
    }
    if wet {
        project.setup.airside_model = AirsideModel::Prescribed;
        write_film(project, film.film_w_m2k);
        s.notes.push(format!(
            "Air film {:.1} W/(m²·K) from {} at inlet air ({}). It is applied as the sensible film on the wet surface, as in the Threlkeld and AHRI 410 wet-coil methods. Wet-surface films can differ from dry ones. Replace it with measured data when available. Air pressure drop is not predicted for wet surfaces.",
            film.film_w_m2k,
            film.model.label(),
            film.detail
        ));
        return AirFilm::DrySurfaceEstimate {
            model: film.model,
            film_w_m2k: film.film_w_m2k,
        };
    }
    if !predicted_film_applies(project, film.model, s.model) {
        project.setup.airside_model = AirsideModel::Prescribed;
        write_film(project, film.film_w_m2k);
        let why = match film.model {
            AirsideModel::WangLouverDry if project.geometry.rows == 1 => {
                "No friction equation is implemented for one louvered row"
            }
            _ => "Fouling or a non-nominal herringbone bank keeps it as the specified film",
        };
        s.notes.push(format!(
            "Air film {:.1} W/(m²·K) calculated by {} at inlet air ({}). {why}, so air pressure drop is not predicted.",
            film.film_w_m2k,
            film.model.label(),
            film.detail
        ));
        return AirFilm::Calculated {
            model: film.model,
            film_w_m2k: film.film_w_m2k,
        };
    }
    project.setup.airside_model = film.model;
    let lanes = if project.has_face_lanes() {
        format!(" {recalculated}.")
    } else {
        String::new()
    };
    let pressure = if project.predicts_air_pressure_loss() {
        "The core static pressure change is predicted."
    } else if project.setup.air_fouling_m2k_w != 0.0 {
        "The air fouling is in series with it. Air pressure drop is not predicted for fouled fins."
    } else if airside::one_louvered_row(project) {
        "No friction equation is implemented for one louvered row, so air pressure drop is not predicted."
    } else {
        "Air pressure drop is not predicted."
    };
    s.notes.push(format!(
        "Air film {:.1} W/(m²·K) calculated by {} ({}).{lanes} {pressure}",
        film.film_w_m2k,
        film.model.label(),
        film.detail
    ));
    AirFilm::Predicted {
        model: film.model,
        film_w_m2k: film.film_w_m2k,
    }
}

fn probe_louver(
    project: &Project,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Result<LouverPerformance, String> {
    let core = project
        .microchannel
        .as_ref()
        .ok_or_else(|| "the flat-tube core is missing.".to_string())?;
    let fin = core.louver_fin.as_ref().ok_or_else(|| {
        "only louvered fins have an implemented correlation (Kim and Bullard 2002).".to_string()
    })?;
    if project.setup.air_fouling_m2k_w != 0.0 {
        return Err(
            "predicted films assume clean fins. Set air fouling to zero to use them.".into(),
        );
    }
    let derived = core.derive().map_err(plain)?;
    louver::predict(
        fin,
        core,
        derived,
        air,
        inlet,
        project.air.dry_air_mass_flow_kg_s.0,
        None::<TemperatureK>,
    )
    .map_err(plain)
}

/// The wide-range Chang and Wang film of a dry louvered slab that the
/// Kim and Bullard family does not cover.
fn wide_louver_film(
    project: &Project,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Result<louver::LouverFilm, String> {
    let core = project
        .microchannel
        .as_ref()
        .ok_or_else(|| "the flat-tube core is missing.".to_string())?;
    let fin = core.louver_fin.as_ref().ok_or_else(|| {
        "only louvered flat-tube fins have an implemented correlation.".to_string()
    })?;
    let derived = core.derive().map_err(plain)?;
    louver::chang_wang_film(
        fin,
        core,
        derived,
        air,
        inlet,
        project.air.dry_air_mass_flow_kg_s.0,
        thermocoil_core::correlation::Envelope::STRICT,
    )
    .map_err(plain)
}

fn flat_air_film(
    project: &mut Project,
    mode: AirFilmMode,
    air: &dyn AirProperties,
    inlet: Option<AirState>,
    s: &mut Selection,
) -> AirFilm {
    if mode == AirFilmMode::Entered {
        return entered_film(project, s, "entered by the engineer.");
    }
    if s.dehumidifying && project.setup.airside_model == AirsideModel::KimBullardLouverWet {
        s.notes.push(format!(
            "Air film: {} with its fully wet envelope checked during the rating.",
            AirsideModel::KimBullardLouverWet.label()
        ));
        return AirFilm::Predicted {
            model: AirsideModel::KimBullardLouverWet,
            film_w_m2k: f64::NAN,
        };
    }
    let probe = inlet
        .ok_or_else(|| "the inlet air state is incomplete.".to_string())
        .and_then(|inlet| probe_louver(project, air, inlet));
    match probe {
        Ok(performance)
            if s.dehumidifying
                && project.has_face_lanes()
                && project.setup.air_fouling_m2k_w == 0.0 =>
        {
            // Each face strip evaluates the dry louver film at its own air.
            project.setup.airside_model = AirsideModel::KimBullardLouverDry;
            s.notes.push(format!(
                "Air film {:.1} W/(m²·K) from {} at the nominal inlet. Each face strip recalculates it at its own inlet air and face mass flux and applies it as the sensible film on the wet surface. Air pressure drop is not predicted for wet surfaces.",
                performance.film_w_m2k,
                AirsideModel::KimBullardLouverDry.label()
            ));
            AirFilm::DrySurfaceEstimate {
                model: AirsideModel::KimBullardLouverDry,
                film_w_m2k: performance.film_w_m2k,
            }
        }
        Ok(performance) if s.dehumidifying => {
            project.setup.airside_model = AirsideModel::Prescribed;
            write_film(project, performance.film_w_m2k);
            s.notes.push(format!(
                "Air film {:.1} W/(m²·K) from {} at inlet air, applied as the sensible film on the wet surface. Wet-surface films can differ from dry ones. Replace it with measured data when available.",
                performance.film_w_m2k,
                AirsideModel::KimBullardLouverDry.label()
            ));
            AirFilm::DrySurfaceEstimate {
                model: AirsideModel::KimBullardLouverDry,
                film_w_m2k: performance.film_w_m2k,
            }
        }
        Ok(performance) => {
            project.setup.airside_model = AirsideModel::KimBullardLouverDry;
            s.notes.push(format!(
                "Air film {:.1} W/(m²·K) predicted by {} at louver Re {:.0}.",
                performance.film_w_m2k,
                AirsideModel::KimBullardLouverDry.label(),
                performance.reynolds_louver
            ));
            AirFilm::Predicted {
                model: AirsideModel::KimBullardLouverDry,
                film_w_m2k: performance.film_w_m2k,
            }
        }
        Err(reason) => {
            let wide = inlet
                .ok_or_else(|| reason.clone())
                .and_then(|inlet| wide_louver_film(project, air, inlet));
            let film = match wide {
                Ok(film) => film,
                Err(reason) => {
                    return entered_film(
                        project,
                        s,
                        &format!("enter it, because no automatic correlation applies: {reason}"),
                    );
                }
            };
            let model = AirsideModel::ChangWangLouverDry;
            let lanes = project.has_face_lanes();
            if lanes {
                // Each face strip evaluates the film at its own air.
                project.setup.airside_model = model;
            } else {
                project.setup.airside_model = AirsideModel::Prescribed;
                write_film(project, film.film_w_m2k);
            }
            s.notes.push(format!(
                "Air film {:.1} W/(m²·K) calculated by {} at the nominal inlet air (louver Re {:.0}){}{}. Air pressure drop is not predicted. Kim and Bullard does not apply: {reason}",
                film.film_w_m2k,
                model.label(),
                film.reynolds_louver,
                if lanes {
                    ". Each face strip recalculates it at its own inlet air and face mass flux"
                } else {
                    " and applied to the whole face"
                },
                if s.dehumidifying {
                    ", as the sensible film on the wet surface"
                } else {
                    ""
                }
            ));
            let film_w_m2k = film.film_w_m2k;
            if s.dehumidifying {
                AirFilm::DrySurfaceEstimate { model, film_w_m2k }
            } else if lanes {
                AirFilm::Predicted { model, film_w_m2k }
            } else {
                AirFilm::Calculated { model, film_w_m2k }
            }
        }
    }
}

/// The dry airside model that the fins would get, whatever the rating uses.
pub(crate) fn dry_fin_model(
    project: &Project,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Option<AirsideModel> {
    round_film(project, air, inlet).ok().map(|film| film.model)
}

/// The cabinet airflow needs dimensions that fit and a coil pressure drop.
fn check_cabinet(
    project: &Project,
    air: &dyn AirProperties,
    inlet: Option<AirState>,
    s: &mut Selection,
) {
    let (Some(cabinet), Some(inlet), true) = (&project.cabinet, inlet, s.issues.is_empty()) else {
        return;
    };
    match crate::cabinet::check(project, air, inlet) {
        Ok(()) => s.notes.push(format!(
            "Air over the face: calculated in the cabinet with {} {}.",
            match cabinet.fans.len() {
                1 => "one fan".into(),
                count => format!("{count} fans"),
            },
            match cabinet.fan_position {
                FanPosition::Front => "in front of the coil",
                FanPosition::Top => "on top",
            }
        )),
        Err(error) => s
            .issues
            .push(Issue::with(plain(error), [Fix::UseUniformInletAir])),
    }
}

/// The dry-air mass flow at which the air film is chosen when a fan curve
/// sets the airflow: each fan at 0.6 of the largest flow on its curve, as the
/// cabinet airflow starts. `None` without a fan curve.
fn fan_probe_mass(project: &Project, inlet: Option<AirState>) -> Option<MassFlowKgS> {
    let system = project.fan_system.as_ref()?;
    let inlet = inlet?;
    let last = system.points.last()?.volume_flow_m3_s;
    let fans = project
        .cabinet
        .as_ref()
        .map_or(1, |cabinet| cabinet.fans.len().max(1)) as f64;
    let mass = fans * 0.6 * last / inlet.volume_m3_kgda;
    (mass.is_finite() && mass > 0.0).then_some(MassFlowKgS(mass))
}

fn check_fan(project: &Project, s: &mut Selection) {
    if project.fan_system.is_none()
        || project.cabinet.is_some()
        || project.setup.model.is_microchannel()
    {
        return;
    }
    let supported = matches!(
        project.setup.model,
        RatingModel::DrySinglePhase
            | RatingModel::WetChilledWater
            | RatingModel::DryR134aCondenser
            | RatingModel::DryR32Condenser
            | RatingModel::DryR410aCondenser
    );
    if !supported || !project.predicts_air_pressure_loss() {
        s.issues.push(Issue::with(
            "The fan operating point needs a predicted air film (dry, or fully wet within its test envelope) on a water coil or a complete condenser with uniform inlet air.",
            [Fix::UseSpecifiedAirflow],
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::{
        circuit::CircuitLayout,
        geometry::{FinCut, FinSlits},
        model::{Applicability, HumidityInput, Project},
        units::{LengthM, MassFlowKgS},
    };
    use thermocoil_properties::{IdealMoistAir, WaterTable};

    fn fin_tube(duty: Duty) -> Application {
        Application::new(CoilFamily::FinTube, duty)
    }

    fn agrees(project: &Project, mode: AirFilmMode) -> bool {
        let application = Application::of_model(project.setup.model);
        agrees_with(project, application, mode, &IdealMoistAir)
    }

    #[test]
    fn illustrative_agreement_compares_the_models_and_the_source_of_the_film() {
        use AirFilmMode::{Automatic, Entered};

        let predicted = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
        assert!(agrees(&predicted, Automatic));
        // The rating finds the mass flow of an entered volume flow by itself.
        let mut volume = predicted.clone();
        volume.air.volume_flow_m3_s = Some(0.2);
        volume.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.0);
        assert!(agrees(&volume, Automatic));
        // Fouled fins: the file names the correlation, and the selector writes
        // the film that follows from it.
        let mut fouled = predicted;
        fouled.setup.air_fouling_m2k_w = 1e-4;
        assert!(agrees(&fouled, Automatic));
        assert!(!agrees(&fouled, Entered));
        // An entered film stays only where the engineer asks for that.
        fouled.setup.airside_model = AirsideModel::Prescribed;
        assert!(!agrees(&fouled, Automatic));
        assert!(agrees(&fouled, Entered));

        // The same film without the air pressure loss of the file.
        let mut herringbone = Project::illustrative_herringbone_airside(Some(CondenserFluid::R32));
        assert!(agrees(&herringbone, Automatic));
        let circuits = CircuitLayout::parallel(&herringbone.geometry, 2).unwrap();
        herringbone.circuit_layout = Some(circuits);
        assert!(!agrees(&herringbone, Automatic));
        // Another rating model, condensation from the air, and missing inputs.
        for other in [
            Project::illustrative_stratified_condenser(),
            Project::illustrative_full_evaporator(CondenserFluid::R32),
            Project::blank(false),
        ] {
            assert!(!agrees(&other, Automatic), "{}", other.name);
        }
    }

    #[test]
    fn illustrative_stored_project_tells_how_automatic_selection_can_go_on() {
        use AirFilmMode::{Automatic, Entered};

        let mode = |project: &Project| {
            let application = Application::of_model(project.setup.model);
            unchanged(project, application, &IdealMoistAir)
        };
        let predicted = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
        assert_eq!(mode(&predicted), Some(Automatic));
        // The rating finds the mass flow of an entered volume flow by itself.
        let mut volume = predicted.clone();
        volume.air.volume_flow_m3_s = Some(0.2);
        volume.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.0);
        assert_eq!(mode(&volume), Some(Automatic));

        // Fouled fins: the selector writes the film as a number, so it would
        // change a file that names the correlation, but not its own project.
        let mut fouled = predicted;
        fouled.setup.air_fouling_m2k_w = 1e-4;
        assert_eq!(mode(&fouled), None);
        configure(
            &mut fouled,
            fin_tube(Duty::Condenser),
            Automatic,
            &IdealMoistAir,
        );
        assert_eq!(mode(&fouled), Some(Automatic));
        // That number does not belong to another airflow, as in a design of a
        // study. It then counts as entered.
        fouled.air.dry_air_mass_flow_kg_s.0 *= 1.1;
        assert_eq!(mode(&fouled), Some(Entered));
        assert_eq!(mode(&Project::illustrative_condenser()), Some(Entered));
        // Nothing is entered yet, or only the film.
        let mut blank = Project::blank(false);
        assert_eq!(mode(&blank), Some(Automatic));
        blank.setup.air_film_w_m2k = 60.0;
        assert_eq!(mode(&blank), Some(Entered));

        // Another rating model, and condensation from the air.
        for other in [
            Project::illustrative_stratified_condenser(),
            Project::illustrative_full_evaporator(CondenserFluid::R32),
        ] {
            assert_eq!(mode(&other), None, "{}", other.name);
        }
    }

    /// A coil for each correlation whose film automatic selection stores as a
    /// number, just as it stores the coil.
    fn stored_films() -> Vec<(AirsideModel, Project)> {
        let dry = Project::illustrative_predicted_airside(false);
        let edited = |base: &Project, edit: &dyn Fn(&mut Project)| {
            let mut project = base.clone();
            edit(&mut project);
            project
        };
        let wet = edited(&dry, &|p| {
            p.fluid.state = FluidInput::Pt {
                pressure_pa: PressurePa(300_000.0),
                temperature_k: TemperatureK::from_celsius(7.0),
            };
            p.air.humidity = HumidityInput::RelativeHumidity(0.5);
            p.air.dry_bulb_k = TemperatureK::from_celsius(25.0);
        });
        let fouled = edited(&dry, &|p| p.setup.air_fouling_m2k_w = 1e-4);
        let inline = |p: &mut Project| p.geometry.arrangement = Arrangement::Inline;
        let louvers = |p: &mut Project| {
            p.geometry.fin.as_mut().unwrap().louver = Some(FinCut {
                height_m: LengthM(0.0011),
                pitch_m: LengthM(0.0024),
            });
        };
        let slits = |p: &mut Project, width_m| {
            p.geometry.fin.as_mut().unwrap().slit = Some(FinSlits {
                height_m: LengthM(0.001),
                count_per_row: 4,
                width_m,
                both_sides: false,
            });
        };
        let mut herringbone = Project::illustrative_herringbone_airside(Some(CondenserFluid::R32));
        herringbone.circuit_layout =
            Some(CircuitLayout::parallel(&herringbone.geometry, 2).unwrap());
        let mut flat = Project::illustrative_louvered_microchannel();
        let core = flat.microchannel.as_mut().unwrap();
        // This louver pitch leaves the Kim and Bullard family.
        core.louver_fin.as_mut().unwrap().louver_pitch_m = LengthM(0.0015);
        let example =
            include_str!("../../../examples/r32-wet-microchannel-boiling.thermocoil.json");
        let mut wet_flat: Project = serde_json::from_str(example).unwrap();
        // The airflow of the example is far beyond the louver data.
        wet_flat.air.dry_air_mass_flow_kg_s.0 *= 0.03;
        let mut coils = vec![
            (AirsideModel::WangDry, wet.clone()),
            (AirsideModel::WangDry, fouled.clone()),
            (AirsideModel::FinChannel, edited(&wet, &inline)),
            (AirsideModel::FinChannel, edited(&fouled, &inline)),
            (AirsideModel::WangLouverDry, edited(&wet, &louvers)),
            (
                AirsideModel::WangLouverDry,
                edited(&dry, &|p| {
                    louvers(p);
                    p.geometry.rows = 1;
                }),
            ),
            (
                AirsideModel::WangSlitDry,
                edited(&fouled, &|p| slits(p, Some(LengthM(0.002)))),
            ),
            (
                AirsideModel::NasutaSlitDry,
                edited(&wet, &|p| slits(p, None)),
            ),
            (AirsideModel::WangHerringboneDry, herringbone),
            (AirsideModel::ChangWangLouverDry, flat),
            (AirsideModel::KimBullardLouverDry, wet_flat),
        ];
        for (model, project) in &mut coils {
            let application = Application::of_model(project.setup.model);
            let s = configure(project, application, AirFilmMode::Automatic, &IdealMoistAir);
            assert!(s.is_ready(), "{model:?}: {:?}", s.issues);
            assert!(project.setup.airside_model.is_prescribed(), "{model:?}");
        }
        coils
    }

    #[test]
    fn illustrative_the_film_of_a_design_is_the_one_of_automatic_selection() {
        type Edit = fn(&mut Project);
        let edits: [Edit; 3] = [
            |p| p.air.dry_air_mass_flow_kg_s.0 *= 1.1,
            |p| {
                let pitch = match p.microchannel.as_mut().and_then(|c| c.louver_fin.as_mut()) {
                    Some(fin) => &mut fin.fin_pitch_m.0,
                    None => &mut p.geometry.fin.as_mut().unwrap().pitch_m.0,
                };
                *pitch *= 1.04;
            },
            // The mass flow follows from the volume flow.
            |p| {
                p.air.volume_flow_m3_s = Some(0.8 * p.air.dry_air_mass_flow_kg_s.0);
                p.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.0);
            },
        ];
        for (model, open) in stored_films() {
            let air = &IdealMoistAir;
            assert_eq!(calculated_film(&open, air), Some(model));
            // Any other number was measured. A project that names its
            // correlation does not use the number.
            let [mut measured, mut named] = [open.clone(), open.clone()];
            measured.setup.air_film_w_m2k *= 1.001;
            named.setup.airside_model = model;
            assert_eq!(calculated_film(&measured, air), None, "{model:?}");
            assert_eq!(calculated_film(&named, air), None, "{model:?}");
            for edit in edits {
                let mut design = open.clone();
                edit(&mut design);
                let mut alone = design.clone();
                let application = Application::of_model(open.setup.model);
                let s = configure(&mut alone, application, AirFilmMode::Automatic, air);
                let (AirFilm::Calculated { model: chosen, .. }
                | AirFilm::DrySurfaceEstimate { model: chosen, .. }) = s.air_film
                else {
                    panic!("{model:?}: {:?}", s.air_film);
                };
                assert_eq!(chosen, model);
                let before = design.clone();
                calculate_film(&mut design, model, air).unwrap();
                assert_eq!(design.setup.air_film_w_m2k, alone.setup.air_film_w_m2k);
                assert_ne!(design.setup.air_film_w_m2k, open.setup.air_film_w_m2k);
                // Nothing else changes.
                design.setup.air_film_w_m2k = before.setup.air_film_w_m2k;
                assert_eq!(design, before);
            }
        }
    }

    #[test]
    fn illustrative_complete_condensers_select_their_published_models() {
        for (fluid, model) in [
            (CondenserFluid::R134a, RatingModel::DryR134aCondenser),
            (CondenserFluid::R32, RatingModel::DryR32Condenser),
            (CondenserFluid::R410a, RatingModel::DryR410aCondenser),
        ] {
            let project = Project::illustrative_predicted_condenser(fluid);
            let s = select(
                &project,
                fin_tube(Duty::Condenser),
                AirFilmMode::Automatic,
                &IdealMoistAir,
            );
            assert_eq!(s.model, model, "{}", fluid.name());
            assert!(s.is_ready(), "{:?}", s.issues);
        }
    }

    #[test]
    fn illustrative_condenser_with_parallel_circuits_uses_the_per_circuit_mass_flux() {
        let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
        let serial = round_mass_flux(&project).unwrap();
        project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 2).unwrap());
        assert!((round_mass_flux(&project).unwrap() - serial / 2.0).abs() < 1e-9 * serial);
        let s = select(
            &project,
            fin_tube(Duty::Condenser),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert!(s.is_ready(), "{:?}", s.issues);
        assert!(s.notes.iter().any(|n| n.contains("2 parallel circuits")));
        assert!(s.notes.iter().any(|n| n.starts_with("Parallel circuits")));
    }

    #[test]
    fn illustrative_condenser_bore_and_mass_flux_choose_the_low_flow_branch() {
        let project = Project::illustrative_condenser();
        let mut small = project.clone();
        small.geometry.inside_diameter_m = LengthM(0.0059);
        small.fluid.mass_flow_kg_s =
            MassFlowKgS(42.0 * std::f64::consts::FRAC_PI_4 * 0.0059_f64.powi(2));
        let s = select(
            &small,
            fin_tube(Duty::Condenser),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert_eq!(s.model, RatingModel::DryR134aLowFlowCondenser);
        let mut outside = project;
        outside.geometry.inside_diameter_m = LengthM(0.0065);
        // Extended: the nearest model is chosen and the extrapolation is stated.
        let s = select(
            &outside,
            fin_tube(Duty::Condenser),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert_eq!(s.model, RatingModel::DryR134aCondenser);
        assert!(s.notes.iter().any(|n| n.contains("nearest model")));
        assert!(s.is_ready(), "{:?}", s.issues);
        // Published: the selector refuses to widen the envelope.
        outside.setup.applicability = Applicability::Published;
        let s = select(
            &outside,
            fin_tube(Duty::Condenser),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert!(
            s.issues
                .iter()
                .any(|issue| issue.message.contains("6.50 mm bore")),
            "{:?}",
            s.issues
        );
    }

    #[test]
    fn illustrative_small_bore_high_flux_r410a_condenser_runs_extended_with_circuits() {
        let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
        project.geometry.inside_diameter_m = LengthM(0.0072);
        let area = std::f64::consts::FRAC_PI_4 * 0.0072_f64.powi(2);
        project.fluid.mass_flow_kg_s = MassFlowKgS(4249.0 * area);
        let s = select(
            &project,
            fin_tube(Duty::Condenser),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert_eq!(s.model, RatingModel::DryR410aCondenser);
        assert!(s.is_ready(), "{:?}", s.issues);
        project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 4).unwrap());
        let s = select(
            &project,
            fin_tube(Duty::Condenser),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert!(s.is_ready(), "{:?}", s.issues);
        assert!(
            s.notes.iter().any(|n| n.contains("1062 kg/(m²·s)")),
            "{:?}",
            s.notes
        );
    }
    #[test]
    fn illustrative_water_coil_switches_to_wet_rating_below_the_dew_point() {
        let mut project = Project::illustrative_predicted_airside(false);
        let application = fin_tube(Duty::WaterCoil);
        let dry = select(
            &project,
            application,
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert_eq!(dry.model, RatingModel::DrySinglePhase);
        assert!(matches!(
            dry.air_film,
            AirFilm::Predicted {
                model: AirsideModel::WangDry,
                ..
            }
        ));
        assert!(dry.is_ready(), "{:?}", dry.issues);
        project.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(300_000.0),
            temperature_k: TemperatureK::from_celsius(7.0),
        };
        project.air.humidity = HumidityInput::RelativeHumidity(0.5);
        // Inside the four-row Wang wet test envelope the published wet model applies.
        project.air.dry_bulb_k = TemperatureK::from_celsius(27.0);
        let wet = select(
            &project,
            application,
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert_eq!(wet.model, RatingModel::WetChilledWater);
        assert_eq!(wet.airside_model, AirsideModel::WangWet);
        // That model is for plain fins on a staggered bank.
        let mut louvered = project.clone();
        louvered.geometry.fin.as_mut().unwrap().louver = Some(FinCut {
            height_m: LengthM(0.0011),
            pitch_m: LengthM(0.0024),
        });
        let mut inline = project.clone();
        inline.geometry.arrangement = Arrangement::Inline;
        for (other, expected) in [
            (louvered, AirsideModel::WangLouverDry),
            (inline, AirsideModel::FinChannel),
        ] {
            let wet = select(&other, application, AirFilmMode::Automatic, &IdealMoistAir);
            assert!(wet.is_ready(), "{expected:?}: {:?}", wet.issues);
            let AirFilm::DrySurfaceEstimate { model, .. } = wet.air_film else {
                panic!("expected the dry-surface estimate, got {:?}", wet.air_film);
            };
            assert_eq!(model, expected);
        }
        // Outside it, the dry-surface film is estimated and labelled as such.
        project.air.dry_bulb_k = TemperatureK::from_celsius(25.0);
        let wet = select(
            &project,
            application,
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert_eq!(wet.model, RatingModel::WetChilledWater);
        assert_eq!(wet.airside_model, AirsideModel::Prescribed);
        let AirFilm::DrySurfaceEstimate { model, film_w_m2k } = wet.air_film else {
            panic!("expected the dry-surface estimate, got {:?}", wet.air_film);
        };
        assert_eq!(model, AirsideModel::WangDry);
        assert!(film_w_m2k > 0.0);
        assert!(wet.is_ready(), "{:?}", wet.issues);
    }

    #[test]
    fn illustrative_inline_bank_calculates_a_channel_film_unless_published_or_bare() {
        let mut project = Project::illustrative();
        project.setup.air_film_w_m2k = 0.0;
        let s = select(
            &project,
            fin_tube(Duty::WaterCoil),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert_eq!(s.airside_model, AirsideModel::FinChannel);
        assert!(s.air_film.film_w_m2k() > 0.0);

        // Published ratings and bare tubes have no calculated film here.
        let mut published = project.clone();
        published.setup.applicability = Applicability::Published;
        let mut bare = project.clone();
        bare.geometry.fin = None;
        for case in [published, bare] {
            let s = select(
                &case,
                fin_tube(Duty::WaterCoil),
                AirFilmMode::Automatic,
                &IdealMoistAir,
            );
            assert_eq!(s.airside_model, AirsideModel::Prescribed);
            assert!(s.issues.iter().any(|i| i.message.contains("air film")));
        }
    }

    /// Plain fins keep the Wang correlation, with its air pressure loss, from
    /// about 0.3 to 6 m/s on tubes up to 10.1 mm. It starts later on larger
    /// tubes, where slow air was not tested. The largest tubes it covers are
    /// 12.7 mm tubes after expansion into the fins.
    #[test]
    fn illustrative_plain_fins_keep_their_correlation_from_slow_to_fast_air() {
        let channel = AirsideModel::FinChannel;
        let wang = AirsideModel::WangDry;
        for (tube_mm, rows, expected) in [
            (9.52, 2, [channel, wang, wang, wang, channel]),
            (9.52, 1, [channel, wang, wang, wang, channel]),
            // Faster air than 6 m/s is covered on small tubes up to Re 5000.
            (7.0, 2, [channel, channel, wang, wang, wang]),
            (12.7, 4, [channel, channel, wang, wang, channel]),
            (13.335, 4, [channel, channel, wang, wang, channel]),
            (13.4, 4, [channel; 5]),
        ] {
            let mut p = Project::illustrative_predicted_airside(false);
            p.setup.air_film_w_m2k = 0.0;
            p.geometry.rows = rows;
            p.geometry.outside_diameter_m = LengthM(tube_mm / 1000.0);
            p.geometry.inside_diameter_m = LengthM(tube_mm / 1000.0 - 0.0006);
            p.geometry.transverse_pitch_m = LengthM(if tube_mm > 12.0 { 0.03175 } else { 0.0254 });
            let face = p.derive_geometry().unwrap().frontal_area_m2;
            for (velocity, model) in [0.25, 0.35, 1.0, 4.0, 6.2].into_iter().zip(expected) {
                p.air.volume_flow_m3_s = Some(velocity * face);
                let pick = |applicability| {
                    let mut p = p.clone();
                    p.setup.applicability = applicability;
                    let application = fin_tube(Duty::WaterCoil);
                    let s = configure(&mut p, application, AirFilmMode::Automatic, &IdealMoistAir);
                    (s, p.predicts_air_pressure_loss())
                };
                let case = format!("{tube_mm} mm, {rows} rows, {velocity} m/s");
                let (s, loss) = pick(Applicability::Extended);
                assert!(s.is_ready(), "{case}: {:?}", s.issues);
                assert_eq!(s.airside_model, model, "{case}");
                assert_eq!(loss, model == wang, "{case}");
                // With published ranges only, the reason names the range.
                let (s, _) = pick(Applicability::Published);
                assert_eq!(s.is_ready(), model == wang, "{case}: {:?}", s.issues);
                let range = if tube_mm > 12.0 {
                    "800–7000 for tubes of this size"
                } else {
                    "300–7000 at 0.3–6 m/s face velocity"
                };
                let named = s.notes.iter().any(|note| note.contains(range));
                assert_eq!(named, model != wang, "{case}: {:?}", s.notes);
            }
        }
    }

    #[test]
    fn illustrative_louvered_slit_and_one_row_fins_select_their_correlations() {
        let cut = FinCut {
            height_m: LengthM(0.0011),
            pitch_m: LengthM(0.0024),
        };
        let mut base = Project::illustrative_predicted_airside(false);
        base.setup.air_film_w_m2k = 0.0;
        base.setup.applicability = Applicability::Extended;
        let pick = |p: &Project| {
            select(
                p,
                fin_tube(Duty::WaterCoil),
                AirFilmMode::Automatic,
                &IdealMoistAir,
            )
        };
        let mut louver = base.clone();
        louver.geometry.fin.as_mut().unwrap().louver = Some(cut);
        let s = pick(&louver);
        assert!(s.is_ready(), "{:?}", s.issues);
        assert_eq!(s.airside_model, AirsideModel::WangLouverDry);

        // Outside the louver data an extended rating says so. A published one stops.
        louver.geometry.fin.as_mut().unwrap().louver = Some(FinCut {
            height_m: LengthM(0.0005),
            ..cut
        });
        let s = pick(&louver);
        assert!(s.is_ready(), "{:?}", s.issues);
        assert!(s.notes.iter().any(|n| n.contains("Extrapolated")));
        louver.setup.applicability = Applicability::Published;
        assert!(!pick(&louver).is_ready());

        // One louvered row has a film without a pressure drop.
        let mut one = base.clone();
        one.geometry.rows = 1;
        one.geometry.fin.as_mut().unwrap().louver = Some(cut);
        let again = |p: &mut Project, previous: Option<&Selection>| {
            reconfigure(
                p,
                fin_tube(Duty::WaterCoil),
                AirFilmMode::Automatic,
                &IdealMoistAir,
                previous,
            )
        };
        let first = again(&mut one, None);
        assert!(first.is_ready(), "{:?}", first.issues);
        assert_eq!(first.airside_model, AirsideModel::Prescribed);
        assert!(matches!(
            first.air_film,
            AirFilm::Calculated { model: AirsideModel::WangLouverDry, film_w_m2k } if film_w_m2k > 0.0
        ));
        // That film is not reused when an edit leaves no correlation, but a
        // film entered afterwards is kept.
        assert!(one.setup.air_film_w_m2k > 0.0);
        one.geometry.rows = 4;
        one.geometry.arrangement = Arrangement::Inline;
        let refused = again(&mut one, Some(&first));
        assert!(!refused.is_ready());
        assert_eq!(one.setup.air_film_w_m2k, 0.0);
        one.setup.air_film_w_m2k = 80.0;
        assert!(again(&mut one, Some(&refused)).is_ready());
        assert_eq!(one.setup.air_film_w_m2k, 80.0);

        // Slit fins predict a film and pressure drop as an estimate, so
        // published ratings need an entered film.
        for rows in [1, 4] {
            let mut slit = base.clone();
            slit.geometry.rows = rows;
            slit.geometry.fin.as_mut().unwrap().slit = Some(FinSlits {
                height_m: LengthM(0.0009),
                count_per_row: 6,
                width_m: None,
                both_sides: false,
            });
            let s = pick(&slit);
            assert!(s.is_ready(), "{:?}", s.issues);
            assert_eq!(s.airside_model, AirsideModel::NasutaSlitDry);
            assert!(s.notes.iter().any(|n| n.contains("estimate")));
            slit.setup.applicability = Applicability::Published;
            assert!(!pick(&slit).is_ready());
        }
        // One plain row uses the Wang one-row equation.
        let mut plain_row = base;
        plain_row.geometry.rows = 1;
        let s = pick(&plain_row);
        assert!(s.is_ready(), "{:?}", s.issues);
        assert_eq!(s.airside_model, AirsideModel::WangDry);
    }

    /// The tube size and the slit width decide between the correlation of
    /// Wang, Lee and Sheu (2001) and the estimate from 5 mm coils.
    #[test]
    fn illustrative_slit_fins_select_by_tube_size_and_slit_width() {
        let coil = |outside_mm: f64, rows: u32, width_mm: Option<f64>| {
            let mut p = Project::illustrative_predicted_airside(false);
            p.setup.air_film_w_m2k = 0.0;
            let mm = |value: f64| LengthM(value / 1000.0);
            let g = &mut p.geometry;
            g.rows = rows;
            g.outside_diameter_m = mm(outside_mm);
            g.inside_diameter_m = mm(outside_mm - 0.6);
            g.fin.as_mut().unwrap().slit = Some(FinSlits {
                height_m: mm(1.0),
                count_per_row: 4,
                width_m: width_mm.map(mm),
                both_sides: false,
            });
            p
        };
        let pick = |p: &Project, applicability| {
            let mut p = p.clone();
            p.setup.applicability = applicability;
            select(
                &p,
                fin_tube(Duty::WaterCoil),
                AirFilmMode::Automatic,
                &IdealMoistAir,
            )
        };
        let says = |s: &Selection, text: &str| s.notes.iter().any(|note| note.contains(text));
        let stops = |s: &Selection, text: &str| !s.is_ready() && says(s, text);

        // Within the tests of the correlation, both kinds of rating use it.
        for rows in [1, 2] {
            let tested = coil(9.97, rows, Some(2.0));
            for applicability in [Applicability::Published, Applicability::Extended] {
                let s = pick(&tested, applicability);
                assert!(s.is_ready(), "{:?}", s.issues);
                assert_eq!(s.airside_model, AirsideModel::WangSlitDry);
                assert!(s.air_film.film_w_m2k() > 0.0);
                assert!(!says(&s, "estimate") && !says(&s, "Extrapolated"));
            }
        }
        // Without the width it stays the estimate, and asks for the width.
        let unknown = coil(9.97, 2, None);
        let s = pick(&unknown, Applicability::Extended);
        assert!(s.is_ready(), "{:?}", s.issues);
        assert_eq!(s.airside_model, AirsideModel::NasutaSlitDry);
        assert!(says(&s, "estimate") && says(&s, "Enter the slit width"));
        assert!(stops(
            &pick(&unknown, Applicability::Published),
            "needs the slit width"
        ));
        // A 7 mm tube is slightly smaller than the tested ones.
        let seven = coil(7.0, 2, Some(1.0));
        let s = pick(&seven, Applicability::Extended);
        assert!(s.is_ready(), "{:?}", s.issues);
        assert_eq!(s.airside_model, AirsideModel::WangSlitDry);
        assert!(says(&s, "Extrapolated") && says(&s, "fin collar"));
        assert!(stops(&pick(&seven, Applicability::Published), "fin collar"));
        // Smaller tubes keep the estimate, whatever the width.
        for width in [None, Some(1.0)] {
            let small = coil(5.2, 2, width);
            let s = pick(&small, Applicability::Extended);
            assert!(s.is_ready(), "{:?}", s.issues);
            assert_eq!(s.airside_model, AirsideModel::NasutaSlitDry);
            assert!(says(&s, "estimate") && !says(&s, "Enter the slit width"));
            assert!(stops(
                &pick(&small, Applicability::Published),
                "Allow extrapolation"
            ));
        }
        // Six rows change the film equation at a collar Re of 700.
        let mut deep = coil(9.97, 6, Some(2.0));
        assert!(!says(&pick(&deep, Applicability::Extended), "Less certain"));
        deep.air.dry_air_mass_flow_kg_s.0 *= 0.27;
        let s = pick(&deep, Applicability::Extended);
        let doubt = "Less certain here: the equations for collar Re below and above 700";
        assert!(says(&s, doubt), "{:?}", s.notes);
    }

    #[test]
    fn analytical_wide_louver_film_covers_slabs_outside_the_kim_bullard_family() {
        let mut project = Project::illustrative_louvered_microchannel();
        let application = Application::new(CoilFamily::Microchannel, Duty::WaterCoil);
        let pick = |p: &Project| select(p, application, AirFilmMode::Automatic, &IdealMoistAir);
        let family = pick(&project);
        assert_eq!(family.airside_model, AirsideModel::KimBullardLouverDry);
        // A 1.5 mm louver pitch leaves the Kim and Bullard family.
        project
            .microchannel
            .as_mut()
            .unwrap()
            .louver_fin
            .as_mut()
            .unwrap()
            .louver_pitch_m = LengthM(0.0015);
        let s = pick(&project);
        assert!(s.is_ready(), "{:?}", s.issues);
        let AirFilm::Calculated { model, film_w_m2k } = s.air_film else {
            panic!("expected a calculated film, got {:?}", s.air_film);
        };
        assert_eq!(model, AirsideModel::ChangWangLouverDry);

        // Restate Chang and Wang (1997) as h = j Re Pr^(1/3) k / Lp.
        let core = project.microchannel.as_ref().unwrap();
        let fin = core.louver_fin.as_ref().unwrap();
        let inlet = IdealMoistAir
            .at_temperature(
                project.air.pressure_pa,
                project.air.dry_bulb_k,
                project.air.humidity,
            )
            .unwrap();
        let t = IdealMoistAir.transport(inlet).unwrap();
        let moist = 1.0 + inlet.humidity_ratio_kg_kgda;
        let lp = 0.0015_f64;
        let flux =
            project.air.dry_air_mass_flow_kg_s.0 * moist / core.derive().unwrap().free_area_m2;
        let re = flux * lp / t.viscosity_pa_s;
        let pr = inlet.cp_j_kgda_k / moist * t.viscosity_pa_s / t.conductivity_w_mk;
        let ln = |length: f64| (length / lp).ln();
        let ln_j = -0.49 * re.ln() + 0.27 * (fin.angle_deg / 90.0).ln()
            - 0.14 * ln(fin.fin_pitch_m.0)
            - 0.29 * ln(0.00815)
            - 0.23 * ln(0.020)
            + 0.68 * ln(fin.louver_length_m.0)
            - 0.28 * ln(0.01015)
            - 0.05 * ln(fin.thickness_m.0);
        let expected = ln_j.exp() * re * pr.cbrt() * t.conductivity_w_mk / lp;
        assert!((film_w_m2k / expected - 1.0).abs() < 1e-9);
        // The two regressions agree on neighbouring louvers.
        assert!((film_w_m2k / family.air_film.film_w_m2k() - 1.0).abs() < 0.15);

        // A louver pitch outside both data sets still needs an entered film.
        project
            .microchannel
            .as_mut()
            .unwrap()
            .louver_fin
            .as_mut()
            .unwrap()
            .louver_pitch_m = LengthM(0.0004);
        assert!(matches!(pick(&project).air_film, AirFilm::Entered { .. }));

        // A rating that states the correlation extrapolates it only when the
        // project allows that.
        project.setup.airside_model = AirsideModel::ChangWangLouverDry;
        project.setup.applicability = Applicability::Published;
        let refused = crate::rate(&project, &WaterTable, &IdealMoistAir, None).unwrap_err();
        let refused = refused.to_string();
        assert!(refused.contains("louver pitch 0.5–3 mm"), "{refused}");
        project.setup.applicability = Applicability::Extended;
        let rating = crate::rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
        let listed = |quantity| {
            rating
                .extrapolations
                .iter()
                .any(|e| e.correlation.contains("Chang and Wang") && e.quantity == quantity)
        };
        assert!(listed("louver pitch"), "{:?}", rating.extrapolations);
        assert!(!listed("fin pitch"));
        assert!(rating.warnings.contains(&crate::EXTRAPOLATION_WARNING));
    }

    #[test]
    fn illustrative_evaporator_rejects_water_and_offers_refrigerants() {
        let project = Project::illustrative();
        let s = select(
            &project,
            fin_tube(Duty::Evaporator),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        let fixes: Vec<_> = s.issues.iter().flat_map(|i| &i.fixes).copied().collect();
        assert!(fixes.contains(&Fix::UseRefrigerant(CondenserFluid::R32)));
        assert!(!s.is_ready());
    }

    #[test]
    fn illustrative_microchannel_condenser_uses_the_full_path_model() {
        let project = Project::illustrative_condensing_microchannel(CondenserFluid::R32);
        let s = select(
            &project,
            Application::new(CoilFamily::Microchannel, Duty::Condenser),
            AirFilmMode::Entered,
            &IdealMoistAir,
        );
        assert_eq!(s.model, RatingModel::R32MicrochannelCondenser);
    }

    #[test]
    fn illustrative_every_application_maps_back_to_itself() {
        let project = Project::illustrative();
        for family in CoilFamily::ALL {
            for &duty in family.duties() {
                let application = Application::new(family, duty);
                let mut configured = project.clone();
                configure(
                    &mut configured,
                    application,
                    AirFilmMode::Automatic,
                    &IdealMoistAir,
                );
                assert_eq!(
                    Application::of_model(configured.setup.model),
                    application,
                    "{}",
                    application.label()
                );
            }
        }
    }
}
