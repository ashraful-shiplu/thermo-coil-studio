use serde::{Deserialize, Serialize};
use thermocoil_core::{
    correlation::{
        Envelope, Limit, churchill_darcy_in,
        dryout::{BoilingRegime, DryoutFilm, MAX_FLUX_W_M2, MIN_FLUX_W_M2, check_heat_flux},
        grooved::{BOILING_REDUCED_PRESSURE, GROOVED_BOILING, GroovedBoiling},
        muller_steinhagen_heck_gradient,
    },
    model::{
        CondenserFluid, CondenserSaturation, FluidInput, FluidProperties, Phase, SaturatedPhase,
    },
};

use super::{
    AirState, CellModel, CellRating, EnthalpyJKg, Error, FluidState, PressureLoss, PressurePa,
    RatedSpan, Result, SECANT_ITERATIONS, close, crossflow_effectiveness, midpoint, positive,
    secant_slope, specific_volume_change, tube_surface_temperature, verify_dry_surface,
};
use crate::{
    condenser::MAX_BOUNDARIES,
    evaporation::{
        MIN_PRESSURE_PA, check_pressure, critical_pressure_pa, pressure_window, saturation,
    },
};

pub const MODEL_VERSION: &str = "dry-r134a-evaporator/2";
const MIN_QUALITY: f64 = 0.60;
const BOUNDARY_HEAT_TOL_W: f64 = 5e-6;
const H_ROUNDOFF: f64 = 1e-7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaporatorZone {
    Subcooled,
    PreDryout,
    /// Boiling in an inner-grooved tube, through dryout to the dew point.
    BoilingGrooved,
    Annular,
    PartialDryout,
    Mist,
    Superheated,
}

impl EvaporatorZone {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Subcooled => "Subcooled liquid",
            Self::PreDryout => "Saturated boiling",
            Self::BoilingGrooved => "Grooved-tube boiling",
            Self::Annular => "Annular boiling",
            Self::PartialDryout => "Partial dryout",
            Self::Mist => "Mist flow",
            Self::Superheated => "Superheated vapor",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct VaporBoundary {
    pub path_distance_m: f64,
    pub pressure_pa_absolute: PressurePa,
    pub specific_enthalpy_j_kg: EnthalpyJKg,
}

const EVAPORATOR_DATA: &str = "Wojtan (2005) evaporator data";
const EXTENDED_EVAPORATOR_DATA: &str = "Shah (2022) boiling and Wojtan (2005) dryout data";

pub(super) fn validate_geometry(
    fluid: CondenserFluid,
    d: f64,
    g: f64,
    roughness: f64,
    envelope: Envelope,
) -> Result<()> {
    let ((d_low, d_high), (g_low, g_high)) = match fluid {
        CondenserFluid::R134a => ((0.013, 0.014), (300.0, 425.0)),
        _ => ((0.0042, 0.006), (200.0, 350.0)),
    };
    let source = if fluid == CondenserFluid::R134a {
        EVAPORATOR_DATA
    } else {
        EXTENDED_EVAPORATOR_DATA
    };
    envelope.check(
        source,
        &[
            Limit::millimetres("inside diameter", d, d_low, d_high),
            Limit::new("mass flux", "kg/(m²·s)", g, g_low, g_high),
            Limit::new("relative roughness", "", roughness, 0.0, 0.001),
        ],
        || {
            format!(
                "{} evaporator requires a plain {:.1}–{:.1} mm bore, {:.0}–{:.0} kg/(m²·s) mass flux and relative roughness at most 0.001.",
                fluid.name(),
                d_low * 1000.0,
                d_high * 1000.0,
                g_low,
                g_high,
            )
        },
    )
}

/// The plain-tube R134a model starts inside annular flow.
fn starts_annular(kind: CondenserFluid, grooved: bool) -> bool {
    kind == CondenserFluid::R134a && !grooved
}

fn minimum_quality(kind: CondenserFluid, grooved: bool) -> f64 {
    if starts_annular(kind, grooved) {
        MIN_QUALITY
    } else {
        0.0
    }
}

/// The pressures of the grooved-tube boiling data for one refrigerant.
fn grooved_pressures(kind: CondenserFluid) -> (f64, f64) {
    let critical = critical_pressure_pa(kind);
    (
        BOILING_REDUCED_PRESSURE.0 * critical,
        BOILING_REDUCED_PRESSURE.1 * critical,
    )
}

fn minimum_pressure(kind: CondenserFluid, grooved: bool, envelope: Envelope) -> f64 {
    let published = if grooved {
        grooved_pressures(kind).0
    } else if kind == CondenserFluid::R134a {
        MIN_PRESSURE_PA
    } else {
        900_000.0
    };
    pressure_window((published, f64::INFINITY), kind, envelope).0
}

pub(super) fn path_saturation(
    fluid: &dyn FluidProperties,
    kind: CondenserFluid,
    p: PressurePa,
) -> Result<CondenserSaturation> {
    path_saturation_in(fluid, kind, false, p, Envelope::STRICT)
}

pub(super) fn path_saturation_in(
    fluid: &dyn FluidProperties,
    kind: CondenserFluid,
    grooved: bool,
    p: PressurePa,
    envelope: Envelope,
) -> Result<CondenserSaturation> {
    if starts_annular(kind, grooved) {
        return saturation(fluid, p, envelope).map(Into::into);
    }
    // The grooved-tube film records its own reduced pressure once accepted.
    let (source, published, envelope) = if grooved {
        (GROOVED_BOILING, grooved_pressures(kind), envelope.quiet())
    } else {
        (EXTENDED_EVAPORATOR_DATA, (900_000.0, 1_200_000.0), envelope)
    };
    check_pressure(source, kind, p, published, envelope, || {
        let (low, high) = pressure_window(published, kind, envelope);
        format!(
            "{} evaporator pressure must be {:.0}–{:.0} kPa absolute. Calculated {:.3} kPa.",
            kind.name(),
            low / 1000.0,
            high / 1000.0,
            p.kpa_absolute(),
        )
    })?;
    fluid.condenser_saturation(kind, p)?.validate(kind, p)
}

fn wet_state(minimum: f64, sat: CondenserSaturation, h: EnthalpyJKg) -> Result<FluidState> {
    let quality = sat.endpoints.quality_at_enthalpy(h);
    if !(minimum - 1e-12..=1.0 + 1e-12).contains(&quality) {
        return Err(Error::Unsupported(format!(
            "Evaporator saturated spans require vapor quality from {minimum:.2} to 1.00.",
        )));
    }
    let mut state = sat.at_quality(quality.clamp(minimum, 1.0))?;
    state.enthalpy_j_kg = h;
    Ok(state)
}

pub(super) fn inlet(
    fluid: &dyn FluidProperties,
    kind: CondenserFluid,
    input: FluidInput,
) -> Result<FluidState> {
    inlet_in(fluid, kind, false, input, Envelope::STRICT)
}

pub(super) fn inlet_in(
    fluid: &dyn FluidProperties,
    kind: CondenserFluid,
    grooved: bool,
    input: FluidInput,
    envelope: Envelope,
) -> Result<FluidState> {
    let path_saturation = |fluid: &dyn FluidProperties, kind, p| {
        path_saturation_in(fluid, kind, grooved, p, envelope)
    };
    let minimum = minimum_quality(kind, grooved);
    let admits_liquid = !starts_annular(kind, grooved);
    let (p, h) = match input {
        FluidInput::Pq {
            pressure_pa,
            molar_quality,
        } => {
            if !(minimum..=1.0).contains(&molar_quality) {
                return Err(Error::Unsupported(format!(
                    "Evaporator inlet quality must be {minimum:.2}–1.00."
                )));
            }
            return path_saturation(fluid, kind, pressure_pa)?.at_quality(molar_quality);
        }
        FluidInput::Ph {
            pressure_pa,
            enthalpy_j_kg,
        } => (pressure_pa, enthalpy_j_kg),
        FluidInput::Pt {
            pressure_pa,
            temperature_k,
        } => {
            let sat = path_saturation(fluid, kind, pressure_pa)?;
            let expected = if temperature_k.0 > sat.dew_temperature_k.0 {
                Phase::Gas
            } else if admits_liquid && temperature_k.0 < sat.endpoints.temperature_k.0 {
                Phase::Liquid
            } else {
                return Err(Error::Unsupported(
                    "dry evaporator P–T inlets require superheated vapor. Specify P–quality or P–H for two-phase inlets".into(),
                ));
            };
            return check_sensible(fluid.flash(kind.name(), input)?, expected);
        }
        FluidInput::Ps { .. } => {
            return Err(Error::Input("unsupported dry evaporator inlet pair".into()));
        }
    };
    let sat = path_saturation(fluid, kind, p)?;
    if admits_liquid && h.0 < sat.endpoints.liquid.enthalpy_j_kg.0 {
        check_sensible(fluid.flash(kind.name(), input)?, Phase::Liquid)
    } else if h.0 <= sat.endpoints.vapor.enthalpy_j_kg.0 {
        wet_state(minimum, sat, h)
    } else {
        check_sensible(fluid.flash(kind.name(), input)?, Phase::Gas)
    }
}

fn check_sensible(state: FluidState, expected: Phase) -> Result<FluidState> {
    if state.phase != expected || state.transport.is_none() || state.molar_quality.is_some() {
        return Err(Error::Property(format!(
            "The evaporator requested {expected:?} properties and received {:?}.",
            state.phase
        )));
    }
    positive("refrigerant density", state.density_kg_m3)?;
    positive("refrigerant temperature", state.temperature_k.0)?;
    Ok(state)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Liquid,
    Boiling,
    Vapor,
}

impl Stage {
    fn of(state: FluidState) -> Self {
        if state.phase == Phase::Liquid {
            Self::Liquid
        } else if state.molar_quality.is_some_and(|x| x < 1.0) {
            Self::Boiling
        } else {
            Self::Vapor
        }
    }

    fn upper_enthalpy(self, sat: CondenserSaturation) -> Option<EnthalpyJKg> {
        match self {
            Self::Liquid => Some(sat.endpoints.liquid.enthalpy_j_kg),
            Self::Boiling => Some(sat.endpoints.vapor.enthalpy_j_kg),
            Self::Vapor => None,
        }
    }
}

struct Film {
    zone: EvaporatorZone,
    coefficient: f64,
    reynolds: f64,
    prandtl: f64,
    conductivity: f64,
    cp: Option<f64>,
    darcy: Option<f64>,
    gradient: f64,
}

/// The boiling film of one span at its midpoint pressure.
enum BoilingFilm {
    Plain(DryoutFilm),
    Grooved(GroovedBoiling),
}

impl BoilingFilm {
    /// The film of a trial heat flux. A plain film in a strict rating clamps
    /// the flux to the dryout data. The accepted flux is checked afterwards.
    fn trial(&self, quality: f64, heat_flux: f64, extended: bool) -> Result<f64> {
        match self {
            Self::Plain(film) if extended => {
                Ok(film.evaluate_in(quality, heat_flux, Envelope::QUIET)?.0)
            }
            Self::Plain(film) => Ok(film
                .evaluate(quality, heat_flux.clamp(MIN_FLUX_W_M2, MAX_FLUX_W_M2))?
                .0),
            Self::Grooved(film) => Ok(film.film_coefficient(quality, heat_flux)),
        }
    }
}

struct BoilingHeat<'a, 'p> {
    h_in: f64,
    mass: f64,
    area: f64,
    resistance: f64,
    c_air: f64,
    air: AirState,
    wet_model: Option<&'a CellModel<'p>>,
    fraction: f64,
    minimum_quality: f64,
    /// Evaluate the trial flux outside the dryout data instead of clamping it.
    extended: bool,
}

impl BoilingHeat<'_, '_> {
    fn residual(&self, sat: CondenserSaturation, film: &BoilingFilm, q: f64) -> Result<f64> {
        let mid_enthalpy = EnthalpyJKg(self.h_in + q / (2.0 * self.mass));
        let quality = sat
            .endpoints
            .quality_at_enthalpy(mid_enthalpy)
            .clamp(self.minimum_quality, 1.0);
        let coefficient = film.trial(quality, q / self.area, self.extended)?;
        let coolant_k = sat.endpoints.temperature_k.0 + quality * sat.glide_k();
        if let Some(model) = self.wet_model {
            let contact = model.dehumidify(self.air, coolant_k, coefficient)?;
            return Ok(q + self.fraction
                * (contact.heat_to_air_w + contact.transfer.condensate_enthalpy_w));
        }
        let ua = (self.resistance + 1.0 / (coefficient * self.area)).recip();
        let approach = self.air.temperature_k.0 - coolant_k;
        Ok(q - crossflow_effectiveness(ua / self.c_air, 0.0) * self.c_air * approach)
    }

    /// Secant steps from `seed`, the root at the last pressure iterate. Returns
    /// `None` when they leave the bracket, which the caller then searches.
    fn polish(
        &self,
        sat: CondenserSaturation,
        film: &BoilingFilm,
        seed: f64,
        upper: f64,
        tolerance: f64,
    ) -> Result<Option<f64>> {
        let inside = |q: f64| q > 0.0 && q < upper;
        if !inside(seed) {
            return Ok(None);
        }
        let mut last = (seed, self.residual(sat, film, seed)?);
        if close(last.1, seed, tolerance) {
            return Ok(Some(seed));
        }
        // The predicted heat hardly depends on the trial, so the residual
        // rises by about one watt per watt.
        let mut q = seed - last.1;
        for _ in 0..6 {
            if !inside(q) {
                return Ok(None);
            }
            let residual = self.residual(sat, film, q)?;
            if close(residual, q, tolerance) {
                return Ok(Some(q));
            }
            let slope = (residual - last.1) / (q - last.0);
            if !(slope.is_finite() && slope > 0.1) {
                return Ok(None);
            }
            last = (q, residual);
            q -= residual / slope;
        }
        Ok(None)
    }

    fn solve(
        &self,
        sat: CondenserSaturation,
        film: &BoilingFilm,
        q_boundary: f64,
        seed: f64,
        tolerance: f64,
        iterations: u32,
    ) -> Result<f64> {
        let upper_heat = if self.wet_model.is_some() {
            q_boundary
        } else {
            self.c_air * (self.air.temperature_k.0 - sat.endpoints.temperature_k.0)
        };
        let mut upper = q_boundary.min(upper_heat);
        if let Some(q) = self.polish(sat, film, seed, upper, tolerance)? {
            return Ok(q);
        }
        let at_upper = self.residual(sat, film, upper)?;
        if at_upper <= 0.0 || close(at_upper, upper, tolerance) {
            return Ok(upper);
        }
        let mut lower = 0.0;
        let mut high_residual = at_upper;
        let mut low_residual = self.residual(sat, film, lower)?;
        let mut q = if seed > lower && seed < upper {
            seed
        } else {
            midpoint(lower, upper)
        };
        let mut prior_side = None;
        // Illinois regula falsi. Reducing the retained residual prevents a
        // stiff dryout film slope from pinning one side of the heat bracket.
        for _ in 0..iterations {
            let residual = self.residual(sat, film, q)?;
            if close(residual, q, tolerance) {
                return Ok(q);
            }
            let high = residual > 0.0;
            if high {
                upper = q;
                high_residual = residual;
                if prior_side == Some(high) {
                    low_residual *= 0.5;
                }
            } else {
                lower = q;
                low_residual = residual;
                if prior_side == Some(high) {
                    high_residual *= 0.5;
                }
            }
            let fraction = -low_residual / (high_residual - low_residual);
            q = lower + (upper - lower) * fraction;
            if q <= lower || q >= upper {
                q = midpoint(lower, upper);
            }
            prior_side = Some(high);
        }
        Err(Error::Numerical(
            "bracketed boiling heat balance did not converge".into(),
        ))
    }
}

struct Trial {
    cell: CellRating,
    zone: EvaporatorZone,
    boiling: Option<BoilingFilm>,
    event_excess_w: Option<f64>,
    heat_flux: f64,
    cold_fluid_k: f64,
}

impl CellModel<'_> {
    fn evaporator_refrigerant(&self) -> CondenserFluid {
        self.project
            .setup
            .model
            .evaporator_fluid()
            .expect("evaporator model")
    }

    fn evaporator_state(
        &self,
        sat: CondenserSaturation,
        h: EnthalpyJKg,
        stage: Stage,
    ) -> Result<FluidState> {
        let endpoint = match stage {
            Stage::Boiling => {
                let minimum =
                    minimum_quality(self.evaporator_refrigerant(), self.grooves.is_some());
                return wet_state(minimum, sat, h);
            }
            Stage::Liquid => sat.endpoints.liquid.enthalpy_j_kg,
            Stage::Vapor => sat.endpoints.vapor.enthalpy_j_kg,
        };
        if (h.0 - endpoint.0).abs() <= H_ROUNDOFF {
            let q = if stage == Stage::Liquid { 0.0 } else { 1.0 };
            let mut endpoint = sat.at_quality(q)?;
            endpoint.enthalpy_j_kg = h;
            return Ok(endpoint);
        }
        let expected = if stage == Stage::Liquid {
            Phase::Liquid
        } else {
            Phase::Gas
        };
        let state = self.refrigerant_ph(
            self.evaporator_refrigerant().name(),
            sat.endpoints.pressure_pa,
            h.0,
        )?;
        check_sensible(state, expected)
    }

    fn evaporator_film(
        &self,
        sat: CondenserSaturation,
        state: FluidState,
        flux: f64,
        boiling_film: Option<&BoilingFilm>,
        stage: Stage,
    ) -> Result<Film> {
        let g = self.mass_flux;
        let d = self.diameter;
        let roughness = self.project.geometry.roughness_m.0 / d;
        let momentum = g.powi(2) / (2.0 * d);
        let boiling_quality = || {
            state
                .molar_quality
                .ok_or_else(|| Error::Property("missing boiling quality".into()))
        };
        if let (Some(BoilingFilm::Grooved(film)), Some(bore)) = (boiling_film, &self.grooves) {
            let x = boiling_quality()?;
            return Ok(Film {
                zone: EvaporatorZone::BoilingGrooved,
                coefficient: film.film_coefficient(x, flux),
                reynolds: film.liquid_only_reynolds(),
                prandtl: film.liquid_prandtl(),
                conductivity: sat.endpoints.liquid.transport.conductivity_w_mk,
                cp: None,
                darcy: None,
                gradient: bore.two_phase_gradient(sat.endpoints, x, g, flux)?,
            });
        }
        if let Some(BoilingFilm::Plain(h)) = boiling_film {
            let x = boiling_quality()?;
            // Bound trial fluxes to the closure's domain. Reject actual ratings
            // outside it after solving the subcell and locating any boundary.
            // An extended rating evaluates the trial flux and records the accepted one.
            let envelope = self.envelope();
            let (coefficient, regime) = if envelope.is_strict() {
                h.evaluate(x, flux.clamp(MIN_FLUX_W_M2, MAX_FLUX_W_M2))?
            } else {
                h.evaluate_in(x, flux, envelope.quiet())?
            };
            let gradient = |p: SaturatedPhase| {
                Ok::<f64, Error>(
                    churchill_darcy_in(g * d / p.transport.viscosity_pa_s, roughness, envelope)?
                        * momentum
                        / p.density_kg_m3,
                )
            };
            let gas = sat.endpoints.vapor.transport;
            if regime == BoilingRegime::Annular
                && self.evaporator_refrigerant() != CondenserFluid::R134a
            {
                let liquid = sat.endpoints.liquid.transport;
                return Ok(Film {
                    zone: EvaporatorZone::PreDryout,
                    coefficient,
                    reynolds: g * (1.0 - x) * d / liquid.viscosity_pa_s,
                    prandtl: liquid.prandtl(),
                    conductivity: liquid.conductivity_w_mk,
                    cp: None,
                    darcy: None,
                    gradient: muller_steinhagen_heck_gradient(
                        x,
                        gradient(sat.endpoints.liquid)?,
                        gradient(sat.endpoints.vapor)?,
                    ),
                });
            }
            return Ok(Film {
                zone: match regime {
                    BoilingRegime::Annular => EvaporatorZone::Annular,
                    BoilingRegime::PartialDryout => EvaporatorZone::PartialDryout,
                    BoilingRegime::Mist => EvaporatorZone::Mist,
                },
                coefficient,
                reynolds: g * d / gas.viscosity_pa_s * sat.endpoints.vapor.density_kg_m3
                    / state.density_kg_m3,
                prandtl: gas.prandtl(),
                conductivity: gas.conductivity_w_mk,
                cp: None,
                darcy: None,
                gradient: muller_steinhagen_heck_gradient(
                    x,
                    gradient(sat.endpoints.liquid)?,
                    gradient(sat.endpoints.vapor)?,
                ),
            });
        }
        let (zone, endpoint) = if stage == Stage::Liquid {
            (EvaporatorZone::Subcooled, sat.endpoints.liquid)
        } else {
            (EvaporatorZone::Superheated, sat.endpoints.vapor)
        };
        let t = state.transport.unwrap_or(endpoint.transport);
        positive("refrigerant heat capacity", t.cp_j_kgk)?;
        let re = g * d / t.viscosity_pa_s;
        let pr = t.prandtl();
        let (nu, darcy) = self.round_tube_flow(re, pr)?;
        Ok(Film {
            zone,
            coefficient: nu * t.conductivity_w_mk / d,
            reynolds: re,
            prandtl: pr,
            conductivity: t.conductivity_w_mk,
            cp: Some(t.cp_j_kgk),
            darcy: Some(darcy),
            gradient: darcy * momentum / state.density_kg_m3,
        })
    }

    fn evaporator_bend(
        &self,
        inlet: FluidState,
        needed: bool,
    ) -> Result<(FluidState, PressureLoss, f64)> {
        let g2 = self.mass_flux.powi(2);
        let vin = inlet.density_kg_m3.recip();
        let mut loss = PressureLoss {
            friction_pa: 0.0,
            bends_pa: if needed {
                self.bend_k * g2 * vin / 2.0
            } else {
                0.0
            },
            acceleration_pa: 0.0,
        };
        if loss.bends_pa == 0.0 {
            return Ok((inlet, loss, 0.0));
        }
        let kind = self.evaporator_refrigerant();
        let stage = Stage::of(inlet);
        let mut dp = loss.bends_pa;
        for _ in 0..self.project.setup.iteration_limit {
            let sat = path_saturation_in(
                self.fluid,
                kind,
                self.grooves.is_some(),
                PressurePa(inlet.pressure_pa.0 - dp),
                self.envelope(),
            )?;
            if stage
                .upper_enthalpy(sat)
                .is_some_and(|h| inlet.enthalpy_j_kg.0 >= h.0)
            {
                return Err(Error::Unsupported(
                    "The evaporator reached a phase boundary in an unheated bend.".into(),
                ));
            }
            let out = self.evaporator_state(sat, inlet.enthalpy_j_kg, stage)?;
            loss.acceleration_pa =
                g2 * specific_volume_change(inlet.density_kg_m3, out.density_kg_m3);
            let residual = dp - loss.total();
            if close(
                residual,
                dp,
                self.cell_tolerances(0.0, inlet.pressure_pa.0).1,
            ) {
                return Ok((out, loss, residual));
            }
            dp -= 0.75 * residual;
        }
        Err(Error::Numerical(
            "isenthalpic evaporator bend did not converge".into(),
        ))
    }

    fn evaporator_span(&self, inlet: FluidState, air: AirState, fraction: f64) -> Result<Trial> {
        let stage = Stage::of(inlet);
        let kind = self.evaporator_refrigerant();
        let dehumidifying = self.project.setup.dehumidifying;
        let pin = inlet.pressure_pa.0;
        let hin = inlet.enthalpy_j_kg.0;
        let mass = self.fluid_mass;
        let air_mass = fraction * self.air_mass;
        let area = fraction * self.internal_area;
        let r_air = 1.0 / (self.air_conductance * fraction);
        positive("air heat capacity", air.cp_j_kgda_k)?;
        let c_air = air_mass * air.cp_j_kgda_k;
        let t_air = air.temperature_k.0;
        let inlet_approach = t_air - inlet.temperature_k.0;
        if inlet_approach <= 0.0 {
            return Err(Error::Unsupported("dry evaporator requires air warmer than the refrigerant inlet to each straight span".into()));
        }
        let mut q = 0.5 * c_air * inlet_approach * -(-1.0 / (r_air * c_air)).exp_m1();
        let mut dp = 0.0_f64;
        // A heat close enough to its root for secant steps alone.
        let mut near_root = false;
        let mut last = None;
        let envelope = self.envelope();
        let grooved = self.grooves.is_some();
        let p_min = minimum_pressure(kind, grooved, envelope);
        let p_limit = pin - p_min;
        let (q_abs, p_abs) = self.cell_tolerances(mass * hin, pin);
        if let Some([heat, loss]) = self.seed.get().filter(|_| fraction == 1.0)
            && heat < 0.0
        {
            q = -heat;
            dp = loss.clamp(0.0, p_limit);
            near_root = true;
        }
        for iteration in 1..=self.project.setup.iteration_limit {
            let p_out = PressurePa((pin - dp).max(p_min));
            let sat_out = path_saturation_in(self.fluid, kind, grooved, p_out, envelope)?;
            let sat_mid = path_saturation_in(
                self.fluid,
                kind,
                grooved,
                PressurePa(midpoint(pin, p_out.0)),
                envelope,
            )?;
            let boundary = stage.upper_enthalpy(sat_out);
            let q_boundary = boundary.map_or(f64::INFINITY, |h| mass * (h.0 - hin));
            if q_boundary <= 0.0 {
                return Err(Error::Numerical("Evaporator trial crosses a phase boundary through pressure loss alone. Refine the axial mesh.".into()));
            }
            let boiling_film = if stage == Stage::Boiling {
                let film = match self.grooves {
                    Some(bore) => BoilingFilm::Grooved(GroovedBoiling::new(
                        kind,
                        bore,
                        sat_mid,
                        self.mass_flux,
                    )?),
                    None => BoilingFilm::Plain(DryoutFilm::for_refrigerant(
                        kind,
                        sat_mid.endpoints,
                        self.diameter,
                        self.mass_flux,
                    )?),
                };
                // Secant steps leave out the phase boundary and the dryout
                // knee, where only a bracket is safe.
                if !(near_root
                    && iteration <= SECANT_ITERATIONS
                    && q > 0.0
                    && q < 0.95 * q_boundary)
                {
                    q = BoilingHeat {
                        h_in: hin,
                        mass,
                        area,
                        resistance: r_air + self.tube_resistance / fraction,
                        c_air,
                        air,
                        wet_model: dehumidifying.then_some(self),
                        fraction,
                        minimum_quality: minimum_quality(kind, grooved),
                        extended: !envelope.is_strict(),
                    }
                    .solve(
                        sat_mid,
                        &film,
                        q_boundary,
                        q,
                        q_abs,
                        self.project.setup.iteration_limit,
                    )?;
                    near_root = true;
                    last = None;
                }
                Some(film)
            } else {
                None
            };
            let at_boundary = q >= q_boundary;
            q = q.min(q_boundary);
            let h_out = boundary
                .filter(|_| at_boundary)
                .unwrap_or_else(|| EnthalpyJKg(hin + q / mass));
            let h_mid = EnthalpyJKg(midpoint(hin, h_out.0));
            let out = self.evaporator_state(sat_out, h_out, stage)?;
            let mid = self.evaporator_state(sat_mid, h_mid, stage)?;
            let heat_flux = q / area;
            let film =
                self.evaporator_film(sat_mid, mid, heat_flux, boiling_film.as_ref(), stage)?;
            let ua =
                (r_air + self.tube_resistance / fraction + 1.0 / (film.coefficient * area)).recip();
            let (c_min, ratio, approach) = if let Some(cp) = film.cp {
                let c_ref = cp * mass;
                (
                    c_air.min(c_ref),
                    c_air.min(c_ref) / c_air.max(c_ref),
                    inlet_approach,
                )
            } else {
                (c_air, 0.0, t_air - mid.temperature_k.0)
            };
            let contact = dehumidifying
                .then(|| self.dehumidify(air, mid.temperature_k.0, film.coefficient))
                .transpose()?;
            let predicted = contact.as_ref().map_or_else(
                || crossflow_effectiveness(ua / c_min, ratio) * c_min * approach,
                |contact| {
                    -fraction * (contact.heat_to_air_w + contact.transfer.condensate_enthalpy_w)
                },
            );
            let pressure = PressureLoss {
                friction_pa: film.gradient * self.cell_dx * fraction,
                bends_pa: 0.0,
                acceleration_pa: self.mass_flux.powi(2)
                    * specific_volume_change(inlet.density_kg_m3, out.density_kg_m3),
            };
            let dq = q - predicted;
            let dp_residual = (pin - p_out.0) - pressure.total();
            if !dq.is_finite() || !dp_residual.is_finite() {
                return Err(Error::Numerical(
                    "non-finite evaporator subcell residual".into(),
                ));
            }
            let event = at_boundary && dq <= q_abs;
            let heat_closed = event || close(dq, q, q_abs);
            let pressure_closed = close(dp_residual, dp, p_abs);
            if heat_closed && !pressure_closed && dp == p_limit && dp_residual < 0.0 {
                return Err(Error::Unsupported(format!(
                    "Evaporator refrigerant pressure would fall below {:.0} kPa absolute.",
                    p_min / 1000.0,
                )));
            }
            if heat_closed && pressure_closed {
                let (h, w) = contact.as_ref().map_or(
                    (
                        air.enthalpy_j_kgda - q / air_mass,
                        air.humidity_ratio_kg_kgda,
                    ),
                    |contact| (contact.enthalpy_j_kgda, contact.humidity_ratio),
                );
                let air_out = self.air.at_enthalpy(air.pressure_pa, h, w)?;
                let surface_k = tube_surface_temperature(
                    midpoint(t_air, air_out.temperature_k.0),
                    mid.temperature_k.0,
                    ua * r_air,
                );
                return Ok(Trial {
                    cell: CellRating {
                        fluid_out: out,
                        air_out,
                        q: contact
                            .as_ref()
                            .map_or(-q, |contact| fraction * contact.heat_to_air_w),
                        ua: contact
                            .as_ref()
                            .map_or(ua, |contact| fraction * contact.dry_ua),
                        pressure,
                        h_i: film.coefficient,
                        reynolds: film.reynolds,
                        prandtl: film.prandtl,
                        nusselt: film.coefficient * self.diameter / film.conductivity,
                        friction: film.darcy,
                        tube_surface_k: contact
                            .as_ref()
                            .map_or(surface_k, |contact| contact.tube_surface_k),
                        inventory: mid.density_kg_m3 * self.volume * fraction,
                        iteration,
                        momentum_residual: dp_residual,
                        thermal_residual: -dq,
                        airside_condensation: contact
                            .map(|contact| contact.transfer.scaled(fraction)),
                    },
                    zone: film.zone,
                    boiling: boiling_film,
                    event_excess_w: event.then_some(-dq),
                    heat_flux,
                    cold_fluid_k: inlet
                        .temperature_k
                        .0
                        .min(mid.temperature_k.0)
                        .min(out.temperature_k.0),
                });
            }
            // The loss hardly depends on its own trial value.
            let (slope, relaxation) = if iteration <= SECANT_ITERATIONS {
                (secant_slope(&mut last, q, dq), 1.0)
            } else {
                (1.0 / 0.60, 0.60)
            };
            q = (q - dq / slope).max(0.0);
            dp = (dp - relaxation * dp_residual).clamp(0.0, p_limit);
        }
        Err(Error::Numerical(
            "Evaporator subcell did not converge. Refine the axial mesh.".into(),
        ))
    }

    fn check_evaporator_span(&self, trial: &Trial, air: AirState, fraction: f64) -> Result<()> {
        match (&trial.boiling, &self.grooves) {
            (Some(BoilingFilm::Grooved(film)), Some(bore)) => {
                film.check(trial.heat_flux, self.envelope())?;
                bore.check_two_phase(self.mass_flux, trial.heat_flux, self.envelope())?;
            }
            (Some(_), _) => {
                check_heat_flux(trial.heat_flux, self.envelope()).map_err(|_| {
                    Error::Unsupported(format!(
                        "dry evaporator two-phase wall heat flux must be 5–17.5 kW/m², calculated {:.3} kW/m²",
                        trial.heat_flux / 1000.0
                    ))
                })?;
            }
            (None, _) => {}
        }
        let out = trial.cell.fluid_out;
        if out.temperature_k.0 >= air.temperature_k.0
            || trial.cell.air_out.temperature_k.0 <= trial.cold_fluid_k
        {
            return Err(Error::Unsupported(
                "dry evaporator span reached a local temperature pinch".into(),
            ));
        }
        if self.project.setup.dehumidifying {
            return Ok(());
        }
        verify_dry_surface(
            air,
            tube_surface_temperature(
                air.temperature_k.0.min(trial.cell.air_out.temperature_k.0),
                trial.cold_fluid_k,
                trial.cell.ua / (self.air_conductance * fraction),
            ),
        )
    }

    pub(super) fn rate_evaporator_cell(
        &self,
        inlet: FluidState,
        air: AirState,
        bend: bool,
    ) -> Result<[Option<RatedSpan>; MAX_BOUNDARIES + 1]> {
        let (mut fluid, bend_loss, bend_residual) = self.evaporator_bend(inlet, bend)?;
        let mut remaining = 1.0;
        let mut spans = [const { None }; MAX_BOUNDARIES + 1];
        for (index, slot) in spans.iter_mut().enumerate() {
            let (mut trial, fraction) = self.evaporator_piece(fluid, air, remaining)?;
            if index == 0 {
                trial.cell.pressure.bends_pa += bend_loss.bends_pa;
                trial.cell.pressure.acceleration_pa += bend_loss.acceleration_pa;
                trial.cell.momentum_residual += bend_residual;
            }
            let crossed = trial.event_excess_w.is_some();
            let stage = Stage::of(fluid);
            fluid = trial.cell.fluid_out;
            *slot = Some(RatedSpan {
                cell: trial.cell,
                fraction,
                zone: None,
                boundary: None,
                evaporator_zone: Some(trial.zone),
                vapor_boundary: crossed && stage == Stage::Boiling,
            });
            remaining -= fraction;
            if remaining <= f64::EPSILON {
                return Ok(spans);
            }
            if Stage::of(fluid) == stage {
                return Err(Error::Numerical(
                    "The evaporator did not advance across the resolved boundary.".into(),
                ));
            }
        }
        Err(Error::Numerical(
            "Too many evaporator phase boundaries in one cell.".into(),
        ))
    }

    fn evaporator_piece(
        &self,
        fluid: FluidState,
        air: AirState,
        mut fraction: f64,
    ) -> Result<(Trial, f64)> {
        let mut accepted = self.evaporator_span(fluid, air, fraction)?;
        if accepted.event_excess_w.is_some() {
            let converged = |trial: &Trial| {
                trial
                    .event_excess_w
                    .is_some_and(|e| e.abs() <= BOUNDARY_HEAT_TOL_W)
            };
            let mut low = 0.0;
            for _ in 0..48 {
                if converged(&accepted) {
                    break;
                }
                let middle = midpoint(low, fraction);
                let trial = self.evaporator_span(fluid, air, middle)?;
                if trial.event_excess_w.is_some() {
                    fraction = middle;
                    accepted = trial;
                } else {
                    low = middle;
                }
            }
            if !converged(&accepted) {
                return Err(Error::Numerical(
                    "Could not locate the evaporator phase boundary.".into(),
                ));
            }
        }
        self.check_evaporator_span(&accepted, air, fraction)?;
        Ok((accepted, fraction))
    }
}
