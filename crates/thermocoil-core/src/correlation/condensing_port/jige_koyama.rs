use serde::Serialize;

use super::{CondensingPortGeometry, check_vapor_quality, jige_vapor_multiplier_squared};
use crate::{Error, Result, model::SaturationEndpoints, positive};

pub const JIGE_KOYAMA_FILM_ID: &str = "jige-koyama-rectangular-condensing-film/1";

const MIN_WALL_SUBCOOLING_K: f64 = 0.1;
const MAX_WALL_SUBCOOLING_K: f64 = 15.0;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum PortWallBoundary {
    WallSubcoolingK(f64),
    InternalHeatFluxWM2(f64),
}

impl PortWallBoundary {
    pub fn validate(self) -> Result<()> {
        match self {
            Self::WallSubcoolingK(value)
                if !(MIN_WALL_SUBCOOLING_K..=MAX_WALL_SUBCOOLING_K).contains(&value) =>
            {
                Err(Error::Unsupported(format!(
                    "Jige–Koyama wall subcooling must be {MIN_WALL_SUBCOOLING_K}–{MAX_WALL_SUBCOOLING_K} K"
                )))
            }
            Self::WallSubcoolingK(_) => Ok(()),
            Self::InternalHeatFluxWM2(value) => positive("internal condensation heat flux", value),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct JigeKoyamaFilm {
    pub correlation: &'static str,
    pub boundary: PortWallBoundary,
    pub wall_subcooling_k: f64,
    pub internal_heat_flux_w_m2: f64,
    pub vapor_plug_fraction: f64,
    pub annular_shear_nusselt: f64,
    pub annular_surface_tension_nusselt: f64,
    pub liquid_slug_nusselt: f64,
    pub nusselt: f64,
    pub film_w_m2k: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heat_flux_residual_w_m2: Option<f64>,
}

/// Precomputed Jige–Koyama film terms for a single saturated state.
pub struct JigeKoyamaPort {
    vapor_plug_fraction: f64,
    liquid_slug_fraction: f64,
    shear_nu: f64,
    surface_nu_at_unit_subcooling: f64,
    slug_nu: f64,
    conductivity_over_diameter: f64,
}

impl JigeKoyamaPort {
    pub fn check_geometry(geometry: CondensingPortGeometry) -> Result<()> {
        if !(0.00076..=0.00106).contains(&geometry.diameter_m)
            || !(100.0..=400.0).contains(&geometry.mass_flux)
        {
            return Err(Error::Unsupported(
                "Jige–Koyama film requires hydraulic diameter 0.76–1.06 mm and mass flux 100–400 kg/(m²·s)".into(),
            ));
        }
        Ok(())
    }

    pub fn new(
        sat: SaturationEndpoints,
        geometry: CondensingPortGeometry,
        surface_tension_n_m: f64,
        quality: f64,
    ) -> Result<Self> {
        Self::check_geometry(geometry)?;
        check_vapor_quality(quality)?;
        sat.validate(sat.pressure_pa)?;
        positive("saturated surface tension", surface_tension_n_m)?;
        let latent_h = sat.vapor.enthalpy_j_kg.0 - sat.liquid.enthalpy_j_kg.0;
        positive("condensing latent enthalpy", latent_h)?;
        let liquid = sat.liquid.transport;
        let gas = sat.vapor.transport;
        let d = geometry.diameter_m;
        let liquid_mass_fraction = 1.0 - quality;
        let rho_v_over_l = sat.vapor.density_kg_m3 / sat.liquid.density_kg_m3;
        let liquid_re_full = geometry.mass_flux * d / liquid.viscosity_pa_s;
        let gas_re_full = geometry.mass_flux * d / gas.viscosity_pa_s;
        let liquid_re = liquid_re_full * liquid_mass_fraction;
        let pr = liquid.prandtl();
        // Use the auxiliary Fanning factors in the film correlation's Table 3.
        let full_flow_fanning = |re: f64| {
            if re < 1500.0 {
                16.0 / re
            } else {
                0.046 / re.powf(0.2)
            }
        };
        let f_lo = full_flow_fanning(liquid_re_full);
        let f_vo = full_flow_fanning(gas_re_full);
        let phi_vo_squared = jige_vapor_multiplier_squared(
            quality,
            rho_v_over_l,
            liquid.viscosity_pa_s / gas.viscosity_pa_s,
            f_lo,
            f_vo,
        );
        let shear_nu = (phi_vo_squared * f_vo / rho_v_over_l).sqrt() * liquid_re.sqrt()
            / liquid_mass_fraction
            * (0.6 + 0.06 * liquid_re.powf(0.4) * pr.powf(0.3));
        let surface_nu = 0.51
            * (sat.liquid.density_kg_m3 * latent_h * surface_tension_n_m * d
                / (liquid.viscosity_pa_s * liquid.conductivity_w_mk))
                .sqrt()
                .sqrt();
        let slug_nu = if liquid_re < 2000.0 {
            3.6
        } else {
            let f_over_two = 0.5 / (3.64 * liquid_re.log10() - 3.28).powi(2);
            f_over_two * (liquid_re - 1000.0) * pr
                / (1.0 + 12.7 * f_over_two.sqrt() * (pr.powf(2.0 / 3.0) - 1.0))
        };
        let slug_flow = liquid_mass_fraction * rho_v_over_l;
        let fraction_divisor = quality + slug_flow;
        positive("Jige–Koyama shear Nusselt term", shear_nu)?;
        positive("Jige–Koyama capillary Nusselt scale", surface_nu)?;
        positive("Jige–Koyama liquid slug Nusselt number", slug_nu)?;
        let port = Self {
            vapor_plug_fraction: quality / fraction_divisor,
            liquid_slug_fraction: slug_flow / fraction_divisor,
            shear_nu,
            surface_nu_at_unit_subcooling: surface_nu,
            slug_nu,
            conductivity_over_diameter: liquid.conductivity_w_mk / d,
        };
        positive(
            "Jige–Koyama maximum wall heat flux",
            port.at_wall(MAX_WALL_SUBCOOLING_K).flux,
        )?;
        Ok(port)
    }

    pub fn evaluate(&self, boundary: PortWallBoundary) -> Result<JigeKoyamaFilm> {
        boundary.validate()?;
        let (delta, residual) = match boundary {
            PortWallBoundary::WallSubcoolingK(value) => (value, None),
            PortWallBoundary::InternalHeatFluxWM2(flux) => {
                let (delta, residual) = self.solve_wall(flux)?;
                (delta, Some(residual))
            }
        };
        let wall = self.at_wall(delta);
        positive("Jige–Koyama film", wall.film)?;
        positive("Jige–Koyama heat flux", wall.flux)?;
        Ok(JigeKoyamaFilm {
            correlation: JIGE_KOYAMA_FILM_ID,
            boundary,
            wall_subcooling_k: delta,
            internal_heat_flux_w_m2: wall.flux,
            vapor_plug_fraction: self.vapor_plug_fraction,
            annular_shear_nusselt: self.shear_nu,
            annular_surface_tension_nusselt: wall.surface_nu,
            liquid_slug_nusselt: self.slug_nu,
            nusselt: wall.nusselt,
            film_w_m2k: wall.film,
            heat_flux_residual_w_m2: residual,
        })
    }

    fn at_wall(&self, delta: f64) -> WallTransport {
        let surface_nu = self.surface_nu_at_unit_subcooling / delta.sqrt().sqrt();
        // Scale the cubic blend to avoid overflow and retain the smaller term.
        let scale = self.shear_nu.max(surface_nu);
        let annular_nu =
            scale * ((self.shear_nu / scale).powi(3) + (surface_nu / scale).powi(3)).cbrt();
        let nusselt =
            self.vapor_plug_fraction * annular_nu + self.liquid_slug_fraction * self.slug_nu;
        let film = nusselt * self.conductivity_over_diameter;
        // d(h delta)/d(delta) is positive because the surface term scales as delta^(-1/4).
        let slope = (self.vapor_plug_fraction
            * annular_nu
            * (1.0 - 0.25 * (surface_nu / annular_nu).powi(3))
            + self.liquid_slug_fraction * self.slug_nu)
            * self.conductivity_over_diameter;
        WallTransport {
            flux: film * delta,
            film,
            nusselt,
            surface_nu,
            slope,
        }
    }

    fn solve_wall(&self, flux: f64) -> Result<(f64, f64)> {
        let (mut lo, mut hi) = (MIN_WALL_SUBCOOLING_K, MAX_WALL_SUBCOOLING_K);
        let (q_lo, q_hi) = (self.at_wall(lo).flux, self.at_wall(hi).flux);
        if !(q_lo..=q_hi).contains(&flux) {
            return Err(Error::Unsupported(format!(
                "Jige–Koyama heat flux must be {q_lo:.6}–{q_hi:.6} W/m² for this saturated state"
            )));
        }
        let mut delta = lo + (hi - lo) * ((flux - q_lo) / (q_hi - q_lo));
        let tol = 1e-8_f64.max(1e-10 * flux);
        for _ in 0..48 {
            let wall = self.at_wall(delta);
            let residual = wall.flux - flux;
            if residual.abs() <= tol {
                return Ok((delta, residual));
            }
            if residual < 0.0 {
                lo = delta;
            } else {
                hi = delta;
            }
            let next = delta - residual / wall.slope;
            delta = if next > lo && next < hi {
                next
            } else {
                lo.midpoint(hi)
            };
        }
        Err(Error::Numerical(
            "Jige–Koyama wall heat-flux solve did not converge".into(),
        ))
    }
}

struct WallTransport {
    flux: f64,
    film: f64,
    nusselt: f64,
    surface_nu: f64,
    slope: f64,
}

#[cfg(test)]
mod tests {
    use crate::{
        model::{SaturatedPhase, Transport},
        units::{EnthalpyJKg, PressurePa, TemperatureK},
    };

    use super::*;

    #[test]
    fn analytical_jige_terms_and_heat_flux_inverse_match_scalar_reference() {
        let phase = |density, viscosity, h, s| SaturatedPhase {
            enthalpy_j_kg: EnthalpyJKg(h),
            entropy_j_kgk: s,
            density_kg_m3: density,
            transport: Transport {
                viscosity_pa_s: viscosity,
                conductivity_w_mk: 0.09,
                cp_j_kgk: 1800.0,
            },
        };
        let mut sat = SaturationEndpoints {
            pressure_pa: PressurePa(2_400_000.0),
            temperature_k: TemperatureK(311.0),
            critical_pressure_pa: PressurePa(5_000_000.0),
            liquid: phase(1000.0, 0.0001, 220_000.0, 1200.0),
            vapor: phase(70.0, 0.000013, 410_000.0, 1750.0),
        };
        // Independent Table 3 calculations using analytical constant properties.
        for (g, x, delta, mu_v, reference) in [
            (
                300.0,
                0.55,
                3.0,
                0.000013,
                [
                    39.606509817296114,
                    35.668706854,
                    3.6,
                    45.169056751938804,
                    14347.818027086441,
                ],
            ),
            (
                400.0,
                0.2,
                7.0,
                0.000013,
                [
                    30.757191099397083,
                    28.859790108602155,
                    12.865831821481201,
                    32.18498520817205,
                    23854.753742527522,
                ],
            ),
            (
                100.0,
                0.7,
                0.15,
                0.000060,
                [
                    21.475250954968462,
                    75.4301312630102,
                    3.6,
                    73.8970476093328,
                    1173.6589914423444,
                ],
            ),
        ] {
            sat.vapor.transport.viscosity_pa_s = mu_v;
            let geometry = CondensingPortGeometry::new(0.00085, 0.695, g).unwrap();
            let model = JigeKoyamaPort::new(sat, geometry, 0.004, x).unwrap();
            let result = model
                .evaluate(PortWallBoundary::WallSubcoolingK(delta))
                .unwrap();
            let actual = [
                result.annular_shear_nusselt,
                result.annular_surface_tension_nusselt,
                result.liquid_slug_nusselt,
                result.nusselt,
                result.internal_heat_flux_w_m2,
            ];
            for (value, expected) in actual.into_iter().zip(reference) {
                assert!((value / expected - 1.0).abs() < 2e-13);
            }
            for known_wall in [MIN_WALL_SUBCOOLING_K, delta, MAX_WALL_SUBCOOLING_K] {
                let forward = model
                    .evaluate(PortWallBoundary::WallSubcoolingK(known_wall))
                    .unwrap();
                let inverse = model
                    .evaluate(PortWallBoundary::InternalHeatFluxWM2(
                        forward.internal_heat_flux_w_m2,
                    ))
                    .unwrap();
                assert!((inverse.wall_subcooling_k / known_wall - 1.0).abs() < 2e-10);
                assert!(
                    inverse.heat_flux_residual_w_m2.unwrap().abs()
                        < 2e-10 * forward.internal_heat_flux_w_m2
                );
            }
            assert!(
                model
                    .evaluate(PortWallBoundary::InternalHeatFluxWM2(1.0))
                    .is_err()
            );
        }
    }
}
