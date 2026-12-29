use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    correlation::{Envelope, Limit},
    microchannel::{LouverFin, MicrochannelCore, MicrochannelDerived},
    model::{AirProperties, AirState, AirTransport, HumidityInput},
    positive,
    units::TemperatureK,
};

use super::airside;

pub(super) const WATER_FILM_RESISTANCE_M2K_W: f64 = 0.0001 / 0.60;
const KIM_BULLARD: &str = "Kim and Bullard (2002) dry louvered flat-tube fin";
const CHANG_WANG: &str = "Chang and Wang (1997) dry louvered flat-tube fin";
/// Louver Reynolds numbers of the dry fins that Kim and Bullard measured.
const DRY_REYNOLDS: (f64, f64) = (100.0, 600.0);

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LouverPerformance {
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub correlation_version: thermocoil_core::persist::Text,
    pub reynolds_louver: f64,
    pub prandtl: f64,
    pub inlet_moist_air_mass_flux_kg_m2s: f64,
    pub colburn_j: f64,
    pub surface_friction_factor: f64,
    pub film_w_m2k: f64,
    pub fin_efficiency: f64,
    pub friction_loss_pa: f64,
    pub entrance_exit_loss_pa: f64,
    pub acceleration_pa: f64,
}

/// Moist mass flux through the least free area, and its Reynolds number on the
/// louver pitch.
fn louver_flow(
    fin: &LouverFin,
    geometry: MicrochannelDerived,
    transport: AirTransport,
    inlet: AirState,
    dry_air_mass_flow: f64,
) -> (f64, f64) {
    let moist_ratio = 1.0 + inlet.humidity_ratio_kg_kgda;
    let g = dry_air_mass_flow * moist_ratio / geometry.free_area_m2;
    (g, g * fin.louver_pitch_m.0 / transport.viscosity_pa_s)
}

/// Enters the louver Reynolds number of dry fins in `envelope` when it lies
/// outside the source data. For a caller that goes on without the correlation.
pub(super) fn record_dry_flow(
    fin: &LouverFin,
    geometry: MicrochannelDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass_flow: f64,
    envelope: Envelope,
) -> Result<()> {
    let (_, re) = louver_flow(
        fin,
        geometry,
        air.transport(inlet)?,
        inlet,
        dry_air_mass_flow,
    );
    let (low, high) = DRY_REYNOLDS;
    envelope.check(
        KIM_BULLARD,
        &[Limit::new("louver Reynolds number", "", re, low, high)],
        || format!("Kim–Bullard louver Reynolds number {re:.1}"),
    )
}

pub(super) fn predict(
    fin: &LouverFin,
    core: &MicrochannelCore,
    geometry: MicrochannelDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass_flow: f64,
    wet_coolant: Option<TemperatureK>,
) -> Result<LouverPerformance> {
    let depth = core.tube.width_m.0;
    let tp = core.transverse_pitch_m.0;
    let gap = tp - core.tube.height_m.0;
    let fp = fin.fin_pitch_m.0;
    let lp = fin.louver_pitch_m.0;
    let ll = fin.louver_length_m.0;
    let t = fin.thickness_m.0;
    let nominal = |value: f64, specified: f64| (value - specified).abs() <= 1e-8;
    if !nominal(depth, 0.020)
        || !nominal(tp, 0.01015)
        || !nominal(gap, 0.00815)
        || !nominal(lp, 0.0017)
        || !nominal(ll, 0.0064)
        || !nominal(t, 0.0001)
        || !(0.001..=0.0014).contains(&fp)
        || !(15.0..=27.0).contains(&fin.angle_deg)
    {
        return Err(Error::Unsupported(
            "Kim–Bullard requires the 20 mm family with 10.15 mm tube pitch, 8.15 mm gap, 1.7 mm louver pitch, 6.4 mm louver length, 0.10 mm fin thickness, 1.0–1.4 mm fin pitch and 15–27° louvers".into(),
        ));
    }
    if !(273.15..=333.15).contains(&inlet.temperature_k.0)
        || !(98_000.0..=103_000.0).contains(&inlet.pressure_pa.0)
    {
        return Err(Error::Unsupported(
            "Kim–Bullard requires inlet air at 0–60 °C and 98–103 kPa absolute".into(),
        ));
    }
    let transport = air.transport(inlet)?;
    positive("louver air viscosity", transport.viscosity_pa_s)?;
    positive("louver air conductivity", transport.conductivity_w_mk)?;
    let (g, re) = louver_flow(fin, geometry, transport, inlet, dry_air_mass_flow);
    let cp = inlet.cp_j_kgda_k / (1.0 + inlet.humidity_ratio_kg_kgda);
    let pr = cp * transport.viscosity_pa_s / transport.conductivity_w_mk;
    positive("louver air Prandtl number", pr)?;
    let wet = wet_coolant.is_some();
    let (low, high) = if wet { (80.0, 300.0) } else { DRY_REYNOLDS };
    if !(low..=high).contains(&re) {
        return Err(Error::Unsupported(format!(
            "Kim–Bullard louver Reynolds number must be {low:.0}–{high:.0} (calculated {re:.1})"
        )));
    }
    let angle = fin.angle_deg / 90.0;
    // Dry Eqs. (13)–(14) and wet Eqs. (17)–(18) are separate regressions.
    let (j, f) = if wet {
        (
            re.powf(-0.512)
                * angle.powf(0.25)
                * (fp / lp).powf(-0.171)
                * (gap / lp).powf(-0.29)
                * (depth / lp).powf(-0.248)
                * (ll / lp).powf(0.68)
                * (tp / lp).powf(-0.275)
                * (t / lp).powf(-0.05),
            re.powf(-0.798)
                * angle.powf(0.395)
                * (fp / lp).powf(-2.635)
                * (gap / lp).powf(-1.22)
                * (depth / lp).powf(0.823)
                * (ll / lp).powf(1.97),
        )
    } else {
        (
            re.powf(-0.487)
                * angle.powf(0.257)
                * (fp / lp).powf(-0.13)
                * (gap / lp).powf(-0.29)
                * (depth / lp).powf(-0.235)
                * (ll / lp).powf(0.68)
                * (tp / lp).powf(-0.279)
                * (t / lp).powf(-0.05),
            re.powf(-0.781)
                * angle.powf(0.444)
                * (fp / lp).powf(-1.682)
                * (gap / lp).powf(-1.22)
                * (depth / lp).powf(0.818)
                * (ll / lp).powf(1.97),
        )
    };
    let film = j * g * cp * pr.powf(-2.0 / 3.0);
    positive("louver air film", film)?;
    let fin_film = if let Some(coolant) = wet_coolant {
        wet_fin_film(air, inlet, coolant, film)?
    } else {
        film
    };
    let ml = (2.0 * fin_film / (fin.material.conductivity_w_mk * t) * (1.0 + t / depth)).sqrt()
        * (0.5 * gap - t);
    let eta = if ml > 1e-8 { ml.tanh() / ml } else { 1.0 };
    Ok(LouverPerformance {
        correlation_version: if wet {
            "kim-bullard-wet-louver/1"
        } else {
            "kim-bullard-dry-louver/1"
        },
        reynolds_louver: re,
        prandtl: pr,
        inlet_moist_air_mass_flux_kg_m2s: g,
        colburn_j: j,
        surface_friction_factor: f,
        film_w_m2k: film,
        fin_efficiency: eta,
        friction_loss_pa: 0.0,
        entrance_exit_loss_pa: 0.0,
        acceleration_pa: 0.0,
    })
}

/// A dry louver film without a matching friction prediction.
pub(super) struct LouverFilm {
    pub film_w_m2k: f64,
    pub reynolds_louver: f64,
}

/// Chang and Wang (1997) generalized louver-fin heat transfer, over the
/// database ranges tabulated with the equation in Table 1 of
/// https://www.intechopen.com/chapters/53343. The Modelica Standard Library
/// (`kc_flatTube`) restates the same equation. It is a plain power law, so an
/// extended rating can evaluate it outside those ranges.
pub(super) fn chang_wang_film(
    fin: &LouverFin,
    core: &MicrochannelCore,
    geometry: MicrochannelDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass_flow: f64,
    envelope: Envelope,
) -> Result<LouverFilm> {
    let depth = core.tube.width_m.0;
    let tp = core.transverse_pitch_m.0;
    let gap = tp - core.tube.height_m.0;
    let fp = fin.fin_pitch_m.0;
    let lp = fin.louver_pitch_m.0;
    let ll = fin.louver_length_m.0;
    let t = fin.thickness_m.0;
    for (name, value, low, high) in [
        ("louver pitch", lp, 0.5, 3.0),
        ("fin pitch", fp, 0.51, 5.08),
        ("fin height", gap, 2.84, 20.0),
        ("louver cut length", ll, 2.13, 18.5),
        ("flow depth", depth, 15.6, 57.4),
        ("tube pitch", tp, 7.51, 25.0),
        ("fin thickness", t, 0.025, 0.16),
    ] {
        envelope.check(
            CHANG_WANG,
            &[Limit::millimetres(name, value, low / 1000.0, high / 1000.0).rounded()],
            || {
                format!(
                    "Chang–Wang louver data cover {name} {low}–{high} mm (entered {:.3} mm)",
                    value * 1000.0
                )
            },
        )?;
    }
    envelope.check(
        CHANG_WANG,
        &[Limit::new("louver angle", "°", fin.angle_deg, 9.5, 35.9)],
        || {
            format!(
                "Chang–Wang louver data cover louver angles 9.5–35.9° (entered {:.1}°)",
                fin.angle_deg
            )
        },
    )?;
    let transport = air.transport(inlet)?;
    positive("louver air viscosity", transport.viscosity_pa_s)?;
    positive("louver air conductivity", transport.conductivity_w_mk)?;
    let moist_ratio = 1.0 + inlet.humidity_ratio_kg_kgda;
    let g = dry_air_mass_flow * moist_ratio / geometry.free_area_m2;
    let cp = inlet.cp_j_kgda_k / moist_ratio;
    let re = g * lp / transport.viscosity_pa_s;
    positive("louver Reynolds number", re)?;
    envelope.check(
        CHANG_WANG,
        &[Limit::new("louver Reynolds number", "", re, 100.0, 3000.0)],
        || format!("Chang–Wang louver Reynolds number must be 100–3000 (calculated {re:.1})"),
    )?;
    let pr = cp * transport.viscosity_pa_s / transport.conductivity_w_mk;
    positive("louver air Prandtl number", pr)?;
    let j = re.powf(-0.49)
        * (fin.angle_deg / 90.0).powf(0.27)
        * (fp / lp).powf(-0.14)
        * (gap / lp).powf(-0.29)
        * (depth / lp).powf(-0.23)
        * (ll / lp).powf(0.68)
        * (tp / lp).powf(-0.28)
        * (t / lp).powf(-0.05);
    let film = j * g * cp * pr.powf(-2.0 / 3.0);
    positive("louver air film", film)?;
    Ok(LouverFilm {
        film_w_m2k: film,
        reynolds_louver: re,
    })
}

fn wet_fin_film(
    air: &dyn AirProperties,
    inlet: AirState,
    coolant: TemperatureK,
    film: f64,
) -> Result<f64> {
    let test_dry_bulb = (299.15..=301.15).contains(&inlet.temperature_k.0);
    let humidity_at = |celsius| {
        air.at_temperature(
            inlet.pressure_pa,
            inlet.temperature_k,
            HumidityInput::WetBulbK(TemperatureK::from_celsius(celsius)),
        )
        .map(|state| state.humidity_ratio_kg_kgda)
    };
    if !test_dry_bulb
        || !(humidity_at(18.0)?..=humidity_at(20.0)?).contains(&inlet.humidity_ratio_kg_kgda)
    {
        return Err(Error::Unsupported(
            "Fully wet Kim–Bullard louvers require 26–28 °C dry bulb and 18–20 °C wet bulb.".into(),
        ));
    }
    let dew = inlet
        .dew_point_k
        .ok_or_else(|| Error::Unsupported("Fully wet louvers require a dew point.".into()))?;
    if dew.0 <= coolant.0 || coolant.0 < 273.16 {
        return Err(Error::Unsupported(
            "Fully wet louvers require coolant above freezing and below the air dew point.".into(),
        ));
    }
    // Eqs. (9) and (12), using a bank-average reference from the available liquid
    // surface temperature interval to evaluate the saturated-air enthalpy slope.
    let saturation = |temperature| {
        air.at_temperature(
            inlet.pressure_pa,
            temperature,
            HumidityInput::RelativeHumidity(1.0),
        )
    };
    let b = (saturation(dew)?.enthalpy_j_kgda - saturation(coolant)?.enthalpy_j_kgda)
        / (dew.0 - coolant.0);
    positive("wet fin saturated-air enthalpy slope", b)?;
    Ok((inlet.cp_j_kgda_k / (b * film) + WATER_FILM_RESISTANCE_M2K_W).recip())
}

pub(super) fn verify_fully_wet(
    model: &crate::CellModel<'_>,
    faces: [AirState; 2],
    surface_k: [f64; 2],
    wet_fraction: f64,
) -> Result<()> {
    if wet_fraction < 1.0 - 1e-8 {
        return Err(Error::Unsupported(
            "Fully wet Kim–Bullard louvers require wet contact throughout each air strip.".into(),
        ));
    }
    let core = model.project.active_microchannel()?;
    let fin = core.louver_fin.as_ref().expect("validated louvered core");
    let t = fin.thickness_m.0;
    let gap = core.transverse_pitch_m.0 - core.tube.height_m.0;
    let half_span = gap * 0.5 - t;
    let length_ratio = 1.0 + t / core.tube.width_m.0;
    for (air, base) in faces.into_iter().zip(surface_k) {
        let dew = air.dew_point_k.ok_or_else(|| {
            Error::Unsupported("Fully wet louvers require an air dew point.".into())
        })?;
        let saturated = model.air.liquid_water_interface(air.pressure_pa, dew)?;
        let latent_heat = saturated.vapor_enthalpy_j_kg - saturated.liquid_enthalpy_j_kg;
        let latent_multiplier = latent_heat * saturated.saturation_slope_per_k / air.cp_j_kgda_k;
        let equivalent_air = dew.0 + (air.temperature_k.0 - dew.0) / (1.0 + latent_multiplier);
        let combined_film = model.air_film * (1.0 + latent_multiplier);
        let water_factor = 1.0 + WATER_FILM_RESISTANCE_M2K_W * combined_film;
        let m_l = half_span
            * (2.0 * combined_film * length_ratio
                / (water_factor * fin.material.conductivity_w_mk * t))
                .sqrt();
        // The tangent to saturated humidity at the dew point bounds the
        // condensation heating below dew. The contact surface temperature
        // overestimates the base metal temperature by the film's temperature rise.
        let tip = equivalent_air - (equivalent_air - base) / (water_factor * m_l.cosh());
        if tip >= dew.0 {
            return Err(Error::Unsupported(format!(
                "Fully wet louver fin-tip bound {:.2} °C reaches the local {:.2} °C dew point.",
                tip - 273.15,
                dew.celsius()
            )));
        }
    }
    Ok(())
}

impl LouverPerformance {
    pub(super) fn outlet(
        &mut self,
        fin: &LouverFin,
        geometry: MicrochannelDerived,
        air: &dyn AirProperties,
        inlet: AirState,
        isobaric: AirState,
    ) -> Result<(AirState, f64)> {
        let sigma = geometry.free_area_m2 / geometry.frontal_area_m2;
        let g2_half = 0.5 * self.inlet_moist_air_mass_flux_kg_m2s.powi(2);
        let surface =
            self.surface_friction_factor * geometry.active_external_area_m2 / geometry.free_area_m2;
        let wet = self.correlation_version == "kim-bullard-wet-louver/1";
        let moist_flux_ratio_sq = ((1.0 + isobaric.humidity_ratio_kg_kgda)
            / (1.0 + inlet.humidity_ratio_kg_kgda))
            .powi(2);
        // Dry Eq. (12) and wet Eq. (15), expressed as a static balance.
        airside::solve_outlet(air, inlet, isobaric, |v_in, v_out, change| {
            let (v_out, change) = if wet {
                let condensed_mass_correction = (moist_flux_ratio_sq - 1.0) * v_out;
                (
                    v_out + condensed_mass_correction,
                    change + condensed_mass_correction,
                )
            } else {
                (v_out, change)
            };
            self.friction_loss_pa = g2_half * surface * 0.5 * (v_in + v_out);
            self.acceleration_pa = g2_half * (1.0 + sigma.powi(2)) * change;
            self.entrance_exit_loss_pa =
                g2_half * (fin.contraction_loss_k * v_in + fin.expansion_loss_k * v_out);
            self.friction_loss_pa + self.acceleration_pa + self.entrance_exit_loss_pa
        })
    }
}
