use serde::Serialize;

use super::{CondensingPortGeometry, check_vapor_quality, jige_vapor_multiplier_squared};
use crate::{Error, Result, model::SaturationEndpoints, positive};

pub const JIGE_FRICTION_ID: &str = "jige-inoue-koyama-rectangular-condensation-friction/1";

#[derive(Debug, Serialize)]
pub struct JigeFriction {
    pub correlation: &'static str,
    pub liquid_only_reynolds: f64,
    pub vapor_only_reynolds: f64,
    pub liquid_only_fanning_factor: f64,
    pub vapor_only_fanning_factor: f64,
    pub vapor_only_gradient_pa_m: f64,
    pub vapor_only_multiplier_squared: f64,
    pub friction_gradient_pa_m: f64,
}

impl JigeFriction {
    pub fn check_geometry(geometry: CondensingPortGeometry) -> Result<()> {
        // Cover the 0.85 mm specimens and the nearby rectangular and square comparisons.
        if !(0.00078..=0.00086).contains(&geometry.diameter_m)
            || !(0.68..=1.0).contains(&geometry.aspect_ratio)
            || !(100.0..=400.0).contains(&geometry.mass_flux)
        {
            return Err(Error::Unsupported(
                "Jige friction comparison requires hydraulic diameter 0.78–0.86 mm, aspect ratio 0.68–1 and mass flux 100–400 kg/(m²·s)".into(),
            ));
        }
        Ok(())
    }

    /// The Jige, Inoue and Koyama straight-friction equations as reproduced
    /// in Huang et al. (2024), Eqs. (31), (33) and (34).
    pub fn evaluate(
        sat: SaturationEndpoints,
        geometry: CondensingPortGeometry,
        quality: f64,
    ) -> Result<Self> {
        Self::check_geometry(geometry)?;
        check_vapor_quality(quality)?;
        sat.validate(sat.pressure_pa)?;
        let liquid = sat.liquid;
        let vapor = sat.vapor;
        let mu_l = liquid.transport.viscosity_pa_s;
        let mu_v = vapor.transport.viscosity_pa_s;
        let gd = geometry.mass_flux * geometry.diameter_m;
        let re_lo = gd / mu_l;
        let re_vo = gd / mu_v;
        positive("Jige liquid-only Reynolds number", re_lo)?;
        positive("Jige vapor-only Reynolds number", re_vo)?;
        let fanning = |re: f64| {
            if re <= 1500.0 {
                geometry.fanning_poiseuille / re
            } else {
                0.046 / re.powf(0.2)
            }
        };
        let f_lo = fanning(re_lo);
        let f_vo = fanning(re_vo);
        let multiplier = jige_vapor_multiplier_squared(
            quality,
            vapor.density_kg_m3 / liquid.density_kg_m3,
            mu_l / mu_v,
            f_lo,
            f_vo,
        );
        let gradient_vo =
            2.0 * f_vo * geometry.mass_flux.powi(2) / (geometry.diameter_m * vapor.density_kg_m3);
        let friction = multiplier * gradient_vo;
        positive("Jige friction gradient", friction)?;
        Ok(Self {
            correlation: JIGE_FRICTION_ID,
            liquid_only_reynolds: re_lo,
            vapor_only_reynolds: re_vo,
            liquid_only_fanning_factor: f_lo,
            vapor_only_fanning_factor: f_vo,
            vapor_only_gradient_pa_m: gradient_vo,
            vapor_only_multiplier_squared: multiplier,
            friction_gradient_pa_m: friction,
        })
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
    fn analytical_jige_friction_matches_scalar_rectangular_reference() {
        let phase = |density, viscosity, enthalpy, entropy| SaturatedPhase {
            enthalpy_j_kg: EnthalpyJKg(enthalpy),
            entropy_j_kgk: entropy,
            density_kg_m3: density,
            transport: Transport {
                viscosity_pa_s: viscosity,
                conductivity_w_mk: 0.1,
                cp_j_kgk: 1800.0,
            },
        };
        let sat = SaturationEndpoints {
            pressure_pa: PressurePa(2_450_000.0),
            temperature_k: TemperatureK(311.0),
            critical_pressure_pa: PressurePa(5_000_000.0),
            liquid: phase(1000.0, 0.0001, 220_000.0, 1200.0),
            vapor: phase(70.0, 0.000013, 410_000.0, 1750.0),
        };
        // Independent scalar references exercise laminar and turbulent liquid-only flow.
        for (flux, friction, liquid_factor) in [
            (100.0, 2_640.219_055_221_228, 0.017_203_114_156_795_037),
            (300.0, 18_917.838_344_829_983, 0.009_581_859_436_901_48),
        ] {
            let geometry = CondensingPortGeometry::new(0.00085, 0.695, flux).unwrap();
            let result = JigeFriction::evaluate(sat, geometry, 0.62).unwrap();
            assert!((result.friction_gradient_pa_m - friction).abs() < 1e-8);
            assert!((result.liquid_only_fanning_factor - liquid_factor).abs() < 1e-14);
            assert!(result.vapor_only_reynolds > 1500.0);
        }
    }
}
