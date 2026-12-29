use serde::Serialize;
use thermocoil_core::{
    Error, Result,
    correlation::condensing_port::{JIGE_KOYAMA_FILM_ID, JigeFriction, PORT_VAPOR_QUALITY_RANGE},
    model::{CondenserFluid, CondenserSaturation, FluidProperties, SaturationEndpoints},
    positive,
    units::{EnthalpyJKg, PressurePa},
};

use super::{
    CondensingPortGeometry, JigeKoyamaPort, KimMudawarPort, PORT_FILM_ID, PORT_FRICTION_ID,
    PortCondensationInput, PortWallBoundary, check_vapor_quality, saturation_at, surface_tension,
    validate_port_input,
};

pub(crate) const MAX_PORT_SECTION_CELLS: usize = 4096;
pub(crate) const SECTION_MODEL: &str = "saturated-rectangular-port-constant-flux/1";
pub(crate) const SECTION_ACCELERATION: &str = "zivi-separated-momentum/1";
const CELL_PRESSURE_TOL_PA: f64 = 2e-8;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct PortSectionInput {
    pub inlet: PortCondensationInput,
    pub length_m: f64,
    pub cells: usize,
    /// Uniform heat removed per unit internal wetted area.
    pub internal_heat_flux_w_m2: f64,
    pub include_jige_koyama_film: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct PortSectionState {
    pub pressure_pa_absolute: PressurePa,
    pub enthalpy_j_kg: EnthalpyJKg,
    pub vapor_mass_quality: f64,
    pub saturation_temperature_k: f64,
    pub zivi_void_fraction: f64,
    pub momentum_flux_pa: f64,
}

#[derive(Debug, Serialize)]
pub struct PortSectionSegment {
    pub end_m: f64,
    pub midpoint: PortSectionState,
    pub outlet: PortSectionState,
    pub kim_mudawar_film_w_m2k: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jige_koyama_wall_subcooling_k: Option<f64>,
    pub friction_loss_pa: f64,
    pub acceleration_loss_pa: f64,
}

#[derive(Debug, Serialize)]
pub struct PortSectionResult {
    pub inputs: PortSectionInput,
    pub model: &'static str,
    pub provider_version: String,
    pub friction_correlation: &'static str,
    pub acceleration_model: &'static str,
    pub film_correlation: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alternate_film_correlation: Option<&'static str>,
    pub inlet: PortSectionState,
    pub outlet: PortSectionState,
    pub flow_area_m2: f64,
    pub internal_heat_transfer_area_m2: f64,
    pub mass_flow_kg_s: f64,
    pub heat_removed_w: f64,
    pub friction_loss_pa: f64,
    pub acceleration_loss_pa: f64,
    pub pressure_loss_pa: f64,
    pub energy_residual_w: f64,
    pub momentum_residual_pa: f64,
    pub kim_mudawar_effective_film_w_m2k: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jige_koyama_effective_film_w_m2k: Option<f64>,
    pub segments: Vec<PortSectionSegment>,
}

/// March one straight horizontal rectangular port at prescribed internal heat flux.
pub fn port_section(
    input: PortSectionInput,
    provider: &dyn FluidProperties,
) -> Result<PortSectionResult> {
    let run = solve_section(input, provider, SectionMode::Profile)?;
    let loss = run.inlet.pressure_pa_absolute.0 - run.outlet.pressure_pa_absolute.0;
    let acceleration = run.outlet.momentum_flux_pa - run.inlet.momentum_flux_pa;
    Ok(PortSectionResult {
        inputs: input,
        model: SECTION_MODEL,
        provider_version: provider.version().into(),
        friction_correlation: PORT_FRICTION_ID,
        acceleration_model: SECTION_ACCELERATION,
        film_correlation: PORT_FILM_ID,
        alternate_film_correlation: run.jige_film.map(|_| JIGE_KOYAMA_FILM_ID),
        inlet: run.inlet,
        outlet: run.outlet,
        flow_area_m2: run.flow_area_m2,
        internal_heat_transfer_area_m2: run.internal_area_m2,
        mass_flow_kg_s: run.mass_flow_kg_s,
        heat_removed_w: run.heat_removed_w,
        friction_loss_pa: run.friction_loss_pa,
        acceleration_loss_pa: acceleration,
        pressure_loss_pa: loss,
        energy_residual_w: run.mass_flow_kg_s
            * (run.inlet.enthalpy_j_kg.0 - run.outlet.enthalpy_j_kg.0)
            - run.heat_removed_w,
        momentum_residual_pa: loss - run.friction_loss_pa - acceleration,
        kim_mudawar_effective_film_w_m2k: required_kim_film(run.kim_film)?,
        jige_koyama_effective_film_w_m2k: run.jige_film,
        segments: run.segments,
    })
}

#[derive(Clone, Copy)]
pub(crate) enum SectionMode {
    Profile,
    CampaignBaseline,
    CampaignJigeFriction,
}

pub(crate) struct SectionRun {
    pub inlet: PortSectionState,
    pub outlet: PortSectionState,
    pub internal_area_m2: f64,
    pub heat_removed_w: f64,
    pub friction_loss_pa: f64,
    pub kim_film: Option<f64>,
    pub jige_film: Option<f64>,
    pub wall_film_error: Option<Error>,
    flow_area_m2: f64,
    mass_flow_kg_s: f64,
    segments: Vec<PortSectionSegment>,
}

fn required_kim_film(value: Option<f64>) -> Result<f64> {
    value.ok_or_else(|| Error::Numerical("port film calculation is missing".into()))
}

pub(crate) fn solve_section(
    input: PortSectionInput,
    provider: &dyn FluidProperties,
    mode: SectionMode,
) -> Result<SectionRun> {
    if !(1..=MAX_PORT_SECTION_CELLS).contains(&input.cells) {
        return Err(Error::Input(format!(
            "port section requires 1–{MAX_PORT_SECTION_CELLS} cells"
        )));
    }
    positive("port section length", input.length_m)?;
    positive(
        "internal condensation heat flux",
        input.internal_heat_flux_w_m2,
    )?;
    let geometry = validate_port_input(input.inlet, provider)?;
    let use_jige_friction = matches!(mode, SectionMode::CampaignJigeFriction);
    let record_segments = matches!(mode, SectionMode::Profile);
    if use_jige_friction {
        JigeFriction::check_geometry(geometry)?;
    }
    let mut wall_film_error = None;
    let mut record_wall_film = |attempt: Result<f64>| match attempt {
        Ok(delta) => Ok(Some(delta)),
        Err(error) if !record_segments => {
            wall_film_error = Some(error);
            Ok(None)
        }
        Err(error) => Err(error),
    };
    let mut wall_film_available = input.include_jige_koyama_film && !use_jige_friction;
    if wall_film_available && let Err(error) = JigeKoyamaPort::check_geometry(geometry) {
        record_wall_film(Err(error))?;
        wall_film_available = false;
    }
    let diameter = input.inlet.hydraulic_diameter_m;
    let aspect = input.inlet.aspect_ratio;
    let area = rectangular_port_flow_area(diameter, aspect);
    let internal_area = 4.0 * area / diameter * input.length_m;
    let mass_flow = input.inlet.mass_flux_kg_m2s * area;
    let heat_removed = input.internal_heat_flux_w_m2 * internal_area;
    positive("port section heat removed", heat_removed)?;
    let h_drop = heat_removed / mass_flow;
    positive("port section enthalpy drop", h_drop)?;
    let length_step = input.length_m / input.cells as f64;
    positive("port section cell length", length_step)?;
    let context = SectionContext {
        provider,
        fluid: input.inlet.fluid,
        geometry,
        mass_flux_squared: input.inlet.mass_flux_kg_m2s.powi(2),
        length_step,
        use_jige_friction,
    };
    let mut saturation = context.saturation(input.inlet.pressure_pa_absolute)?;
    let inlet_enthalpy = saturation
        .endpoints
        .enthalpy_at_quality(input.inlet.vapor_mass_quality)?;
    if inlet_enthalpy.0 - h_drop >= inlet_enthalpy.0 {
        return Err(Error::Numerical(
            "prescribed port heat removal is smaller than the enthalpy resolution".into(),
        ));
    }
    let inlet = context.state(saturation, inlet_enthalpy, input.inlet.vapor_mass_quality);
    let mut state = inlet;
    let mut friction_loss = 0.0;
    let mut inverse_kim_film_sum = 0.0;
    let mut jige_wall_delta_sum = 0.0;
    let mut segments = Vec::with_capacity(if record_segments { input.cells } else { 0 });
    for cell in 1..=input.cells {
        let fraction = cell as f64 / input.cells as f64;
        let outlet_h = EnthalpyJKg(inlet_enthalpy.0 - fraction * h_drop);
        let trial =
            context
                .solve_cell(state, saturation, outlet_h)
                .map_err(|error| match error {
                    Error::Unsupported(message) => {
                        Error::Unsupported(format!("port cell {cell}: {message}"))
                    }
                    Error::Numerical(message) => {
                        Error::Numerical(format!("port cell {cell}: {message}"))
                    }
                    other => other,
                })?;
        let kim_film = if use_jige_friction {
            None
        } else {
            let film = context
                .kim_mudawar(trial.midpoint_saturation)?
                .evaluate(trial.midpoint.vapor_mass_quality)?
                .film_w_m2k;
            inverse_kim_film_sum += film.recip();
            Some(film)
        };
        let jige_delta = if wall_film_available {
            let attempt = JigeKoyamaPort::new(
                trial.midpoint_saturation.endpoints,
                geometry,
                context.surface_tension(trial.midpoint_saturation),
                trial.midpoint.vapor_mass_quality,
            )
            .and_then(|film| {
                film.evaluate(PortWallBoundary::InternalHeatFluxWM2(
                    input.internal_heat_flux_w_m2,
                ))
            })
            .map(|film| film.wall_subcooling_k);
            let delta = record_wall_film(attempt)?;
            if let Some(delta) = delta {
                jige_wall_delta_sum += delta;
            } else {
                wall_film_available = false;
            }
            delta
        } else {
            None
        };
        friction_loss += trial.friction_loss;
        if record_segments {
            segments.push(PortSectionSegment {
                end_m: input.length_m * fraction,
                midpoint: trial.midpoint,
                outlet: trial.outlet,
                kim_mudawar_film_w_m2k: required_kim_film(kim_film)?,
                jige_koyama_wall_subcooling_k: jige_delta,
                friction_loss_pa: trial.friction_loss,
                acceleration_loss_pa: trial.outlet.momentum_flux_pa - state.momentum_flux_pa,
            });
        }
        state = trial.outlet;
        saturation = trial.outlet_saturation;
    }
    Ok(SectionRun {
        inlet,
        outlet: state,
        flow_area_m2: area,
        internal_area_m2: internal_area,
        mass_flow_kg_s: mass_flow,
        heat_removed_w: heat_removed,
        friction_loss_pa: friction_loss,
        kim_film: (!use_jige_friction).then(|| input.cells as f64 / inverse_kim_film_sum),
        jige_film: wall_film_available
            .then(|| input.internal_heat_flux_w_m2 * (input.cells as f64 / jige_wall_delta_sum)),
        segments,
        wall_film_error,
    })
}

pub(crate) fn rectangular_port_flow_area(diameter: f64, aspect: f64) -> f64 {
    let long_side = diameter * (1.0 + aspect) / (2.0 * aspect);
    aspect * long_side.powi(2)
}

struct SectionContext<'a> {
    provider: &'a dyn FluidProperties,
    fluid: CondenserFluid,
    geometry: CondensingPortGeometry,
    mass_flux_squared: f64,
    length_step: f64,
    use_jige_friction: bool,
}

struct CellTrial {
    midpoint: PortSectionState,
    midpoint_saturation: CondenserSaturation,
    outlet: PortSectionState,
    outlet_saturation: CondenserSaturation,
    friction_loss: f64,
    residual: f64,
}

impl SectionContext<'_> {
    fn saturation(&self, p: PressurePa) -> Result<CondenserSaturation> {
        saturation_at(self.provider, self.fluid, p)
    }

    fn surface_tension(&self, sat: CondenserSaturation) -> f64 {
        surface_tension(self.fluid, sat.endpoints.temperature_k.0)
    }

    fn kim_mudawar(&self, sat: CondenserSaturation) -> Result<KimMudawarPort> {
        KimMudawarPort::for_geometry(sat.endpoints, self.geometry, self.surface_tension(sat))
    }

    fn state(&self, sat: CondenserSaturation, h: EnthalpyJKg, quality: f64) -> PortSectionState {
        // Bound the numerical continuation of the acceleration term at a trial face.
        let (alpha, momentum_volume) = zivi_momentum(sat.endpoints, quality.clamp(0.0, 1.0));
        PortSectionState {
            pressure_pa_absolute: sat.endpoints.pressure_pa,
            enthalpy_j_kg: h,
            vapor_mass_quality: quality,
            saturation_temperature_k: sat.endpoints.temperature_k.0 + quality * sat.glide_k(),
            zivi_void_fraction: alpha,
            momentum_flux_pa: self.mass_flux_squared * momentum_volume,
        }
    }

    fn solve_cell(
        &self,
        inlet: PortSectionState,
        inlet_sat: CondenserSaturation,
        outlet_h: EnthalpyJKg,
    ) -> Result<CellTrial> {
        let pin = inlet.pressure_pa_absolute.0;
        let midpoint_h = EnthalpyJKg(inlet.enthalpy_j_kg.0.midpoint(outlet_h.0));
        let (p_min, p_max) = self.fluid.pressure_limits();
        let eval = |loss: f64| -> Result<CellTrial> {
            let p_out = (pin - loss).clamp(p_min, p_max);
            let (outlet_sat, midpoint_sat) = if p_out == pin {
                (inlet_sat, inlet_sat)
            } else {
                (
                    self.saturation(PressurePa(p_out))?,
                    self.saturation(PressurePa(pin.midpoint(p_out)))?,
                )
            };
            let midpoint_x = midpoint_sat.endpoints.quality_at_enthalpy(midpoint_h);
            let outlet_x = outlet_sat.endpoints.quality_at_enthalpy(outlet_h);
            if !midpoint_x.is_finite() || !outlet_x.is_finite() {
                return Err(Error::Numerical("nonfinite port quality".into()));
            }
            // Continue at the nearest supported film quality during a pressure search only.
            let bounded_x = midpoint_x.clamp(
                *PORT_VAPOR_QUALITY_RANGE.start(),
                *PORT_VAPOR_QUALITY_RANGE.end(),
            );
            let gradient = if self.use_jige_friction {
                JigeFriction::evaluate(midpoint_sat.endpoints, self.geometry, bounded_x)?
                    .friction_gradient_pa_m
            } else {
                self.kim_mudawar(midpoint_sat)?
                    .friction_gradient_pa_m(bounded_x)?
            };
            let midpoint = self.state(midpoint_sat, midpoint_h, midpoint_x);
            let outlet = self.state(outlet_sat, outlet_h, outlet_x);
            let friction = gradient * self.length_step;
            let residual =
                (pin - p_out) - friction - (outlet.momentum_flux_pa - inlet.momentum_flux_pa);
            if !residual.is_finite() {
                return Err(Error::Numerical("nonfinite port momentum residual".into()));
            }
            Ok(CellTrial {
                midpoint,
                midpoint_saturation: midpoint_sat,
                outlet,
                outlet_saturation: outlet_sat,
                friction_loss: friction,
                residual,
            })
        };
        let accept = |trial: CellTrial| -> Result<CellTrial> {
            check_vapor_quality(trial.midpoint.vapor_mass_quality)?;
            check_vapor_quality(trial.outlet.vapor_mass_quality)?;
            Ok(trial)
        };
        let center = eval(0.0)?;
        if center.residual.abs() <= CELL_PRESSURE_TOL_PA {
            return accept(center);
        }
        let mut opposite_loss = -center.residual;
        let (mut left, mut right) = loop {
            let bounded_loss = opposite_loss.clamp(pin - p_max, pin - p_min);
            let trial = eval(bounded_loss)?;
            if trial.residual.abs() <= CELL_PRESSURE_TOL_PA {
                return accept(trial);
            }
            if trial.residual.is_sign_positive() != center.residual.is_sign_positive() {
                break if bounded_loss < 0.0 {
                    (trial, center)
                } else {
                    (center, trial)
                };
            }
            if bounded_loss == pin - p_max || bounded_loss == pin - p_min {
                return Err(Error::Unsupported(
                    "port momentum balance leaves the absolute saturation-pressure range".into(),
                ));
            }
            opposite_loss *= 2.0;
        };
        for iteration in 0..48 {
            let lo = pin - left.outlet.pressure_pa_absolute.0;
            let hi = pin - right.outlet.pressure_pa_absolute.0;
            let secant = lo + (hi - lo) * (-left.residual / (right.residual - left.residual));
            // Regular bisection prevents an endpoint from being retained indefinitely.
            let secant_pressure = pin - secant;
            let candidate = if iteration % 3 != 2
                && secant_pressure < left.outlet.pressure_pa_absolute.0
                && secant_pressure > right.outlet.pressure_pa_absolute.0
            {
                secant
            } else {
                lo.midpoint(hi)
            };
            let trial = eval(candidate)?;
            if trial.residual.abs() <= CELL_PRESSURE_TOL_PA {
                return accept(trial);
            }
            if trial.outlet.pressure_pa_absolute == left.outlet.pressure_pa_absolute
                || trial.outlet.pressure_pa_absolute == right.outlet.pressure_pa_absolute
            {
                break;
            }
            if trial.residual.is_sign_positive() == left.residual.is_sign_positive() {
                left = trial;
            } else {
                right = trial;
            }
        }
        Err(Error::Numerical(
            "port cell momentum balance did not close; refine the axial mesh".into(),
        ))
    }
}

pub(crate) fn zivi_momentum(sat: SaturationEndpoints, quality: f64) -> (f64, f64) {
    let (rho_l, rho_v) = (sat.liquid.density_kg_m3, sat.vapor.density_kg_m3);
    let density_factor = (rho_v / rho_l).cbrt().powi(2);
    let liquid = 1.0 - quality;
    let divisor = quality + liquid * density_factor;
    // Expanded from x²/(rho_v alpha) + (1-x)²/(rho_l (1-alpha)).
    let momentum_volume = divisor * (quality / rho_v + liquid / (rho_l * density_factor));
    (quality / divisor, momentum_volume)
}
