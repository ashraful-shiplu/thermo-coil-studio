use thermocoil_core::{
    correlation::{
        Envelope, Limit, ShahBoiling, churchill_darcy_in, muller_steinhagen_heck_gradient,
    },
    model::{CondenserFluid, CondenserSaturation, FluidInput, FluidProperties, R134aSaturation},
};

use super::{
    AirState, CellModel, CellRating, EnthalpyJKg, Error, FluidState, PressureLoss, PressurePa,
    Result, close, midpoint, positive, specific_volume_change, tube_surface_temperature,
    verify_dry_surface,
};

pub const MODEL_VERSION: &str = "dry-r134a-evaporation/2";
pub(super) const MIN_PRESSURE_PA: f64 = 350_000.0;
const MAX_PRESSURE_PA: f64 = 600_000.0;
const MIN_QUALITY: f64 = 0.05;
const MAX_QUALITY: f64 = 0.60;

pub(super) fn version(fluid: CondenserFluid, dehumidifying: bool) -> &'static str {
    if dehumidifying {
        return match fluid {
            CondenserFluid::R134a => "r134a-dehumidifying-boiling-section/1",
            CondenserFluid::R32 => "r32-dehumidifying-boiling-section/1",
            CondenserFluid::R410a => "r410a-dehumidifying-boiling-section/1",
        };
    }
    match fluid {
        CondenserFluid::R134a => MODEL_VERSION,
        CondenserFluid::R32 => "dry-r32-boiling-section/2",
        CondenserFluid::R410a => "dry-r410a-boiling-section/2",
    }
}

fn pressure_bounds(fluid: CondenserFluid) -> (f64, f64) {
    match fluid {
        CondenserFluid::R134a => (MIN_PRESSURE_PA, MAX_PRESSURE_PA),
        _ => (900_000.0, 1_200_000.0),
    }
}

/// Lowest absolute pressure of an extended refrigerant rating.
const PHYSICAL_MIN_PRESSURE_PA: f64 = 100_000.0;

/// Critical pressures from the reference equations of state in CoolProp.
pub(super) fn critical_pressure_pa(fluid: CondenserFluid) -> f64 {
    match fluid {
        CondenserFluid::R134a => 4_059_280.0,
        CondenserFluid::R32 => 5_782_000.0,
        CondenserFluid::R410a => 4_901_200.0,
    }
}

/// The pressures a rating admits. A published rating keeps the source data
/// range. An extended rating admits 100 kPa absolute to 90 % of the critical
/// pressure, where the property provider and saturated phase models still hold.
pub(super) fn pressure_window(
    published: (f64, f64),
    fluid: CondenserFluid,
    envelope: Envelope,
) -> (f64, f64) {
    if envelope.is_strict() {
        published
    } else {
        (PHYSICAL_MIN_PRESSURE_PA, 0.9 * critical_pressure_pa(fluid))
    }
}

/// Checks a saturation pressure against the admissible window, then records
/// any excursion from the published range.
pub(super) fn check_pressure(
    source: &'static str,
    fluid: CondenserFluid,
    pressure: PressurePa,
    published: (f64, f64),
    envelope: Envelope,
    message: impl Fn() -> String,
) -> Result<()> {
    let (low, high) = pressure_window(published, fluid, envelope);
    if !(low..=high).contains(&pressure.0) {
        return Err(Error::Unsupported(message()));
    }
    envelope.check(
        source,
        &[Limit::kilopascals(
            "saturation pressure",
            pressure.0,
            published.0,
            published.1,
        )],
        message,
    )
}

pub(super) fn saturation(
    fluid: &dyn FluidProperties,
    pressure: PressurePa,
    envelope: Envelope,
) -> Result<R134aSaturation> {
    check_pressure(
        SHAH_BOILING,
        CondenserFluid::R134a,
        pressure,
        (MIN_PRESSURE_PA, MAX_PRESSURE_PA),
        envelope,
        || {
            if envelope.is_strict() {
                format!(
                    "dry evaporation requires 350–600 kPa absolute, calculated {:.3} kPa",
                    pressure.kpa_absolute()
                )
            } else {
                format!(
                    "R134a evaporation requires 100 kPa absolute to 90 % of the critical pressure, calculated {:.3} kPa",
                    pressure.kpa_absolute()
                )
            }
        },
    )?;
    fluid.r134a_saturation(pressure)?.validate(pressure)
}

fn quality_limit() -> Error {
    Error::Unsupported(
        "Saturated boiling requires vapor quality from 0.05 to 0.60. Dryout and transition to superheat are outside this model.".into(),
    )
}

fn saturation_for(
    provider: &dyn FluidProperties,
    fluid: CondenserFluid,
    pressure: PressurePa,
    envelope: Envelope,
) -> Result<CondenserSaturation> {
    if fluid == CondenserFluid::R134a {
        return saturation(provider, pressure, envelope).map(Into::into);
    }
    let published = pressure_bounds(fluid);
    check_pressure(SHAH_BOILING, fluid, pressure, published, envelope, || {
        let (lo, hi) = pressure_window(published, fluid, envelope);
        format!(
            "{} boiling requires {:.0}–{:.0} kPa absolute, calculated {:.3} kPa",
            fluid.name(),
            lo / 1000.0,
            hi / 1000.0,
            pressure.kpa_absolute(),
        )
    })?;
    provider
        .condenser_saturation(fluid, pressure)?
        .validate(fluid, pressure)
}

fn check_quality(x: f64) -> Result<f64> {
    if !(MIN_QUALITY - 1e-12..=MAX_QUALITY + 1e-12).contains(&x) {
        return Err(quality_limit());
    }
    Ok(x.clamp(MIN_QUALITY, MAX_QUALITY))
}

pub(super) fn inlet(
    provider: &dyn FluidProperties,
    fluid: CondenserFluid,
    input: FluidInput,
    envelope: Envelope,
) -> Result<FluidState> {
    match input {
        FluidInput::Pq {
            pressure_pa,
            molar_quality,
        } => saturation_for(provider, fluid, pressure_pa, envelope)?
            .at_quality(check_quality(molar_quality)?),
        FluidInput::Ph {
            pressure_pa,
            enthalpy_j_kg,
        } => {
            let sat = saturation_for(provider, fluid, pressure_pa, envelope)?;
            let quality = check_quality(sat.endpoints.quality_at_enthalpy(enthalpy_j_kg))?;
            let mut state = sat.at_quality(quality)?;
            state.enthalpy_j_kg = enthalpy_j_kg;
            Ok(state)
        }
        _ => Err(Error::Unsupported(
            "dry evaporation requires a saturated pressure–quality or pressure–enthalpy inlet"
                .into(),
        )),
    }
}

const SHAH_BOILING: &str = "Shah (2022) saturated boiling";

pub(super) fn validate_geometry(
    refrigerant: CondenserFluid,
    diameter: f64,
    mass_flux: f64,
    relative_roughness: f64,
    envelope: Envelope,
) -> Result<()> {
    let ((d_low, d_high), (g_low, g_high)) = match refrigerant {
        CondenserFluid::R134a => ((0.006, 0.014), (300.0, 500.0)),
        _ => ((0.0042, 0.007), (200.0, 400.0)),
    };
    envelope.check(
        SHAH_BOILING,
        &[
            Limit::millimetres("inside diameter", diameter, d_low, d_high),
            Limit::new("mass flux", "kg/(m²·s)", mass_flux, g_low, g_high),
            Limit::new("relative roughness", "", relative_roughness, 0.0, 0.001),
        ],
        || {
            format!(
                "{} saturated boiling requires a smooth {:.1}–{:.1} mm bore, mass flux {:.0}–{:.0} kg/(m²·s) and relative roughness at most 0.001.",
                refrigerant.name(),
                d_low * 1000.0,
                d_high * 1000.0,
                g_low,
                g_high,
            )
        },
    )
}

fn enthalpy_at(sat: R134aSaturation, x: f64) -> f64 {
    sat.liquid.enthalpy_j_kg.0 + x * (sat.vapor.enthalpy_j_kg.0 - sat.liquid.enthalpy_j_kg.0)
}

impl CellModel<'_> {
    pub(super) fn evaporate_cell(
        &self,
        fluid_in: FluidState,
        air_in: AirState,
        bend: bool,
    ) -> Result<CellRating> {
        let refrigerant = self
            .project
            .setup
            .model
            .boiling_fluid()
            .expect("boiling cell");
        let envelope = self.envelope();
        let (minimum_pressure, _) =
            pressure_window(pressure_bounds(refrigerant), refrigerant, envelope);
        let flux_range = match refrigerant {
            CondenserFluid::R134a => (2_000.0, 17_500.0),
            _ => (5_000.0, 15_000.0),
        };
        let mass = self.fluid_mass;
        let pin = fluid_in.pressure_pa.0;
        let hin = fluid_in.enthalpy_j_kg.0;
        let x_in = check_quality(fluid_in.molar_quality.unwrap_or(f64::NAN))?;
        let dynamic_factor = self.mass_flux.powi(2) / 2.0;
        let bend_loss = if bend {
            self.bend_k * dynamic_factor / fluid_in.density_kg_m3
        } else {
            0.0
        };
        let p_limit = pin - minimum_pressure;
        if bend_loss > p_limit {
            return Err(Error::Unsupported(format!(
                "The evaporating bend loss would cross {:.0} kPa absolute.",
                minimum_pressure / 1000.0
            )));
        }
        let p_start = pin - bend_loss;
        let mut coldest_fluid = fluid_in.temperature_k.0;
        let mut warmest_fluid = coldest_fluid;
        if bend_loss != 0.0 {
            let bend_sat = saturation_for(self.fluid, refrigerant, PressurePa(p_start), envelope)?;
            let quality = check_quality(
                bend_sat
                    .endpoints
                    .quality_at_enthalpy(fluid_in.enthalpy_j_kg),
            )?;
            let temperature = bend_sat.endpoints.temperature_k.0 + quality * bend_sat.glide_k();
            coldest_fluid = coldest_fluid.min(temperature);
            warmest_fluid = warmest_fluid.max(temperature);
        }
        positive("air specific heat", air_in.cp_j_kgda_k)?;
        let capacity = self.air_mass * air_in.cp_j_kgda_k;
        let r_air = self.air_conductance.recip();
        let roughness = self.project.geometry.roughness_m.0 / self.diameter;
        let (q_tolerance, p_tolerance) = self.cell_tolerances(mass * hin, pin);
        let mut q = 0.0_f64; // Positive into refrigerant.
        let mut dp = bend_loss;
        for iteration in 1..=self.project.setup.iteration_limit {
            let p_out = PressurePa((pin - dp).max(minimum_pressure));
            let sat_out = saturation_for(self.fluid, refrigerant, p_out, envelope)?;
            let sat_mid = saturation_for(
                self.fluid,
                refrigerant,
                PressurePa(midpoint(p_start, p_out.0)),
                envelope,
            )?;

            // The admissible q interval changes with the pressure iterate. Both
            // states must remain inside the bounded boiling region on every trial.
            let q_min = (mass * (enthalpy_at(sat_out.endpoints, MIN_QUALITY) - hin))
                .max(2.0 * mass * (enthalpy_at(sat_mid.endpoints, MIN_QUALITY) - hin))
                .max(0.0);
            let q_max = (mass * (enthalpy_at(sat_out.endpoints, MAX_QUALITY) - hin))
                .min(2.0 * mass * (enthalpy_at(sat_mid.endpoints, MAX_QUALITY) - hin));
            if q_max <= q_min {
                return Err(quality_limit());
            }
            q = q.clamp(q_min, q_max);
            let h_out = EnthalpyJKg(hin + q / mass);
            let h_mid = EnthalpyJKg(hin + 0.5 * q / mass);
            let x_mid = check_quality(sat_mid.endpoints.quality_at_enthalpy(h_mid))?;
            let x_out = check_quality(sat_out.endpoints.quality_at_enthalpy(h_out))?;
            let mut fluid_out = sat_out.at_quality(x_out)?;
            fluid_out.enthalpy_j_kg = h_out;
            let mid = sat_mid.at_quality(x_mid)?;
            let approach = air_in.temperature_k.0 - mid.temperature_k.0;
            if approach <= 0.0 {
                return Err(Error::Unsupported(
                    "Boiling requires air warmer than the local refrigerant.".into(),
                ));
            }
            let boiling = ShahBoiling::for_refrigerant(
                refrigerant,
                sat_mid.endpoints,
                self.diameter,
                self.mass_flux,
            )?;
            let heat_flux = q / self.internal_area;
            let (h_i, re_liquid) = boiling.evaluate(x_mid, heat_flux)?;
            let ua = (r_air + self.tube_resistance + (h_i * self.internal_area).recip()).recip();
            let contact = self
                .project
                .setup
                .dehumidifying
                .then(|| self.dehumidify(air_in, mid.temperature_k.0, h_i))
                .transpose()?;
            let proposed_heat = contact.as_ref().map_or_else(
                || -(-ua / capacity).exp_m1() * capacity * approach,
                |air| -air.heat_to_air_w - air.transfer.condensate_enthalpy_w,
            );

            let pure_gradient = |phase: thermocoil_core::model::SaturatedPhase| {
                let re = self.mass_flux * self.diameter / phase.transport.viscosity_pa_s;
                Ok::<f64, Error>(
                    churchill_darcy_in(re, roughness, envelope)? * dynamic_factor
                        / (phase.density_kg_m3 * self.diameter),
                )
            };
            let pressure = PressureLoss {
                friction_pa: self.cell_dx
                    * muller_steinhagen_heck_gradient(
                        x_mid,
                        pure_gradient(sat_mid.endpoints.liquid)?,
                        pure_gradient(sat_mid.endpoints.vapor)?,
                    ),
                bends_pa: bend_loss,
                acceleration_pa: 2.0
                    * dynamic_factor
                    * specific_volume_change(fluid_in.density_kg_m3, fluid_out.density_kg_m3),
            };
            let thermal_residual = q - proposed_heat;
            let momentum_residual = (pin - p_out.0) - pressure.total();
            if !thermal_residual.is_finite() || !momentum_residual.is_finite() {
                return Err(Error::Numerical(
                    "non-finite evaporation cell residual".into(),
                ));
            }
            let pressure_closed = close(momentum_residual, dp, p_tolerance);
            let heat_closed = close(thermal_residual, q, q_tolerance);
            if dp == p_limit && momentum_residual < 0.0 && heat_closed && !pressure_closed {
                return Err(Error::Unsupported(format!(
                    "Evaporation pressure loss would cross {:.0} kPa absolute.",
                    minimum_pressure / 1000.0
                )));
            }
            if pressure_closed
                && !heat_closed
                && ((q == q_max && thermal_residual < 0.0)
                    || (q == q_min && thermal_residual > 0.0))
            {
                return Err(quality_limit());
            }
            if pressure_closed && heat_closed {
                envelope.check(
                    SHAH_BOILING,
                    &[
                        Limit::scaled(
                            "internal heat flux",
                            "kW/m²",
                            0.001,
                            heat_flux,
                            flux_range.0,
                            flux_range.1,
                        ),
                        Limit::new(
                            "liquid superficial Reynolds number",
                            "",
                            re_liquid,
                            3_000.0,
                            f64::INFINITY,
                        ),
                    ],
                    || {
                        format!(
                            "Saturated boiling requires {:.1}–{:.1} kW/m² of internal heat flux and liquid superficial Reynolds number of at least 3000. Calculated {:.3} kW/m² and {re_liquid:.0}.",
                            flux_range.0 / 1000.0,
                            flux_range.1 / 1000.0,
                            heat_flux / 1000.0
                        )
                    },
                )?;
                if x_out <= x_in || p_out.0 >= pin {
                    return Err(Error::Unsupported(
                        "Evaporation requires increasing vapor quality and falling absolute pressure.".into(),
                    ));
                }
                let (air_enthalpy, humidity_ratio) = contact.as_ref().map_or(
                    (
                        air_in.enthalpy_j_kgda - q / self.air_mass,
                        air_in.humidity_ratio_kg_kgda,
                    ),
                    |air| (air.enthalpy_j_kgda, air.humidity_ratio),
                );
                let air_out =
                    self.air
                        .at_enthalpy(air_in.pressure_pa, air_enthalpy, humidity_ratio)?;
                let air_out_k = air_out.temperature_k.0;
                if air_out_k
                    <= warmest_fluid
                        .max(mid.temperature_k.0)
                        .max(fluid_out.temperature_k.0)
                {
                    return Err(Error::Unsupported(
                        "evaporation cell reached its local temperature pinch. Refine the axial mesh".into(),
                    ));
                }
                let r_air_fraction = ua * r_air;
                let surface_bound = tube_surface_temperature(
                    air_in.temperature_k.0.min(air_out_k),
                    coldest_fluid
                        .min(mid.temperature_k.0)
                        .min(fluid_out.temperature_k.0),
                    r_air_fraction,
                );
                let (heat_to_air, dry_ua, tube_surface_k, condensation) = if let Some(air) = contact
                {
                    (
                        air.heat_to_air_w,
                        air.dry_ua,
                        air.tube_surface_k,
                        Some(air.transfer),
                    )
                } else {
                    verify_dry_surface(air_in, surface_bound)?;
                    (
                        -q,
                        ua,
                        tube_surface_temperature(
                            midpoint(air_in.temperature_k.0, air_out_k),
                            mid.temperature_k.0,
                            r_air_fraction,
                        ),
                        None,
                    )
                };
                return Ok(CellRating {
                    fluid_out,
                    air_out,
                    q: heat_to_air,
                    ua: dry_ua,
                    pressure,
                    h_i,
                    reynolds: re_liquid,
                    prandtl: boiling.liquid_prandtl,
                    nusselt: h_i * self.diameter
                        / sat_mid.endpoints.liquid.transport.conductivity_w_mk,
                    friction: None,
                    tube_surface_k,
                    inventory: mid.density_kg_m3 * self.volume,
                    iteration,
                    momentum_residual,
                    thermal_residual: -thermal_residual,
                    airside_condensation: condensation,
                });
            }
            let relaxation = if iteration <= 4 { 0.85 } else { 0.60 };
            q -= relaxation * thermal_residual;
            dp = (dp - relaxation * momentum_residual).clamp(bend_loss, p_limit);
        }
        Err(Error::Numerical(format!(
            "evaporating cell did not converge within {} iterations",
            self.project.setup.iteration_limit
        )))
    }
}
