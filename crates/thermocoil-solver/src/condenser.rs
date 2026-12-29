use serde::{Deserialize, Serialize};
use thermocoil_core::{
    FlowNeed,
    correlation::{
        Envelope, ShahLowFlow, ShahRegimeI, ShahStratifiedR134a, churchill_darcy_in,
        grooved::GroovedCondensation, muller_steinhagen_heck_gradient,
    },
    model::{
        CondenserFluid, CondenserSaturation, FluidBackend, FluidInput, FluidProperties, Phase,
        RatingModel, SaturatedPhase, SaturationEndpoints,
    },
};

use super::{
    AirState, CellModel, CellRating, EnthalpyJKg, Error, FluidState, PressureLoss, PressurePa,
    RatedSpan, Result, SECANT_ITERATIONS, close, crossflow_effectiveness, midpoint, positive,
    secant_slope, specific_volume_change, tube_surface_temperature, verify_dry_surface,
};

pub(super) fn version(model: RatingModel, fluid: CondenserFluid, grooved: bool) -> &'static str {
    if grooved {
        return match fluid {
            CondenserFluid::R134a => "grooved-r134a-condenser/2",
            CondenserFluid::R32 => "grooved-r32-condenser/2",
            CondenserFluid::R410a => "grooved-r410a-condenser/2",
        };
    }
    if model.is_low_flow_condenser() {
        return match fluid {
            CondenserFluid::R134a => "dry-r134a-low-flow-condenser/2",
            CondenserFluid::R32 => "dry-r32-low-flow-condenser/2",
            CondenserFluid::R410a => "dry-r410a-low-flow-condenser/2",
        };
    }
    if model == RatingModel::DryR134aStratifiedCondenser {
        return "dry-r134a-stratified-condenser/2";
    }
    match fluid {
        CondenserFluid::R134a => "dry-r134a-condenser/2",
        CondenserFluid::R32 => "dry-r32-condenser/2",
        CondenserFluid::R410a => "dry-r410a-condenser/2",
    }
}

pub(super) fn saturation_at(
    provider: &dyn FluidProperties,
    fluid: CondenserFluid,
    pressure: PressurePa,
) -> Result<CondenserSaturation> {
    saturation_in(provider, fluid, pressure, Envelope::STRICT)
}

/// Condenser saturation. Embedded tables keep their data range. With native
/// CoolProp, an extended rating admits 100 kPa absolute to 90 % of the
/// critical pressure. The film correlations record their own pressure range.
pub(super) fn saturation_in(
    provider: &dyn FluidProperties,
    fluid: CondenserFluid,
    pressure: PressurePa,
    envelope: Envelope,
) -> Result<CondenserSaturation> {
    let (lo, hi) = if provider.provider_id() == FluidBackend::CoolProp {
        crate::evaporation::pressure_window(fluid.pressure_limits(), fluid, envelope)
    } else {
        fluid.pressure_limits()
    };
    if !(lo..=hi).contains(&pressure.0) {
        return Err(Error::Unsupported(format!(
            "dry {} condenser requires {:.0}–{:.0} kPa absolute, calculated {:.3} kPa",
            fluid.name(),
            lo / 1000.0,
            hi / 1000.0,
            pressure.kpa_absolute()
        )));
    }
    provider
        .condenser_saturation(fluid, pressure)?
        .validate(fluid, pressure)
}

/// Nominal saturated state in a straight, horizontal smooth round tube.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct CondenserFrictionInput {
    pub fluid: CondenserFluid,
    pub pressure_pa_absolute: PressurePa,
    pub vapor_mass_quality: f64,
    pub mass_flux_kg_m2s: f64,
    pub inside_diameter_m: f64,
    pub roughness_m: f64,
    pub length_m: f64,
}

#[derive(Debug, Serialize)]
pub struct CondenserFrictionResult {
    pub inputs: CondenserFrictionInput,
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub correlation: thermocoil_core::persist::Text,
    pub provider_version: String,
    pub friction_gradient_pa_m: f64,
    pub constant_state_friction_loss_pa: f64,
}

/// Evaluates the complete condenser's straight-friction closure at a fixed
/// saturated state. Multiplying by length assumes the gradient is constant.
pub fn condenser_friction(
    input: CondenserFrictionInput,
    provider: &dyn FluidProperties,
) -> Result<CondenserFrictionResult> {
    positive("tube inside diameter", input.inside_diameter_m)?;
    positive("refrigerant mass flux", input.mass_flux_kg_m2s)?;
    positive("straight test length", input.length_m)?;
    if !(0.0..=1.0).contains(&input.vapor_mass_quality) {
        return Err(Error::Input("vapor mass quality must be in [0, 1]".into()));
    }
    let relative_roughness = input.roughness_m / input.inside_diameter_m;
    if !(0.0..=0.001).contains(&relative_roughness) {
        return Err(Error::Unsupported(
            "straight condenser friction requires relative roughness in [0, 0.001]".into(),
        ));
    }
    let backend = provider.provider_id();
    if backend != FluidBackend::CoolProp && backend != input.fluid.table_backend() {
        return Err(Error::Input(
            "select the phase-resolved table for this refrigerant or native CoolProp".into(),
        ));
    }
    let saturation = saturation_at(provider, input.fluid, input.pressure_pa_absolute)?;
    let friction_gradient_pa_m = straight_friction_gradient(
        saturation.endpoints,
        input.vapor_mass_quality,
        input.mass_flux_kg_m2s,
        input.inside_diameter_m,
        relative_roughness,
        Envelope::STRICT,
    )?;
    let constant_state_friction_loss_pa = friction_gradient_pa_m * input.length_m;
    positive(
        "straight condenser friction gradient",
        friction_gradient_pa_m,
    )?;
    positive(
        "constant-state straight condenser friction loss",
        constant_state_friction_loss_pa,
    )?;
    Ok(CondenserFrictionResult {
        inputs: input,
        correlation: "muller-steinhagen-heck",
        provider_version: provider.version().into(),
        friction_gradient_pa_m,
        constant_state_friction_loss_pa,
    })
}

fn straight_friction_gradient(
    saturation: SaturationEndpoints,
    quality: f64,
    mass_flux: f64,
    diameter: f64,
    relative_roughness: f64,
    envelope: Envelope,
) -> Result<f64> {
    let phase_gradient = |state: SaturatedPhase| -> Result<f64> {
        let re = mass_flux * diameter / state.transport.viscosity_pa_s;
        let darcy = churchill_darcy_in(re, relative_roughness, envelope)?;
        Ok(darcy * mass_flux.powi(2) / (2.0 * state.density_kg_m3 * diameter))
    };
    let liquid = phase_gradient(saturation.liquid)?;
    let vapor = phase_gradient(saturation.vapor)?;
    Ok(muller_steinhagen_heck_gradient(quality, liquid, vapor))
}

pub(super) fn inlet(
    provider: &dyn FluidProperties,
    fluid: CondenserFluid,
    input: FluidInput,
) -> Result<FluidState> {
    inlet_in(provider, fluid, input, Envelope::STRICT)
}

pub(super) fn inlet_in(
    provider: &dyn FluidProperties,
    fluid: CondenserFluid,
    input: FluidInput,
    envelope: Envelope,
) -> Result<FluidState> {
    if fluid == CondenserFluid::R134a {
        return provider.flash(fluid.name(), input);
    }
    let pressure = match input {
        FluidInput::Pt { pressure_pa, .. }
        | FluidInput::Ph { pressure_pa, .. }
        | FluidInput::Pq { pressure_pa, .. }
        | FluidInput::Ps { pressure_pa, .. } => pressure_pa,
    };
    let saturation = saturation_in(provider, fluid, pressure, envelope)?;
    match input {
        FluidInput::Pq { molar_quality, .. } => saturation.at_quality(molar_quality),
        FluidInput::Ph { enthalpy_j_kg, .. } => {
            let quality = saturation.endpoints.quality_at_enthalpy(enthalpy_j_kg);
            if !(0.0..=1.0).contains(&quality) {
                return provider.flash(fluid.name(), input);
            }
            let mut state = saturation.at_quality(quality)?;
            state.enthalpy_j_kg = enthalpy_j_kg;
            Ok(state)
        }
        FluidInput::Pt { temperature_k, .. }
            if (saturation.endpoints.temperature_k.0 - 1e-9..=saturation.dew_temperature_k.0 + 1e-9)
                .contains(&temperature_k.0) =>
        {
            Err(Error::Input("condenser P–T input lies in the saturation interval. Specify pressure and quality or enthalpy".into()))
        }
        _ => provider.flash(fluid.name(), input),
    }
}
/// Reported with a rating in which a condensing path has slow vapor.
pub const SLOW_VAPOR_NOTE: &str = "In at least one tube path the vapor is too slow for Shah's Regime I at the dew point. The film there follows the regimes of Shah (2022). It is 9% off on average, and 28% at most, for 45 R134a films measured at 75 and 100 kg/(m²·s) in an 8.38 mm tube. For seven R410A films at 100 kg/(m²·s) in an 8.8 mm tube it is 10% too low on average, and 15% at most. Straight friction was overpredicted at nearby published conditions.";
/// The dew point, the bubble point, and up to two turns between Shah's
/// Regimes I and II.
pub(super) const MAX_BOUNDARIES: usize = 4;
const EVENT_ITERATIONS: usize = 40;
const EVENT_HEAT_TOL_W: f64 = 5e-6;
const ENTHALPY_ROUNDOFF_J_KG: f64 = 1e-7;
/// Resolution of a temperature recovered from pressure and enthalpy.
const TEMPERATURE_ROUNDOFF_K: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CondenserZone {
    Desuperheating,
    CondensingRegimeI,
    CondensingRegimeII,
    CondensingRegimeIII,
    CondensingPort,
    /// Condensation in an inner-grooved tube, from dew to bubble point.
    CondensingGrooved,
    Subcooling,
}

/// The order of condensing zones along a tube.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ZonePath {
    /// Shah Regime I above the transition quality and Regime II below it.
    Plain,
    /// Regime II above the transition quality and Regime III below it.
    Stratified,
    /// One film from the dew point to the bubble point.
    Grooved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CondenserBoundary {
    DewPoint,
    ShahRegimeTransition,
    ShahStratifiedTransition,
    BubblePoint,
}

impl CondenserBoundary {
    pub const fn label(self) -> &'static str {
        match self {
            Self::DewPoint => "Dew point",
            Self::ShahRegimeTransition => "Shah regime transition",
            Self::ShahStratifiedTransition => "Shah Regime II–III transition",
            Self::BubblePoint => "Bubble point",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BoundaryPoint {
    pub boundary: CondenserBoundary,
    /// The parallel circuit. Absent for a serial path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circuit_index: Option<u32>,
    pub path_distance_m: f64,
    pub pressure_pa_absolute: PressurePa,
    pub specific_enthalpy_j_kg: EnthalpyJKg,
    pub vapor_quality: f64,
}

impl CondenserZone {
    pub const fn is_condensing(self) -> bool {
        matches!(
            self,
            Self::CondensingRegimeI
                | Self::CondensingRegimeII
                | Self::CondensingRegimeIII
                | Self::CondensingPort
                | Self::CondensingGrooved
        )
    }

    const fn successor(self, path: ZonePath) -> Option<(CondenserBoundary, Self)> {
        let stratified = matches!(path, ZonePath::Stratified);
        match self {
            Self::Desuperheating if matches!(path, ZonePath::Grooved) => {
                Some((CondenserBoundary::DewPoint, Self::CondensingGrooved))
            }
            Self::Desuperheating => Some((CondenserBoundary::DewPoint, Self::CondensingRegimeI)),
            Self::CondensingRegimeI => Some((
                CondenserBoundary::ShahRegimeTransition,
                Self::CondensingRegimeII,
            )),
            Self::CondensingRegimeII if stratified => Some((
                CondenserBoundary::ShahStratifiedTransition,
                Self::CondensingRegimeIII,
            )),
            Self::CondensingRegimeII | Self::CondensingGrooved => {
                Some((CondenserBoundary::BubblePoint, Self::Subcooling))
            }
            Self::Subcooling | Self::CondensingRegimeIII | Self::CondensingPort => None,
        }
    }

    /// The zone entered when local reverse heat flow raises the enthalpy
    /// across the zone's upper limit, and the boundary crossed.
    const fn predecessor(self, path: ZonePath) -> Option<(CondenserBoundary, Self)> {
        let stratified = matches!(path, ZonePath::Stratified);
        match self {
            Self::CondensingRegimeI | Self::CondensingGrooved => {
                Some((CondenserBoundary::DewPoint, Self::Desuperheating))
            }
            Self::CondensingRegimeII if stratified => None,
            Self::CondensingRegimeII => Some((
                CondenserBoundary::ShahRegimeTransition,
                Self::CondensingRegimeI,
            )),
            Self::CondensingRegimeIII => Some((
                CondenserBoundary::ShahStratifiedTransition,
                Self::CondensingRegimeII,
            )),
            Self::Subcooling if matches!(path, ZonePath::Grooved) => {
                Some((CondenserBoundary::BubblePoint, Self::CondensingGrooved))
            }
            Self::Subcooling => Some((CondenserBoundary::BubblePoint, Self::CondensingRegimeII)),
            Self::Desuperheating | Self::CondensingPort => None,
        }
    }
}

/// The specific enthalpies between which Shah's Regime I holds in a tube whose
/// vapor is too slow for it at the dew point, highest first. Regime II lies on
/// both sides. The two are equal in a tube too slow for any Regime I. It still
/// ends a span there, so that no span appears or vanishes as the flow changes.
///
/// A cell keeps the turns of its inlet pressure, so that a pressure change
/// inside it neither opens nor closes the stretch of Regime I.
#[derive(Clone, Copy)]
struct RegimeTurns {
    turns: [f64; 2],
    /// Above the first turn.
    top: CondenserZone,
}

impl RegimeTurns {
    /// The stretch below an enthalpy, which may be one of the turns.
    fn below(self, h: f64) -> Stretch {
        self.stretch(self.turns.iter().filter(|turn| h <= **turn).count())
    }

    /// The stretch above a turn.
    fn above(self, h: f64) -> Stretch {
        self.stretch(self.turns.iter().filter(|turn| h < **turn).count())
    }

    fn stretch(self, passed: usize) -> Stretch {
        let zones = [
            self.top,
            CondenserZone::CondensingRegimeI,
            CondenserZone::CondensingRegimeII,
        ];
        Stretch {
            zone: zones[passed],
            slow: Some(SlowStretch {
                low: self.turns.get(passed).copied(),
                high: passed.checked_sub(1).map(|last| self.turns[last]),
            }),
        }
    }
}

/// The regime turns that bound a stretch of slow condensing vapor. Where there
/// is none, it ends at the bubble or dew point.
#[derive(Clone, Copy)]
struct SlowStretch {
    low: Option<f64>,
    high: Option<f64>,
}

/// The part of a zone that a span can cover.
#[derive(Clone, Copy)]
struct Stretch {
    zone: CondenserZone,
    slow: Option<SlowStretch>,
}

impl From<CondenserZone> for Stretch {
    fn from(zone: CondenserZone) -> Self {
        Self { zone, slow: None }
    }
}

/// Where a condensing path has got to.
#[derive(Clone, Copy)]
pub(super) struct CondenserPosition {
    zone: CondenserZone,
    /// The regime turns at the pressure there, for slow condensing vapor.
    turns: Option<RegimeTurns>,
}

impl CondenserPosition {
    /// The stretch that starts at an enthalpy.
    fn stretch(self, h: f64) -> Stretch {
        self.turns.map_or(self.zone.into(), |turns| turns.below(h))
    }
}

#[derive(Clone, Copy)]
struct LocalProperties {
    saturation: CondenserSaturation,
    film: Option<CondenserFilm>,
    transition_h: Option<f64>,
}

#[derive(Clone, Copy)]
enum CondenserFilm {
    Shah2009(ShahRegimeI),
    LowFlow(ShahLowFlow),
    Stratified(ShahStratifiedR134a),
    Grooved(GroovedCondensation),
}

impl CondenserFilm {
    /// The quality where the film law changes regime, if it does. In a tube
    /// whose vapor is too slow for Shah's Regime I at the dew point, the
    /// [`RegimeTurns`] replace it.
    fn transition_quality(self) -> Result<Option<f64>> {
        match self {
            Self::Shah2009(shah) => shah
                .at_least_dew_point_flux()
                .transition_quality()
                .map(Some),
            Self::LowFlow(_) => Ok(Some(ShahLowFlow::TRANSITION_QUALITY)),
            Self::Stratified(shah) => shah.transition_quality().map(Some),
            Self::Grooved(_) => Ok(None),
        }
    }

    fn evaluate(
        self,
        sat: SaturationEndpoints,
        ends: [f64; 2],
        quality: f64,
        zone: CondenserZone,
    ) -> (f64, f64, f64) {
        let regime_i = zone == CondenserZone::CondensingRegimeI;
        match self {
            Self::Shah2009(shah) => {
                let h = if regime_i {
                    shah.trial_film_coefficient(quality)
                } else {
                    shah.regime_ii_span_film(ends, quality, sat)
                };
                (h, shah.liquid_only_reynolds, shah.liquid_prandtl)
            }
            Self::LowFlow(shah) => {
                let h = if regime_i {
                    shah.regime_i_film_coefficient(quality)
                } else {
                    shah.regime_ii_film_coefficient(quality, sat)
                };
                (h, shah.liquid_only_reynolds, shah.liquid_prandtl)
            }
            Self::Stratified(shah) => {
                let h = if zone == CondenserZone::CondensingRegimeIII {
                    shah.regime_iii_film_coefficient(quality, sat)
                } else {
                    shah.film.regime_ii_film_coefficient(quality, sat)
                };
                (h, shah.film.liquid_only_reynolds, shah.film.liquid_prandtl)
            }
            Self::Grooved(film) => (
                film.film_coefficient(quality),
                film.liquid_only_reynolds,
                film.liquid_prandtl,
            ),
        }
    }
}

impl LocalProperties {
    fn stretch_limits(self, stretch: Stretch) -> (f64, f64) {
        let Some(slow) = stretch.slow else {
            return self.limits(stretch.zone);
        };
        let sat = self.saturation.endpoints;
        (
            slow.low.unwrap_or(sat.liquid.enthalpy_j_kg.0),
            slow.high.unwrap_or(sat.vapor.enthalpy_j_kg.0),
        )
    }

    /// Shah Regime I or II in a tube with the one transition between them.
    fn regime(self, h: f64) -> CondenserZone {
        if self.transition_h.is_some_and(|transition| h > transition) {
            CondenserZone::CondensingRegimeI
        } else {
            CondenserZone::CondensingRegimeII
        }
    }

    fn limits(self, zone: CondenserZone) -> (f64, f64) {
        if matches!(self.film, Some(CondenserFilm::Stratified(_))) {
            let at_quality = |x| {
                self.saturation
                    .endpoints
                    .enthalpy_at_quality(x)
                    .expect("stratified quality bounds")
                    .0
            };
            let threshold = self.transition_h.expect("stratified transition");
            return if zone == CondenserZone::CondensingRegimeIII {
                (at_quality(ShahStratifiedR134a::MIN_QUALITY), threshold)
            } else {
                (threshold, at_quality(ShahStratifiedR134a::MAX_QUALITY))
            };
        }
        let liquid = self.saturation.endpoints.liquid.enthalpy_j_kg.0;
        let vapor = self.saturation.endpoints.vapor.enthalpy_j_kg.0;
        match zone {
            CondenserZone::Desuperheating => (vapor, f64::INFINITY),
            CondenserZone::CondensingRegimeI => {
                (self.transition_h.expect("Shah properties"), vapor)
            }
            CondenserZone::CondensingRegimeII => {
                (liquid, self.transition_h.expect("Shah properties"))
            }
            CondenserZone::CondensingGrooved => (liquid, vapor),
            CondenserZone::Subcooling => (f64::NEG_INFINITY, liquid),
            CondenserZone::CondensingRegimeIII => {
                unreachable!("Regime III requires the stratified film")
            }
            CondenserZone::CondensingPort => {
                unreachable!("port condensation uses the microchannel integrator")
            }
        }
    }

    fn quality(self, h: f64) -> f64 {
        self.saturation
            .endpoints
            .quality_at_enthalpy(EnthalpyJKg(h))
    }
}

#[derive(Clone, Copy)]
struct TubeFilm {
    coefficient: f64,
    reynolds: f64,
    prandtl: f64,
    nusselt: f64,
    darcy: Option<f64>,
    friction_gradient: f64,
    cp: Option<f64>,
}

#[derive(Clone, Copy)]
struct SpanInput {
    fluid: FluidState,
    air: AirState,
    stretch: Stretch,
    fraction: f64,
}

struct Candidate {
    cell: CellRating,
    outlet: LocalProperties,
    /// Excess predicted duty magnitude at an imposed terminal enthalpy.
    boundary_excess_w: Option<f64>,
    /// The imposed terminal is the zone's upper enthalpy limit: air warmer
    /// than the refrigerant drives it back across its last boundary.
    reverse: bool,
}

impl Candidate {
    fn is_resolved(&self) -> bool {
        self.boundary_excess_w
            .is_some_and(|excess| excess.abs() <= EVENT_HEAT_TOL_W)
    }
}

impl CellModel<'_> {
    fn stratified_condenser(&self) -> bool {
        self.project.setup.model == RatingModel::DryR134aStratifiedCondenser
    }

    fn zone_path(&self) -> ZonePath {
        if self.grooves.is_some() {
            ZonePath::Grooved
        } else if self.stratified_condenser() {
            ZonePath::Stratified
        } else {
            ZonePath::Plain
        }
    }

    /// Wetted-area heat flux of `heat_w` in a span covering `fraction` of a cell.
    fn inside_heat_flux(&self, heat_w: f64, fraction: f64) -> f64 {
        heat_w.abs() / (self.internal_area * fraction)
    }

    fn condensing_fluid(&self) -> CondenserFluid {
        self.project
            .setup
            .model
            .condenser_fluid()
            .expect("condenser model")
    }

    fn local(&self, p: f64, condensing: bool) -> Result<LocalProperties> {
        let saturation = self.condenser_saturation(PressurePa(p))?;
        self.condenser_properties(saturation, condensing)
    }

    fn condenser_saturation(&self, p: PressurePa) -> Result<CondenserSaturation> {
        saturation_in(self.fluid, self.condensing_fluid(), p, self.envelope())
    }

    fn condenser_properties(
        &self,
        saturation: CondenserSaturation,
        condensing: bool,
    ) -> Result<LocalProperties> {
        let sat = saturation.endpoints;
        let envelope = self.envelope();
        let film = if let Some(bore) = &self.grooves {
            condensing
                .then(|| GroovedCondensation::new_in(bore, sat, self.mass_flux, envelope))
                .transpose()?
                .map(CondenserFilm::Grooved)
        } else if self.stratified_condenser() {
            Some(CondenserFilm::Stratified(ShahStratifiedR134a::new_in(
                sat,
                self.diameter,
                self.mass_flux,
                envelope,
            )?))
        } else if self.project.setup.model.is_low_flow_condenser() {
            // Enforce the pressure and geometric envelope even in sensible zones.
            let model = ShahLowFlow::for_refrigerant_in(
                self.condensing_fluid(),
                sat,
                self.diameter,
                self.mass_flux,
                envelope,
            )?;
            condensing.then_some(CondenserFilm::LowFlow(model))
        } else if condensing {
            let film_at = |mass_flux: f64, envelope: Envelope<'_>| {
                ShahRegimeI::for_condenser_in(
                    self.condensing_fluid(),
                    sat,
                    self.diameter,
                    mass_flux,
                    envelope,
                )
            };
            let need = |film: ShahRegimeI| {
                let ratio = film.lowest_flux_ratio();
                if envelope.is_strict() {
                    let published = ShahRegimeI::lowest_published_flux(sat, self.diameter);
                    ratio.max(published / self.mass_flux)
                } else {
                    ratio
                }
            };
            let film = film_at(self.mass_flux, envelope).inspect_err(|_| {
                // Outside the published data by its flow alone.
                if let Ok(film) = film_at(self.mass_flux, Envelope::QUIET) {
                    let ratio = need(film);
                    let enough = (1.0 + 1e-9) * ratio * self.mass_flux;
                    if film_at(enough, envelope.quiet()).is_ok() {
                        self.note_flow_need(ratio, film);
                    }
                }
            })?;
            self.note_flow_need(need(film), film);
            Some(CondenserFilm::Shah2009(film))
        } else {
            None
        };
        let transition_h = match film {
            Some(law) => law
                .transition_quality()?
                .map(|x| sat.enthalpy_at_quality(x).map(|h| h.0))
                .transpose()?,
            None => None,
        };
        Ok(LocalProperties {
            saturation,
            film,
            transition_h,
        })
    }

    /// Keeps the largest ratio of the lowest mass flux that a film covers to
    /// the tube's. A rating goes on below that flux, because the first splits
    /// of a flow balance say little about the last. A coil that ends below it
    /// is refused.
    fn note_flow_need(&self, ratio: f64, film: ShahRegimeI) {
        let need = FlowNeed {
            ratio,
            mass_flux: self.mass_flux,
            bore_m: self.diameter,
            slow_vapor: !film.regime_i_at_dew_point(),
            path: self.path,
            segment: None,
            coil: None,
        };
        self.flow_need
            .set(FlowNeed::larger(self.flow_need.get(), Some(need)));
    }

    /// `error`, or the low refrigerant flow of the path it stopped on.
    pub(super) fn flow_error(&self, error: Error) -> Error {
        match self.flow_need.get().filter(FlowNeed::is_short) {
            Some(need) if !matches!(error, Error::Cancelled) => Error::FlowTooLow(need),
            _ => error,
        }
    }

    fn classify_condenser_state(
        &self,
        saturation: CondenserSaturation,
        enthalpy: EnthalpyJKg,
    ) -> Result<CondenserPosition> {
        use CondenserZone::*;
        let sat = saturation.endpoints;
        if !enthalpy.0.is_finite() {
            return Err(Error::Property("non-finite condenser enthalpy".into()));
        }
        if self.stratified_condenser() {
            let local = self.condenser_properties(saturation, true)?;
            let threshold = local.transition_h.expect("stratified transition");
            let (zone, minimum, maximum) = if enthalpy.0 > threshold {
                let (min, max) = local.limits(CondensingRegimeII);
                (CondensingRegimeII, min, max)
            } else {
                let (min, max) = local.limits(CondensingRegimeIII);
                (CondensingRegimeIII, min, max)
            };
            if !(minimum..=maximum).contains(&enthalpy.0) {
                return Err(Error::Unsupported(
                    "dry stratified R134a must stay within vapor quality 0.10–0.90".into(),
                ));
            }
            return Ok(CondenserPosition { zone, turns: None });
        }
        let desuperheating = enthalpy.0 > sat.vapor.enthalpy_j_kg.0;
        let subcooling = enthalpy.0 <= sat.liquid.enthalpy_j_kg.0;
        let local = self.condenser_properties(saturation, !desuperheating && !subcooling)?;
        let zone = if desuperheating {
            Desuperheating
        } else if subcooling {
            Subcooling
        } else if self.grooves.is_some() {
            CondensingGrooved
        } else {
            local.regime(enthalpy.0)
        };
        self.position(zone, saturation)
    }

    fn position(
        &self,
        zone: CondenserZone,
        saturation: CondenserSaturation,
    ) -> Result<CondenserPosition> {
        let model = self.project.setup.model;
        let plain = self.zone_path() == ZonePath::Plain && !model.is_low_flow_condenser();
        if !plain || !zone.is_condensing() {
            return Ok(CondenserPosition { zone, turns: None });
        }
        let sat = saturation.endpoints;
        // The films of the cell report what lies outside their data.
        let film = ShahRegimeI::for_condenser_in(
            self.condensing_fluid(),
            sat,
            self.diameter,
            self.mass_flux,
            Envelope::QUIET,
        )?;
        let turns = match film.slow_vapor_turns()? {
            Some([first, last]) => Some(RegimeTurns {
                turns: [
                    sat.enthalpy_at_quality(first)?.0,
                    sat.enthalpy_at_quality(last)?.0,
                ],
                top: if ShahRegimeI::is_near_dew_point(first) {
                    CondenserZone::CondensingRegimeI
                } else {
                    CondenserZone::CondensingRegimeII
                },
            }),
            None => None,
        };
        Ok(CondenserPosition { zone, turns })
    }

    pub(super) fn starting_position(&self, fluid: FluidState) -> Result<CondenserPosition> {
        let sat = self.condenser_saturation(fluid.pressure_pa)?;
        self.classify_condenser_state(sat, fluid.enthalpy_j_kg)
    }

    fn state(&self, local: LocalProperties, h: f64, stretch: Stretch) -> Result<FluidState> {
        let sat = local.saturation.endpoints;
        let zone = stretch.zone;
        let (min, max) = local.stretch_limits(stretch);
        if !h.is_finite() || h < min - ENTHALPY_ROUNDOFF_J_KG || h > max + ENTHALPY_ROUNDOFF_J_KG {
            return Err(Error::Numerical("condenser trial left its prescribed phase or heat transfer regime; refine the mesh".into()));
        }
        let mut state = if zone.is_condensing()
            || (h - sat.liquid.enthalpy_j_kg.0).abs() <= ENTHALPY_ROUNDOFF_J_KG
            || (h - sat.vapor.enthalpy_j_kg.0).abs() <= ENTHALPY_ROUNDOFF_J_KG
        {
            local
                .saturation
                .at_quality(local.quality(h).clamp(0.0, 1.0))?
        } else {
            let state = self.refrigerant_ph(self.condensing_fluid().name(), sat.pressure_pa, h)?;
            let expected = if zone == CondenserZone::Desuperheating {
                Phase::Gas
            } else {
                Phase::Liquid
            };
            if state.phase != expected {
                return Err(Error::Property(
                    "condenser P–H phase disagrees with the saturation boundary".into(),
                ));
            }
            state
        };
        positive("condenser refrigerant density", state.density_kg_m3)?;
        state.enthalpy_j_kg = EnthalpyJKg(h);
        Ok(state)
    }

    fn tube_film(
        &self,
        local: LocalProperties,
        fluid: FluidState,
        ends: [f64; 2],
        zone: CondenserZone,
        heat_flux: f64,
    ) -> Result<TubeFilm> {
        let sat = local.saturation.endpoints;
        let gradient = |darcy: f64, density: f64| {
            darcy * self.mass_flux.powi(2) / (2.0 * density * self.diameter)
        };
        if let Some(film) = local.film {
            let quality = local.quality(fluid.enthalpy_j_kg.0).clamp(0.0, 1.0);
            let ends = ends.map(|h| local.quality(h).clamp(0.0, 1.0));
            let (h, re, pr) = film.evaluate(sat, ends, quality, zone);
            let glide = local.saturation.glide_k();
            let latent = sat.vapor.enthalpy_j_kg.0 - sat.liquid.enthalpy_j_kg.0;
            let h = if self.project.setup.model == RatingModel::DryR410aLowFlowCondenser {
                // Shah (2022), Eqs. (23)–(25), using the Bell–Ghaly dT/dh
                // and the same linear glide as the property interpolation.
                let vapor = sat.vapor.transport;
                let re_v = self.mass_flux * self.diameter / vapor.viscosity_pa_s;
                let h_vs =
                    0.023 * re_v.powf(0.8) * vapor.prandtl().powf(0.4) * vapor.conductivity_w_mk
                        / self.diameter;
                let y_v = quality * vapor.cp_j_kgk * glide / latent;
                (h.recip() + y_v / h_vs).recip()
            } else {
                h
            };
            let friction_gradient = match &self.grooves {
                Some(bore) => bore.two_phase_gradient(sat, quality, self.mass_flux, heat_flux)?,
                None => straight_friction_gradient(
                    sat,
                    quality,
                    self.mass_flux,
                    self.diameter,
                    self.project.geometry.roughness_m.0 / self.diameter,
                    self.envelope(),
                )?,
            };
            return Ok(TubeFilm {
                coefficient: h,
                reynolds: re,
                prandtl: pr,
                nusselt: h * self.diameter / sat.liquid.transport.conductivity_w_mk,
                darcy: None,
                friction_gradient,
                cp: (glide > 0.0).then(|| latent / glide),
            });
        }
        let limiting_phase = if zone == CondenserZone::Desuperheating {
            sat.vapor
        } else {
            sat.liquid
        };
        let transport = fluid.transport.unwrap_or(limiting_phase.transport);
        let re = self.mass_flux * self.diameter / transport.viscosity_pa_s;
        let pr = transport.prandtl();
        let (nu, darcy) = self.round_tube_flow(re, pr)?;
        Ok(TubeFilm {
            coefficient: nu * transport.conductivity_w_mk / self.diameter,
            reynolds: re,
            prandtl: pr,
            nusselt: nu,
            darcy: Some(darcy),
            friction_gradient: gradient(darcy, fluid.density_kg_m3),
            cp: Some(transport.cp_j_kgk),
        })
    }

    /// `None` when the pressure change over the span exceeds the thin stretch
    /// it starts in, so that the stretch ends within a shorter span.
    fn rate_span(&self, input: SpanInput) -> Result<Option<Candidate>> {
        let SpanInput {
            fluid,
            air,
            stretch,
            fraction,
        } = input;
        let zone = stretch.zone;
        let mass = self.fluid_mass;
        let pin = fluid.pressure_pa.0;
        let hin = fluid.enthalpy_j_kg.0;
        let air_mass = fraction * self.air_mass;
        let p_air = air.pressure_pa;
        let h_air = air.enthalpy_j_kgda;
        let w = air.humidity_ratio_kg_kgda;
        let r_air = 1.0 / (self.air_conductance * fraction);
        let (q_tol, dp_tol) = self.cell_tolerances(mass * hin, pin);
        let mut dp = 0.0;
        let initial_capacity = air_mass * air.cp_j_kgda_k;
        // Signed: air that upstream rows warmed above the refrigerant heats it.
        let mut q = 0.5
            * initial_capacity
            * (fluid.temperature_k.0 - air.temperature_k.0)
            * -(-1.0 / (r_air * initial_capacity)).exp_m1();
        if let Some([heat, loss]) = self.seed.get().filter(|_| fraction == 1.0) {
            (q, dp) = (heat, loss);
        }
        let mut last = None;
        for iteration in 1..=self.project.setup.iteration_limit {
            // Use the same phase at trial midpoints and endpoints. The terminal enthalpy moves with pressure.
            let midpoint_pressure = pin - 0.5 * dp;
            let outlet_pressure = pin - dp;
            let local_mid = self.local(midpoint_pressure, zone.is_condensing())?;
            let local_out = if outlet_pressure == midpoint_pressure {
                local_mid
            } else {
                self.local(outlet_pressure, zone.is_condensing())?
            };
            let (low, high) = local_out.stretch_limits(stretch);
            let (low_mid, high_mid) = local_mid.stretch_limits(stretch);
            // Negative duty heats the refrigerant back toward the zone's upper
            // enthalpy limit, the boundary it crossed last.
            let q_reverse = mass * (hin - high);
            let q_min = q_reverse.max(2.0 * mass * (hin - high_mid));
            let q_terminal = mass * (hin - low);
            let q_max = q_terminal.min(2.0 * mass * (hin - low_mid));
            if q_max <= q_min {
                if q_min <= q_max + mass * ENTHALPY_ROUNDOFF_J_KG {
                    return Err(Error::Numerical(
                        "degenerate condenser span at a phase boundary; refine the mesh".into(),
                    ));
                }
                if stretch.slow.is_some_and(|slow| slow.low.is_some()) {
                    return Ok(None);
                }
                return Err(Error::Unsupported(
                    "the pressure change alone moves the refrigerant out of its condenser zone"
                        .into(),
                ));
            }
            q = q.clamp(q_min, q_max);
            let at_terminal = q == q_terminal;
            let at_reverse = q == q_reverse;
            let h_out = if at_terminal {
                low
            } else if at_reverse {
                high
            } else {
                hin - q / mass
            };
            let fluid_out = self.state(local_out, h_out, stretch)?;
            let fluid_mid = self.state(local_mid, midpoint(hin, h_out), stretch)?;
            let air_mid = self
                .air
                .at_enthalpy(p_air, h_air + q / (2.0 * air_mass), w)?;
            positive("condenser air heat capacity", air_mid.cp_j_kgda_k)?;
            let film = self.tube_film(
                local_mid,
                fluid_mid,
                [hin, h_out],
                zone,
                self.inside_heat_flux(q, fraction),
            )?;
            let ua = (r_air
                + self.tube_resistance / fraction
                + (film.coefficient * self.internal_area * fraction).recip())
            .recip();
            let c_air = air_mass * air_mid.cp_j_kgda_k;
            let (c_min, ratio) = if let Some(cp) = film.cp {
                positive("condenser fluid heat capacity", cp)?;
                let c_ref = mass * cp;
                (c_air.min(c_ref), c_air.min(c_ref) / c_air.max(c_ref))
            } else {
                (c_air, 0.0)
            };
            let effective_ref_temp = if zone.is_condensing() {
                // Reconstruct the span inlet along the saturation T–h line at
                // midpoint pressure. Pressure variation still updates the EOS.
                fluid_mid.temperature_k.0 + film.cp.map_or(0.0, |cp| q / (2.0 * mass * cp))
            } else {
                fluid.temperature_k.0
            };
            // A negative approach, where upstream rows have heated the air
            // above the local refrigerant temperature, reverses the duty. The
            // same dry sensible effectiveness applies in either direction.
            let approach = effective_ref_temp - air.temperature_k.0;
            let predicted_q = crossflow_effectiveness(ua / c_min, ratio) * c_min * approach;
            let pressure = PressureLoss {
                friction_pa: film.friction_gradient * self.cell_dx * fraction,
                bends_pa: 0.0,
                acceleration_pa: self.mass_flux.powi(2)
                    * specific_volume_change(fluid.density_kg_m3, fluid_out.density_kg_m3),
            };
            let q_residual = q - predicted_q;
            let dp_residual = dp - pressure.total();
            if !q_residual.is_finite() || !dp_residual.is_finite() {
                return Err(Error::Numerical(
                    "non-finite condenser subcell residual".into(),
                ));
            }
            if close(dp_residual, dp, dp_tol) {
                if q == q_min && !at_reverse && q_residual > 0.0 && !close(q_residual, q, q_tol) {
                    return Err(Error::Numerical(
                        "condenser subcell midpoint left its zone against the local heat flow; refine the mesh"
                            .into(),
                    ));
                }
                let forward = at_terminal && q_residual <= q_tol;
                let reverse = at_reverse && q_residual >= -q_tol;
                if forward || reverse || close(q_residual, q, q_tol) {
                    // An imposed terminal state with excess heat only brackets a
                    // phase boundary: its duty follows the enthalpy limit, not the air.
                    let bracket = (forward || reverse) && q_residual.abs() > EVENT_HEAT_TOL_W;
                    if !zone.is_condensing()
                        && !bracket
                        && q.abs() > q_tol
                        && self.heat_crosses_air(pin, h_out, fluid_out, air, q)?
                    {
                        return Err(Error::Numerical(format!(
                            "condenser {} crosses the {:.2} °C local inlet air temperature within one subcell; refine the mesh",
                            if zone == CondenserZone::Desuperheating {
                                "vapor"
                            } else {
                                "liquid"
                            },
                            air.temperature_k.celsius()
                        )));
                    }
                    let air_out = self.air.at_enthalpy(p_air, h_air + q / air_mass, w)?;
                    let r_air_weight = ua * r_air;
                    verify_dry_surface(
                        air,
                        tube_surface_temperature(
                            air.temperature_k.0.min(air_out.temperature_k.0),
                            fluid
                                .temperature_k
                                .0
                                .min(fluid_mid.temperature_k.0)
                                .min(fluid_out.temperature_k.0),
                            r_air_weight,
                        ),
                    )?;
                    return Ok(Some(Candidate {
                        outlet: local_out,
                        cell: CellRating {
                            fluid_out,
                            air_out,
                            q,
                            ua,
                            pressure,
                            h_i: film.coefficient,
                            reynolds: film.reynolds,
                            prandtl: film.prandtl,
                            nusselt: film.nusselt,
                            friction: film.darcy,
                            tube_surface_k: tube_surface_temperature(
                                air_mid.temperature_k.0,
                                fluid_mid.temperature_k.0,
                                r_air_weight,
                            ),
                            inventory: fluid_mid.density_kg_m3 * self.volume * fraction,
                            iteration,
                            momentum_residual: dp_residual,
                            thermal_residual: q_residual,
                            airside_condensation: None,
                        },
                        boundary_excess_w: if forward {
                            Some(-q_residual)
                        } else if reverse {
                            Some(q_residual)
                        } else {
                            None
                        },
                        reverse,
                    }));
                }
            }
            if iteration <= SECANT_ITERATIONS {
                q -= q_residual / secant_slope(&mut last, q, q_residual);
                dp -= dp_residual;
            } else {
                q -= 0.60 * q_residual;
                dp -= 0.60 * dp_residual;
            }
        }
        Err(Error::Numerical(
            "condenser subcell failed to converge; refine the mesh".into(),
        ))
    }

    /// Whether the heat exchanged carries a sensible state past the inlet air
    /// temperature. Pressure drop also changes the temperature, in any zone, and
    /// may carry it past the air, so the outlet enthalpy is judged at the inlet pressure.
    fn heat_crosses_air(
        &self,
        inlet_pressure: f64,
        outlet_enthalpy: f64,
        fluid_out: FluidState,
        air: AirState,
        q: f64,
    ) -> Result<bool> {
        let past = |t: f64| q.signum() * (air.temperature_k.0 - t);
        if past(fluid_out.temperature_k.0) < 0.0 {
            return Ok(false);
        }
        let isobaric = self.refrigerant_ph(
            self.condensing_fluid().name(),
            PressurePa(inlet_pressure),
            outlet_enthalpy,
        )?;
        Ok(past(isobaric.temperature_k.0) > TEMPERATURE_ROUNDOFF_K)
    }

    /// The state after an adiabatic bend. Its pressure loss can move the state
    /// across a phase or regime boundary, so the zone follows the new state.
    fn after_bend(
        &self,
        fluid: FluidState,
        position: &mut CondenserPosition,
        bend: bool,
    ) -> Result<(FluidState, PressureLoss, f64)> {
        let bends_pa = if bend {
            self.bend_k * self.mass_flux.powi(2) / (2.0 * fluid.density_kg_m3)
        } else {
            0.0
        };
        let mut loss = PressureLoss {
            friction_pa: 0.0,
            bends_pa,
            acceleration_pa: 0.0,
        };
        if bends_pa == 0.0 {
            return Ok((fluid, loss, 0.0));
        }
        let mut dp = bends_pa;
        for _ in 0..self.project.setup.iteration_limit {
            let p = PressurePa(fluid.pressure_pa.0 - dp);
            let kind = self.condensing_fluid();
            let sat = self.condenser_saturation(p)?;
            let h = fluid.enthalpy_j_kg;
            let quality = sat.endpoints.quality_at_enthalpy(h);
            let out = if (0.0..=1.0).contains(&quality) {
                let mut out = sat.at_quality(quality)?;
                out.enthalpy_j_kg = h;
                out
            } else {
                self.refrigerant_ph(kind.name(), p, h.0)?
            };
            positive("post-bend refrigerant density", out.density_kg_m3)?;
            loss.acceleration_pa = self.mass_flux.powi(2)
                * specific_volume_change(fluid.density_kg_m3, out.density_kg_m3);
            let residual = dp - loss.total();
            if close(
                residual,
                dp,
                self.cell_tolerances(0.0, fluid.pressure_pa.0).1,
            ) {
                *position = self.classify_condenser_state(sat, h)?;
                return Ok((out, loss, residual));
            }
            dp -= 0.75 * residual;
        }
        Err(Error::Numerical(
            "isenthalpic condenser bend failed to converge".into(),
        ))
    }

    pub(super) fn rate_condenser_cell(
        &self,
        fluid: FluidState,
        air: AirState,
        position: &mut CondenserPosition,
        bend: bool,
    ) -> Result<[Option<RatedSpan>; MAX_BOUNDARIES + 1]> {
        let (mut fluid, bend_loss, bend_residual) = self.after_bend(fluid, position, bend)?;
        let mut turns = position.turns;
        let mut stretch = position.stretch(fluid.enthalpy_j_kg.0);
        let mut rated: [Option<RatedSpan>; MAX_BOUNDARIES + 1] = std::array::from_fn(|_| None);
        let mut remaining = 1.0;
        for (index, output) in rated.iter_mut().enumerate() {
            let zone = stretch.zone;
            let mut input = SpanInput {
                fluid,
                air,
                stretch,
                fraction: remaining,
            };
            let mut candidate = self.rate_span(input)?;
            if zone == CondenserZone::CondensingRegimeIII
                && let Some(candidate) = candidate.as_mut().filter(|c| !c.reverse)
            {
                if candidate
                    .boundary_excess_w
                    .is_some_and(|excess| excess > EVENT_HEAT_TOL_W)
                {
                    return Err(Error::Unsupported("dry stratified R134a would condense beyond its lower vapor quality limit of 0.10".into()));
                }
                candidate.boundary_excess_w = None;
            }
            // Without a candidate, the span is too long for its stretch.
            let ends =
                |c: &Option<Candidate>| c.as_ref().is_none_or(|c| c.boundary_excess_w.is_some());
            let crosses = ends(&candidate);
            if crosses {
                // Length only moves while solving one regime. Each trial uses a parallel air strip.
                let (mut low, mut high) = (0.0, remaining);
                for _ in 0..EVENT_ITERATIONS {
                    if candidate.as_ref().is_some_and(Candidate::is_resolved) {
                        break;
                    }
                    input.fraction = midpoint(low, high);
                    let trial = self.rate_span(input)?;
                    if ends(&trial) {
                        high = input.fraction;
                        candidate = trial;
                    } else {
                        low = input.fraction;
                    }
                }
                input.fraction = high;
            }
            let candidate = candidate
                .filter(|c| !crosses || c.is_resolved())
                .ok_or_else(|| {
                    Error::Numerical(
                        "could not resolve the condenser boundary within its heat tolerance".into(),
                    )
                })?;
            let transition = if crosses {
                let path = self.zone_path();
                let turn = stretch.slow.and_then(|slow| {
                    if candidate.reverse {
                        slow.high
                    } else {
                        slow.low
                    }
                });
                Some(if let (Some(turns), Some(turn)) = (turns, turn) {
                    let next = if candidate.reverse {
                        turns.above(turn)
                    } else {
                        turns.below(turn)
                    };
                    (CondenserBoundary::ShahRegimeTransition, next)
                } else if candidate.reverse && stretch.slow.is_some() {
                    (
                        CondenserBoundary::DewPoint,
                        CondenserZone::Desuperheating.into(),
                    )
                } else if candidate.reverse {
                    let (boundary, zone) = zone.predecessor(path).ok_or_else(|| {
                        Error::Unsupported(
                            "air warmer than the refrigerant would raise dry stratified R134a above its upper vapor quality limit of 0.90"
                                .into(),
                        )
                    })?;
                    (boundary, zone.into())
                } else {
                    let (boundary, zone) = zone.successor(path).ok_or_else(|| {
                        Error::Numerical("unexpected condenser terminal phase".into())
                    })?;
                    (boundary, zone.into())
                })
            } else {
                None
            };
            // A span may end at a turn without a change of regime.
            let boundary = transition
                .filter(|(_, next)| next.zone != zone)
                .map(|(boundary, _)| boundary);
            let mut cell = candidate.cell;
            if let Some(bore) = self.grooves.filter(|_| zone.is_condensing()) {
                bore.check_two_phase(
                    self.mass_flux,
                    self.inside_heat_flux(cell.q, input.fraction),
                    self.envelope(),
                )?;
            }
            if index == 0 {
                cell.pressure.bends_pa += bend_loss.bends_pa;
                cell.pressure.acceleration_pa += bend_loss.acceleration_pa;
                cell.momentum_residual += bend_residual;
            }
            fluid = cell.fluid_out;
            *output = Some(RatedSpan {
                cell,
                fraction: input.fraction,
                zone: Some(zone),
                boundary,
                evaporator_zone: None,
                vapor_boundary: false,
            });
            remaining -= input.fraction;
            let (outlet, h) = (candidate.outlet, fluid.enthalpy_j_kg.0);
            if let Some((_, next)) = transition {
                stretch = next;
                if next.zone.is_condensing() && !zone.is_condensing() {
                    // Condensation starts at this pressure.
                    let start = self.position(next.zone, outlet.saturation)?;
                    turns = start.turns;
                    stretch = start.stretch(h);
                }
            }
            if remaining <= f64::EPSILON {
                *position = self.position(stretch.zone, outlet.saturation)?;
                if turns.is_some() && position.turns.is_none() && stretch.zone.is_condensing() {
                    // From here on the vapor is fast enough at the dew point.
                    position.zone = outlet.regime(h);
                }
                return Ok(rated);
            }
        }
        Err(Error::Numerical(
            "too many condenser transitions in a single cell".into(),
        ))
    }
}
