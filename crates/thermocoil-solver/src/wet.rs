use std::cell::Cell;

use serde::{Deserialize, Serialize};
use thermocoil_core::{
    model::{AirThermalState, AirsideModel, LiquidWaterInterface},
    units::TemperatureK,
};

use super::{
    AirProperties, AirState, CellModel, CellRating, Error, FluidState, Phase, PressureLoss,
    PressurePa, Result, close, midpoint, positive,
};

use crate::wet_fin::{FinBoundary, PlateFin, RADIAL_NODES, SurfaceTransfer};

pub const MODEL_VERSION: &str = "wet-chilled-water-inline/1";
pub const PLATE_FIN_MODEL_VERSION: &str = "wet-chilled-water-plate-fin/1";
const MIN_LIQUID_K: f64 = 273.16;
const MAX_LIQUID_K: f64 = 333.15;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct AirsideCondensation {
    pub wet_contact_fraction: f64,
    pub condensate_kg_s: f64,
    pub condensate_enthalpy_w: f64,
    pub sensible_heat_to_air_w: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fin: Option<FinPerformance>,
}

impl AirsideCondensation {
    pub(super) fn scaled(mut self, fraction: f64) -> Self {
        self.condensate_kg_s *= fraction;
        self.condensate_enthalpy_w *= fraction;
        self.sensible_heat_to_air_w *= fraction;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct FinPerformance {
    pub wet_area_fraction: f64,
    pub efficiency: f64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct AirsideCondensationBalance {
    #[serde(flatten)]
    pub transfer: AirsideCondensation,
    pub coolant_heat_gain_w: f64,
    pub moisture_residual_kg_s: f64,
}

pub(super) fn validate_coolant(state: FluidState) -> Result<()> {
    if state.phase != Phase::Liquid
        || !(MIN_LIQUID_K..=MAX_LIQUID_K).contains(&state.temperature_k.0)
    {
        return Err(Error::Unsupported(
            "wet chilled-water rating requires liquid water from 0.01 to 60 °C".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct ContactState {
    h: f64,
    w: f64,
    drain_h: f64,
    sensible: f64,
    wall_integral: f64,
    fin_wet_integral: f64,
    fin_heat: f64,
    isothermal_fin_heat: f64,
}

impl ContactState {
    fn advance(self, derivative: Self, dt: f64) -> Self {
        Self {
            h: self.h + dt * derivative.h,
            w: self.w + dt * derivative.w,
            drain_h: self.drain_h + dt * derivative.drain_h,
            sensible: self.sensible + dt * derivative.sensible,
            wall_integral: self.wall_integral + dt * derivative.wall_integral,
            fin_wet_integral: self.fin_wet_integral + dt * derivative.fin_wet_integral,
            fin_heat: self.fin_heat + dt * derivative.fin_heat,
            isothermal_fin_heat: self.isothermal_fin_heat + dt * derivative.isothermal_fin_heat,
        }
    }

    fn integration_error(self, other: Self, step: f64, plate_fin: bool) -> f64 {
        let scale = step.max(0.1).recip();
        let transport_tolerance = if plate_fin { 100.0 } else { 1.0 };
        [
            (self.h - other.h).abs() / (1e-5 * transport_tolerance),
            (self.w - other.w).abs() / (1e-11 * transport_tolerance),
            (self.drain_h - other.drain_h).abs() / (1e-5 * transport_tolerance),
            (self.sensible - other.sensible).abs() / (1e-5 * transport_tolerance),
            (self.wall_integral - other.wall_integral).abs() / (1e-7 * transport_tolerance),
            (self.fin_wet_integral - other.fin_wet_integral).abs() / 1e-4,
            (self.fin_heat - other.fin_heat).abs() / 1e-3,
            (self.isothermal_fin_heat - other.isothermal_fin_heat).abs() / 1e-3,
        ]
        .into_iter()
        .fold(0.0_f64, f64::max)
            * scale
    }
}

#[derive(Clone, Copy)]
struct WallFlux {
    temperature_k: f64,
    vapor_rate: f64,
    sensible_w: f64,
    phase: LiquidWaterInterface,
}

struct Contact<'a> {
    air: &'a dyn AirProperties,
    pressure: PressurePa,
    air_mass: f64,
    air_conductance: f64,
    inside_resistance: f64,
    coolant_k: f64,
    plate_fin: Option<&'a PlateFin>,
    lewis_factor: f64,
    mass_conductance: Option<f64>,
    fin_profile: Cell<Option<[f64; RADIAL_NODES]>>,
}

impl Contact<'_> {
    fn ua(&self) -> f64 {
        (self.inside_resistance + self.air_conductance.recip()).recip()
    }

    fn dry_wall(&self, air_k: f64) -> f64 {
        self.coolant_k + (air_k - self.coolant_k) * self.ua() * self.inside_resistance
    }

    fn flux(&self, air_k: f64, w: f64, k_mass: f64, wall_k: f64) -> Result<WallFlux> {
        let phase = self
            .air
            .liquid_water_interface(self.pressure, TemperatureK(wall_k))?;
        Ok(WallFlux {
            temperature_k: wall_k,
            vapor_rate: k_mass * (w - phase.saturation_humidity_ratio).max(0.0),
            sensible_w: self.air_conductance * (air_k - wall_k),
            phase,
        })
    }

    fn wall_residual(&self, flux: WallFlux, dry_wall_k: f64) -> f64 {
        let latent_heat = flux.phase.vapor_enthalpy_j_kg - flux.phase.liquid_enthalpy_j_kg;
        // Express the energy balance in K, referenced to the exact dry root.
        flux.temperature_k
            - dry_wall_k
            - flux.vapor_rate * latent_heat * self.inside_resistance
                / (1.0 + self.air_conductance * self.inside_resistance)
    }

    fn interface(
        &self,
        air_k: f64,
        w: f64,
        cp: f64,
        bulk_saturation: LiquidWaterInterface,
    ) -> Result<WallFlux> {
        let dry_wall = self.dry_wall(air_k);
        let k_mass = self
            .mass_conductance
            .unwrap_or_else(|| (self.air_conductance / cp) / self.lewis_factor);
        let dry = self.flux(air_k, w, k_mass, dry_wall)?;
        if dry.vapor_rate == 0.0 || self.inside_resistance == 0.0 {
            return Ok(dry);
        }
        let (mut lo, mut hi) = (dry_wall, air_k);
        let mut f_lo = self.wall_residual(dry, dry_wall);
        let mut f_hi = self.wall_residual(
            WallFlux {
                temperature_k: air_k,
                vapor_rate: k_mass * (w - bulk_saturation.saturation_humidity_ratio).max(0.0),
                sensible_w: 0.0,
                phase: bulk_saturation,
            },
            dry_wall,
        );
        if f_hi <= 0.0 {
            return Err(Error::Unsupported(
                "wet contact reached a supersaturated bulk air state".into(),
            ));
        }
        let mut last_high = None;
        for _ in 0..40 {
            let weight = -f_lo / (f_hi - f_lo);
            let mut wall = lo + (hi - lo) * weight;
            if wall <= lo || wall >= hi {
                wall = midpoint(lo, hi);
            }
            let flux = self.flux(air_k, w, k_mass, wall)?;
            let residual = self.wall_residual(flux, dry_wall);
            if residual.abs() <= 1e-9 {
                return Ok(flux);
            }
            let high = residual > 0.0;
            if high {
                hi = wall;
                f_hi = residual;
                if last_high == Some(high) {
                    f_lo *= 0.5;
                }
            } else {
                lo = wall;
                f_lo = residual;
                if last_high == Some(high) {
                    f_hi *= 0.5;
                }
            }
            last_high = Some(high);
        }
        Err(Error::Numerical(
            "wet air–water interface energy balance did not converge".into(),
        ))
    }

    fn bulk_air(
        &self,
        state: ContactState,
    ) -> Result<Option<(AirThermalState, LiquidWaterInterface)>> {
        if state.w < 0.0 {
            return Ok(None);
        }
        let bulk = self
            .air
            .thermal_at_enthalpy(self.pressure, state.h, state.w)?;
        let bulk_saturation = self
            .air
            .liquid_water_interface(self.pressure, bulk.temperature_k)?;
        if state.w > bulk_saturation.saturation_humidity_ratio * (1.0 + 1e-9) {
            return Ok(None);
        }
        Ok(Some((bulk, bulk_saturation)))
    }

    fn derivative(&self, state: ContactState) -> Result<Option<ContactState>> {
        let Some((bulk, bulk_saturation)) = self.bulk_air(state)? else {
            return Ok(None);
        };
        let flux = if let Some(fin) = self.plate_fin {
            fin.surface(
                FinBoundary {
                    air_k: bulk.temperature_k.0,
                    humidity_ratio: state.w,
                    cp: bulk.cp_j_kgda_k,
                    lewis_factor: self.lewis_factor,
                    coolant_k: self.coolant_k,
                    resistance: self.inside_resistance,
                    dry_base_k: self.dry_wall(bulk.temperature_k.0),
                },
                &self.fin_profile,
            )?
        } else {
            let wall = self.interface(
                bulk.temperature_k.0,
                state.w,
                bulk.cp_j_kgda_k,
                bulk_saturation,
            )?;
            SurfaceTransfer {
                base_k: wall.temperature_k,
                sensible_w: wall.sensible_w,
                condensate_kg_s: wall.vapor_rate,
                vapor_enthalpy_w: wall.vapor_rate * wall.phase.vapor_enthalpy_j_kg,
                drain_enthalpy_w: wall.vapor_rate * wall.phase.liquid_enthalpy_j_kg,
                ..SurfaceTransfer::default()
            }
        };
        Ok(Some(ContactState {
            h: -(flux.sensible_w + flux.vapor_enthalpy_w) / self.air_mass,
            w: -flux.condensate_kg_s / self.air_mass,
            drain_h: flux.drain_enthalpy_w / self.air_mass,
            sensible: flux.sensible_w / self.air_mass,
            wall_integral: flux.base_k,
            fin_wet_integral: flux.fin_wet_fraction,
            fin_heat: flux.fin_heat_w / self.air_mass,
            isothermal_fin_heat: flux.isothermal_fin_heat_w / self.air_mass,
        }))
    }

    fn rk4(
        &self,
        state: ContactState,
        k1: ContactState,
        step: f64,
    ) -> Result<Option<ContactState>> {
        let Some(k2) = self.derivative(state.advance(k1, step * 0.5))? else {
            return Ok(None);
        };
        let Some(k3) = self.derivative(state.advance(k2, step * 0.5))? else {
            return Ok(None);
        };
        let Some(k4) = self.derivative(state.advance(k3, step))? else {
            return Ok(None);
        };
        Ok(Some(
            state
                .advance(k1, step / 6.0)
                .advance(k2, step / 3.0)
                .advance(k3, step / 3.0)
                .advance(k4, step / 6.0),
        ))
    }

    fn doubled_step(
        &self,
        state: ContactState,
        start: ContactState,
        step: f64,
    ) -> Result<Option<(ContactState, f64)>> {
        let Some(coarse) = self.rk4(state, start, step)? else {
            return Ok(None);
        };
        let Some(half) = self.rk4(state, start, step * 0.5)? else {
            return Ok(None);
        };
        let Some(half_start) = self.derivative(half)? else {
            return Ok(None);
        };
        let Some(fine) = self.rk4(half, half_start, step * 0.5)? else {
            return Ok(None);
        };
        Ok(Some((
            fine,
            fine.integration_error(coarse, step, self.plate_fin.is_some()),
        )))
    }

    fn integrate_wet(
        &self,
        mut state: ContactState,
        mut remaining: f64,
        cp: f64,
    ) -> Result<ContactState> {
        let air_conductance = self
            .plate_fin
            .map_or(self.air_conductance, PlateFin::isothermal_conductance);
        let max_step = 0.25 * self.air_mass * cp / air_conductance;
        let mut step = max_step.min(remaining);
        let initial = |state| {
            self.derivative(state)?.ok_or_else(|| {
            Error::Unsupported("wet contact reached a supersaturated bulk air state. Fog requires a separate model".into())
        })
        };
        let mut start = initial(state)?;
        for _ in 0..512 {
            let last_step = remaining - step <= f64::EPSILON;
            if let Some((fine, error)) = self.doubled_step(state, start, step)?
                && error <= 1.0
            {
                // An RK stage is not the weighted endpoint. Verify the latter
                // before accepting it, including the last step in the cell.
                if last_step {
                    if self.bulk_air(fine)?.is_some() {
                        return Ok(fine);
                    }
                } else if let Some(next) = self.derivative(fine)? {
                    state = fine;
                    remaining -= step;
                    start = next;
                    if error < 0.05 {
                        step = (2.0 * step).min(max_step);
                    }
                    step = step.min(remaining);
                    continue;
                }
            }
            step *= 0.5;
            if step <= 1e-10 {
                return Err(Error::Unsupported(
                    "wet contact cannot continue within the single-vapor air domain".into(),
                ));
            }
        }
        Err(Error::Numerical(
            "wet airside integration exhausted its error-controlled steps".into(),
        ))
    }

    fn solve(&self, inlet: AirState) -> Result<(ContactState, f64)> {
        let cp = inlet.cp_j_kgda_k;
        let t_in = inlet.temperature_k.0;
        positive("air heat capacity", cp)?;
        let ntu = self.ua() / (self.air_mass * cp);
        positive("dry air contact NTU", ntu)?;
        let wall_approach = (t_in - self.coolant_k) * self.ua() * self.inside_resistance;
        let wall_in = self.coolant_k + wall_approach;
        let wall_drop = wall_approach * -(-ntu).exp_m1();
        let dry_fraction = match inlet.dew_point_k {
            Some(dew) if dew.0 > wall_in => 0.0,
            Some(dew) if wall_drop > 0.0 && wall_in - dew.0 < wall_drop => {
                // On the dry portion humidity is constant. The exponential
                // dry solution locates the first equality T_wall = T_dew.
                let fractional_wall_drop = (dew.0 - wall_in) / wall_approach;
                (-fractional_wall_drop.ln_1p() / ntu).clamp(0.0, 1.0)
            }
            _ => 1.0,
        };
        let factor = -(-ntu * dry_fraction).exp_m1();
        let dry_sensible = cp * (t_in - self.coolant_k) * factor;
        let dry_fin_heat = self
            .plate_fin
            .map_or(0.0, |fin| dry_sensible * fin.dry_fin_share());
        let mut state = ContactState {
            h: inlet.enthalpy_j_kgda - dry_sensible,
            w: inlet.humidity_ratio_kg_kgda,
            sensible: dry_sensible,
            drain_h: 0.0,
            wall_integral: self.coolant_k * dry_fraction + wall_approach * (factor / ntu),
            fin_heat: dry_fin_heat,
            isothermal_fin_heat: self
                .plate_fin
                .map_or(0.0, |fin| dry_fin_heat / fin.dry_efficiency()),
            ..ContactState::default()
        };
        let wet_fraction = 1.0 - dry_fraction;
        if wet_fraction > 0.0 {
            state = self.integrate_wet(state, wet_fraction, cp)?;
        }
        Ok((state, wet_fraction))
    }
}

pub(super) struct WetAirContact {
    pub enthalpy_j_kgda: f64,
    pub humidity_ratio: f64,
    pub heat_to_air_w: f64,
    pub tube_surface_k: f64,
    pub dry_ua: f64,
    pub louver_surface_k: Option<[f64; 2]>,
    pub transfer: AirsideCondensation,
}

impl CellModel<'_> {
    pub(super) fn dehumidify(
        &self,
        air: AirState,
        fluid_temperature_k: f64,
        internal_film: f64,
    ) -> Result<WetAirContact> {
        let setup = &self.project.setup;
        let characterized = self.characterized_wet_mass_conductance.is_some();
        let wet_louver = setup.airside_model == AirsideModel::KimBullardLouverWet;
        let water_film = if wet_louver {
            crate::louver::WATER_FILM_RESISTANCE_M2K_W * self.air_film / self.air_conductance
        } else {
            0.0
        };
        let area = std::f64::consts::PI * self.project.geometry.outside_diameter_m.0 * self.cell_dx;
        let fouling = if characterized || wet_louver {
            0.0
        } else {
            setup.air_fouling_m2k_w / area
        };
        let contact = Contact {
            air: self.air,
            pressure: air.pressure_pa,
            air_mass: self.air_mass,
            air_conductance: self.plate_fin.as_ref().map_or_else(
                || {
                    if characterized || wet_louver {
                        self.air_conductance
                    } else {
                        self.air_film * area
                    }
                },
                PlateFin::dry_conductance,
            ),
            inside_resistance: self.tube_resistance
                + (internal_film * self.internal_area).recip()
                + (fouling + water_film),
            coolant_k: fluid_temperature_k,
            plate_fin: self.plate_fin.as_ref(),
            lewis_factor: setup.wet_lewis_factor(),
            mass_conductance: self.characterized_wet_mass_conductance,
            fin_profile: Cell::default(),
        };
        let (exit, tube_wet_fraction) = contact.solve(air)?;
        let louver_surface_k = if wet_louver {
            let local_surface = |t, w, cp| -> Result<f64> {
                let bulk = self
                    .air
                    .liquid_water_interface(air.pressure_pa, TemperatureK(t))?;
                Ok(contact.interface(t, w, cp, bulk)?.temperature_k)
            };
            let outlet = self
                .air
                .thermal_at_enthalpy(air.pressure_pa, exit.h, exit.w)?;
            Some([
                local_surface(
                    air.temperature_k.0,
                    air.humidity_ratio_kg_kgda,
                    air.cp_j_kgda_k,
                )?,
                local_surface(outlet.temperature_k.0, exit.w, outlet.cp_j_kgda_k)?,
            ])
        } else {
            None
        };
        let fin = contact.plate_fin.map(|fin| FinPerformance {
            wet_area_fraction: exit.fin_wet_integral.clamp(0.0, 1.0),
            efficiency: if exit.isothermal_fin_heat.abs() > 1e-9 {
                (exit.fin_heat / exit.isothermal_fin_heat).clamp(0.0, 1.0)
            } else {
                fin.dry_efficiency()
            },
        });
        let wet_fraction = contact.plate_fin.map_or(tube_wet_fraction, |fins| {
            let tube_share = fins.tube_area_fraction();
            tube_wet_fraction * tube_share
                + exit.fin_wet_integral.clamp(0.0, 1.0) * (1.0 - tube_share)
        });
        Ok(WetAirContact {
            enthalpy_j_kgda: exit.h,
            humidity_ratio: exit.w,
            heat_to_air_w: self.air_mass * (exit.h - air.enthalpy_j_kgda),
            tube_surface_k: exit.wall_integral,
            dry_ua: contact.ua(),
            louver_surface_k,
            transfer: AirsideCondensation {
                wet_contact_fraction: wet_fraction,
                condensate_kg_s: self.air_mass * (air.humidity_ratio_kg_kgda - exit.w),
                condensate_enthalpy_w: self.air_mass * exit.drain_h,
                sensible_heat_to_air_w: -self.air_mass * exit.sensible,
                fin,
            },
        })
    }

    pub(super) fn rate_wet_cell(
        &self,
        fluid: FluidState,
        air: AirState,
        bend: bool,
    ) -> Result<CellRating> {
        let setup = &self.project.setup;
        let mass = self.fluid_mass;
        let pin = fluid.pressure_pa.0;
        let hin = fluid.enthalpy_j_kg.0;
        let g2 = self.mass_flux.powi(2);
        let bend_loss = if bend {
            self.bend_k * g2 / (2.0 * fluid.density_kg_m3)
        } else {
            0.0
        };
        let mut coolant_heat = 0.0;
        let mut dp = bend_loss;
        let mut previous_heat_residual: Option<(f64, f64)> = None;
        let (abs_heat, abs_dp) = self.cell_tolerances(mass * hin, pin);
        for iteration in 1..=setup.iteration_limit {
            let out = self.outlet_fluid(pin - dp, hin + coolant_heat / mass, fluid.phase)?;
            let mid = self.outlet_fluid(
                midpoint(pin - bend_loss, pin - dp),
                hin + coolant_heat / (2.0 * mass),
                fluid.phase,
            )?;
            validate_coolant(out)?;
            validate_coolant(mid)?;
            let film = self.single_phase_film(mid)?;
            let contact = self.dehumidify(air, mid.temperature_k.0, film.coefficient)?;
            let heat_to_air = contact.heat_to_air_w;
            let transfer = contact.transfer;
            let pressure = PressureLoss {
                friction_pa: film.darcy * self.cell_dx / self.diameter * g2
                    / (2.0 * mid.density_kg_m3),
                bends_pa: bend_loss,
                acceleration_pa: g2
                    * super::specific_volume_change(fluid.density_kg_m3, out.density_kg_m3),
            };
            let thermal_residual = coolant_heat + heat_to_air + transfer.condensate_enthalpy_w;
            let momentum_residual = dp - pressure.total();
            if !thermal_residual.is_finite() || !momentum_residual.is_finite() {
                return Err(Error::Numerical(
                    "non-finite wet chilled-water cell residual".into(),
                ));
            }
            if close(thermal_residual, coolant_heat, abs_heat)
                && close(momentum_residual, dp, abs_dp)
            {
                if setup.airside_model == super::AirsideModel::WangWet
                    && transfer.wet_contact_fraction < 1.0 - 1e-8
                {
                    return Err(Error::Unsupported(format!(
                        "Wang wet airside correlation requires fully wet contact (calculated {:.3}% wet). Select a prescribed film or an applicable partly wet airside model",
                        100.0 * transfer.wet_contact_fraction
                    )));
                }
                return Ok(CellRating {
                    fluid_out: out,
                    air_out: self.air.at_enthalpy(
                        air.pressure_pa,
                        contact.enthalpy_j_kgda,
                        contact.humidity_ratio,
                    )?,
                    q: heat_to_air,
                    ua: contact.dry_ua,
                    pressure,
                    h_i: film.coefficient,
                    reynolds: film.reynolds,
                    prandtl: film.prandtl,
                    nusselt: film.nusselt,
                    friction: Some(film.darcy),
                    tube_surface_k: contact.tube_surface_k,
                    inventory: mid.density_kg_m3 * self.volume,
                    iteration,
                    momentum_residual,
                    thermal_residual,
                    airside_condensation: Some(transfer),
                });
            }
            let relaxation = if iteration <= 4 { 0.85 } else { 0.60 };
            if self.plate_fin.is_some() {
                // Increasing the trial coolant gain raises the coolant temperature
                // and reduces the predicted gain. The thermal residual has slope
                // at least one at fixed pressure. Constrain the secant estimate
                // against conditioning loss as the hydraulic iterate settles.
                let slope = previous_heat_residual
                    .filter(|(q, _)| (coolant_heat - q).abs() > 1e-12)
                    .map_or(1.0, |(q, residual)| {
                        ((thermal_residual - residual) / (coolant_heat - q)).max(1.0)
                    });
                previous_heat_residual = Some((coolant_heat, thermal_residual));
                coolant_heat -= thermal_residual / slope;
                dp -= momentum_residual;
            } else {
                coolant_heat -= relaxation * thermal_residual;
                dp -= relaxation * momentum_residual;
            }
        }
        Err(Error::Numerical(
            "wet chilled-water cell did not converge. Refine the axial mesh".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::model::HumidityInput;
    use thermocoil_properties::IdealMoistAir;

    #[test]
    fn analytical_isothermal_wet_contact_matches_integral_solution() {
        let air = IdealMoistAir;
        let pressure = PressurePa(101_325.0);
        let inlet = air
            .at_temperature(
                pressure,
                TemperatureK(300.15),
                HumidityInput::RelativeHumidity(0.60),
            )
            .unwrap();
        let surface = air
            .at_temperature(
                pressure,
                TemperatureK(280.15),
                HumidityInput::RelativeHumidity(1.0),
            )
            .unwrap();
        let contact = Contact {
            air: &air,
            pressure,
            air_mass: 0.05,
            air_conductance: 20.0,
            inside_resistance: 0.0,
            coolant_k: 280.15,
            plate_fin: None,
            lewis_factor: 1.0,
            mass_conductance: None,
            fin_profile: Cell::default(),
        };
        let (out, fraction) = contact.solve(inlet).unwrap();
        let w_s = surface.humidity_ratio_kg_kgda;
        let w_in = inlet.humidity_ratio_kg_kgda;
        // Integrate c_p(W)/(W-W_s) analytically for the isothermal surface.
        let moisture_fraction = (out.w - w_s) / (w_in - w_s);
        let exposure = surface.cp_j_kgda_k * moisture_fraction.ln() + 1860.0 * (out.w - w_in);
        assert_eq!(fraction, 1.0);
        assert!((exposure + 20.0 / 0.05).abs() < 1e-5);
        let enthalpy_fraction =
            (out.h - surface.enthalpy_j_kgda) / (inlet.enthalpy_j_kgda - surface.enthalpy_j_kgda);
        assert!((enthalpy_fraction - moisture_fraction).abs() < 1e-10);
        assert!((out.drain_h - (w_in - out.w) * 4186.0 * 7.0).abs() < 1e-8);
        assert!((out.wall_integral - 280.15).abs() < 1e-10);

        let nonunit = Contact {
            lewis_factor: 0.5,
            ..contact
        };
        let (out, fraction) = nonunit.solve(inlet).unwrap();
        let moisture_fraction = (out.w - w_s) / (w_in - w_s);
        let exposure = surface.cp_j_kgda_k * moisture_fraction.ln() + 1860.0 * (out.w - w_in);
        assert_eq!(fraction, 1.0);
        assert!((exposure + 20.0 / (0.05 * 0.5)).abs() < 1e-5);
        assert!((out.drain_h - (w_in - out.w) * 4186.0 * 7.0).abs() < 1e-8);
    }

    #[test]
    fn analytical_wet_contact_excludes_supersaturated_bulk_trial_states() {
        let air = IdealMoistAir;
        let pressure = PressurePa(101_325.0);
        let saturated = air
            .at_temperature(
                pressure,
                TemperatureK(293.15),
                HumidityInput::RelativeHumidity(1.0),
            )
            .unwrap();
        let mut state = ContactState {
            h: saturated.enthalpy_j_kgda,
            w: saturated.humidity_ratio_kg_kgda,
            sensible: 0.0,
            drain_h: 0.0,
            wall_integral: 0.0,
            ..ContactState::default()
        };
        let contact = Contact {
            air: &air,
            pressure,
            air_mass: 0.05,
            air_conductance: 20.0,
            inside_resistance: 0.004,
            coolant_k: 281.0,
            plate_fin: None,
            lewis_factor: 1.0,
            mass_conductance: None,
            fin_profile: Cell::default(),
        };
        assert!(contact.derivative(state).unwrap().is_some());
        state.h -= 2.0;
        assert!(contact.derivative(state).unwrap().is_none());
    }

    #[test]
    fn analytical_dry_to_wet_contact_locates_wall_dew_point() {
        let air = IdealMoistAir;
        let pressure = PressurePa(101_325.0);
        let inlet = air
            .at_temperature(
                pressure,
                TemperatureK(302.15),
                HumidityInput::DewPointK(TemperatureK(288.15)),
            )
            .unwrap();
        let contact = Contact {
            air: &air,
            pressure,
            air_mass: 0.005,
            air_conductance: 10.0,
            inside_resistance: 0.1,
            coolant_k: 280.15,
            plate_fin: None,
            lewis_factor: 1.0,
            mass_conductance: None,
            fin_profile: Cell::default(),
        };
        let (out, wet) = contact.solve(inlet).unwrap();
        let dry_ntu = 5.0 / (0.005 * inlet.cp_j_kgda_k);
        let dry_r = (288.15 - 280.15) / ((302.15 - 280.15) * 0.5);
        let dry_r: f64 = dry_r;
        assert!((wet - (1.0 + dry_r.ln() / dry_ntu)).abs() < 1e-11);
        assert!(out.w < inlet.humidity_ratio_kg_kgda);
        assert!(out.drain_h > 0.0);
    }

    #[test]
    fn analytical_contact_at_the_dew_point_retains_a_sub_ulp_wall_drop() {
        let air = IdealMoistAir;
        let pressure = PressurePa(101_325.0);
        let mut inlet = air
            .at_temperature(
                pressure,
                TemperatureK(300.15),
                HumidityInput::DewPointK(TemperatureK(290.15)),
            )
            .unwrap();
        let contact = Contact {
            air: &air,
            pressure,
            air_mass: 1e14,
            air_conductance: 10.0,
            inside_resistance: 0.1,
            coolant_k: 280.15,
            plate_fin: None,
            lewis_factor: 1.0,
            mass_conductance: None,
            fin_profile: Cell::default(),
        };
        // Set the exact limiting condition independently of the rounded provider dew point.
        inlet.dew_point_k = Some(TemperatureK(290.15));
        assert_eq!(contact.dry_wall(inlet.temperature_k.0), 290.15);
        let (_, wet) = contact.solve(inlet).unwrap();
        assert_eq!(wet, 1.0);
    }
}
