//! Tube-side correlations for inner-grooved (micro-fin) round tubes.
//!
//! Callers pass the mass flux of the actual flow area, and every film
//! coefficient returned is based on the wetted inside area, fins included.
//! The single-phase sources use the envelope of the bore instead: the
//! groove-root diameter with its plain flow and inside areas. The conversion
//! is made here. The two-phase sources use the hydraulic diameter, the actual
//! flow area and the wetted area.

use std::f64::consts::PI;

use crate::{
    Error, Result,
    geometry::{InnerGrooves, RoundTube},
    model::{CondenserFluid, CondenserSaturation, SaturationEndpoints},
    positive,
};

use super::{Envelope, Limit, churchill_darcy_in, extended_surface_tension, gnielinski};

const GRAVITY: f64 = 9.80665;

pub const GROOVED_FRICTION_ID: &str = "jensen-vlakancic-grooved/1";
pub const GROOVED_CONVECTION_ID: &str = "wang-chiou-lu-grooved/1";
pub const GROOVED_BOILING_ID: &str = "kedzierski-lin-grooved/1";
pub const GROOVED_CONDENSATION_ID: &str = "kedzierski-goncalves-grooved/1";
pub const GROOVED_TWO_PHASE_FRICTION_ID: &str = "choi-kedzierski-domanski/1";

pub const GROOVED_FRICTION: &str = "Jensen and Vlakancic (1999) grooved-tube friction";
pub const GROOVED_CONVECTION: &str = "Wang, Chiou and Lu (1996) grooved-tube convection";
pub const GROOVED_BOILING: &str = "Kedzierski and Lin (2022) grooved-tube boiling";
pub const GROOVED_CONDENSATION: &str = "Kedzierski and Goncalves (1999) grooved-tube condensation";
pub const GROOVED_TWO_PHASE_FRICTION: &str =
    "Choi, Kedzierski and Domanski (1999) grooved-tube two-phase friction";

/// Reduced pressures of the boiling data, Kedzierski and Lin (2022), Table 4.
pub const BOILING_REDUCED_PRESSURE: (f64, f64) = (0.04, 0.69);
/// Reduced pressures of the condensation data.
pub const CONDENSING_REDUCED_PRESSURE: (f64, f64) = (0.22, 0.62);

const BOILING_QUALITY: (f64, f64) = (0.002, 0.986);
const BOILING_NUMBER: (f64, f64) = (1.2e-5, 1.9e-3);
/// Phase-change numbers of the grooved-tube pressure-drop data.
const PHASE_CHANGE_NUMBER: (f64, f64) = (650.0, 5620.0);

/// The bore of an inner-grooved tube with triangular fins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroovedBore {
    pub root_diameter_m: f64,
    pub height_m: f64,
    pub count: f64,
    pub helix_rad: f64,
    pub apex_rad: f64,
    pub flow_area_m2: f64,
    /// Wetted inside area per metre of tube.
    pub wetted_perimeter_m: f64,
    pub hydraulic_diameter_m: f64,
}

/// Single-phase coefficients on the groove-root diameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroovedSinglePhase {
    /// `h D_root / k`, with `h` on the wetted inside area.
    pub nusselt: f64,
    /// Darcy factor of `Δp = f (L / D_root) G² / (2 ρ)`.
    pub darcy: f64,
}

impl GroovedBore {
    /// The bore of `tube`, or `None` for a plain tube.
    pub fn of(tube: &RoundTube) -> Result<Option<Self>> {
        tube.grooves
            .map(|grooves| Self::new(tube.inside_diameter_m.0, grooves))
            .transpose()
    }

    /// `root_diameter_m` is the largest inside diameter, at the groove roots.
    /// The fin section is measured normal to the fin, so its trace on the tube
    /// cross-section is longer by `1 / cos α`.
    pub fn new(root_diameter_m: f64, grooves: InnerGrooves) -> Result<Self> {
        positive("inside diameter at the groove root", root_diameter_m)?;
        positive("groove height", grooves.height_m.0)?;
        let e = grooves.height_m.0;
        if grooves.count < 10 {
            return Err(Error::Input("enter at least 10 inside grooves".into()));
        }
        if !(1.0..=45.0).contains(&grooves.helix_deg) {
            return Err(Error::Input(
                "groove helix angle must be between 1° and 45°".into(),
            ));
        }
        if !(5.0..=120.0).contains(&grooves.apex_deg) {
            return Err(Error::Input(
                "groove fin apex angle must be between 5° and 120°".into(),
            ));
        }
        if e > 0.1 * root_diameter_m {
            return Err(Error::Input(
                "groove height must be at most 10 % of the inside diameter".into(),
            ));
        }
        let helix = grooves.helix_deg.to_radians();
        let half_apex = 0.5 * grooves.apex_deg.to_radians();
        let n = f64::from(grooves.count);
        let base = 2.0 * e * half_apex.tan() / helix.cos();
        if n * base >= PI * (root_diameter_m - 2.0 * e) {
            return Err(Error::Input(format!(
                "{} fins with a {:.3} mm base do not fit around the bore. Check the groove height, count and apex angle",
                grooves.count,
                base * 1000.0
            )));
        }
        let flow_area_m2 = 0.25 * PI * root_diameter_m.powi(2) - 0.5 * n * e * base;
        let wetted_perimeter_m =
            PI * root_diameter_m + n * (2.0 * e / (half_apex.cos() * helix.cos()) - base);
        Ok(Self {
            root_diameter_m,
            height_m: e,
            count: n,
            helix_rad: helix,
            apex_rad: 2.0 * half_apex,
            flow_area_m2,
            wetted_perimeter_m,
            hydraulic_diameter_m: 4.0 * flow_area_m2 / wetted_perimeter_m,
        })
    }

    /// Flow area relative to a plain tube of the root diameter.
    fn flow_area_ratio(&self) -> f64 {
        self.flow_area_m2 / (0.25 * PI * self.root_diameter_m.powi(2))
    }

    /// Wetted inside area relative to a plain tube of the root diameter.
    pub fn area_ratio(&self) -> f64 {
        self.wetted_perimeter_m / (PI * self.root_diameter_m)
    }

    fn relative_height(&self) -> f64 {
        self.height_m / self.root_diameter_m
    }

    /// Friction relative to a smooth tube of the root diameter. The published
    /// ratio applies from Re 2000 to 80 000 and is held constant outside it.
    fn friction_ratio(&self, reynolds: f64) -> f64 {
        let re = reynolds.clamp(2000.0, 80_000.0);
        let d = self.root_diameter_m;
        let fin_width = 4.0 / 3.0 * self.height_m * (0.5 * self.apex_rad).tan();
        let core = 1.0
            - 0.994
                * (self.count * self.helix_rad.sin() / PI).powf(0.89)
                * (2.0 * self.relative_height()).powf(0.44)
                * ((PI / self.count - fin_width / d) * self.helix_rad.cos()).powf(0.41);
        let limit = core.powf(-1.25) * self.flow_area_ratio().powf(-1.75);
        let smooth_fanning = 0.25 * (0.79 * re.ln() - 1.64).powi(-2);
        limit - 0.0151 / smooth_fanning * (limit - 1.0) * (-re / 6780.0).exp()
    }

    /// Heat–momentum analogy of Wang, Chiou and Lu (1996), Eqs. (24)–(34), with
    /// `h` on the plain area of the root diameter. Their two branches of `g`
    /// differ by 3 % where they meet at `e⁺ = 23`, so they are blended over 20–26.
    fn turbulent_nusselt(&self, reynolds: f64, prandtl: f64, fanning: f64) -> f64 {
        let ratio = self.relative_height();
        let u = (0.5 * fanning).sqrt();
        let roughness_re = ratio * reynolds * u;
        let b =
            (2.45805 - 0.98726 * roughness_re.ln()).exp() * reynolds * ratio * self.helix_rad.cos()
                / self.count.powf(0.7);
        let low = 0.007_705 + 0.321 * roughness_re.ln() / roughness_re;
        let high = 0.065_01 - 0.519_03 / roughness_re + 5.5956 / roughness_re.powi(2);
        let weight = ((roughness_re - 20.0) / 6.0).clamp(0.0, 1.0);
        let g = (low + weight * (high - low)) * self.count * self.helix_rad.tan().powf(0.1)
            / ratio.powf(0.4);
        let stanton = 0.5 * fanning / (1.0 + u * (g * prandtl.powf(0.59) - b));
        stanton * reynolds * prandtl
    }

    /// Fully developed single-phase flow. `reynolds` is `G D_root / μ` with the
    /// mass flux of the actual flow area, as is the returned friction factor.
    ///
    /// Grooves bring no measured gain at low Reynolds number, so the film never
    /// falls below that of a plain tube with the same root diameter. Laminar and
    /// transitional flow follow the plain tube. Above Re 40 000, the end of the
    /// data, the gain over the plain tube is held constant.
    pub fn single_phase_in(
        &self,
        reynolds: f64,
        prandtl: f64,
        envelope: Envelope,
    ) -> Result<GroovedSinglePhase> {
        positive("Reynolds number", reynolds)?;
        positive("Prandtl number", prandtl)?;
        // Both sources define Re and f with the plain flow area of the root
        // diameter, at the same mass flow.
        let area = self.flow_area_ratio();
        let reynolds = reynolds * area;
        let darcy = churchill_darcy_in(reynolds, 0.0, envelope)?
            * self.friction_ratio(reynolds)
            * area.powi(2);
        let turbulent = |re: f64| {
            let data_re = re.min(40_000.0);
            let plain = gnielinski(data_re, prandtl);
            let fanning =
                0.25 * (0.79 * data_re.ln() - 1.64).powi(-2) * self.friction_ratio(data_re);
            let gain = self.turbulent_nusselt(data_re, prandtl, fanning) / plain;
            gain.max(1.0) * gnielinski(re, prandtl)
        };
        let nominal = if reynolds < 2300.0 {
            3.66
        } else {
            self.check_single_phase(reynolds, prandtl, envelope)?;
            if reynolds < 4000.0 {
                3.66 + (reynolds - 2300.0) / 1700.0 * (turbulent(4000.0) - 3.66)
            } else {
                turbulent(reynolds)
            }
        };
        let nusselt = nominal / self.area_ratio();
        positive("grooved-tube Nusselt number", nusselt)?;
        positive("grooved-tube friction factor", darcy)?;
        Ok(GroovedSinglePhase { nusselt, darcy })
    }

    fn check_single_phase(&self, reynolds: f64, prandtl: f64, envelope: Envelope) -> Result<()> {
        let helix = self.helix_rad.to_degrees();
        envelope.check(
            GROOVED_FRICTION,
            &[
                Limit::new("Reynolds number", "", reynolds, 2000.0, 80_000.0),
                Limit::new(
                    "groove height to diameter",
                    "",
                    self.relative_height(),
                    0.0075,
                    0.05,
                )
                .rounded(),
            ],
            || {
                format!(
                    "grooved-tube friction requires Re 2000–80 000 and groove height 0.75–5 % of the inside diameter (Re={reynolds:.0})"
                )
            },
        )?;
        envelope.check(
            GROOVED_CONVECTION,
            &[
                Limit::new("Reynolds number", "", reynolds, 2500.0, 40_000.0),
                Limit::new("Prandtl number", "", prandtl, 5.38, 7.33),
                Limit::millimetres(
                    "inside diameter",
                    self.root_diameter_m,
                    0.006_46,
                    0.008_96,
                )
                .rounded(),
                Limit::millimetres("groove height", self.height_m, 0.000_15, 0.000_2).rounded(),
                Limit::new("groove count", "", self.count, 50.0, 65.0),
                Limit::new("helix angle", "°", helix, 17.0, 25.0).rounded(),
            ],
            || {
                format!(
                    "grooved-tube convection requires water data conditions: Re 2500–40 000, Pr 5.4–7.3, 6.46–8.96 mm inside diameter, 50–65 grooves 0.15–0.20 mm high at 17–25° (Re={reynolds:.0}, Pr={prandtl:.2})"
                )
            },
        )
    }

    /// Two-phase friction gradient, Choi, Kedzierski and Domanski (1999),
    /// Eqs. (15) and (16). Their phase-change number `Δx h_fg / (L g)` equals
    /// `4 q″ / (G D_h g)`. It is held at the lowest tested value for small heat
    /// flux, since the fit vanishes without phase change.
    ///
    /// Callers pass accepted states to `check_two_phase`.
    pub fn two_phase_gradient(
        &self,
        sat: SaturationEndpoints,
        quality: f64,
        mass_flux: f64,
        heat_flux: f64,
    ) -> Result<f64> {
        positive("refrigerant mass flux", mass_flux)?;
        let dh = self.hydraulic_diameter_m;
        let re = mass_flux * dh / sat.liquid.transport.viscosity_pa_s;
        let fanning = 0.00506
            * re.powf(-0.0951)
            * self.phase_change_number(mass_flux, heat_flux).powf(0.1554);
        let volume = quality / sat.vapor.density_kg_m3 + (1.0 - quality) / sat.liquid.density_kg_m3;
        let gradient = 2.0 * fanning * volume * mass_flux.powi(2) / dh;
        positive("grooved-tube two-phase friction gradient", gradient)?;
        Ok(gradient)
    }

    fn phase_change_number(&self, mass_flux: f64, heat_flux: f64) -> f64 {
        (4.0 * heat_flux.abs() / (mass_flux * self.hydraulic_diameter_m * GRAVITY))
            .max(PHASE_CHANGE_NUMBER.0)
    }

    /// Checks an accepted two-phase state against the pressure-drop data.
    pub fn check_two_phase(
        &self,
        mass_flux: f64,
        heat_flux: f64,
        envelope: Envelope,
    ) -> Result<()> {
        let dh = self.hydraulic_diameter_m;
        let phase_change = self.phase_change_number(mass_flux, heat_flux);
        envelope.check(
            GROOVED_TWO_PHASE_FRICTION,
            &[
                Limit::new("mass flux", "kg/(m²·s)", mass_flux, 85.0, 791.0),
                Limit::millimetres("hydraulic diameter", dh, 0.004_339, 0.008_443),
                Limit::new(
                    "phase-change number",
                    "",
                    phase_change,
                    PHASE_CHANGE_NUMBER.0,
                    PHASE_CHANGE_NUMBER.1,
                ),
            ],
            || {
                format!(
                    "grooved-tube two-phase friction requires 85–791 kg/(m²·s), hydraulic diameter 4.3–8.4 mm and a phase-change number below 5620 (calculated {mass_flux:.0} kg/(m²·s), {:.2} mm and {phase_change:.0})",
                    dh * 1000.0
                )
            },
        )
    }
}

/// Local condensation film, Kedzierski and Goncalves (1999), Eq. (11).
#[derive(Debug, Clone, Copy)]
pub struct GroovedCondensation {
    sat: SaturationEndpoints,
    hydraulic_diameter_m: f64,
    reduced_pressure: f64,
    pub liquid_only_reynolds: f64,
    pub liquid_prandtl: f64,
}

impl GroovedCondensation {
    pub fn new_in(
        bore: &GroovedBore,
        sat: SaturationEndpoints,
        mass_flux: f64,
        envelope: Envelope,
    ) -> Result<Self> {
        positive("refrigerant mass flux", mass_flux)?;
        let dh = bore.hydraulic_diameter_m;
        let reduced_pressure = sat.pressure_pa.0 / sat.critical_pressure_pa.0;
        if !(reduced_pressure > 0.0 && reduced_pressure < 1.0) {
            return Err(Error::Unsupported(
                "grooved-tube condensation requires a subcritical pressure".into(),
            ));
        }
        let re = mass_flux * dh / sat.liquid.transport.viscosity_pa_s;
        let pr = sat.liquid.transport.prandtl();
        envelope.check(
            GROOVED_CONDENSATION,
            &[
                // One tube, 8.91 mm inside diameter with 60 grooves.
                Limit::millimetres("hydraulic diameter", dh, 0.005_3, 0.005_6),
                Limit::new("mass flux", "kg/(m²·s)", mass_flux, 57.0, 552.0),
                Limit::new(
                    "reduced pressure",
                    "",
                    reduced_pressure,
                    CONDENSING_REDUCED_PRESSURE.0,
                    CONDENSING_REDUCED_PRESSURE.1,
                ),
                Limit::new("liquid-only Reynolds number", "", re, 3500.0, 24_000.0),
                Limit::new("liquid Prandtl number", "", pr, 1.7, 3.64),
            ],
            || {
                format!(
                    "grooved-tube condensation requires a hydraulic diameter near 5.45 mm, 57–552 kg/(m²·s), reduced pressure 0.22–0.62 and liquid-only Reynolds number 3500–24 000 (calculated {:.2} mm, {mass_flux:.0} kg/(m²·s), {reduced_pressure:.3} and {re:.0})",
                    dh * 1000.0
                )
            },
        )?;
        Ok(Self {
            sat,
            hydraulic_diameter_m: dh,
            reduced_pressure,
            liquid_only_reynolds: re,
            liquid_prandtl: pr,
        })
    }

    /// `h D_h / k_l` from dimensionless inputs. `volume_ratio` is
    /// `(v_v − v_l) / v` at the local quality.
    pub fn nusselt(re: f64, pr: f64, reduced_pressure: f64, volume_ratio: f64, x: f64) -> f64 {
        4.94 * re.powf(0.235)
            * pr.powf(0.308)
            * reduced_pressure.powf(-1.16 * x * x)
            * (-reduced_pressure.log10()).powf(-0.887 * x * x)
            * volume_ratio.powf(2.708 * x)
    }

    pub fn film_coefficient(&self, quality: f64) -> f64 {
        let ratio = self.sat.liquid.density_kg_m3 / self.sat.vapor.density_kg_m3;
        let volume_ratio = (ratio - 1.0) / (quality * ratio + 1.0 - quality);
        Self::nusselt(
            self.liquid_only_reynolds,
            self.liquid_prandtl,
            self.reduced_pressure,
            volume_ratio,
            quality,
        ) * self.sat.liquid.transport.conductivity_w_mk
            / self.hydraulic_diameter_m
    }
}

/// Dimensionless inputs of the boiling correlation.
#[derive(Debug, Clone, Copy)]
pub struct GroovedBoilingNumbers {
    pub liquid_only_reynolds: f64,
    pub liquid_prandtl: f64,
    pub reduced_pressure: f64,
    pub boiling: f64,
    pub bond: f64,
    pub density_ratio: f64,
}

impl GroovedBoilingNumbers {
    /// `h D_h / k_l`, Kedzierski and Lin (2022), Eq. (7).
    pub fn nusselt(&self, x: f64) -> f64 {
        let x2 = x * x;
        let convection = ((1.0 - x) / x).powf(0.8) / self.density_ratio.sqrt();
        713.50
            * self.liquid_only_reynolds.powf(0.53 - 0.64 * x2)
            * self.liquid_prandtl.powf(-0.23 * x2)
            * self.reduced_pressure.powf(-5.80 * x + 7.46 * x2)
            * self.boiling.powf(0.44 - 0.77 * x + 0.40 * x2)
            * self.bond.powf(0.56 - 0.11 * x)
            * convection.powf(-0.068)
            * self.density_ratio.powf(-4.70 * x + 6.22 * x2)
    }
}

/// Local boiling film, Kedzierski and Lin (2022), Eqs. (7) and (8).
#[derive(Debug, Clone, Copy)]
pub struct GroovedBoiling {
    bore: GroovedBore,
    sat: CondenserSaturation,
    mass_flux: f64,
    /// Every input but the boiling number, which follows the heat flux.
    numbers: GroovedBoilingNumbers,
    latent_heat: f64,
    /// Single-phase film of saturated vapor, the end of the path at quality 1.
    vapor_film: f64,
}

impl GroovedBoiling {
    pub fn new(
        fluid: CondenserFluid,
        bore: GroovedBore,
        sat: CondenserSaturation,
        mass_flux: f64,
    ) -> Result<Self> {
        positive("refrigerant mass flux", mass_flux)?;
        let ends = sat.endpoints;
        let (liquid, vapor) = (ends.liquid, ends.vapor);
        let dh = bore.hydraulic_diameter_m;
        let sigma = extended_surface_tension(fluid, ends.temperature_k.0)?;
        let vapor_re = mass_flux * bore.root_diameter_m / vapor.transport.viscosity_pa_s;
        let vapor_flow =
            bore.single_phase_in(vapor_re, vapor.transport.prandtl(), Envelope::QUIET)?;
        Ok(Self {
            bore,
            sat,
            mass_flux,
            numbers: GroovedBoilingNumbers {
                liquid_only_reynolds: mass_flux * dh / liquid.transport.viscosity_pa_s,
                liquid_prandtl: liquid.transport.prandtl(),
                reduced_pressure: ends.pressure_pa.0 / ends.critical_pressure_pa.0,
                boiling: BOILING_NUMBER.0,
                bond: GRAVITY * dh * (liquid.density_kg_m3 - vapor.density_kg_m3) * bore.height_m
                    / (sigma * bore.count),
                density_ratio: liquid.density_kg_m3 / vapor.density_kg_m3,
            },
            latent_heat: vapor.enthalpy_j_kg.0 - liquid.enthalpy_j_kg.0,
            vapor_film: vapor_flow.nusselt * vapor.transport.conductivity_w_mk
                / bore.root_diameter_m,
        })
    }

    pub fn liquid_only_reynolds(&self) -> f64 {
        self.numbers.liquid_only_reynolds
    }

    pub fn liquid_prandtl(&self) -> f64 {
        self.numbers.liquid_prandtl
    }

    /// Factor of Eq. (8) for the glide of a refrigerant mixture.
    pub fn mixture_factor(&self, x: f64) -> f64 {
        let glide = self.sat.glide_k();
        if glide <= 0.0 {
            return 1.0;
        }
        1.0 - 0.166 * (glide / self.sat.endpoints.temperature_k.0).powf(0.12 * x * (1.0 - x))
    }

    /// Film coefficient at a local quality and wetted-area heat flux. The film
    /// uses the lowest tested boiling number when the flux is smaller, and falls
    /// linearly to the vapor film from quality 0.986, the end of the data, to 1.
    pub fn film_coefficient(&self, quality: f64, heat_flux: f64) -> f64 {
        let x = quality.clamp(BOILING_QUALITY.0, BOILING_QUALITY.1);
        let numbers = GroovedBoilingNumbers {
            boiling: (heat_flux / (self.mass_flux * self.latent_heat)).max(BOILING_NUMBER.0),
            ..self.numbers
        };
        let wet = numbers.nusselt(x)
            * self.mixture_factor(x)
            * self.sat.endpoints.liquid.transport.conductivity_w_mk
            / self.bore.hydraulic_diameter_m;
        let dry = ((quality - BOILING_QUALITY.1) / (1.0 - BOILING_QUALITY.1)).clamp(0.0, 1.0);
        wet + dry * (self.vapor_film - wet)
    }

    /// Checks an accepted state against Table 4 of the source.
    pub fn check(&self, heat_flux: f64, envelope: Envelope) -> Result<()> {
        let n = self.numbers;
        let boiling = heat_flux / (self.mass_flux * self.latent_heat);
        let b = &self.bore;
        envelope.check(
            GROOVED_BOILING,
            &[
                Limit::new("mass flux", "kg/(m²·s)", self.mass_flux, 48.0, 859.0),
                Limit::millimetres("inside diameter", b.root_diameter_m, 0.002_11, 0.011_98)
                    .rounded(),
                Limit::millimetres("hydraulic diameter", b.hydraulic_diameter_m, 0.000_95, 0.006_67),
                Limit::millimetres("groove height", b.height_m, 0.0001, 0.000_26).rounded(),
                Limit::new("groove count", "", b.count, 40.0, 82.0),
                Limit::new("helix angle", "°", b.helix_rad.to_degrees(), 6.3, 30.0).rounded(),
                Limit::new("fin apex angle", "°", b.apex_rad.to_degrees(), 11.0, 66.0).rounded(),
                Limit::new(
                    "reduced pressure",
                    "",
                    n.reduced_pressure,
                    BOILING_REDUCED_PRESSURE.0,
                    BOILING_REDUCED_PRESSURE.1,
                ),
                Limit::new(
                    "liquid-only Reynolds number",
                    "",
                    n.liquid_only_reynolds,
                    628.0,
                    23_512.0,
                ),
                Limit::new(
                    "boiling number",
                    "",
                    boiling,
                    BOILING_NUMBER.0,
                    BOILING_NUMBER.1,
                ),
                Limit::new("Bond number", "", n.bond, 3.5e-3, 3.8e-2),
            ],
            || {
                format!(
                    "grooved-tube boiling is outside the published data at {:.0} kg/(m²·s), {:.2} mm inside diameter and {:.2} kW/m²",
                    self.mass_flux,
                    b.root_diameter_m * 1000.0,
                    heat_flux / 1000.0
                )
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{SaturatedPhase, Transport},
        units::{EnthalpyJKg, LengthM, PressurePa, TemperatureK},
    };

    fn grooves(height_mm: f64, count: u32, helix_deg: f64, apex_deg: f64) -> InnerGrooves {
        InnerGrooves {
            height_m: LengthM(height_mm / 1000.0),
            count,
            helix_deg,
            apex_deg,
        }
    }

    /// The tube of the NIST condensation and pressure-drop reports.
    fn nist_tube() -> GroovedBore {
        GroovedBore::new(0.00891, grooves(0.2, 60, 18.0, 50.0)).unwrap()
    }

    #[test]
    fn analytical_published_bore_dimensions_are_reproduced() {
        // NISTIR 6333 Table 1: 60.8 mm², 44.6 mm inside perimeter, D_h 5.45 mm.
        let bore = nist_tube();
        assert!((bore.flow_area_m2 * 1e6 / 60.8 - 1.0).abs() < 0.01);
        assert!((bore.wetted_perimeter_m * 1e3 / 44.6 - 1.0).abs() < 0.015);
        assert!((bore.hydraulic_diameter_m * 1e3 / 5.45 - 1.0).abs() < 0.02);
        // Meyer and Olivier (2011) Table 1: hydraulic diameters of four tubes.
        for (d, dh, e, apex, helix, n) in [
            (14.648, 11.291, 0.399, 46.97, 18.0, 25),
            (14.557, 10.201, 0.395, 43.93, 27.0, 35),
            (17.658, 13.400, 0.480, 38.49, 18.0, 25),
            (17.816, 13.111, 0.467, 41.92, 27.0, 35),
        ] {
            let bore = GroovedBore::new(d / 1000.0, grooves(e, n, helix, apex)).unwrap();
            let ratio = bore.hydraulic_diameter_m * 1000.0 / dh;
            assert!((ratio - 1.0).abs() < 0.08, "D_h ratio {ratio}");
        }
    }

    #[test]
    fn analytical_impossible_grooves_are_rejected() {
        let reason = |g| GroovedBore::new(0.0065, g).unwrap_err().to_string();
        assert!(reason(grooves(0.2, 200, 18.0, 50.0)).contains("do not fit"));
        assert!(reason(grooves(0.2, 60, 0.0, 50.0)).contains("helix"));
        assert!(reason(grooves(0.9, 20, 18.0, 30.0)).contains("10 %"));
        assert!(reason(grooves(0.0, 60, 18.0, 30.0)).contains("height"));
    }

    #[test]
    fn published_water_data_bound_the_single_phase_models() {
        // Wang, Chiou and Lu (1996), Table 1: Nu = C Re^0.8 Pr^0.4 on the root
        // diameter and its plain area. Fin apex angles are not given.
        let mut friction = Vec::new();
        for (d, e, helix, n, c, f_ratio) in [
            (8.96, 0.20, 18.0, 60, 0.0452, 1.97),
            (8.96, 0.15, 25.0, 65, 0.0370, 2.29),
            (8.92, 0.20, 18.0, 60, 0.04086, 1.69),
            (8.96, 0.15, 18.0, 60, 0.0363, 1.59),
            (7.38, 0.15, 17.0, 65, 0.03365, 2.16),
            (6.46, 0.15, 18.0, 60, 0.04165, 2.12),
            (6.48, 0.15, 18.0, 50, 0.04198, 1.57),
        ] {
            let bore = GroovedBore::new(d / 1000.0, grooves(e, n, helix, 50.0)).unwrap();
            let film = bore
                .single_phase_in(30_000.0 / bore.flow_area_ratio(), 6.0, Envelope::STRICT)
                .unwrap();
            let measured = c * 30_000.0_f64.powf(0.8) * 6.0_f64.powf(0.4);
            let ratio = film.nusselt * bore.area_ratio() / measured;
            assert!((0.75..1.10).contains(&ratio), "Nu ratio {ratio} for {d} mm");
            friction.push(bore.friction_ratio(30_000.0) / f_ratio);
        }
        let mean = friction.iter().sum::<f64>() / friction.len() as f64;
        assert!((0.80..1.0).contains(&mean), "mean friction ratio {mean}");
        assert!(friction.iter().all(|r| (0.70..1.10).contains(r)));
    }

    #[test]
    fn analytical_single_phase_flow_is_continuous_and_never_below_plain() {
        let bore = GroovedBore::new(0.0065, grooves(0.15, 60, 18.0, 40.0)).unwrap();
        let at = |re: f64, pr| bore.single_phase_in(re, pr, Envelope::QUIET).unwrap();
        for pr in [0.9, 2.5, 7.0] {
            let mut previous = at(500.0, pr);
            let mut re = 500.0_f64;
            while re < 400_000.0 {
                re *= 1.002;
                let next = at(re, pr);
                let change = next.nusselt / previous.nusselt;
                assert!((0.995..1.05).contains(&change), "Nu step {change} at {re}");
                assert!((0.98..1.02).contains(&(next.darcy / previous.darcy)));
                let envelope_re = re * bore.flow_area_ratio();
                let plain =
                    super::super::round_tube_nusselt_in(envelope_re, pr, Envelope::QUIET).unwrap();
                assert!(next.nusselt * bore.area_ratio() >= plain * (1.0 - 1e-12));
                previous = next;
            }
        }
        assert!(
            bore.single_phase_in(60_000.0, 6.0, Envelope::STRICT)
                .is_err()
        );
    }

    #[test]
    #[allow(clippy::approx_constant, reason = "a measured quality of 0.318")]
    fn published_condensation_data_are_predicted() {
        // Kedzierski and Goncalves, NISTIR 6095 (1997), Appendix B:
        // Nu, Re, x, p/p_c, (v_v − v_l)/v, Pr. A sample of the readings, with
        // one near-dry R134a point that the fit overpredicts by 42 %.
        let readings = [
            // R32
            (217.7, 7719.0, 0.747, 0.278, 1.26, 1.70),
            (186.9, 7717.0, 0.490, 0.278, 1.86, 1.70),
            (153.1, 7716.0, 0.318, 0.278, 2.73, 1.70),
            // R125
            (310.6, 18370.0, 0.852, 0.452, 1.04, 3.27),
            // R410A
            (234.3, 14240.0, 0.775, 0.302, 1.18, 2.20),
            (208.0, 14250.0, 0.513, 0.302, 1.71, 2.19),
            (176.4, 14260.0, 0.336, 0.302, 2.45, 2.19),
            (288.3, 21280.0, 0.711, 0.304, 1.28, 2.20),
            // R134a
            (198.6, 10510.0, 0.418, 0.236, 2.17, 3.63),
            (172.2, 10510.0, 0.276, 0.236, 3.13, 3.63),
            (261.3, 8567.0, 0.911, 0.254, 1.04, 3.62),
        ];
        let mut deviation = 0.0;
        for (nu, re, x, p, sv, pr) in readings {
            let ratio = GroovedCondensation::nusselt(re, pr, p, sv, x) / nu;
            assert!((0.75..1.45).contains(&ratio), "{ratio} at Nu {nu}");
            deviation += (ratio - 1.0_f64).abs() / readings.len() as f64;
        }
        assert!(deviation < 0.15, "mean absolute deviation {deviation}");
    }

    #[test]
    fn analytical_published_boiling_curve_shape_is_reproduced() {
        // Kedzierski and Lin (2022), Figure 10, uniform heating. The figure
        // omits the conductivity, so ratios are compared.
        let numbers = GroovedBoilingNumbers {
            liquid_only_reynolds: 5000.0,
            liquid_prandtl: 4.0,
            reduced_pressure: 0.2,
            boiling: 1e-4,
            bond: 0.015,
            density_ratio: 30.0,
        };
        let middle = numbers.nusselt(0.5);
        assert!((middle / 176.0 - 1.0).abs() < 0.02, "{middle}");
        assert!((numbers.nusselt(0.1) / middle / (1.5 / 2.27) - 1.0).abs() < 0.06);
        assert!((numbers.nusselt(0.9) / middle / (3.1 / 2.27) - 1.0).abs() < 0.06);
    }

    fn phase(density: f64, enthalpy: f64, viscosity: f64) -> SaturatedPhase {
        SaturatedPhase {
            density_kg_m3: density,
            enthalpy_j_kg: EnthalpyJKg(enthalpy),
            entropy_j_kgk: 1000.0,
            transport: Transport {
                viscosity_pa_s: viscosity,
                conductivity_w_mk: 0.09,
                cp_j_kgk: 1700.0,
            },
        }
    }

    #[test]
    fn published_pressure_drop_data_are_predicted() {
        // NISTIR 6333 (1999). Measured Δp (kPa), G, length (m), inlet and outlet
        // quality, h_fg (kJ/kg), v_f, v_g (m³/kg), μ_f (1e-7 Pa·s).
        // Appendix A, condensation in the NIST tube. Appendix C, the 5/16 in tube.
        let small = GroovedBore {
            hydraulic_diameter_m: 0.004_339,
            ..nist_tube()
        };
        let nist = GroovedBore {
            hydraulic_diameter_m: 0.00545,
            ..nist_tube()
        };
        for (bore, dp, g, length, x_in, x_out, h_fg, v_f, v_g, mu) in [
            (
                nist, 5.207, 335.11, 1.587, 0.9999, 0.834, 253.72, 0.00108, 0.01642, 1037.0,
            ),
            (
                nist, 3.779, 268.85, 1.588, 0.76, 0.476, 266.46, 0.00105, 0.019485, 1129.0,
            ),
            (
                nist, 1.638, 232.55, 1.587, 0.481, 0.212, 266.05, 0.00105, 0.019375, 1126.0,
            ),
            (
                nist, 4.074, 468.06, 1.587, 0.962, 0.758, 93.17, 0.00091, 0.007185, 1189.0,
            ),
        ] {
            let sat = SaturationEndpoints {
                pressure_pa: PressurePa(2e6),
                temperature_k: TemperatureK(305.0),
                critical_pressure_pa: PressurePa(5.795e6),
                liquid: phase(1.0 / v_f, 0.0, mu * 1e-7),
                vapor: phase(1.0 / v_g, h_fg * 1000.0, 1.3e-5),
            };
            // Uniform heat flux over the section.
            let flux =
                g * bore.hydraulic_diameter_m * (x_in - x_out) * h_fg * 1000.0 / (4.0 * length);
            let friction = bore
                .two_phase_gradient(sat, 0.5 * (x_in + x_out), g, flux)
                .unwrap()
                * length;
            let acceleration = (x_out - x_in) * (v_g - v_f) * g * g;
            let ratio = (friction + acceleration) / (dp * 1000.0);
            assert!((0.80..1.25).contains(&ratio), "{ratio} at {dp} kPa");
        }
        // The same state loses more pressure in the smaller bore.
        let sat = SaturationEndpoints {
            pressure_pa: PressurePa(2e6),
            temperature_k: TemperatureK(305.0),
            critical_pressure_pa: PressurePa(5.795e6),
            liquid: phase(950.0, 0.0, 1.1e-4),
            vapor: phase(55.0, 260_000.0, 1.3e-5),
        };
        let gradient = |bore: &GroovedBore, q| bore.two_phase_gradient(sat, 0.5, 300.0, q).unwrap();
        assert!(gradient(&small, 1e4) > gradient(&nist, 1e4));
        // No phase change keeps the friction of the lowest tested value.
        assert!(gradient(&nist, 0.0) > 0.7 * gradient(&nist, 1e4));
    }
}
