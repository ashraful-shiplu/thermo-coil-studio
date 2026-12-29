use thermocoil_core::{
    correlation::{
        condensing_port::{
            CondensingPortGeometry, KimMudawarPort, PORT_VAPOR_QUALITY_RANGE, check_vapor_quality,
        },
        extended_surface_tension,
    },
    model::{CondenserFluid, CondenserSaturation, FluidInput, FluidProperties, RatingModel},
};

use crate::{
    AirState, CellModel, CellRating, EnthalpyJKg, Error, FluidState, PressureLoss, PressurePa,
    Result, close, condenser::saturation_at, midpoint, port_condensation::zivi_momentum, positive,
    tube_surface_temperature, verify_dry_surface,
};

#[derive(Clone, Copy)]
pub(super) struct Mode {
    pub fluid: CondenserFluid,
    pub boiling: bool,
}

impl Mode {
    pub fn of(model: RatingModel) -> Option<Self> {
        model.microchannel_phase_fluid().map(|fluid| Self {
            fluid,
            boiling: model.microchannel_evaporator_fluid().is_some(),
        })
    }

    fn saturation(self, fluid: &dyn FluidProperties, p: PressurePa) -> Result<CondenserSaturation> {
        if self.boiling {
            crate::evaporator::path_saturation(fluid, self.fluid, p)
        } else {
            saturation_at(fluid, self.fluid, p)
        }
    }
}

pub(super) fn inlet(
    mode: Mode,
    fluid: &dyn FluidProperties,
    input: FluidInput,
) -> Result<FluidState> {
    match input {
        FluidInput::Pq {
            pressure_pa,
            molar_quality,
        } => {
            check_vapor_quality(molar_quality)?;
            mode.saturation(fluid, pressure_pa)?
                .at_quality(molar_quality)
        }
        FluidInput::Ph {
            pressure_pa,
            enthalpy_j_kg,
        } => state(fluid, mode, pressure_pa, enthalpy_j_kg),
        _ => Err(Error::Input(
            "A saturated microchannel requires pressure with quality or enthalpy.".into(),
        )),
    }
}

pub(super) fn state(
    fluid: &dyn FluidProperties,
    mode: Mode,
    pressure: PressurePa,
    enthalpy: EnthalpyJKg,
) -> Result<FluidState> {
    let sat = mode.saturation(fluid, pressure)?;
    let quality = sat.endpoints.quality_at_enthalpy(enthalpy);
    check_vapor_quality(quality)?;
    let mut state = sat.at_quality(quality)?;
    state.enthalpy_j_kg = enthalpy;
    Ok(state)
}

impl CellModel<'_> {
    pub(super) fn two_phase_port_cell(
        &self,
        mode: Mode,
        inlet: FluidState,
        air: AirState,
        pressure_tolerance: f64,
    ) -> Result<CellRating> {
        let tube = &self.project.active_microchannel()?.tube;
        let d = self.diameter;
        let aspect = tube.port_height_m.0.min(tube.port_width_m.0)
            / tube.port_height_m.0.max(tube.port_width_m.0);
        let geometry = CondensingPortGeometry::new(d, aspect, self.mass_flux)?;
        let pin = inlet.pressure_pa.0;
        let hin = inlet.enthalpy_j_kg.0;
        let xi = inlet
            .molar_quality
            .ok_or_else(|| Error::Property("Missing inlet vapor quality.".into()))?;
        let initial = mode.saturation(self.fluid, inlet.pressure_pa)?;
        let momentum_scale = self.mass_flux.powi(2);
        let (_, inlet_volume) = zivi_momentum(initial.endpoints, xi);
        let (min_p, max_p) = if mode.boiling {
            (900_000.0, 1_200_000.0)
        } else {
            mode.fluid.pressure_limits()
        };
        let capacity = self.air_mass * air.cp_j_kgda_k;
        positive("air thermal capacity", capacity)?;
        let air_resistance = self.air_conductance.recip();
        let mut q = 0.0;
        let mut dp = 0.0;
        for iteration in 1..=self.project.setup.iteration_limit {
            let pout = PressurePa((pin - dp).clamp(min_p, max_p));
            let (sat_out, sat_mid) = if pin == pout.0 {
                (initial, initial)
            } else {
                (
                    mode.saturation(self.fluid, pout)?,
                    mode.saturation(self.fluid, PressurePa(midpoint(pin, pout.0)))?,
                )
            };
            let hout = EnthalpyJKg(hin - q / self.fluid_mass);
            let quality = sat_out.endpoints.quality_at_enthalpy(hout);
            let mid_quality = sat_mid
                .endpoints
                .quality_at_enthalpy(EnthalpyJKg(midpoint(hin, hout.0)));
            let trial_quality = mid_quality.clamp(
                *PORT_VAPOR_QUALITY_RANGE.start(),
                *PORT_VAPOR_QUALITY_RANGE.end(),
            );
            let transport = KimMudawarPort::for_geometry(
                sat_mid.endpoints,
                geometry,
                extended_surface_tension(mode.fluid, sat_mid.endpoints.temperature_k.0)?,
            )?;
            let heat_flux = -q / self.internal_area;
            let (film, friction_gradient, reynolds, dryout) = if mode.boiling {
                let local = transport.evaluate_boiling(trial_quality, heat_flux.max(0.0))?;
                (
                    local.film_w_m2k,
                    local.friction_gradient_pa_m,
                    local.liquid_reynolds,
                    Some(local.dryout_quality),
                )
            } else {
                let local = transport.evaluate(trial_quality)?;
                (
                    local.film_w_m2k,
                    local.friction_gradient_pa_m,
                    local.liquid_reynolds,
                    None,
                )
            };
            let refrigerant_temperature =
                sat_mid.endpoints.temperature_k.0 + trial_quality * sat_mid.glide_k();
            let driving_temperature = refrigerant_temperature - air.temperature_k.0;
            if (mode.boiling && driving_temperature >= 0.0)
                || (!mode.boiling && driving_temperature <= 0.0)
            {
                return Err(Error::Unsupported("The local temperature difference reverses the selected phase-change direction.".into()));
            }
            let ua = (air_resistance + self.tube_resistance + (film * self.internal_area).recip())
                .recip();
            let wet_contact = self
                .project
                .setup
                .dehumidifying
                .then(|| self.dehumidify(air, refrigerant_temperature, film))
                .transpose()?;
            let proposed = wet_contact.as_ref().map_or_else(
                || -(-ua / capacity).exp_m1() * capacity * driving_temperature,
                |contact| contact.heat_to_air_w + contact.transfer.condensate_enthalpy_w,
            );
            let (_, outlet_volume) = zivi_momentum(sat_out.endpoints, quality.clamp(0.0, 1.0));
            let pressure = PressureLoss {
                friction_pa: friction_gradient * self.cell_dx,
                bends_pa: 0.0,
                acceleration_pa: momentum_scale * (outlet_volume - inlet_volume),
            };
            let dq = q - proposed;
            let dp_residual = (pin - pout.0) - pressure.total();
            if !dq.is_finite() || !dp_residual.is_finite() {
                return Err(Error::Numerical(
                    "Nonfinite two-phase microchannel residual.".into(),
                ));
            }
            if close(dq, q, 1e-7) && close(dp_residual, dp, pressure_tolerance) {
                check_vapor_quality(quality)?;
                check_vapor_quality(mid_quality)?;
                if let Some(dryout) = dryout {
                    if !(5_000.0..=35_000.0).contains(&heat_flux) {
                        return Err(Error::Unsupported(format!(
                            "Microchannel boiling requires wall heat flux of 5–35 kW/m². Calculated {:.3} kW/m².",
                            heat_flux / 1000.0
                        )));
                    }
                    if xi.max(mid_quality).max(quality) >= dryout {
                        return Err(Error::Unsupported(format!(
                            "The microchannel reaches predicted dryout at vapor quality {dryout:.4}."
                        )));
                    }
                }
                let mut fluid_out = sat_out.at_quality(quality)?;
                fluid_out.enthalpy_j_kg = hout;
                let (h, w) = wet_contact.as_ref().map_or(
                    (
                        air.enthalpy_j_kgda + q / self.air_mass,
                        air.humidity_ratio_kg_kgda,
                    ),
                    |contact| (contact.enthalpy_j_kgda, contact.humidity_ratio),
                );
                let air_out = self.air.at_enthalpy(air.pressure_pa, h, w)?;
                let coldest_fluid = inlet
                    .temperature_k
                    .0
                    .min(refrigerant_temperature)
                    .min(fluid_out.temperature_k.0);
                let warmest_fluid = inlet
                    .temperature_k
                    .0
                    .max(refrigerant_temperature)
                    .max(fluid_out.temperature_k.0);
                if let Some(contact) = &wet_contact
                    && let Some(surfaces) = contact.louver_surface_k
                {
                    crate::louver::verify_fully_wet(
                        self,
                        [air, air_out],
                        surfaces,
                        contact.transfer.wet_contact_fraction,
                    )?;
                }
                if (mode.boiling && air_out.temperature_k.0 <= warmest_fluid)
                    || (!mode.boiling && air_out.temperature_k.0 >= coldest_fluid)
                {
                    return Err(Error::Unsupported(
                        "The microchannel reached a local temperature pinch.".into(),
                    ));
                }
                if wet_contact.is_none() {
                    verify_dry_surface(
                        air,
                        tube_surface_temperature(
                            air.temperature_k.0.min(air_out.temperature_k.0),
                            coldest_fluid,
                            ua * air_resistance,
                        ),
                    )?;
                }
                let liquid = sat_mid.endpoints.liquid;
                let vapor = sat_mid.endpoints.vapor;
                let (alpha, _) = zivi_momentum(sat_mid.endpoints, mid_quality);
                return Ok(CellRating {
                    fluid_out,
                    air_out,
                    q: wet_contact
                        .as_ref()
                        .map_or(q, |contact| contact.heat_to_air_w),
                    ua: wet_contact.as_ref().map_or(ua, |contact| contact.dry_ua),
                    pressure,
                    h_i: film,
                    reynolds,
                    prandtl: liquid.transport.prandtl(),
                    nusselt: film * d / liquid.transport.conductivity_w_mk,
                    friction: None,
                    tube_surface_k: wet_contact.as_ref().map_or_else(
                        || {
                            tube_surface_temperature(
                                midpoint(air.temperature_k.0, air_out.temperature_k.0),
                                refrigerant_temperature,
                                ua * air_resistance,
                            )
                        },
                        |contact| contact.tube_surface_k,
                    ),
                    inventory: self.volume
                        * (alpha * vapor.density_kg_m3 + (1.0 - alpha) * liquid.density_kg_m3),
                    iteration,
                    momentum_residual: dp_residual,
                    thermal_residual: dq,
                    airside_condensation: wet_contact.map(|contact| contact.transfer),
                });
            }
            if (pout.0 == min_p && dp_residual < -pressure_tolerance)
                || (pout.0 == max_p && dp_residual > pressure_tolerance)
            {
                return Err(Error::Unsupported(
                    "Microchannel momentum balance leaves the absolute saturation-pressure range."
                        .into(),
                ));
            }
            q -= 0.8 * dq;
            dp -= 0.8 * dp_residual;
        }
        Err(Error::Numerical(
            "Two-phase microchannel cell did not converge. Refine the axial mesh.".into(),
        ))
    }
}
