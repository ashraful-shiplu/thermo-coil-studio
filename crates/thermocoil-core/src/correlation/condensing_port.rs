use serde::Serialize;

use super::RectangularLaminar;
use crate::{Error, Result, model::SaturationEndpoints, positive};

mod jige_friction;
mod jige_koyama;
pub use jige_friction::{JIGE_FRICTION_ID, JigeFriction};
pub use jige_koyama::{JIGE_KOYAMA_FILM_ID, JigeKoyamaFilm, JigeKoyamaPort, PortWallBoundary};

pub const PORT_FRICTION_ID: &str = "kim-mudawar-condensing-port-friction/1";
pub const PORT_FILM_ID: &str = "kim-mudawar-condensing-port-film/1";
pub const PORT_BOILING_ID: &str = "kim-mudawar-boiling-port/1";
pub const PORT_VAPOR_QUALITY_RANGE: std::ops::RangeInclusive<f64> = 0.06..=0.92;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PortCondensationRegime {
    Annular,
    SlugOrBubbly,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct PortTransport {
    pub regime: PortCondensationRegime,
    pub liquid_reynolds: f64,
    pub vapor_reynolds: f64,
    pub vapor_only_suratman: f64,
    pub modified_weber: f64,
    pub modified_weber_transition: f64,
    pub liquid_phase_friction_pa_m: f64,
    pub vapor_phase_friction_pa_m: f64,
    pub chisholm_c: f64,
    pub friction_gradient_pa_m: f64,
    pub nusselt: f64,
    pub film_w_m2k: f64,
}

pub struct PortBoiling {
    pub liquid_reynolds: f64,
    pub friction_gradient_pa_m: f64,
    pub film_w_m2k: f64,
    pub dryout_quality: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct CondensingPortGeometry {
    diameter_m: f64,
    aspect_ratio: f64,
    fanning_poiseuille: f64,
    mass_flux: f64,
}

impl CondensingPortGeometry {
    pub fn new(diameter_m: f64, aspect_ratio: f64, mass_flux: f64) -> Result<Self> {
        if !(0.00066..=0.00116).contains(&diameter_m)
            || !(0.5..=1.0).contains(&aspect_ratio)
            || !(100.0..=900.0).contains(&mass_flux)
        {
            return Err(Error::Unsupported(
                "condensing port diagnostic requires hydraulic diameter 0.66–1.16 mm, aspect ratio 0.5–1.0 and mass flux 100–900 kg/(m²·s)".into(),
            ));
        }
        Ok(Self {
            diameter_m,
            aspect_ratio,
            fanning_poiseuille: RectangularLaminar::uniform_wall_temperature(aspect_ratio)?
                .darcy_poiseuille
                / 4.0,
            mass_flux,
        })
    }
}

fn jige_vapor_multiplier_squared(
    quality: f64,
    rho_v_over_l: f64,
    mu_l_over_v: f64,
    f_lo: f64,
    f_vo: f64,
) -> f64 {
    let liquid = 1.0 - quality;
    quality.powf(1.8)
        + liquid.powf(1.8) * rho_v_over_l * f_lo / f_vo
        + 0.65
            * quality.powf(0.68)
            * liquid.powf(0.43)
            * mu_l_over_v.powf(1.25)
            * rho_v_over_l.powf(0.75)
}

pub fn check_vapor_quality(quality: f64) -> Result<()> {
    if !PORT_VAPOR_QUALITY_RANGE.contains(&quality) {
        return Err(Error::Unsupported(
            "condensing port diagnostic requires vapor mass quality 0.06–0.92".into(),
        ));
    }
    Ok(())
}

/// Fixed saturated properties and geometry for one smooth rectangular port.
pub struct KimMudawarPort {
    sat: SaturationEndpoints,
    diameter_m: f64,
    mass_flux: f64,
    fanning_poiseuille: f64,
    liquid_only_reynolds: f64,
    vapor_only_suratman: f64,
    density_ratio: f64,
    viscosity_ratio: f64,
    liquid_only_weber: f64,
    liquid_capillary_number: f64,
}

struct FrictionTerms {
    liquid_re: f64,
    vapor_re: f64,
    liquid_gradient: f64,
    vapor_gradient: f64,
    c: f64,
    friction: f64,
}

impl KimMudawarPort {
    pub fn new(
        sat: SaturationEndpoints,
        diameter_m: f64,
        aspect_ratio: f64,
        mass_flux: f64,
        surface_tension_n_m: f64,
    ) -> Result<Self> {
        let geometry = CondensingPortGeometry::new(diameter_m, aspect_ratio, mass_flux)?;
        Self::for_geometry(sat, geometry, surface_tension_n_m)
    }

    pub fn for_geometry(
        sat: SaturationEndpoints,
        geometry: CondensingPortGeometry,
        surface_tension_n_m: f64,
    ) -> Result<Self> {
        sat.validate(sat.pressure_pa)?;
        positive("saturated surface tension", surface_tension_n_m)?;
        let CondensingPortGeometry {
            diameter_m,
            fanning_poiseuille,
            mass_flux,
            ..
        } = geometry;
        let liquid = sat.liquid;
        let vapor = sat.vapor;
        let mu_l = liquid.transport.viscosity_pa_s;
        let mu_v = vapor.transport.viscosity_pa_s;
        let liquid_only_reynolds = mass_flux * diameter_m / mu_l;
        let vapor_only_suratman =
            vapor.density_kg_m3 * surface_tension_n_m * diameter_m / mu_v.powi(2);
        positive("liquid-only Reynolds number", liquid_only_reynolds)?;
        positive("vapor-only Suratman number", vapor_only_suratman)?;
        Ok(Self {
            sat,
            diameter_m,
            mass_flux,
            fanning_poiseuille,
            liquid_only_reynolds,
            vapor_only_suratman,
            density_ratio: liquid.density_kg_m3 / vapor.density_kg_m3,
            viscosity_ratio: mu_l / mu_v,
            liquid_only_weber: mass_flux.powi(2) * diameter_m
                / (liquid.density_kg_m3 * surface_tension_n_m),
            liquid_capillary_number: mu_l * mass_flux
                / (liquid.density_kg_m3 * surface_tension_n_m),
        })
    }

    fn friction_terms(&self, quality: f64) -> Result<FrictionTerms> {
        let g_l = self.mass_flux * (1.0 - quality);
        let g_v = self.mass_flux * quality;
        let liquid_re = self.liquid_only_reynolds * (1.0 - quality);
        let vapor_re =
            self.mass_flux * self.diameter_m / self.sat.vapor.transport.viscosity_pa_s * quality;
        let phase_gradient = |g: f64, re: f64, density: f64| {
            2.0 * fanning_factor(re, self.fanning_poiseuille) * g.powi(2)
                / (self.diameter_m * density)
        };
        let liquid_gradient = phase_gradient(g_l, liquid_re, self.sat.liquid.density_kg_m3);
        let vapor_gradient = phase_gradient(g_v, vapor_re, self.sat.vapor.density_kg_m3);
        let su = self.vapor_only_suratman;
        let re_lo = self.liquid_only_reynolds;
        let rho_ratio = self.density_ratio;
        // 2012 Table 5. Use the actual phase Reynolds numbers to select C.
        let c = match (liquid_re >= 2000.0, vapor_re >= 2000.0) {
            (true, true) => 0.39 * re_lo.powf(0.03) * su.powf(0.10) * rho_ratio.powf(0.35),
            (true, false) => 8.7e-4 * re_lo.powf(0.17) * su.powf(0.50) * rho_ratio.powf(0.14),
            (false, true) => 0.0015 * re_lo.powf(0.59) * su.powf(0.19) * rho_ratio.powf(0.36),
            (false, false) => 3.5e-5 * re_lo.powf(0.44) * su.powf(0.50) * rho_ratio.powf(0.48),
        };
        // Expand the multiplier to avoid dividing by the small phase gradient.
        let friction =
            liquid_gradient + vapor_gradient + c * liquid_gradient.sqrt() * vapor_gradient.sqrt();
        positive("condensing port friction gradient", friction)?;
        Ok(FrictionTerms {
            liquid_re,
            vapor_re,
            liquid_gradient,
            vapor_gradient,
            c,
            friction,
        })
    }

    pub fn friction_gradient_pa_m(&self, quality: f64) -> Result<f64> {
        check_vapor_quality(quality)?;
        Ok(self.friction_terms(quality)?.friction)
    }

    /// Fully heated rectangular passage. Kim and Mudawar (2013), Table 4
    /// for film, Eq. (20) for friction and the Part I dryout criterion.
    /// A zero-flux evaluation is also available for numerical trial states.
    pub fn evaluate_boiling(&self, quality: f64, heat_flux_w_m2: f64) -> Result<PortBoiling> {
        check_vapor_quality(quality)?;
        self.evaluate_boiling_interior(quality, heat_flux_w_m2)
    }

    /// Midpoint correlation for a fully heated port, including the interval
    /// between the bubble point and the saturated-section quality floor.
    pub fn evaluate_boiling_interior(
        &self,
        quality: f64,
        heat_flux_w_m2: f64,
    ) -> Result<PortBoiling> {
        if !(quality > 0.0 && quality < 1.0) {
            return Err(Error::Unsupported(
                "Pre-dryout boiling requires an interior vapor quality (0 < x < 1).".into(),
            ));
        }
        crate::nonnegative("port boiling heat flux", heat_flux_w_m2)?;
        let terms = self.friction_terms(quality)?;
        let liquid_fraction = 1.0 - quality;
        let latent = self.sat.vapor.enthalpy_j_kg.0 - self.sat.liquid.enthalpy_j_kg.0;
        let bo = heat_flux_w_m2 / (self.mass_flux * latent);
        let pr_reduced = self.sat.pressure_pa.0 / self.sat.critical_pressure_pa.0;
        let rho_v_over_l = self.density_ratio.recip();
        let x_tt = self.viscosity_ratio.powf(0.1)
            * (liquid_fraction / quality).powf(0.9)
            * rho_v_over_l.sqrt();
        let we = self.liquid_only_weber;
        let nucleate = 2345.0 * bo.powf(0.70) * pr_reduced.powf(0.38) * liquid_fraction.powf(-0.51);
        let convective =
            5.2 * bo.powf(0.08) * we.powf(-0.54) + 3.5 * x_tt.powf(-0.94) * rho_v_over_l.powf(0.25);
        let liquid = self.sat.liquid.transport;
        let convection_scale = 0.023
            * terms.liquid_re.powf(0.8)
            * liquid.prandtl().powf(0.4)
            * liquid.conductivity_w_mk
            / self.diameter_m;
        let increment = if terms.liquid_re >= 2000.0 {
            60.0 * we.powf(0.32) * bo.powf(0.78)
        } else {
            530.0 * we.powf(0.52) * bo.powf(1.09)
        };
        let friction_gradient_pa_m = terms.friction
            + increment * terms.c * terms.liquid_gradient.sqrt() * terms.vapor_gradient.sqrt();
        let dryout_quality = 1.4 * we.powf(0.03) * pr_reduced.powf(0.08)
            - 15.0
                * bo.powf(0.15)
                * self.liquid_capillary_number.powf(0.35)
                * rho_v_over_l.powf(0.06);
        let film_w_m2k = nucleate.hypot(convective) * convection_scale;
        positive("pre-dryout boiling film", film_w_m2k)?;
        positive("boiling port friction gradient", friction_gradient_pa_m)?;
        positive("port dryout quality", dryout_quality)?;
        Ok(PortBoiling {
            liquid_reynolds: terms.liquid_re,
            friction_gradient_pa_m,
            film_w_m2k,
            dryout_quality,
        })
    }

    pub fn evaluate(&self, quality: f64) -> Result<PortTransport> {
        check_vapor_quality(quality)?;
        self.evaluate_interior(quality)
    }

    /// Condensation film at an integration point strictly between the bubble
    /// and dew endpoints. The two endpoints use single-phase transport.
    pub fn evaluate_interior(&self, quality: f64) -> Result<PortTransport> {
        if !(quality > 0.0 && quality < 1.0) {
            return Err(Error::Unsupported(
                "The condensing film requires an interior vapor quality (0 < x < 1).".into(),
            ));
        }
        let FrictionTerms {
            liquid_re,
            vapor_re,
            liquid_gradient,
            vapor_gradient,
            c,
            friction,
        } = self.friction_terms(quality)?;
        let phi_v = (friction / vapor_gradient).sqrt();
        let su = self.vapor_only_suratman;
        let rho_ratio = self.density_ratio;

        // The 2013 film uses both the general Martinelli multiplier (above)
        // and the separate conventional turbulent–turbulent X_tt.
        let x_tt = self.viscosity_ratio.powf(0.1) * ((1.0 - quality) / quality).powf(0.9)
            / rho_ratio.sqrt();
        let we_denominator = su.powf(0.3) * (1.0 + 1.09 * x_tt.powf(0.039)).powf(0.4);
        let we = if liquid_re <= 1250.0 {
            2.45 * vapor_re.powf(0.64) / we_denominator
        } else {
            0.85 * vapor_re.powf(0.79) * x_tt.powf(0.157) / we_denominator
                * (rho_ratio / self.viscosity_ratio.powi(3)).powf(0.084)
        };
        positive("modified vapor Weber number", we)?;
        let transition = 7.0 * x_tt.powf(0.2);
        let transport = self.sat.liquid.transport;
        let shear_nu = 0.048 * liquid_re.powf(0.69) * transport.prandtl().powf(0.34) * phi_v / x_tt;
        let (regime, nusselt) = if we > transition {
            (PortCondensationRegime::Annular, shear_nu)
        } else {
            let surface_nu = 3.2e-7 * liquid_re.powf(-0.38) * su.powf(1.39);
            (
                PortCondensationRegime::SlugOrBubbly,
                shear_nu.hypot(surface_nu),
            )
        };
        let film = nusselt * transport.conductivity_w_mk / self.diameter_m;
        positive("condensing port film", film)?;
        Ok(PortTransport {
            regime,
            liquid_reynolds: liquid_re,
            vapor_reynolds: vapor_re,
            vapor_only_suratman: su,
            modified_weber: we,
            modified_weber_transition: transition,
            liquid_phase_friction_pa_m: liquid_gradient,
            vapor_phase_friction_pa_m: vapor_gradient,
            chisholm_c: c,
            friction_gradient_pa_m: friction,
            nusselt,
            film_w_m2k: film,
        })
    }
}

fn fanning_factor(re: f64, poiseuille: f64) -> f64 {
    if re < 2000.0 {
        poiseuille / re
    } else if re < 20_000.0 {
        0.079 * re.powf(-0.25)
    } else {
        0.046 * re.powf(-0.20)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        model::{SaturatedPhase, Transport},
        units::{EnthalpyJKg, PressurePa, TemperatureK},
    };

    use super::*;

    #[test]
    fn analytical_port_reference_exercises_every_phase_reynolds_case() {
        // Constant saturation properties for an analytical equation check.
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
        let sat = SaturationEndpoints {
            pressure_pa: PressurePa(2_400_000.0),
            temperature_k: TemperatureK(311.0),
            critical_pressure_pa: PressurePa(5_000_000.0),
            liquid: phase(1000.0, 0.0001, 220_000.0, 1200.0),
            vapor: phase(70.0, 0.000013, 410_000.0, 1750.0),
        };
        // Independent scalar evaluation uses the vapor-side multiplier form.
        let points = [
            (
                100.0,
                0.10,
                3.373313066134407,
                708.974839630036,
                1.7352755863524958,
                14.826735115734962,
                PortCondensationRegime::SlugOrBubbly,
            ),
            (
                330.0,
                0.06,
                6.441522975441488,
                5133.018693649095,
                2.5758665046177405,
                28.90827880283241,
                PortCondensationRegime::SlugOrBubbly,
            ),
            (
                300.0,
                0.50,
                6.683732454074149,
                15049.82039974241,
                8.822426158426618,
                51.00386461694058,
                PortCondensationRegime::Annular,
            ),
            (
                600.0,
                0.40,
                5.377147666856867,
                42995.08810178352,
                13.503856958821327,
                72.578081842716,
                PortCondensationRegime::Annular,
            ),
            (
                900.0,
                0.80,
                12.77969818444158,
                157719.34375141189,
                25.29076246203913,
                164.82867854445598,
                PortCondensationRegime::Annular,
            ),
        ];
        for (g, x, c, friction, weber, nu, regime) in points {
            let port = KimMudawarPort::new(sat, 0.001, 0.8, g, 0.004).unwrap();
            let r = port.evaluate(x).unwrap();
            assert_eq!(r.regime, regime);
            for (actual, expected) in [
                (r.chisholm_c, c),
                (r.friction_gradient_pa_m, friction),
                (r.modified_weber, weber),
                (r.nusselt, nu),
                (r.film_w_m2k, nu * 90.0),
            ] {
                assert!((actual / expected - 1.0).abs() < 2e-13);
            }
        }
        let port = KimMudawarPort::new(sat, 0.001, 0.8, 300.0, 0.004).unwrap();
        for quality in [0.0, 0.059, 0.921, 1.0, f64::NAN] {
            assert!(matches!(port.evaluate(quality), Err(Error::Unsupported(_))));
        }
    }
}
