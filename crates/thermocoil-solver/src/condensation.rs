use thermocoil_core::{
    correlation::{ShahRegimeI, churchill_darcy, muller_steinhagen_heck_gradient},
    model::R134aSaturation,
    units::PressurePa,
};

use super::{
    AirState, CellModel, CellRating, EnthalpyJKg, Error, FluidState, PressureLoss, Result, close,
    midpoint, positive, specific_volume_change, tube_surface_temperature, verify_dry_surface,
};

pub const MODEL_VERSION: &str = "dry-r134a-condensation/2";

pub fn saturation_at(
    fluid: &dyn thermocoil_core::model::FluidProperties,
    pressure: PressurePa,
) -> Result<R134aSaturation> {
    if !(600_000.0..=1_400_000.0).contains(&pressure.0) {
        return Err(Error::Unsupported(format!(
            "dry R134a condensation requires 600–1400 kPa absolute, calculated {:.3} kPa",
            pressure.kpa_absolute()
        )));
    }
    fluid.r134a_saturation(pressure)?.validate(pressure)
}

fn quality_for_trial(sat: R134aSaturation, enthalpy: f64) -> Result<f64> {
    let quality = sat.quality_at_enthalpy(EnthalpyJKg(enthalpy));
    // Permit roundoff at a bracket endpoint, but do not extrapolate phase properties.
    if !(-1e-12..=1.0 + 1e-12).contains(&quality) {
        return Err(Error::Unsupported(
            "cell reached the R134a saturation boundary. Phase-transition cells are unavailable"
                .into(),
        ));
    }
    Ok(quality.clamp(0.0, 1.0))
}

impl CellModel<'_> {
    pub(super) fn condense_cell(
        &self,
        fluid_in: FluidState,
        air_in: AirState,
        bend: bool,
    ) -> Result<CellRating> {
        let mass = self.fluid_mass;
        let pin = fluid_in.pressure_pa.0;
        let hin = fluid_in.enthalpy_j_kg.0;
        let inlet_quality = fluid_in
            .molar_quality
            .ok_or_else(|| Error::Property("missing pure R134a inlet quality".into()))?;
        let w = air_in.humidity_ratio_kg_kgda;
        let p_air = air_in.pressure_pa;
        let dynamic_factor = self.mass_flux.powi(2) / 2.0;
        let bend_loss = if bend {
            self.bend_k * dynamic_factor / fluid_in.density_kg_m3
        } else {
            0.0
        };
        let straight_inlet = pin - bend_loss;
        if bend_loss != 0.0 {
            let bend_sat = saturation_at(self.fluid, PressurePa(straight_inlet))?;
            quality_for_trial(bend_sat, hin)?;
        }
        let r_air = self.air_conductance.recip();
        let roughness = self.project.geometry.roughness_m.0 / self.diameter;
        // Allocate a fixed whole-coil absolute allowance across cells so refinement
        // does not enlarge the accepted cumulative cell imbalance.
        let (q_absolute, p_absolute) = self.cell_tolerances(mass * hin, pin);
        let mut q = 0.0_f64;
        let mut dp = bend_loss;
        for iteration in 1..=self.project.setup.iteration_limit {
            let sat_mid =
                saturation_at(self.fluid, PressurePa(midpoint(straight_inlet, pin - dp)))?;
            let sat_out = saturation_at(self.fluid, PressurePa(pin - dp))?;
            let film = ShahRegimeI::from_saturation(sat_mid, self.diameter, self.mass_flux)?;
            let approach = sat_mid.temperature_k.0 - air_in.temperature_k.0;
            if approach <= 0.0 {
                return Err(Error::Unsupported("R134a saturation temperature must exceed the local inlet air temperature for condensation".into()));
            }

            // Both midpoint and outlet enthalpies must remain between saturation endpoints.
            let q_min = (mass * (hin - sat_out.vapor.enthalpy_j_kg.0))
                .max(2.0 * mass * (hin - sat_mid.vapor.enthalpy_j_kg.0))
                .max(0.0);
            let q_max = (mass * (hin - sat_out.liquid.enthalpy_j_kg.0))
                .min(2.0 * mass * (hin - sat_mid.liquid.enthalpy_j_kg.0));
            if q_max <= q_min {
                return Err(Error::Unsupported(
                    "no positive-duty in-dome interval remains in the condensing cell".into(),
                ));
            }
            q = q.clamp(q_min, q_max);
            let h_out = hin - q / mass;
            let x_mid = quality_for_trial(sat_mid, hin - q / (2.0 * mass))?;
            let x_out = quality_for_trial(sat_out, h_out)?;
            let mut fluid_out = sat_out.at_quality(x_out)?;
            fluid_out.enthalpy_j_kg = EnthalpyJKg(h_out);
            let fluid_mid = sat_mid.at_quality(x_mid)?;
            let air_mid = self.air.at_enthalpy(
                p_air,
                air_in.enthalpy_j_kgda + q / (2.0 * self.air_mass),
                w,
            )?;
            positive("air specific heat", air_mid.cp_j_kgda_k)?;
            let h_i = film.trial_film_coefficient(x_mid);
            let ua = (r_air + self.tube_resistance + (h_i * self.internal_area).recip()).recip();
            let capacity = self.air_mass * air_mid.cp_j_kgda_k;
            let proposed_heat = -(-ua / capacity).exp_m1() * capacity * approach;

            let all_phase_gradient =
                |transport: thermocoil_core::model::SaturatedPhase| -> Result<f64> {
                    let re = self.mass_flux * self.diameter / transport.transport.viscosity_pa_s;
                    Ok(churchill_darcy(re, roughness)? * dynamic_factor
                        / (transport.density_kg_m3 * self.diameter))
                };
            let gradient = muller_steinhagen_heck_gradient(
                x_mid,
                all_phase_gradient(sat_mid.liquid)?,
                all_phase_gradient(sat_mid.vapor)?,
            );
            let pressure = PressureLoss {
                friction_pa: gradient * self.cell_dx,
                bends_pa: bend_loss,
                acceleration_pa: 2.0
                    * dynamic_factor
                    * specific_volume_change(fluid_in.density_kg_m3, fluid_out.density_kg_m3),
            };
            let thermal_residual = q - proposed_heat;
            let momentum_residual = dp - pressure.total();
            if !thermal_residual.is_finite() || !momentum_residual.is_finite() {
                return Err(Error::Numerical(
                    "non-finite condensation cell residual".into(),
                ));
            }
            if close(momentum_residual, dp, p_absolute) {
                if (q == q_min && proposed_heat < q_min && !close(thermal_residual, q, q_absolute))
                    || (q == q_max
                        && proposed_heat > q_max
                        && !close(thermal_residual, q, q_absolute))
                {
                    return Err(Error::Unsupported("thermal duty would cross an R134a saturation boundary. Phase-transition cells are unavailable".into()));
                }
                if close(thermal_residual, q, q_absolute) {
                    if !film.is_regime_i(x_mid) {
                        return Err(Error::Unsupported(format!(
                            "Shah horizontal Regime I applicability exceeded at midpoint quality {x_mid:.5}"
                        )));
                    }
                    if !(0.0 < x_out && x_out < 1.0) || x_out >= inlet_quality {
                        return Err(Error::Unsupported(
                            "cell outlet must remain inside the dome and show net condensation"
                                .into(),
                        ));
                    }
                    let air_out = self.air.at_enthalpy(
                        p_air,
                        air_in.enthalpy_j_kgda + q / self.air_mass,
                        w,
                    )?;
                    let r_air_fraction = ua * r_air;
                    let surface_bound = tube_surface_temperature(
                        air_in.temperature_k.0.min(air_out.temperature_k.0),
                        fluid_in
                            .temperature_k
                            .0
                            .min(fluid_out.temperature_k.0)
                            .min(sat_mid.temperature_k.0),
                        r_air_fraction,
                    );
                    verify_dry_surface(air_in, surface_bound)?;
                    return Ok(CellRating {
                        fluid_out,
                        air_out,
                        q,
                        ua,
                        pressure,
                        h_i,
                        reynolds: film.liquid_only_reynolds,
                        prandtl: film.liquid_prandtl,
                        nusselt: h_i * self.diameter / sat_mid.liquid.transport.conductivity_w_mk,
                        friction: None,
                        tube_surface_k: tube_surface_temperature(
                            air_mid.temperature_k.0,
                            sat_mid.temperature_k.0,
                            r_air_fraction,
                        ),
                        inventory: fluid_mid.density_kg_m3 * self.volume,
                        iteration,
                        momentum_residual,
                        thermal_residual,
                        airside_condensation: None,
                    });
                }
            }
            let relaxation = if iteration <= 4 { 0.85 } else { 0.60 };
            q -= relaxation * thermal_residual;
            dp -= relaxation * momentum_residual;
        }
        Err(Error::Numerical(format!(
            "condensing cell did not converge within {} iterations",
            self.project.setup.iteration_limit
        )))
    }
}
