use crate::{
    Error, Result,
    model::{CondenserFluid, R134aSaturation},
    positive,
};

use super::{Envelope, Limit, ShahBoiling, extended_surface_tension};

const GRAVITY: f64 = 9.80665;
pub const MIN_FLUX_W_M2: f64 = 5_000.0;
pub const MAX_FLUX_W_M2: f64 = 17_500.0;
pub const WOJTAN_DRYOUT: &str = "Wojtan, Ursenbacher and Thome (2005) dryout";

/// Checks the wall heat flux of the dryout data against an envelope.
pub fn check_heat_flux(heat_flux: f64, envelope: Envelope) -> Result<()> {
    envelope.check(
        WOJTAN_DRYOUT,
        &[Limit::scaled(
            "two-phase wall heat flux",
            "kW/m²",
            0.001,
            heat_flux,
            MIN_FLUX_W_M2,
            MAX_FLUX_W_M2,
        )],
        || {
            format!(
                "dry evaporator two-phase heat flux must be 5–17.5 kW/m², calculated {:.3} kW/m²",
                heat_flux / 1000.0
            )
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoilingRegime {
    Annular,
    PartialDryout,
    Mist,
}

#[derive(Clone, Copy)]
pub struct DryoutLimits {
    pub inception: f64,
    pub completion: f64,
}

pub struct DryoutFilm {
    sat: R134aSaturation,
    diameter: f64,
    mass_flux: f64,
    drift_specific_volume: f64,
    weber_vapor: f64,
    froude_vapor: f64,
    critical_heat_flux: f64,
    pre_dryout: Option<ShahBoiling>,
}

impl DryoutFilm {
    /// Wojtan, Ursenbacher and Thome (2005), horizontal plain tubes.
    pub fn new(sat: R134aSaturation, diameter: f64, mass_flux: f64) -> Result<Self> {
        Self::for_refrigerant(CondenserFluid::R134a, sat, diameter, mass_flux)
    }

    /// Use Shah before dryout for the extended refrigerants. The partial
    /// dryout interpolation starts at that same film, preserving continuity.
    pub fn for_refrigerant(
        refrigerant: CondenserFluid,
        sat: R134aSaturation,
        diameter: f64,
        mass_flux: f64,
    ) -> Result<Self> {
        sat.validate(sat.pressure_pa)?;
        positive("dryout tube diameter", diameter)?;
        positive("dryout mass flux", mass_flux)?;
        let rho_l = sat.liquid.density_kg_m3;
        let rho_v = sat.vapor.density_kg_m3;
        let sigma = extended_surface_tension(refrigerant, sat.temperature_k.0)?;
        let density_difference = rho_l - rho_v;
        let interfacial_scale = (GRAVITY * sigma * density_difference).powf(0.25);
        let latent_heat = sat.vapor.enthalpy_j_kg.0 - sat.liquid.enthalpy_j_kg.0;
        Ok(Self {
            sat,
            diameter,
            mass_flux,
            drift_specific_volume: 1.18 * interfacial_scale / (mass_flux * rho_l.sqrt()),
            weber_vapor: mass_flux.powi(2) * diameter / (rho_v * sigma),
            froude_vapor: mass_flux.powi(2) / (GRAVITY * diameter * rho_v * density_difference),
            critical_heat_flux: 0.131 * rho_v.sqrt() * latent_heat * interfacial_scale,
            pre_dryout: (refrigerant != CondenserFluid::R134a)
                .then(|| ShahBoiling::for_refrigerant(refrigerant, sat, diameter, mass_flux))
                .transpose()?,
        })
    }

    pub fn limits(&self, heat_flux: f64) -> Result<DryoutLimits> {
        self.limits_in(heat_flux, Envelope::STRICT)
    }

    pub fn limits_in(&self, heat_flux: f64, envelope: Envelope) -> Result<DryoutLimits> {
        check_heat_flux(heat_flux, envelope)?;
        let density_ratio = self.sat.vapor.density_kg_m3 / self.sat.liquid.density_kg_m3;
        let q_ratio = heat_flux / self.critical_heat_flux;
        let inception = 0.58
            * (0.52
                - 0.235
                    * self.weber_vapor.powf(0.17)
                    * self.froude_vapor.powf(0.37)
                    * density_ratio.powf(0.25)
                    * q_ratio.powf(0.70))
            .exp();
        // If the empirical fit reaches beyond saturated vapor, the extended
        // path has no separate mist region before the dew endpoint.
        let highest = if self.pre_dryout.is_some() {
            1.0
        } else {
            0.999
        };
        let completion = (0.61
            * (0.57
                - 0.0058
                    * self.weber_vapor.powf(0.38)
                    * self.froude_vapor.powf(0.15)
                    * density_ratio.powf(-0.09)
                    * q_ratio.powf(0.27))
            .exp())
        .min(highest);
        if !(0.0 < inception && inception < completion && completion <= 1.0) {
            return Err(Error::Unsupported(
                "dryout quality boundaries are not ordered".into(),
            ));
        }
        Ok(DryoutLimits {
            inception,
            completion,
        })
    }

    fn annular(&self, quality: f64, q: f64) -> f64 {
        let liquid_flow = 1.0 - quality;
        let v_v = self.sat.vapor.density_kg_m3.recip();
        let v_l = self.sat.liquid.density_kg_m3.recip();
        let v_mix = quality * v_v + liquid_flow * v_l;
        // Steiner form of the Rouhani–Axelsson drift-flux expression,
        // rearranged to compute liquid hold-up without subtracting near-unity terms.
        let hold_up_scale = v_l + 0.12 * v_mix + self.drift_specific_volume;
        let hold_up = liquid_flow * hold_up_scale / (quality * v_v + liquid_flow * hold_up_scale);
        let film_thickness = 0.5 * self.diameter * hold_up / (1.0 + (1.0 - hold_up).sqrt());
        let liquid = self.sat.liquid.transport;
        let re_film =
            4.0 * self.mass_flux * liquid_flow * film_thickness / (liquid.viscosity_pa_s * hold_up);
        let convective =
            0.0133 * re_film.powf(0.69) * liquid.prandtl().powf(0.4) * liquid.conductivity_w_mk
                / film_thickness;
        let pr = self.sat.pressure_pa.0 / self.sat.critical_pressure_pa.0;
        // Cooper with the 1 µm surface parameter and Wojtan's 0.8 suppression.
        let nucleate = 0.8
            * 55.0
            * pr.powf(0.12)
            * (-pr.log10()).powf(-0.55)
            * 102.032_f64.powf(-0.5)
            * q.powf(0.67);
        (convective.powi(3) + nucleate.powi(3)).cbrt()
    }

    fn mist(&self, quality: f64) -> f64 {
        let density_ratio = self.sat.vapor.density_kg_m3 / self.sat.liquid.density_kg_m3;
        let gas = self.sat.vapor.transport;
        let re = self.mass_flux * self.diameter / gas.viscosity_pa_s
            * (quality + (1.0 - quality) * density_ratio);
        let y = 1.0 - 0.1 * ((density_ratio.recip() - 1.0) * (1.0 - quality)).powf(0.4);
        0.0117 * re.powf(0.79) * gas.prandtl().powf(1.06) * y.powf(-1.83) * gas.conductivity_w_mk
            / self.diameter
    }

    pub fn evaluate(&self, quality: f64, heat_flux: f64) -> Result<(f64, BoilingRegime)> {
        self.evaluate_in(quality, heat_flux, Envelope::STRICT)
    }

    pub fn evaluate_in(
        &self,
        quality: f64,
        heat_flux: f64,
        envelope: Envelope,
    ) -> Result<(f64, BoilingRegime)> {
        let minimum = if self.pre_dryout.is_some() { 0.0 } else { 0.60 };
        if !(minimum..=1.0).contains(&quality) {
            return Err(Error::Unsupported(format!(
                "Evaporator vapor quality must be within {minimum:.2}–1.00."
            )));
        }
        // Outside the data, the dryout qualities stay at the nearest measured
        // heat flux. The films still use the actual flux.
        let limits = if envelope.is_strict() {
            self.limits(heat_flux)?
        } else {
            check_heat_flux(heat_flux, envelope)?;
            self.limits(heat_flux.clamp(MIN_FLUX_W_M2, MAX_FLUX_W_M2))?
        };
        let before_dryout = |x| match &self.pre_dryout {
            Some(film) => film.evaluate(x, heat_flux).map(|(h, _)| h),
            None => Ok(self.annular(x, heat_flux)),
        };
        let (h, regime) = if quality < limits.inception {
            (before_dryout(quality)?, BoilingRegime::Annular)
        } else if quality < limits.completion {
            let annular = before_dryout(limits.inception)?;
            let mist = self.mist(limits.completion);
            let fraction = (quality - limits.inception) / (limits.completion - limits.inception);
            (
                annular + fraction * (mist - annular),
                BoilingRegime::PartialDryout,
            )
        } else {
            (self.mist(quality), BoilingRegime::Mist)
        };
        positive("evaporator film coefficient", h)?;
        Ok((h, regime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{SaturatedPhase, Transport},
        units::{EnthalpyJKg, PressurePa, TemperatureK},
    };

    #[test]
    fn analytical_dryout_limits_and_film_match_independent_scalar_calculation() {
        let sat = R134aSaturation {
            pressure_pa: PressurePa(500_000.0),
            temperature_k: TemperatureK(289.0),
            critical_pressure_pa: PressurePa(4_059_276.0),
            liquid: SaturatedPhase {
                enthalpy_j_kg: EnthalpyJKg(220_000.0),
                entropy_j_kgk: 1000.0,
                density_kg_m3: 1250.0,
                transport: Transport {
                    viscosity_pa_s: 0.00024,
                    conductivity_w_mk: 0.086,
                    cp_j_kgk: 1420.0,
                },
            },
            vapor: SaturatedPhase {
                enthalpy_j_kg: EnthalpyJKg(410_000.0),
                entropy_j_kgk: 1720.0,
                density_kg_m3: 24.0,
                transport: Transport {
                    viscosity_pa_s: 0.000011,
                    conductivity_w_mk: 0.013,
                    cp_j_kgk: 880.0,
                },
            },
        };
        let film = DryoutFilm::new(sat, 0.01384, 350.0).unwrap();
        let q = 10_000.0;
        let limits = film.limits(q).unwrap();
        assert!((limits.inception - 0.875_627_226_650_251).abs() < 1e-12);
        assert!((limits.completion - 0.925_466_830_056_867).abs() < 1e-12);
        assert!(film.limits(17_500.0).unwrap().inception < limits.inception);
        for (x, h, zone) in [
            (0.72, 5_299.494_723_939, BoilingRegime::Annular),
            (
                0.5 * (limits.inception + limits.completion),
                3_620.010_200_614,
                BoilingRegime::PartialDryout,
            ),
            (0.99, 265.257_644_586, BoilingRegime::Mist),
        ] {
            let (calculated, regime) = film.evaluate(x, q).unwrap();
            assert_eq!(zone, regime);
            assert!((calculated - h).abs() < 1e-8);
        }
        for x in [limits.inception, limits.completion] {
            let (left, _) = film.evaluate(x - 1e-9, q).unwrap();
            let (right, _) = film.evaluate(x + 1e-9, q).unwrap();
            assert!((left - right).abs() < 0.001);
        }
        assert!(film.evaluate(0.59, q).is_err());
        assert!(film.evaluate(0.8, 2_000.0).is_err());
    }
}
