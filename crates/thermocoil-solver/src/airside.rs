use serde::{Deserialize, Serialize};
use thermocoil_core::{
    Error, Result,
    correlation::{Envelope, FIN_CHANNEL, FIN_CHANNEL_ID, Limit, stephan_plate_nusselt},
    geometry::{Arrangement, FinCut, FinSlits, PlateFin, RoundDerived, RoundTube},
    model::{AirBackend, AirProperties, AirState, AirsideModel, Project},
    positive,
    units::{PressurePa, TemperatureK},
};

/// Airflow range of the plain-fin correlation. Wang, Chi and Chang (2000) state
/// limits for the coil dimensions only, so these are read from the test points
/// in their Figs. 1–4. Tubes up to 10.1 mm were tested from about 0.3 to 6 m/s
/// face velocity, at collar Reynolds numbers from about 300 to 7000. Tubes of
/// 13.2 and 13.3 mm were tested from about 820 to far above 7000.
const DRY_RE_MIN: f64 = 300.0;
const DRY_RE_MAX: f64 = 7000.0;
const DRY_FACE_VELOCITY_MIN: f64 = 0.3;
const DRY_FACE_VELOCITY_MAX: f64 = 6.0;
const DRY_SMALL_TUBE_MAX_M: f64 = 0.0101;
/// Collar Reynolds numbers at which tubes of 6.7 to 13.3 mm were tested. The
/// face velocity is not limited here: on the smallest tubes 5000 is above 6 m/s.
const DRY_RE_COMMON_MIN: f64 = 800.0;
const DRY_RE_COMMON_MAX: f64 = 5000.0;
/// Largest tube of the plain-fin correlation. The paper states 12.7 mm, but its
/// Table 1 lists 14 of the coils behind it with tubes of 13.233 and 13.335 mm.
/// These are probably 12.7 mm tubes after expansion into the fins.
const DRY_TUBE_MAX_M: f64 = 0.01334;
const HERRINGBONE_RE_MIN: f64 = 300.0;
const HERRINGBONE_RE_MAX: f64 = 8000.0;
const LOUVER_RE_MIN: f64 = 300.0;
const LOUVER_RE_MAX: f64 = 7000.0;
const SLIT_RE_MIN: f64 = 500.0;
const SLIT_RE_MAX: f64 = 2230.0;
/// Mean measured film of the four production slit coils in Nasuta (2017),
/// Appendix D, over the Wang plain-fin film of the same coil: 1.37–1.62 by
/// coil. Four prototype coils with suspected poor fin contact gave 1.07–1.26.
const SLIT_FILM_GAIN: f64 = 1.5;
/// Measured correction of the slit friction fit, Nasuta (2017), section 6.4.2.
const SLIT_FRICTION_CORRECTION: f64 = 0.834;
/// Reynolds numbers of the six coils that Wang, Lee and Sheu (2001) tested
/// themselves, read from their Fig. 2. They state no range for the other 50.
const WANG_SLIT_RE_MIN: f64 = 250.0;
const WANG_SLIT_RE_MAX: f64 = 5700.0;
/// Where their two j equations for three or more rows meet.
pub(super) const WANG_SLIT_RE_STEP: f64 = 700.0;
/// The smallest fin collar on which the selector uses their equations, 10%
/// below the smallest tested one. On 5.4 mm collars the equations gave 19–56%
/// too little of the pressure drops that Nasuta measured.
pub(super) const WANG_SLIT_COLLAR_MIN_M: f64 = 0.0068;
/// The louver exponents contain `ln(Re) - c` terms that lose meaning far below
/// the data, so no louvered or slit rating is evaluated under this value.
const CUT_FIN_RE_FLOOR: f64 = 150.0;
const WET_RE_MIN: f64 = 300.0;
const WET_RE_MAX: f64 = 5500.0;
const WET_FACE_VELOCITY_MIN: f64 = 0.3;
const WET_FACE_VELOCITY_MAX: f64 = 4.5;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AirsidePerformance {
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub correlation_version: thermocoil_core::persist::Text,
    pub minimum_free_flow_area_m2: f64,
    pub hydraulic_diameter_m: f64,
    pub inlet_moist_air_mass_flux_kg_m2s: f64,
    pub reynolds_collar: f64,
    pub prandtl: f64,
    pub colburn_j: f64,
    pub surface_friction_factor: f64,
    pub film_w_m2k: f64,
    pub friction_loss_pa: f64,
    pub acceleration_pa: f64,
}

pub(super) fn minimum_area(project: &Project, d: RoundDerived) -> Result<f64> {
    let g = &project.geometry;
    if g.arrangement == Arrangement::Inline || g.rows == 1 {
        return Ok(d.tube_plane_free_area_m2);
    }
    let dc = d.airside_tube_diameter_m;
    let pt = g.transverse_pitch_m.0;
    let diagonal_pitch = g.longitudinal_pitch_m.0.hypot(0.5 * pt);
    let diagonal_area_ratio = 2.0 * (diagonal_pitch - dc) / (pt - dc);
    let minimum_area = if g.envelope.is_some() && diagonal_area_ratio < 1.0 {
        // Only the repeating tube lanes constrict at the diagonal throat.
        let tubes = f64::from(g.tubes_per_row);
        let transverse_width = d.height_m - tubes * dc;
        let diagonal_width = d.height_m - tubes * pt + 2.0 * tubes * (diagonal_pitch - dc);
        d.tube_plane_free_area_m2 * (diagonal_width / transverse_width)
    } else {
        d.tube_plane_free_area_m2 * diagonal_area_ratio.min(1.0)
    };
    positive("minimum airside flow area", minimum_area)?;
    Ok(minimum_area)
}

/// Whether the plain-fin correlation was tested with slow air on tubes of this
/// outside diameter.
fn dry_small_tube(outside_diameter_m: f64) -> bool {
    // A diameter entered in millimetres can round to just above the limit.
    outside_diameter_m <= DRY_SMALL_TUBE_MAX_M * (1.0 + 1e-9)
}

/// The volume flows at the inlet state between which the correlation of
/// `project` covers the airflow.
pub(super) fn volume_limits(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
) -> Result<[f64; 2]> {
    let area = minimum_area(project, d)?;
    let viscosity = air.transport(inlet)?.viscosity_pa_s;
    positive("air viscosity", viscosity)?;
    positive("inlet dry-air specific volume", inlet.volume_m3_kgda)?;
    let volume_per_re = (area * viscosity * inlet.volume_m3_kgda)
        / (d.airside_tube_diameter_m * (1.0 + inlet.humidity_ratio_kg_kgda));
    positive("air volume per collar Reynolds number", volume_per_re)?;
    // Keep the computed endpoints inside the inclusive envelope after rounding
    // the volume-to-mass conversion and recomputing the Reynolds number.
    let inward = 16.0 * f64::EPSILON;
    if project.setup.airside_model == AirsideModel::WangWet {
        return Ok([
            (WET_RE_MIN * volume_per_re).max(WET_FACE_VELOCITY_MIN * d.frontal_area_m2)
                * (1.0 + inward),
            (WET_RE_MAX * volume_per_re).min(WET_FACE_VELOCITY_MAX * d.frontal_area_m2)
                * (1.0 - inward),
        ]);
    }
    if project.setup.airside_model == AirsideModel::WangDry
        && dry_small_tube(project.geometry.outside_diameter_m.0)
    {
        let slowest = (DRY_RE_MIN * volume_per_re).max(DRY_FACE_VELOCITY_MIN * d.frontal_area_m2);
        let fastest = (DRY_RE_MAX * volume_per_re).min(DRY_FACE_VELOCITY_MAX * d.frontal_area_m2);
        return Ok([
            slowest.min(DRY_RE_COMMON_MIN * volume_per_re) * (1.0 + inward),
            fastest.max(DRY_RE_COMMON_MAX * volume_per_re) * (1.0 - inward),
        ]);
    }
    let (min, max) = match project.setup.airside_model {
        AirsideModel::WangHerringboneDry => (HERRINGBONE_RE_MIN, HERRINGBONE_RE_MAX),
        AirsideModel::WangLouverDry => (LOUVER_RE_MIN, LOUVER_RE_MAX),
        AirsideModel::NasutaSlitDry => (SLIT_RE_MIN, SLIT_RE_MAX),
        AirsideModel::WangSlitDry => (WANG_SLIT_RE_MIN, WANG_SLIT_RE_MAX),
        _ => (DRY_RE_COMMON_MIN, DRY_RE_MAX),
    };
    Ok([
        min * (1.0 + inward) * volume_per_re,
        max * (1.0 - inward) * volume_per_re,
    ])
}

/// Kelvin offset for reporting air and coolant temperatures in the envelope.
const KELVIN: f64 = 273.15;
/// Envelope names of the round-tube airside correlations.
pub const WANG_DRY: &str = "Wang, Chi and Chang (2000) dry plain fin";
pub const WANG_HERRINGBONE: &str = "Wang, Jang and Chiou (1999) dry herringbone fin";
pub const WANG_WET: &str = "Wang, Hsieh and Lin (1997) fully wet plain fin";
pub const WANG_LOUVER: &str = "Wang, Lee, Chang and Lin (1999) dry louvered fin";
pub const NASUTA_SLIT: &str = "Nasuta (2017) dry slit fin";
pub const WANG_SLIT: &str = "Wang, Lee and Sheu (2001) dry slit fin";

/// A dimension that the source data held at one nominal value.
fn nominal_mm(quantity: &'static str, value: f64, reference: f64) -> Limit {
    Limit::millimetres(quantity, value, reference - 1e-8, reference + 1e-8)
}

pub(super) fn predict(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    coolant: TemperatureK,
    envelope: Envelope,
) -> Result<Option<AirsidePerformance>> {
    let mass = project.air.dry_air_mass_flow_kg_s.0;
    predict_at(project, d, air, inlet, mass, coolant, envelope)
}

/// The inlet air that the dry round-tube correlations are used for.
fn check_dry_air(correlation: &'static str, inlet: AirState, envelope: Envelope) -> Result<()> {
    let (t, p) = (inlet.temperature_k.0, inlet.pressure_pa.0);
    envelope.check(
        correlation,
        &[
            Limit::new("inlet air temperature", "K", t, KELVIN, KELVIN + 60.0),
            Limit::kilopascals("inlet air pressure", p, 98_000.0, 103_000.0),
        ],
        || "dry airside prediction requires 0–60 °C and 98–103 kPa absolute".into(),
    )
}

/// The airside prediction for a bank whose whole face carries `dry_air_mass`
/// at `inlet`. A face-mapped lane is evaluated at its own inlet state and at
/// the bank flow that gives its local face mass flux. `None` for the models
/// without a friction equation: see [`channel_at`] and [`louver_film`].
pub(super) fn predict_at(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass: f64,
    coolant: TemperatureK,
    envelope: Envelope,
) -> Result<Option<AirsidePerformance>> {
    let selection = project.setup.airside_model;
    if matches!(
        selection,
        AirsideModel::Prescribed | AirsideModel::PirompugdPartlyWet | AirsideModel::FinChannel
    ) || one_louvered_row(project)
    {
        return Ok(None);
    }
    match selection {
        AirsideModel::WangDry => check_dry_air(WANG_DRY, inlet, envelope)?,
        AirsideModel::WangHerringboneDry => check_dry_air(WANG_HERRINGBONE, inlet, envelope)?,
        AirsideModel::WangLouverDry => check_dry_air(WANG_LOUVER, inlet, envelope)?,
        AirsideModel::NasutaSlitDry => check_dry_air(NASUTA_SLIT, inlet, envelope)?,
        AirsideModel::WangSlitDry => check_dry_air(WANG_SLIT, inlet, envelope)?,
        AirsideModel::WangWet => envelope.check(
            WANG_WET,
            &[Limit::kilopascals(
                "inlet air pressure",
                inlet.pressure_pa.0,
                100_000.0,
                103_000.0,
            )],
            || "Wang fully wet transport requires 100–103 kPa absolute".into(),
        )?,
        _ => {}
    }
    let g = &project.geometry;
    let fin = g.fin.as_ref().ok_or_else(|| {
        Error::Unsupported("predicted airside performance requires plate fins".into())
    })?;
    let dc = d.airside_tube_diameter_m;
    let pt = g.transverse_pitch_m.0;
    let pl = g.longitudinal_pitch_m.0;
    let fp = fin.pitch_m.0;
    let rows = f64::from(g.rows);
    let external_area = d.primary_area_m2 + d.secondary_area_m2;
    let flow = CollarFlow::at(project, d, air, inlet, dry_air_mass)?;
    let CollarFlow {
        minimum_area,
        dh,
        mass_flux,
        re,
        pr,
        ..
    } = flow;

    let (j, f, version) = match selection {
        AirsideModel::WangDry => {
            let od = g.outside_diameter_m.0;
            let small_tube = dry_small_tube(od);
            let re_min = if small_tube {
                DRY_RE_MIN
            } else {
                DRY_RE_COMMON_MIN
            };
            let face_velocity = dry_air_mass * inlet.volume_m3_kgda / d.frontal_area_m2;
            let common = (DRY_RE_COMMON_MIN..=DRY_RE_COMMON_MAX).contains(&re);
            let (slowest, fastest) = if small_tube && !common {
                (DRY_FACE_VELOCITY_MIN, DRY_FACE_VELOCITY_MAX)
            } else {
                (0.0, f64::INFINITY)
            };
            envelope.check(
                WANG_DRY,
                &[
                    Limit::new("tube rows", "", rows, 1.0, 6.0),
                    Limit::millimetres("tube outside diameter", od, 0.00635, DRY_TUBE_MAX_M)
                        .rounded(),
                    Limit::millimetres("fin pitch", fp, 0.00119, 0.0087),
                    Limit::millimetres("fin thickness", fin.thickness_m.0, 0.000115, 0.00020),
                    Limit::millimetres("transverse tube pitch", pt, 0.0177, 0.03175),
                    Limit::millimetres("longitudinal tube pitch", pl, 0.0124, 0.0275),
                    Limit::new("collar Reynolds number", "", re, re_min, DRY_RE_MAX),
                    Limit::new("face velocity", "m/s", face_velocity, slowest, fastest).rounded(),
                ],
                || {
                    let velocity = if small_tube {
                        format!(
                            " at {DRY_FACE_VELOCITY_MIN}–{DRY_FACE_VELOCITY_MAX} m/s face velocity (calculated {re:.0} at {face_velocity:.2} m/s)"
                        )
                    } else {
                        format!(" for tubes of this size (calculated {re:.0})")
                    };
                    format!(
                        "Wang dry plain-fin envelope requires 1–6 rows, tube OD 6.35–13.34 mm, fin pitch 1.19–8.70 mm, fin thickness 0.115–0.200 mm, transverse pitch 17.7–31.75 mm, longitudinal pitch 12.4–27.5 mm and collar Reynolds number {re_min:.0}–{DRY_RE_MAX:.0}{velocity}"
                    )
                },
            )?;
            let [j, f] = plain_factors(g, d, fin, dh, re);
            (j, f, "wang-chi-chang-dry/1")
        }
        AirsideModel::WangHerringboneDry => {
            let (j, f) = herringbone_factors(g, d, fin, dh, re, envelope)?;
            (j, f, "wang-jang-chiou-herringbone-dry/1")
        }
        AirsideModel::WangLouverDry => {
            let j = louver_j(g, d, dh, re, envelope)?;
            (
                j,
                louver_f(g, d, dh, re)?,
                "wang-lee-chang-lin-louver-dry/1",
            )
        }
        AirsideModel::NasutaSlitDry => {
            let slits = fin.slit.ok_or_else(|| {
                Error::Unsupported("slit-fin prediction requires slit dimensions".into())
            })?;
            check_slits(g, fin, slits, re, envelope)?;
            let [plain, _] = plain_factors(g, d, fin, dh, re);
            (
                SLIT_FILM_GAIN * plain,
                slit_f(g, d, fin, slits, re),
                "nasuta-slit-dry/1",
            )
        }
        AirsideModel::WangSlitDry => {
            let slits = WangSlits::of(g, d)?;
            slits.check(g, d, re, envelope)?;
            (slits.j(re), slits.f(re), "wang-lee-sheu-slit-dry/1")
        }
        AirsideModel::WangWet => {
            let face_velocity = dry_air_mass * inlet.volume_m3_kgda / d.frontal_area_m2;
            envelope.check(
                WANG_WET,
                &[
                    Limit::new("tube rows", "", rows, 4.0, 4.0),
                    nominal_mm("collar diameter", dc, 0.01023),
                    nominal_mm("transverse tube pitch", pt, 0.0254),
                    nominal_mm("longitudinal tube pitch", pl, 0.022),
                    nominal_mm("fin thickness", fin.thickness_m.0, 0.00013),
                    Limit::millimetres("fin pitch", fp, 0.00203, 0.003),
                    Limit::new("collar Reynolds number", "", re, WET_RE_MIN, WET_RE_MAX),
                    Limit::new(
                        "face velocity",
                        "m/s",
                        face_velocity,
                        WET_FACE_VELOCITY_MIN,
                        WET_FACE_VELOCITY_MAX,
                    ),
                    Limit::new(
                        "inlet air temperature",
                        "K",
                        inlet.temperature_k.0,
                        KELVIN + 26.5,
                        KELVIN + 27.5,
                    ),
                    Limit::new(
                        "inlet relative humidity",
                        "",
                        inlet.relative_humidity,
                        0.50 - 1e-12,
                        0.90 + 1e-12,
                    ),
                    Limit::new(
                        "inlet coolant temperature",
                        "K",
                        coolant.0,
                        KELVIN + 6.5,
                        KELVIN + 7.5,
                    ),
                ],
                || {
                    format!(
                        "Wang fully wet envelope requires four rows, 10.23 mm collar diameter, 25.4 × 22 mm tube pitch, 0.13 mm fin thickness, 2.03–3.00 mm fin pitch, collar Reynolds number 300–5500 (calculated {re:.0}), 0.3–4.5 m/s face velocity, 26.5–27.5 °C inlet air at 50–90% RH and 6.5–7.5 °C inlet water"
                    )
                },
            )?;
            // Wang, Hsieh and Lin (1997), eqs. 26–28, four-row branch.
            let area_ratio = external_area / d.primary_area_m2;
            let j = 0.29773 * re.powf(-0.364) * area_ratio.powf(-0.168);
            let f = 28.209
                * re.powf(-0.5653)
                * rows.powf(-0.1026)
                * (fp / dc).powf(-1.3405)
                * area_ratio.powf(-1.3343);
            (j, f, "wang-hsieh-lin-wet/1")
        }
        AirsideModel::Prescribed
        | AirsideModel::PirompugdPartlyWet
        | AirsideModel::FinChannel
        | AirsideModel::KimBullardLouverDry
        | AirsideModel::KimBullardLouverWet
        | AirsideModel::ChangWangLouverDry => {
            unreachable!("airside selection has no coupled film and pressure prediction")
        }
    };
    let film = flow.film(j)?;
    positive("air surface friction factor", f)?;
    Ok(Some(AirsidePerformance {
        correlation_version: version,
        minimum_free_flow_area_m2: minimum_area,
        hydraulic_diameter_m: dh,
        inlet_moist_air_mass_flux_kg_m2s: mass_flux,
        reynolds_collar: re,
        prandtl: pr,
        colburn_j: j,
        surface_friction_factor: f,
        film_w_m2k: film,
        friction_loss_pa: 0.0,
        acceleration_pa: 0.0,
    }))
}

/// Colburn j and external-area friction factor of dry plain fins, Wang, Chi
/// and Chang (2000): one-row and multirow j equations with one f equation.
fn plain_factors(g: &RoundTube, d: RoundDerived, fin: &PlateFin, dh: f64, re: f64) -> [f64; 2] {
    let (pt, pl, fp) = (
        g.transverse_pitch_m.0,
        g.longitudinal_pitch_m.0,
        fin.pitch_m.0,
    );
    let dc = d.airside_tube_diameter_m;
    let rows = f64::from(g.rows);
    let ln_re = re.ln();
    let fp_dc = fp / dc;
    let pt_pl = pt / pl;
    let j = if g.rows == 1 {
        let p1 = 1.9 - 0.23 * ln_re;
        let p2 = -0.236 + 0.126 * ln_re;
        0.108
            * re.powf(-0.29)
            * pt_pl.powf(p1)
            * fp_dc.powf(-1.084)
            * (fp / dh).powf(-0.786)
            * (fp / pt).powf(p2)
    } else {
        let p3 = -0.361 - 0.042 * rows / ln_re + 0.158 * (rows * fp_dc.powf(0.41)).ln();
        let p4 = -1.224 - 0.076 * (pl / dh).powf(1.42) / ln_re;
        let p5 = -0.083 + 0.058 * rows / ln_re;
        let p6 = -5.735 + 1.21 * (re / rows).ln();
        0.086
            * re.powf(p3)
            * rows.powf(p4)
            * fp_dc.powf(p5)
            * (fp / dh).powf(p6)
            * (fp / pt).powf(-0.93)
    };
    let f1 = -0.764 + 0.739 * pt_pl + 0.177 * fp_dc - 0.00758 / rows;
    let f2 = -15.689 + 64.021 / ln_re;
    let f3 = 1.696 - 15.695 / ln_re;
    let f = 0.0267 * re.powf(f1) * pt_pl.powf(f2) * fp_dc.powf(f3);
    [j, f]
}

/// Airflow through the minimum free-flow area, on the fin-collar diameter.
struct CollarFlow {
    minimum_area: f64,
    dh: f64,
    mass_flux: f64,
    cp: f64,
    re: f64,
    pr: f64,
}

impl CollarFlow {
    fn at(
        project: &Project,
        d: RoundDerived,
        air: &dyn AirProperties,
        inlet: AirState,
        dry_air_mass: f64,
    ) -> Result<Self> {
        let minimum_area = minimum_area(project, d)?;
        let moist_mass_ratio = 1.0 + inlet.humidity_ratio_kg_kgda;
        let mass_flux = dry_air_mass * moist_mass_ratio / minimum_area;
        let cp = inlet.cp_j_kgda_k / moist_mass_ratio;
        let transport = air.transport(inlet)?;
        positive("air viscosity", transport.viscosity_pa_s)?;
        positive("air conductivity", transport.conductivity_w_mk)?;
        let pr = cp * transport.viscosity_pa_s / transport.conductivity_w_mk;
        positive("air Prandtl number", pr)?;
        Ok(Self {
            minimum_area,
            dh: 4.0 * minimum_area * d.depth_m / (d.primary_area_m2 + d.secondary_area_m2),
            mass_flux,
            cp,
            re: mass_flux * d.airside_tube_diameter_m / transport.viscosity_pa_s,
            pr,
        })
    }

    fn film(&self, j: f64) -> Result<f64> {
        let film = j * self.mass_flux * self.cp * self.pr.powf(-2.0 / 3.0);
        positive("predicted air film coefficient", film)?;
        Ok(film)
    }
}

/// Whether the airside model is the louvered-fin correlation on one row. It
/// gives a film only, because the friction equation of one row is not
/// implemented.
pub(super) fn one_louvered_row(project: &Project) -> bool {
    project.setup.airside_model == AirsideModel::WangLouverDry && project.geometry.rows == 1
}

/// A dry louvered film without a matching friction prediction.
pub(super) struct LouverFilm {
    pub film_w_m2k: f64,
    pub reynolds_collar: f64,
}

/// The film of one louvered row whose whole face carries `dry_air_mass` at
/// `inlet`.
pub(super) fn louver_film(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass: f64,
    envelope: Envelope,
) -> Result<LouverFilm> {
    check_dry_air(WANG_LOUVER, inlet, envelope)?;
    let flow = CollarFlow::at(project, d, air, inlet, dry_air_mass)?;
    let j = louver_j(&project.geometry, d, flow.dh, flow.re, envelope)?;
    Ok(LouverFilm {
        film_w_m2k: flow.film(j)?,
        reynolds_collar: flow.re,
    })
}

/// The bank flow at which a face lane's film is evaluated, and the envelope
/// that checks it. The louvered and slit equations stop at a collar Reynolds
/// number of 150. Air that slow leaves close to the surface temperature
/// whatever its film, so an extended rating that needs the film alone, and no
/// pressure loss, holds the film at that limit. The lane's own Reynolds number
/// is recorded.
pub(super) fn lane_film_flow<'e>(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass: f64,
    envelope: Envelope<'e>,
) -> Result<(f64, Envelope<'e>)> {
    let (correlation, min, max) = match project.setup.airside_model {
        AirsideModel::WangLouverDry => (WANG_LOUVER, LOUVER_RE_MIN, LOUVER_RE_MAX),
        AirsideModel::NasutaSlitDry => (NASUTA_SLIT, SLIT_RE_MIN, SLIT_RE_MAX),
        AirsideModel::WangSlitDry => (WANG_SLIT, WANG_SLIT_RE_MIN, WANG_SLIT_RE_MAX),
        _ => return Ok((dry_air_mass, envelope)),
    };
    if envelope.is_strict() || project.predicts_air_pressure_loss() {
        return Ok((dry_air_mass, envelope));
    }
    let Some((re, at_floor)) = flow_at_floor(project, d, air, inlet, dry_air_mass)? else {
        return Ok((dry_air_mass, envelope));
    };
    envelope.check(
        correlation,
        &[Limit::new("collar Reynolds number", "", re, min, max)],
        || format!("the collar Reynolds number of a face lane is {re:.0}"),
    )?;
    Ok((at_floor, envelope.quiet()))
}

/// The collar Reynolds number of `dry_air_mass`, and the flow with which the
/// louvered and slit equations begin, for less air than that.
pub(super) fn flow_at_floor(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass: f64,
) -> Result<Option<(f64, f64)>> {
    if !matches!(
        project.setup.airside_model,
        AirsideModel::WangLouverDry | AirsideModel::NasutaSlitDry | AirsideModel::WangSlitDry
    ) {
        return Ok(None);
    }
    let re = CollarFlow::at(project, d, air, inlet, dry_air_mass)?.re;
    if re >= CUT_FIN_RE_FLOOR {
        return Ok(None);
    }
    positive("collar Reynolds number", re)?;
    // Stay above the limit after rounding.
    let to_floor = CUT_FIN_RE_FLOOR / re * (1.0 + 16.0 * f64::EPSILON);
    Ok(Some((re, dry_air_mass * to_floor)))
}

fn check_cut_fin_floor(re: f64) -> Result<()> {
    if re >= CUT_FIN_RE_FLOOR {
        return Ok(());
    }
    Err(Error::Unsupported(format!(
        "louvered and slit fin correlations need a collar Reynolds number of at least {CUT_FIN_RE_FLOOR:.0} (calculated {re:.0})"
    )))
}

/// Colburn j of dry louvered plate fins, Wang, Lee, Chang and Lin (1999).
/// The equations change at a Reynolds number of 1000, where they can differ
/// by 20–50% on three or more rows. They are blended over 900–1100, as in the
/// Modelica Standard Library, so that the film has no step.
fn louver_j(g: &RoundTube, d: RoundDerived, dh: f64, re: f64, envelope: Envelope) -> Result<f64> {
    let (fin, louver) = g
        .fin
        .as_ref()
        .and_then(|fin| fin.louver.map(|louver| (fin, louver)))
        .ok_or_else(|| {
            Error::Unsupported("louvered-fin prediction requires louver dimensions".into())
        })?;
    check_cut_fin_floor(re)?;
    let (pt, pl, fp) = (
        g.transverse_pitch_m.0,
        g.longitudinal_pitch_m.0,
        fin.pitch_m.0,
    );
    let rows = f64::from(g.rows);
    envelope.check(
        WANG_LOUVER,
        &[
            Limit::new("tube rows", "", rows, 1.0, 6.0),
            Limit::millimetres(
                "tube outside diameter",
                g.outside_diameter_m.0,
                0.00693,
                0.01042,
            ),
            Limit::millimetres("fin pitch", fp, 0.00121, 0.00249),
            Limit::millimetres("transverse tube pitch", pt, 0.0177, 0.0254),
            Limit::millimetres("longitudinal tube pitch", pl, 0.0127, 0.022),
            Limit::millimetres("louver height", louver.height_m.0, 0.0009, 0.0014),
            Limit::millimetres("major louver pitch", louver.pitch_m.0, 0.0017, 0.00375),
            Limit::new(
                "collar Reynolds number",
                "",
                re,
                LOUVER_RE_MIN,
                LOUVER_RE_MAX,
            ),
        ],
        || {
            format!(
                "Wang louvered-fin data cover 1–6 rows, tube OD 6.93–10.42 mm, fin pitch 1.21–2.49 mm, transverse pitch 17.7–25.4 mm, longitudinal pitch 12.7–22.0 mm, louver height 0.9–1.4 mm, major louver pitch 1.7–3.75 mm and collar Reynolds number 300–7000 (calculated {re:.0})"
            )
        },
    )?;
    let [low, high] = louver_regimes(g, d, fin.pitch_m.0, louver, dh, re);
    let weight = ((re - 900.0) / 200.0).clamp(0.0, 1.0);
    Ok((1.0 - weight) * low + weight * high)
}

/// The low and high Reynolds j equations of the louvered-fin correlation.
fn louver_regimes(
    g: &RoundTube,
    d: RoundDerived,
    fp: f64,
    louver: FinCut,
    dh: f64,
    re: f64,
) -> [f64; 2] {
    let pl = g.longitudinal_pitch_m.0;
    let pl_pt = pl / g.transverse_pitch_m.0;
    let rows = f64::from(g.rows);
    let dc = d.airside_tube_diameter_m;
    let ln_re = re.ln();
    let slope = louver.height_m.0 / louver.pitch_m.0;
    let j1 = -0.991 - 0.1055 * pl_pt.powf(3.1) * slope.ln();
    let j2 = -0.7344 + 2.1059 * rows.powf(0.55) / (ln_re - 3.2);
    let j3 = 0.08485 * pl_pt.powf(-4.4) * rows.powf(-0.68);
    let j4 = -0.1741 * rows.ln();
    let j5 = -0.6027 + 0.02593 * (pl / dh).powf(0.52) * rows.powf(-0.5) * slope.ln();
    let j6 = -0.4776 + 0.40774 * rows.powf(0.7) / (ln_re - 4.4);
    let j7 = -0.58655 * (fp / dh).powf(2.3) * pl_pt.powf(-1.6) * rows.powf(-0.65);
    let j8 = 0.0814 * (ln_re - 3.0);
    [
        14.3117
            * re.powf(j1)
            * (fp / dc).powf(j2)
            * slope.powf(j3)
            * (fp / pl).powf(j4)
            * pl_pt.powf(-1.724),
        1.1373
            * re.powf(j5)
            * (fp / pl).powf(j6)
            * slope.powf(j7)
            * pl_pt.powf(j8)
            * rows.powf(0.3545),
    ]
}

/// The ratio of the high to the low Reynolds louver j where they meet, at a
/// collar Reynolds number of 1000.
pub(super) fn louver_step(project: &Project, d: RoundDerived) -> Result<Option<f64>> {
    let g = &project.geometry;
    let Some((fin, louver)) = g.fin.as_ref().and_then(|f| f.louver.map(|l| (f, l))) else {
        return Ok(None);
    };
    let external_area = d.primary_area_m2 + d.secondary_area_m2;
    let dh = 4.0 * minimum_area(project, d)? * d.depth_m / external_area;
    let [low, high] = louver_regimes(g, d, fin.pitch_m.0, louver, dh, 1000.0);
    Ok(Some(high / low))
}

/// External-area friction factor of dry louvered plate fins on two or more
/// rows, Wang, Lee, Chang and Lin (1999). Limits are checked with `louver_j`.
fn louver_f(g: &RoundTube, d: RoundDerived, dh: f64, re: f64) -> Result<f64> {
    let (fin, louver) = g
        .fin
        .as_ref()
        .and_then(|fin| fin.louver.map(|louver| (fin, louver)))
        .ok_or_else(|| {
            Error::Unsupported("louvered-fin prediction requires louver dimensions".into())
        })?;
    if g.rows < 2 {
        return Err(Error::Unsupported(
            "the louvered-fin friction equation requires at least two tube rows".into(),
        ));
    }
    let (pt, pl, fp) = (
        g.transverse_pitch_m.0,
        g.longitudinal_pitch_m.0,
        fin.pitch_m.0,
    );
    let dc = d.airside_tube_diameter_m;
    let ln_re = re.ln();
    let slope = louver.height_m.0 / louver.pitch_m.0;
    let ln_area_ratio = (d.secondary_area_m2 / d.primary_area_m2).ln_1p();
    let f5 = 0.1395
        - 0.0101 * (fp / pl).powf(0.58) * slope.powi(-2) * ln_area_ratio * (pl / pt).powf(1.9);
    let f6 = -6.4367 / ln_re;
    let f7 = 0.07191 * ln_re;
    let f8 = -2.0585 * (fp / pt).powf(1.67) * ln_re;
    let f9 = 0.1036 * (pl / pt).ln();
    Ok(0.06393
        * re.powf(f5)
        * (fp / dc).powf(f6)
        * (dh / dc).powf(f7)
        * slope.powf(f8)
        * f64::from(g.rows).powf(f9)
        * (ln_re - 4.0).powf(-1.093))
}

/// The limits of the measured slit coils of Nasuta (2017). Slit count and
/// relative height follow the wider simulated range of the friction fit.
fn check_slits(
    g: &RoundTube,
    fin: &PlateFin,
    slits: FinSlits,
    re: f64,
    envelope: Envelope,
) -> Result<()> {
    check_cut_fin_floor(re)?;
    let gap = fin.pitch_m.0 - fin.thickness_m.0;
    envelope.check(
        NASUTA_SLIT,
        &[
            Limit::new("tube rows", "", f64::from(g.rows), 1.0, 2.0),
            Limit::millimetres(
                "tube outside diameter",
                g.outside_diameter_m.0,
                0.0050,
                0.0053,
            ),
            Limit::millimetres("fin pitch", fin.pitch_m.0, 0.00085, 0.00151),
            Limit::millimetres("transverse tube pitch", g.transverse_pitch_m.0, 0.016, 0.0195),
            Limit::millimetres(
                "longitudinal tube pitch",
                g.longitudinal_pitch_m.0,
                0.0116,
                0.01386,
            ),
            Limit::new("slits per row", "", f64::from(slits.count_per_row), 2.0, 6.0),
            Limit::new("slit height over fin gap", "", slits.height_m.0 / gap, 0.3, 0.75),
            Limit::new("collar Reynolds number", "", re, SLIT_RE_MIN, SLIT_RE_MAX),
        ],
        || {
            format!(
                "the slit model covers 1–2 rows, tube OD 5.2 mm, fin pitch 0.85–1.50 mm, transverse pitch 16–19.5 mm, longitudinal pitch 11.6–13.86 mm, 2–6 slits per row, slit height 0.3–0.75 of the fin gap and collar Reynolds number 500–2230 (calculated {re:.0}). Measured coils had 5 slits per row, and the other counts are simulated"
            )
        },
    )
}

/// External-area friction factor of dry slit plate fins: the log-polynomial of
/// Nasuta (2017), Appendix C, fitted to simulations of 3–5 mm tubes and scaled
/// by the correction measured on eight coils. Lengths are in metres.
fn slit_f(g: &RoundTube, d: RoundDerived, fin: &PlateFin, slits: FinSlits, re: f64) -> f64 {
    let x = [
        d.airside_tube_diameter_m,
        g.longitudinal_pitch_m.0,
        g.transverse_pitch_m.0,
        f64::from(g.rows),
        slits.height_m.0,
        f64::from(slits.count_per_row),
        fin.pitch_m.0,
        re,
    ]
    .map(f64::ln);
    let linear: f64 = SLIT_F_LINEAR.iter().zip(x).map(|(c, x)| c * x).sum();
    let products: f64 = SLIT_F_PRODUCTS
        .iter()
        .map(|&(i, k, c)| c * x[i] * x[k])
        .sum();
    SLIT_FRICTION_CORRECTION * (SLIT_F_CONSTANT + linear + products).exp()
}

const SLIT_F_CONSTANT: f64 = 9.576553623937787;
/// Collar diameter, longitudinal and transverse pitch, rows, slit height,
/// slits per row, fin pitch and collar Reynolds number.
const SLIT_F_LINEAR: [f64; 8] = [
    0.4900168640088172,
    -0.08820407806899437,
    -0.07071586732786345,
    0.08580095140774813,
    -1.1900871655082168,
    -0.9543419835184718,
    2.772517426456465,
    -1.1980736352569965,
];
/// Coefficients of the products of two logarithms, by the order above.
const SLIT_F_PRODUCTS: [(usize, usize, f64); 32] = [
    (0, 1, -0.18292595479673554),
    (0, 2, 0.5776489783860661),
    (0, 3, 0.05652843890559729),
    (0, 5, -0.14461295650727943),
    (0, 6, -0.09542197222128837),
    (0, 7, -0.06801573226582848),
    (1, 3, -0.015694324169362003),
    (1, 4, -0.044906549778924776),
    (1, 5, -0.0908558862117366),
    (1, 6, -0.09348416386626622),
    (1, 7, -0.11416568619876205),
    (2, 4, -0.17928373971065767),
    (2, 5, 0.09897802608589605),
    (2, 6, -0.07049598401315839),
    (2, 7, -0.05396153703084427),
    (3, 4, 0.01635373936302218),
    (3, 5, 0.012134686946732144),
    (3, 6, -0.051453254728477824),
    (3, 7, -0.017294797012964016),
    (4, 5, 0.0831266434845741),
    (4, 6, 1.5249076022678887),
    (4, 7, 0.045488132666827275),
    (5, 6, -0.0985450056949451),
    (5, 7, 0.04027280911409157),
    (6, 7, 0.15562374127850595),
    (0, 0, -0.12441925235277188),
    (1, 1, 0.19238868743590706),
    (2, 2, -0.250688688429597),
    (4, 4, -0.6912115792625164),
    (5, 5, 0.08498761727245654),
    (6, 6, -0.4479169400134929),
    (7, 7, 0.06281211510127858),
];

/// The slit-fin equations of Wang, Lee and Sheu (2001), Eqs. (1)–(15), in
/// their dimensionless groups.
struct WangSlits {
    rows: f64,
    /// Clear fin spacing over collar diameter.
    gap: f64,
    /// Transverse over longitudinal tube pitch.
    pitches: f64,
    /// Slit width over overall slit height.
    shape: f64,
    /// Slits per tube row.
    count: f64,
}

impl WangSlits {
    /// The slit width over the overall height in the tests.
    const SHAPE: [f64; 2] = [0.5, 2.2 / 0.99];

    /// The fewest slits per row in the tests. Only the 16 mm tubes had three,
    /// which on smaller tubes would give more friction than four.
    fn fewest(collar_m: f64) -> f64 {
        if collar_m < 0.012 { 4.0 } else { 3.0 }
    }

    /// The lowest overall slit height in the tests. Every coil with a collar
    /// below 8 mm had strips on both sides of the fin, 1.6 or 2 mm high
    /// overall. Lower ones were tested on collars of 8.4 mm and larger.
    fn lowest(collar_m: f64) -> f64 {
        if collar_m < 0.008 { 0.0016 } else { 0.000_99 }
    }

    /// The fin, its slits and the slit width.
    fn dimensions(g: &RoundTube) -> Result<(&PlateFin, FinSlits, f64)> {
        g.fin
            .as_ref()
            .and_then(|fin| {
                let slits = fin.slit?;
                Some((fin, slits, slits.width_m?.0))
            })
            .ok_or_else(|| {
                Error::Unsupported(
                    "the Wang slit-fin prediction requires the slit height, width and number per row".into(),
                )
            })
    }

    /// The groups of a coil. The slit shape and a low slit count are held at
    /// the nearest tested value, because their exponents run away outside it.
    /// On an illustrative 7 mm coil a shape of 0.3 would give 600 times the
    /// friction at 0.7, a shape of 3 a tenth of the film at 2, and two slits
    /// six times the friction of four. [`Self::check`] still reports the
    /// entered values.
    fn of(g: &RoundTube, d: RoundDerived) -> Result<Self> {
        let (fin, slits, width) = Self::dimensions(g)?;
        let collar = d.airside_tube_diameter_m;
        let [narrow, wide] = Self::SHAPE;
        Ok(Self {
            rows: f64::from(g.rows),
            gap: (fin.pitch_m.0 - fin.thickness_m.0) / collar,
            pitches: g.transverse_pitch_m.0 / g.longitudinal_pitch_m.0,
            shape: (width / slits.overall_height_m()).clamp(narrow, wide),
            count: f64::from(slits.count_per_row).max(Self::fewest(collar)),
        })
    }

    /// The dimensions of the 56 coils in Table 1, and the ratios they span.
    fn check(&self, g: &RoundTube, d: RoundDerived, re: f64, envelope: Envelope) -> Result<()> {
        check_cut_fin_floor(re)?;
        let (fin, slits, width) = Self::dimensions(g)?;
        let collar = d.airside_tube_diameter_m;
        let height = slits.overall_height_m();
        let count = f64::from(slits.count_per_row);
        let fewest = Self::fewest(collar);
        let [narrow, wide] = Self::SHAPE;
        envelope.check(
            WANG_SLIT,
            &[
                Limit::new("tube rows", "", self.rows, 1.0, 6.0),
                Limit::millimetres("fin collar diameter", collar, 0.00752, 0.0164),
                Limit::millimetres("fin pitch", fin.pitch_m.0, 0.0012, 0.0025),
                Limit::millimetres("fin thickness", fin.thickness_m.0, 0.00011, 0.0002),
                Limit::millimetres("transverse tube pitch", g.transverse_pitch_m.0, 0.02, 0.038),
                Limit::millimetres(
                    "longitudinal tube pitch",
                    g.longitudinal_pitch_m.0,
                    0.0127,
                    0.033,
                ),
                Limit::scaled(
                    "fin gap over collar diameter",
                    "%",
                    100.0,
                    self.gap,
                    1.55 / 16.3,
                    2.3 / 9.9,
                ),
                Limit::new(
                    "transverse over longitudinal tube pitch",
                    "",
                    self.pitches,
                    25.0 / 22.0,
                    28.0 / 15.0,
                ),
                Limit::new("slits per row", "", count, fewest, 7.0),
                Limit::millimetres("slit width", width, 0.001, 0.0022),
                Limit::millimetres("overall slit height", height, Self::lowest(collar), 0.002),
                Limit::new("slit width over height", "", width / height, narrow, wide),
                Limit::new(
                    "collar Reynolds number",
                    "",
                    re,
                    WANG_SLIT_RE_MIN,
                    WANG_SLIT_RE_MAX,
                ),
            ]
            .map(Limit::rounded),
            || {
                format!(
                    "Wang slit-fin data cover 1–6 rows, fin collar 7.52–16.4 mm, fin pitch 1.20–2.50 mm, fin thickness 0.11–0.20 mm, transverse pitch 20–38 mm, longitudinal pitch 12.7–33 mm, pitch ratio 1.14–1.87, fin gap 9.5–23.2% of the collar diameter, 4–7 slits per row (3 on 16 mm tubes), slit width 1.0–2.2 mm, overall slit height 0.99–2.0 mm (from 1.6 mm, with strips on both sides of the fin, below 8 mm collars), slit width 0.5–2.2 times that height and collar Reynolds number 250–5700 (calculated {re:.0})"
                )
            },
        )
    }

    /// The two j equations, Eqs. (1) and (3)–(9). The first applies to three
    /// or more rows below the Reynolds step, the second everywhere else.
    fn j_regimes(&self, re: f64) -> [f64; 2] {
        let &Self {
            rows,
            gap,
            pitches,
            shape,
            ..
        } = self;
        let root = re.sqrt();
        let j1 = -0.2555 - 0.0312 / gap - 0.0487 * rows;
        let j2 = 0.9703 - 0.0455 * root - 0.4986 * pitches.ln().powi(2);
        let j3 = 0.2405 - 0.003 * re + 5.5349 * gap;
        let depth = (rows / re).sqrt();
        let j4 = -0.535 + 0.017 * pitches - 0.0107 * rows;
        let j5 = 0.4115 + 5.5756 * depth * (rows / re).ln() + 24.2028 * depth;
        let j6 = 0.2646 + 1.0491 * shape * shape.ln() - 0.216 * shape.powi(3);
        let j7 = 0.3749 + 0.0046 * root * re.ln() - 0.0433 * root;
        [
            0.9047
                * re.powf(j1)
                * gap.powf(j2)
                * pitches.powf(j3)
                * shape.powf(-0.0305)
                * rows.powf(0.0782),
            1.0691 * re.powf(j4) * gap.powf(j5) * shape.powf(j6) * rows.powf(j7),
        ]
    }

    /// Colburn j. On three or more rows the paper changes the equation at the
    /// Reynolds step, where the second gives 0.8–2.3 times the first on its
    /// own coils. They are blended over 10% on each side, so that the film has
    /// no jump.
    fn j(&self, re: f64) -> f64 {
        let [low, high] = self.j_regimes(re);
        if self.rows <= 2.0 {
            return high;
        }
        let weight = ((re / WANG_SLIT_RE_STEP - 0.9) / 0.2).clamp(0.0, 1.0);
        (1.0 - weight) * low + weight * high
    }

    /// Fanning friction factor on the external area, Eqs. (2) and (10)–(15).
    /// Two printed exponents divide by the logarithm of their own base, and
    /// `x^(1/ln x)` is `e`. Written out this way, the slit shape has no
    /// singularity at one. One row keeps `1^f5 = 1`, which matches the
    /// friction of the paper's two one-row coils within 1% on average. The
    /// factor of the other rows would put them 25% too low.
    fn f(&self, re: f64) -> f64 {
        let &Self {
            rows,
            gap,
            pitches,
            shape,
            count,
        } = self;
        let ln_re = re.ln();
        let f1 = -0.1401 + 0.2567 * gap.ln() + 4.399 * (-count).exp();
        let f2 = -0.383 + 0.7998 * gap.ln() + 5.1772 / count;
        let f3 = -1.7266 - 0.1102 * ln_re - 1.4501 * gap;
        let slit =
            shape.powf(0.4034) * (0.4208 * (shape.ln() / shape).powi(2) - 0.199 * shape).exp();
        let depth = if rows > 1.0 {
            let f5 = -9.0566 + 0.6199 * ln_re + 32.8057 / ln_re + 0.9583 / rows.powf(1.5);
            rows.powf(f5) * (-0.2881_f64).exp()
        } else {
            1.0
        };
        let f6 = -1.4994 + 1.209 * pitches + 1.4601 / count;
        1.201 * re.powf(f1) * gap.powf(f2) * pitches.powf(f3) * slit * depth * count.powf(f6)
    }
}

/// Whether the slits are lower than on any coil that Wang, Lee and Sheu (2001)
/// tested with a fin collar of about this size.
pub(super) fn slits_lower_than_tested(g: &RoundTube, collar_m: f64) -> bool {
    let slits = g.fin.as_ref().and_then(|fin| fin.slit);
    slits.is_some_and(|slits| slits.overall_height_m() < WangSlits::lowest(collar_m))
}

/// Whether slit fins by Wang, Lee and Sheu (2001) come out with less friction
/// than the same plain fins by Wang, Chi and Chang (2000). Strips cannot lower
/// it, but the two correlations are separate fits.
pub(super) fn slits_below_plain(
    g: &RoundTube,
    d: RoundDerived,
    performance: &AirsidePerformance,
) -> bool {
    let (Some(fin), Ok(slits)) = (&g.fin, WangSlits::of(g, d)) else {
        return false;
    };
    let re = performance.reynolds_collar;
    let [_, plain] = plain_factors(g, d, fin, performance.hydraulic_diameter_m, re);
    slits.f(re) < plain
}

/// The ratio of the second to the first j equation of Wang, Lee and Sheu
/// (2001) where they meet. `None` on one or two rows, which use one equation.
pub(super) fn slit_step(project: &Project, d: RoundDerived) -> Result<Option<f64>> {
    let g = &project.geometry;
    if g.rows <= 2 {
        return Ok(None);
    }
    let [low, high] = WangSlits::of(g, d)?.j_regimes(WANG_SLIT_RE_STEP);
    Ok(Some(high / low))
}

/// Air film of plain fins treated as a channel between continuous parallel
/// plates, evaluated at the inlet air state.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ChannelPerformance {
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub correlation_version: thermocoil_core::persist::Text,
    /// Clear spacing `s` between adjacent fins.
    pub clear_fin_spacing_m: f64,
    /// Parallel-plate hydraulic diameter `2 s`.
    pub hydraulic_diameter_m: f64,
    /// Coil depth in the airflow direction, the channel length.
    pub flow_length_m: f64,
    /// Inlet moist-air volume flow over the face area.
    pub face_velocity_m_s: f64,
    /// Inlet moist-air volume flow over the mean free-flow area between the
    /// fins, net of the tube collars.
    pub channel_velocity_m_s: f64,
    pub reynolds_hydraulic: f64,
    pub prandtl: f64,
    /// `x* = L / (D_h Re Pr)`.
    pub axial_coordinate: f64,
    pub nusselt: f64,
    pub film_w_m2k: f64,
}

/// Plain-fin channel film: Stephan (1959) simultaneously developing laminar
/// flow between isothermal parallel plates, with `D_h = 2 s` and the mean
/// velocity in the free volume between the fins. Continuous plates have
/// neither the vortices that the tubes generate nor the slow wakes behind
/// them, so the film can be too high or too low for a fin-and-tube coil.
pub(super) fn channel(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    envelope: Envelope,
) -> Result<ChannelPerformance> {
    let mass = project.air.dry_air_mass_flow_kg_s.0;
    channel_at(project, d, air, inlet, mass, envelope)
}

/// The channel film for a bank whose whole face carries `dry_air_mass`.
pub(super) fn channel_at(
    project: &Project,
    d: RoundDerived,
    air: &dyn AirProperties,
    inlet: AirState,
    dry_air_mass: f64,
    envelope: Envelope,
) -> Result<ChannelPerformance> {
    let g = &project.geometry;
    let fin = g.fin.as_ref().ok_or_else(|| {
        Error::Unsupported("the plain-fin channel film requires plate fins".into())
    })?;
    if fin.enhanced.is_some() || fin.herringbone.is_some() || fin.is_interrupted() {
        return Err(Error::Unsupported(
            "the plain-fin channel film applies to flat plain fins".into(),
        ));
    }
    let fp = fin.pitch_m.0;
    let spacing = fp - fin.thickness_m.0;
    positive("clear fin spacing", spacing)?;
    let depth = d.depth_m;
    let dc = d.airside_tube_diameter_m;
    let legs = d.tube_legs as f64;
    // Free volume between fins: the core less the tube collars, times the
    // open fraction of the fin pitch. Its mean cross section sets the velocity.
    let collar_volume = legs * std::f64::consts::FRAC_PI_4 * dc * dc * g.finned_length_m.0;
    let free_area = (d.frontal_area_m2 * depth - collar_volume) * (spacing / fp) / depth;
    positive("mean free-flow area between fins", free_area)?;
    let volume_flow = dry_air_mass * inlet.volume_m3_kgda;
    positive("inlet air volume flow", volume_flow)?;
    let moist_mass_ratio = 1.0 + inlet.humidity_ratio_kg_kgda;
    let density = moist_mass_ratio / inlet.volume_m3_kgda;
    let cp = inlet.cp_j_kgda_k / moist_mass_ratio;
    let transport = air.transport(inlet)?;
    positive("air viscosity", transport.viscosity_pa_s)?;
    positive("air conductivity", transport.conductivity_w_mk)?;
    let dh = 2.0 * spacing;
    let velocity = volume_flow / free_area;
    let re = density * velocity * dh / transport.viscosity_pa_s;
    let pr = cp * transport.viscosity_pa_s / transport.conductivity_w_mk;
    envelope.check(
        FIN_CHANNEL,
        &[
            Limit::new("channel Reynolds number", "", re, 0.0, 2300.0),
            Limit::new("Prandtl number", "", pr, 0.1, 1000.0),
        ],
        || {
            format!(
                "the parallel-plate fin channel film requires laminar flow, Re_Dh ≤ 2300 (calculated {re:.0})"
            )
        },
    )?;
    let x_star = depth / (dh * re * pr);
    let nusselt = stephan_plate_nusselt(x_star, pr)?;
    let film = nusselt * transport.conductivity_w_mk / dh;
    positive("plain-fin channel air film", film)?;
    Ok(ChannelPerformance {
        correlation_version: FIN_CHANNEL_ID,
        clear_fin_spacing_m: spacing,
        hydraulic_diameter_m: dh,
        flow_length_m: depth,
        face_velocity_m_s: volume_flow / d.frontal_area_m2,
        channel_velocity_m_s: velocity,
        reynolds_hydraulic: re,
        prandtl: pr,
        axial_coordinate: x_star,
        nusselt,
        film_w_m2k: film,
    })
}

fn herringbone_factors(
    g: &RoundTube,
    d: RoundDerived,
    fin: &PlateFin,
    dh: f64,
    re: f64,
    envelope: Envelope,
) -> Result<(f64, f64)> {
    let wave = fin.herringbone.ok_or_else(|| {
        Error::Unsupported("dry herringbone prediction requires wave dimensions".into())
    })?;
    let (pt, pl, fp) = (
        g.transverse_pitch_m.0,
        g.longitudinal_pitch_m.0,
        fin.pitch_m.0,
    );
    let dc = d.airside_tube_diameter_m;
    let slope = wave.slope();
    let theta_degrees = slope.atan().to_degrees();
    envelope.check(
        WANG_HERRINGBONE,
        &[
            Limit::new("tube rows", "", f64::from(g.rows), 2.0, 6.0),
            nominal_mm("transverse tube pitch", pt, 0.0254),
            nominal_mm("longitudinal tube pitch", pl, 0.01905),
            nominal_mm("fin thickness", fin.thickness_m.0, 0.000115),
            Limit::millimetres("collar diameter", dc, 0.00858, 0.01038),
            Limit::millimetres("fin pitch", fp, 0.00121, 0.00366),
            Limit::millimetres(
                "wave half-wavelength",
                wave.half_wavelength_m.0,
                0.00476,
                0.00635,
            ),
            Limit::millimetres("wave depth", wave.peak_to_valley_m.0, 0.00118, 0.00168),
            Limit::new("wave angle", "°", theta_degrees, 14.5, 18.5),
            Limit::new(
                "collar Reynolds number",
                "",
                re,
                HERRINGBONE_RE_MIN,
                HERRINGBONE_RE_MAX,
            ),
        ],
        || {
            format!(
                "dry Wang herringbone envelope requires 2–6 rows, 25.4 × 19.05 mm tube pitch, 0.115 mm fin thickness, 8.58–10.38 mm collar OD, 1.21–3.66 mm fin pitch, 4.76–6.35 mm half-wavelength, 1.18–1.68 mm wave depth, 14.5–18.5° wave angle and collar Reynolds number 300–8000 (calculated {theta_degrees:.2}° and {re:.0})"
            )
        },
    )?;
    let rows = f64::from(g.rows);
    let ln_re = re.ln();
    let fp_pl = fp / pl;
    let pl_pt = pl / pt;
    let ln_area_ratio = (d.secondary_area_m2 / d.primary_area_m2).ln_1p();
    // Wang, Jang and Chiou (1999). The first author restates the friction
    // equation and exponent grouping in Wang, Hwang and Lin (2002).
    let j1 = -0.229
        + 0.115
            * (fp / dc).powf(0.6)
            * (pl / dh).powf(0.54)
            * rows.powf(-0.284)
            * (0.5 * slope).ln();
    let j2 = -0.251 + 0.232 * rows.powf(1.37) / (ln_re - 2.303);
    let j3 = -0.439 * (fp / dh).powf(0.09) * pl_pt.powf(-1.75) * rows.powf(-0.93);
    let j4 = 0.502 * (ln_re - 2.54);
    let j =
        0.324 * re.powf(j1) * fp_pl.powf(j2) * slope.powf(j3) * pl_pt.powf(j4) * rows.powf(0.428);

    let f1 = 0.4604 - 0.01336 * fp_pl.powf(0.58) * ln_area_ratio * slope.powf(-1.5);
    let f2 = 3.247 * (fp / pt).powf(1.4) * ln_area_ratio;
    let f3 = -20.113 / ln_re;
    let f = 0.01915
        * re.powf(f1)
        * slope.powf(f2)
        * fp_pl.powf(f3)
        * ln_area_ratio.powf(-5.35)
        * (dh / dc).powf(1.3796)
        * rows.powf(-0.0916);
    Ok((j, f))
}

impl AirsidePerformance {
    pub(super) fn core_total_drop(self, d: RoundDerived, inlet: AirState, outlet: AirState) -> f64 {
        let sigma = self.minimum_free_flow_area_m2 / d.frontal_area_m2;
        let mass_ratio_in = 1.0 + inlet.humidity_ratio_kg_kgda;
        let humidity_change = outlet.humidity_ratio_kg_kgda - inlet.humidity_ratio_kg_kgda;
        if humidity_change == 0.0 {
            // The dry face correction is the sigma² share of the acceleration term.
            return self.friction_loss_pa + self.acceleration_pa / (1.0 + sigma.powi(2));
        }
        // Face velocity pressure is (ṁ_da/A_face)² (1 + W) v_da / 2.
        // The gas mass changes even though the dry-air flow is conserved.
        let face_dry_flux = sigma * self.inlet_moist_air_mass_flux_kg_m2s / mass_ratio_in;
        let volume_change = outlet.volume_m3_kgda - inlet.volume_m3_kgda;
        let velocity_pressure_change = 0.5
            * face_dry_flux.powi(2)
            * (mass_ratio_in * volume_change + humidity_change * outlet.volume_m3_kgda);
        self.friction_loss_pa + self.acceleration_pa - velocity_pressure_change
    }

    pub(super) fn outlet(
        &mut self,
        d: RoundDerived,
        air: &dyn AirProperties,
        inlet: AirState,
        isobaric_outlet: AirState,
    ) -> Result<(AirState, f64)> {
        solve_outlet(
            air,
            inlet,
            isobaric_outlet,
            self.core_loss(d, inlet, isobaric_outlet),
        )
    }

    /// The static pressure change of `outlet`, without the outlet state.
    pub(super) fn drop(
        &mut self,
        d: RoundDerived,
        air: &dyn AirProperties,
        inlet: AirState,
        isobaric_outlet: AirState,
    ) -> Result<f64> {
        solve_drop(
            air,
            inlet,
            isobaric_outlet,
            self.core_loss(d, inlet, isobaric_outlet),
        )
    }

    /// Friction and acceleration loss from the inlet and outlet specific
    /// volumes and their change, recorded in the prediction.
    fn core_loss(
        &mut self,
        d: RoundDerived,
        inlet: AirState,
        isobaric_outlet: AirState,
    ) -> impl FnMut(f64, f64, f64) -> f64 + '_ {
        let sigma = self.minimum_free_flow_area_m2 / d.frontal_area_m2;
        // Use mean total gas mass flux when water has drained from the air stream.
        let g_mean = self.inlet_moist_air_mass_flux_kg_m2s
            * (1.0
                + 0.5 * (isobaric_outlet.humidity_ratio_kg_kgda - inlet.humidity_ratio_kg_kgda)
                    / (1.0 + inlet.humidity_ratio_kg_kgda));
        let g2_half = 0.5 * g_mean.powi(2);
        let surface = self.surface_friction_factor * (d.primary_area_m2 + d.secondary_area_m2)
            / self.minimum_free_flow_area_m2;
        move |v_in, v_out, change| {
            self.friction_loss_pa = g2_half * surface * 0.5 * (v_in + v_out);
            self.acceleration_pa = g2_half * (1.0 + sigma.powi(2)) * change;
            self.friction_loss_pa + self.acceleration_pa
        }
    }
}

pub(super) fn solve_outlet(
    air: &dyn AirProperties,
    inlet: AirState,
    isobaric_outlet: AirState,
    loss: impl FnMut(f64, f64, f64) -> f64,
) -> Result<(AirState, f64)> {
    let drop = solve_drop(air, inlet, isobaric_outlet, loss)?;
    let outlet = air.at_enthalpy(
        PressurePa(inlet.pressure_pa.0 - drop),
        isobaric_outlet.enthalpy_j_kgda,
        isobaric_outlet.humidity_ratio_kg_kgda,
    )?;
    Ok((outlet, drop))
}

/// The static pressure change of `solve_outlet`, without the outlet state.
fn solve_drop(
    air: &dyn AirProperties,
    inlet: AirState,
    isobaric_outlet: AirState,
    mut loss: impl FnMut(f64, f64, f64) -> f64,
) -> Result<f64> {
    let v_in = inlet.volume_m3_kgda / (1.0 + inlet.humidity_ratio_kg_kgda);
    let v_out_ref = isobaric_outlet.volume_m3_kgda / (1.0 + isobaric_outlet.humidity_ratio_kg_kgda);
    positive("inlet moist-air specific volume", v_in)?;
    positive("outlet moist-air specific volume", v_out_ref)?;
    let p_in = inlet.pressure_pa.0;
    let outlet_mass_ratio = 1.0 + isobaric_outlet.humidity_ratio_kg_kgda;
    let outlet_at_drop = |drop| {
        air.at_enthalpy(
            PressurePa(p_in - drop),
            isobaric_outlet.enthalpy_j_kgda,
            isobaric_outlet.humidity_ratio_kg_kgda,
        )
    };
    let mut drop = 0.0;
    // A real gas expands by the ideal-gas amount times a factor that does not
    // change over the small differences between successive drops, so one
    // provider state fixes it.
    let mut real_gas = None;
    for _ in 0..16 {
        // Thermal cells use inlet pressure. Evaluate the volume change at
        // the outlet pressure while preserving enthalpy and humidity ratio.
        let ideal = v_out_ref * (drop / (p_in - drop));
        let expansion = if air.provider_id() == AirBackend::IdealMoistAir || drop == 0.0 {
            ideal
        } else {
            let factor = match real_gas {
                Some(factor) => factor,
                None => {
                    let outlet = outlet_at_drop(drop)?;
                    let factor = (outlet.volume_m3_kgda - isobaric_outlet.volume_m3_kgda)
                        / (outlet_mass_ratio * ideal);
                    real_gas = Some(factor);
                    factor
                }
            };
            ideal * factor
        };
        let next = loss(v_in, v_out_ref + expansion, (v_out_ref - v_in) + expansion);
        if !next.is_finite() || next.abs() > 0.01 * p_in {
            return Err(Error::Unsupported(
                "estimated airside static pressure change exceeds 1% of inlet absolute pressure"
                    .into(),
            ));
        }
        if (next - drop).abs() <= 1e-8 {
            return Ok(next);
        }
        drop = next;
    }
    Err(Error::Numerical(
        "airside face pressure did not converge".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::{
        correlation::REGISTRY,
        geometry::RoundEnvelope,
        model::FluidProperties,
        units::{LengthM, MassFlowKgS},
    };
    use thermocoil_properties::{IdealMoistAir, WaterTable};

    /// Ideal moist air whose volume also falls with pressure, as a real gas,
    /// under the id of a real-gas provider. It counts its state solves.
    struct Compressible(std::sync::atomic::AtomicU32);

    impl AirProperties for Compressible {
        fn provider_id(&self) -> AirBackend {
            AirBackend::CoolProp
        }
        fn version(&self) -> &str {
            "compressible"
        }
        fn at_temperature(
            &self,
            p: PressurePa,
            t: TemperatureK,
            humidity: thermocoil_core::model::HumidityInput,
        ) -> Result<AirState> {
            let mut state = IdealMoistAir.at_temperature(p, t, humidity)?;
            state.volume_m3_kgda *= 1.0 - 3e-9 * p.0;
            Ok(state)
        }
        fn at_enthalpy(&self, p: PressurePa, h: f64, w: f64) -> Result<AirState> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut state = IdealMoistAir.at_enthalpy(p, h, w)?;
            state.volume_m3_kgda *= 1.0 - 3e-9 * p.0;
            Ok(state)
        }
    }

    #[test]
    fn analytical_real_gas_pressure_drop_needs_one_provider_state() {
        let air = Compressible(0.into());
        let p = PressurePa(101_325.0);
        let at = |t: f64| {
            air.at_temperature(
                p,
                TemperatureK(t),
                thermocoil_core::model::HumidityInput::HumidityRatio(0.01),
            )
            .unwrap()
        };
        let (inlet, outlet) = (at(308.15), at(321.0));
        let loss = |v_in: f64, v_out: f64, change: f64| 45.0 * 0.5 * (v_in + v_out) + 20.0 * change;
        let drop = solve_drop(&air, inlet, outlet, loss).unwrap();
        let solves = air.0.load(std::sync::atomic::Ordering::Relaxed);
        assert!(solves <= 1, "{solves} provider states");
        // The drop satisfies the loss with the provider's own outlet volume.
        let ratio = 1.0 + outlet.humidity_ratio_kg_kgda;
        let after = air
            .at_enthalpy(PressurePa(p.0 - drop), outlet.enthalpy_j_kgda, 0.01)
            .unwrap();
        let (v_in, v_out) = (inlet.volume_m3_kgda / ratio, after.volume_m3_kgda / ratio);
        assert!(
            (loss(v_in, v_out, v_out - v_in) - drop).abs() < 2e-8,
            "{drop}"
        );
    }

    #[test]
    fn analytical_wang_equations_and_published_wet_drag_trend() {
        let wet = Project::illustrative_predicted_airside(true);
        let mut dry = Project::illustrative_predicted_airside(false);
        dry.air = wet.air.clone();
        let inlet = IdealMoistAir
            .at_temperature(wet.air.pressure_pa, wet.air.dry_bulb_k, wet.air.humidity)
            .unwrap();
        let transport = IdealMoistAir.transport(inlet).unwrap();
        // Independent scalar calculation at Re_Dc = 1500 on the sample #4 pitches.
        // The rating length and tube count here are illustrative.
        let section = 0.040_885_273_8;
        let mass = 1500.0 * transport.viscosity_pa_s * section
            / (0.01023 * (1.0 + inlet.humidity_ratio_kg_kgda));
        let cases = [
            (dry, 0.013_526_885_498_211_1, 0.049_971_478_128_268_95),
            (wet, 0.012_957_847_996_983_59, 0.080_356_171_142_313_65),
        ];
        for (mut project, j, f) in cases {
            project.air.dry_air_mass_flow_kg_s = MassFlowKgS(mass);
            let geometry = project.validate_rating().unwrap();
            let water = WaterTable
                .flash("Water", project.fluid.state)
                .unwrap()
                .temperature_k;
            let result = predict(
                &project,
                geometry,
                &IdealMoistAir,
                inlet,
                water,
                Envelope::STRICT,
            )
            .unwrap()
            .unwrap();
            assert!((result.minimum_free_flow_area_m2 - section).abs() < 1e-13);
            assert!((result.hydraulic_diameter_m - 0.002_494_932_669_197_995).abs() < 1e-13);
            assert!((result.reynolds_collar - 1500.0).abs() < 1e-8);
            assert!((result.colburn_j - j).abs() < 1e-13);
            assert!((result.surface_friction_factor - f).abs() < 1e-13);
        }
    }

    #[test]
    fn analytical_single_row_plain_fin_matches_an_independent_calculation() {
        // Illustrative one-row bank. No measured film is compared.
        let mut p = Project::illustrative_predicted_airside(false);
        p.geometry.rows = 1;
        let inlet = IdealMoistAir
            .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
            .unwrap();
        let mut previous = None;
        for arrangement in [Arrangement::Staggered, Arrangement::Inline] {
            p.geometry.arrangement = arrangement;
            let d = p.validate_rating().unwrap();
            let r = predict(
                &p,
                d,
                &IdealMoistAir,
                inlet,
                inlet.temperature_k,
                Envelope::STRICT,
            )
            .unwrap()
            .unwrap();
            // Restated as one exponential of summed logarithms.
            let fin = p.geometry.fin.as_ref().unwrap();
            let [pt, pl] = [
                p.geometry.transverse_pitch_m.0,
                p.geometry.longitudinal_pitch_m.0,
            ];
            let (fp, dc) = (fin.pitch_m.0, d.airside_tube_diameter_m);
            let x = r.reynolds_collar.ln();
            let ln_j = 0.108_f64.ln() - 0.29 * x + (1.9 - 0.23 * x) * (pt / pl).ln()
                - 1.084 * (fp / dc).ln()
                - 0.786 * (fp / r.hydraulic_diameter_m).ln()
                + (0.126 * x - 0.236) * (fp / pt).ln();
            assert!((r.colburn_j / ln_j.exp() - 1.0).abs() < 1e-12);
            let ln_f = 0.0267_f64.ln()
                + (0.739 * pt / pl + 0.177 * fp / dc - 0.764 - 0.00758) * x
                + (64.021 / x - 15.689) * (pt / pl).ln()
                + (1.696 - 15.695 / x) * (fp / dc).ln();
            assert!((r.surface_friction_factor / ln_f.exp() - 1.0).abs() < 1e-12);
            // A single row has no stagger, so both arrangements agree.
            if let Some(j) = previous.replace(r.colburn_j) {
                assert_eq!(j, r.colburn_j);
            }
        }
        // The one-row and two-row regressions meet within their data scatter.
        p.geometry.arrangement = Arrangement::Staggered;
        p.geometry.rows = 2;
        let d = p.validate_rating().unwrap();
        let two = predict(
            &p,
            d,
            &IdealMoistAir,
            inlet,
            inlet.temperature_k,
            Envelope::STRICT,
        )
        .unwrap()
        .unwrap();
        assert!((previous.unwrap() / two.colburn_j - 1.0).abs() < 0.25);
    }

    /// Measured comparison. Wang, Chi and Chang (2000), Fig. 1, name two coils
    /// tested by Wang, Hsieh, Chang and Lin (1996): four rows of 9.97 mm tubes
    /// with 0.13 mm fins. Their Colburn factors are read from that figure, from
    /// about 0.3 to 6 m/s face velocity. The correlation was fitted to these
    /// and other coils, so this shows where it was tested. It is no check with
    /// independent measurements.
    #[test]
    fn measured_plain_fin_coils_show_the_tested_airflows() {
        for (pitch_mm, points) in [
            (
                3.0,
                &[
                    (369.0, 0.0279),
                    (622.0, 0.0199),
                    (805.0, 0.0173),
                    (1298.0, 0.0139),
                    (1802.0, 0.0119),
                    (2923.0, 0.0099),
                    (4108.0, 0.0087),
                    (5415.0, 0.0080),
                    (7127.0, 0.0072),
                ],
            ),
            (
                2.03,
                &[
                    (370.0, 0.0264),
                    (622.0, 0.0217),
                    (1317.0, 0.0150),
                    (1779.0, 0.0131),
                    (2877.0, 0.0109),
                    (4010.0, 0.0093),
                    (5346.0, 0.0083),
                    (6497.0, 0.0078),
                    (7071.0, 0.0075),
                ],
            ),
        ] {
            let mut p = Project::illustrative_predicted_airside(false);
            p.geometry.fin.as_mut().unwrap().pitch_m = LengthM(pitch_mm / 1000.0);
            for &(re, measured) in points {
                // The fastest air of each coil is just outside.
                let inside = at_reynolds(&p, re, Envelope::STRICT).is_ok();
                assert_eq!(inside, re < 7000.0, "Re {re}");
                let j = at_reynolds(&p, re, Envelope::QUIET).unwrap().colburn_j;
                let error = j / measured - 1.0;
                assert!((-0.17..0.0).contains(&error), "Re {re}: {error}");
            }
        }
    }

    /// Illustrative staggered coil with plain fins on tubes of another size.
    fn plain_project(tube_mm: f64) -> Project {
        let mut p = Project::illustrative_predicted_airside(false);
        p.geometry.outside_diameter_m = LengthM(tube_mm * 0.001);
        p.geometry.inside_diameter_m = LengthM(tube_mm * 0.001 - 0.0006);
        if tube_mm > 12.0 {
            // Tubes of this size do not fit on the other pitch.
            p.geometry.transverse_pitch_m = LengthM(0.03175);
        }
        p
    }

    /// Published coils. Table 1 of Wang, Chi and Chang (2000) lists 14 with
    /// tubes of 13.233 and 13.335 mm, which are larger than the 12.7 mm of the
    /// text. They are inside the range at the airflows of their tests. No
    /// measured film of them is compared, only the published equations.
    #[test]
    fn published_coils_with_expanded_tubes_are_inside_the_range() {
        let coils = (1..=6)
            .map(|rows| (13.233, rows, 1.75))
            .chain([8.7, 5.75, 3.81, 3.31, 2.77, 2.17, 1.75, 1.23].map(|pitch| (13.335, 4, pitch)));
        for (tube_mm, rows, pitch_mm) in coils {
            let mut p = plain_project(tube_mm);
            p.geometry.rows = rows;
            p.geometry.longitudinal_pitch_m = LengthM(0.0275);
            let fin = p.geometry.fin.as_mut().unwrap();
            fin.pitch_m = LengthM(pitch_mm / 1000.0);
            fin.thickness_m = LengthM(0.000152);
            let (n, dc, fp) = (f64::from(rows), tube_mm + 2.0 * 0.152, pitch_mm);
            let (pt, pl) = (31.75_f64, 27.5_f64);
            for re in [823.0_f64, 2000.0, 6900.0] {
                let r = at_reynolds(&p, re, Envelope::STRICT).unwrap();
                // Eqs. (3) to (15) restated as sums of logarithms.
                let (x, dh) = (re.ln(), 1000.0 * r.hydraulic_diameter_m);
                let ln_j = if rows == 1 {
                    0.108_f64.ln() - 0.29 * x + (1.9 - 0.23 * x) * (pt / pl).ln()
                        - 1.084 * (fp / dc).ln()
                        - 0.786 * (fp / dh).ln()
                        + (0.126 * x - 0.236) * (fp / pt).ln()
                } else {
                    0.086_f64.ln() + (0.158 * (n.ln() + 0.41 * (fp / dc).ln()) - 0.361) * x
                        - 0.042 * n
                        - (1.224 + 0.076 * (pl / dh).powf(1.42) / x) * n.ln()
                        + (0.058 * n / x - 0.083) * (fp / dc).ln()
                        + (1.21 * (x - n.ln()) - 5.735) * (fp / dh).ln()
                        - 0.93 * (fp / pt).ln()
                };
                let ln_f = 0.0267_f64.ln()
                    + (0.739 * pt / pl + 0.177 * fp / dc - 0.764 - 0.00758 / n) * x
                    + (64.021 / x - 15.689) * (pt / pl).ln()
                    + (1.696 - 15.695 / x) * (fp / dc).ln();
                let case = format!("{tube_mm} mm, {rows} rows, {pitch_mm} mm fins, Re {re}");
                assert!((r.colburn_j / ln_j.exp() - 1.0).abs() < 1e-9, "{case}");
                assert!(
                    (r.surface_friction_factor / ln_f.exp() - 1.0).abs() < 1e-9,
                    "{case}"
                );
            }
        }
    }

    /// The tube size decides how slow the air may be. The reason for a refusal
    /// and the list of an extended rating give the range of that tube size.
    #[test]
    fn analytical_plain_fin_range_is_given_for_the_tube_size() {
        // Re 700 is about 0.6 m/s here. Re 340 is just below 0.3 m/s.
        for (tube_mm, re, range, outside) in [
            (10.1, 700.0, "", &[][..]),
            (
                10.1,
                340.0,
                "300–7000 at 0.3–6 m/s face velocity (calculated 340 at 0.2",
                &["0.300–6.000 m/s"],
            ),
            (
                10.1,
                150.0,
                "300–7000 at 0.3–6 m/s face velocity (calculated 150 at 0.1",
                &["300.0–7000", "0.300–6.000 m/s"],
            ),
            (
                10.2,
                700.0,
                "800–7000 for tubes of this size (calculated 700)",
                &["800.0–7000"],
            ),
            (12.7, 6900.0, "", &[]),
            (
                12.7,
                7100.0,
                "800–7000 for tubes of this size (calculated 7100)",
                &["800.0–7000"],
            ),
            // Tubes of 12.7 mm after expansion, and larger ones.
            (13.34, 6900.0, "", &[]),
            (13.4, 2000.0, "tube OD 6.35–13.34 mm", &["6.350–13.3 mm"]),
        ] {
            let p = plain_project(tube_mm);
            match at_reynolds(&p, re, Envelope::STRICT) {
                Ok(_) => assert!(range.is_empty(), "{tube_mm} mm, Re {re}"),
                Err(error) => {
                    let error = error.to_string();
                    assert!(!range.is_empty() && error.contains(range), "{error}");
                }
            }
            let log =
                std::cell::RefCell::new(thermocoil_core::correlation::ExcursionLog::default());
            at_reynolds(&p, re, Envelope::recording(&log)).unwrap();
            let listed: Vec<_> = log
                .borrow()
                .entries()
                .iter()
                .map(|e| e.published())
                .collect();
            assert_eq!(listed, outside, "{tube_mm} mm, Re {re}");
        }
        // A tube size or face velocity that rounding puts just beyond its
        // limit stays inside.
        for (limit, re) in [(DRY_SMALL_TUBE_MAX_M, 700.0), (DRY_TUBE_MAX_M, 2000.0)] {
            let mut p = plain_project(limit * 1000.0);
            p.geometry.outside_diameter_m = LengthM(limit * (1.0 + f64::EPSILON));
            assert!(p.geometry.outside_diameter_m.0 > limit);
            assert!(at_reynolds(&p, re, Envelope::STRICT).is_ok(), "{limit} m");
        }
        for (tube_mm, face_velocity) in [(10.1, 0.3 * (1.0 - 1e-12)), (8.4, 6.0 * (1.0 + 1e-12))] {
            let mut p = plain_project(tube_mm);
            let d = p.validate_rating().unwrap();
            let inlet = IdealMoistAir
                .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
                .unwrap();
            p.air.dry_air_mass_flow_kg_s =
                MassFlowKgS(face_velocity * d.frontal_area_m2 / inlet.volume_m3_kgda);
            let coolant = inlet.temperature_k;
            let rated = predict(&p, d, &IdealMoistAir, inlet, coolant, Envelope::STRICT);
            assert!(rated.is_ok(), "{tube_mm} mm at {face_velocity} m/s");
        }
        // The list of correlations gives the ranges of both tube sizes.
        let entry = REGISTRY.iter().find(|c| c.id == "wang-chi-chang-dry/1");
        let entry = entry.unwrap().applicability;
        for range in [
            "tube OD 6.35–13.34 mm",
            "300–7000 at 0.3–6 m/s face velocity on tubes up to 10.1 mm",
            "800–7000 on larger ones",
        ] {
            assert!(entry.contains(range), "{entry}");
        }
    }

    /// Illustrative coil inside the published louver ranges. No measured
    /// louver film or pressure drop is compared.
    fn louver_project(rows: u32) -> Project {
        let mut p = Project::illustrative_predicted_airside(false);
        p.geometry.rows = rows;
        p.setup.airside_model = AirsideModel::WangLouverDry;
        p.geometry.fin.as_mut().unwrap().louver = Some(FinCut {
            height_m: LengthM(0.0011),
            pitch_m: LengthM(0.0024),
        });
        p
    }
    #[test]
    fn analytical_louvered_fin_factors_match_an_independent_calculation() {
        for rows in [2, 3, 6] {
            let mut p = louver_project(rows);
            let d = p.validate_rating().unwrap();
            let inlet = IdealMoistAir
                .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
                .unwrap();
            let mut at = |re: f64| {
                let viscosity = IdealMoistAir.transport(inlet).unwrap().viscosity_pa_s;
                p.air.dry_air_mass_flow_kg_s = MassFlowKgS(
                    re * viscosity * minimum_area(&p, d).unwrap()
                        / (d.airside_tube_diameter_m * (1.0 + inlet.humidity_ratio_kg_kgda)),
                );
                let coolant = inlet.temperature_k;
                predict(&p, d, &IdealMoistAir, inlet, coolant, Envelope::STRICT)
                    .unwrap()
                    .unwrap()
            };
            // Restated from Taylor (2004), Eqs. (6.21)–(6.31), and the Modelica
            // Standard Library as exponentials of summed logarithms.
            let n = f64::from(rows);
            let (fp, pt, pl, dc) = (0.00203_f64, 0.0254_f64, 0.022_f64, 0.01023_f64);
            let h = (0.0011_f64 / 0.0024).ln();
            let dh = at(1500.0).hydraulic_diameter_m;
            let area = ((d.primary_area_m2 + d.secondary_area_m2) / d.primary_area_m2).ln();
            let low = |re: f64| {
                let x = re.ln();
                (14.3117_f64.ln()
                    + (-0.991 - 0.1055 * (pl / pt).powf(3.1) * h) * x
                    + (2.1059 * n.powf(0.55) / (x - 3.2) - 0.7344) * (fp / dc).ln()
                    + 0.08485 * (pt / pl).powf(4.4) / n.powf(0.68) * h
                    - 0.1741 * n.ln() * (fp / pl).ln()
                    - 1.724 * (pl / pt).ln())
                .exp()
            };
            let high = |re: f64| {
                let x = re.ln();
                (1.1373_f64.ln()
                    + (0.02593 * (pl / dh).powf(0.52) / n.sqrt() * h - 0.6027) * x
                    + (0.40774 * n.powf(0.7) / (x - 4.4) - 0.4776) * (fp / pl).ln()
                    - 0.58655 * (fp / dh).powf(2.3) * (pt / pl).powf(1.6) / n.powf(0.65) * h
                    + 0.0814 * (x - 3.0) * (pl / pt).ln()
                    + 0.3545 * n.ln())
                .exp()
            };
            let friction = |re: f64| {
                let x = re.ln();
                let f5 = 0.1395
                    - 0.0101 * (fp / pl).powf(0.58) * (-2.0 * h).exp() * area * (pl / pt).powf(1.9);
                (0.06393_f64.ln() + f5 * x - 6.4367 / x * (fp / dc).ln()
                    + 0.07191 * x * (dh / dc).ln()
                    - 2.0585 * (fp / pt).powf(1.67) * x * h
                    + 0.1036 * (pl / pt).ln() * n.ln()
                    - 1.093 * (x - 4.0).ln())
                .exp()
            };
            for (re, j) in [
                (500.0, low(500.0)),
                (899.0, low(899.0)),
                (1000.0, 0.5 * (low(1000.0) + high(1000.0))),
                (1101.0, high(1101.0)),
                (4000.0, high(4000.0)),
            ] {
                let r = at(re);
                assert!((r.colburn_j / j - 1.0).abs() < 1e-9, "{rows} rows, Re {re}");
                assert!((r.surface_friction_factor / friction(re) - 1.0).abs() < 1e-9);
            }
            // The two regressions nearly meet on two rows and part on more.
            let step = louver_step(&p, d).unwrap().unwrap();
            assert!((step * low(1000.0) / high(1000.0) - 1.0).abs() < 1e-9);
            assert_eq!((step - 1.0).abs() < 0.15, rows == 2, "{rows} rows: {step}");
        }
    }

    #[test]
    fn illustrative_louvers_raise_the_film_and_friction_of_plain_fins() {
        let louver = louver_project(3);
        let mut plain = louver.clone();
        plain.geometry.fin.as_mut().unwrap().louver = None;
        plain.setup.airside_model = AirsideModel::WangDry;
        let inlet = IdealMoistAir
            .at_temperature(
                louver.air.pressure_pa,
                louver.air.dry_bulb_k,
                louver.air.humidity,
            )
            .unwrap();
        let [cut, flat] = [&louver, &plain].map(|p| {
            let d = p.validate_rating().unwrap();
            let coolant = inlet.temperature_k;
            predict(p, d, &IdealMoistAir, inlet, coolant, Envelope::STRICT)
                .unwrap()
                .unwrap()
        });
        assert_eq!(cut.reynolds_collar, flat.reynolds_collar);
        let film = cut.film_w_m2k / flat.film_w_m2k;
        let friction = cut.surface_friction_factor / flat.surface_friction_factor;
        assert!((1.1..2.5).contains(&film), "film ratio {film}");
        assert!((1.1..3.5).contains(&friction), "friction ratio {friction}");
    }

    #[test]
    fn analytical_one_row_louver_film_has_no_friction() {
        let one = louver_project(1);
        let d = one.validate_rating().unwrap();
        let inlet = IdealMoistAir
            .at_temperature(one.air.pressure_pa, one.air.dry_bulb_k, one.air.humidity)
            .unwrap();
        assert!(!one.predicts_air_pressure_loss());
        let bank = predict(
            &one,
            d,
            &IdealMoistAir,
            inlet,
            inlet.temperature_k,
            Envelope::STRICT,
        );
        assert!(bank.unwrap().is_none());
        let mass = one.air.dry_air_mass_flow_kg_s.0;
        let at = |mass, envelope| louver_film(&one, d, &IdealMoistAir, inlet, mass, envelope);
        let film = at(mass, Envelope::STRICT).unwrap();
        assert!(film.film_w_m2k > 0.0);
        // It is not evaluated far below its data, even extended.
        let slow = mass * 100.0 / film.reynolds_collar;
        assert!(at(slow, Envelope::QUIET).is_err());
    }

    #[test]
    fn analytical_face_lane_with_little_air_holds_a_film_that_has_no_friction() {
        let inlet = |project: &Project| {
            let air = &project.air;
            IdealMoistAir
                .at_temperature(air.pressure_pa, air.dry_bulb_k, air.humidity)
                .unwrap()
        };
        let mut fouled = louver_project(2);
        fouled.setup.air_fouling_m2k_w = 1e-4;
        for project in [louver_project(1), fouled] {
            let (d, air) = (project.validate_rating().unwrap(), inlet(&project));
            let mass = project.air.dry_air_mass_flow_kg_s.0;
            let re = CollarFlow::at(&project, d, &IdealMoistAir, air, mass)
                .unwrap()
                .re;
            let slow = mass * 30.0 / re;
            let log =
                std::cell::RefCell::new(thermocoil_core::correlation::ExcursionLog::default());
            let recording = Envelope::recording(&log);
            let lane = |mass, envelope| {
                lane_film_flow(&project, d, &IdealMoistAir, air, mass, envelope).unwrap()
            };
            // Enough air: the lane's own flow, and nothing recorded.
            assert_eq!(lane(mass, recording).0, mass);
            assert!(log.borrow().is_empty());
            let held = lane(slow, recording).0;
            let held_re = CollarFlow::at(&project, d, &IdealMoistAir, air, held)
                .unwrap()
                .re;
            assert!((CUT_FIN_RE_FLOOR..CUT_FIN_RE_FLOOR * (1.0 + 1e-12)).contains(&held_re));
            let entries = log.borrow().entries().to_vec();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].quantity, "collar Reynolds number");
            assert!((entries[0].minimum - 30.0).abs() < 1e-9);
            assert!((entries[0].maximum - 30.0).abs() < 1e-9);
            // Published limits stop such a lane.
            let (own, strict) = lane(slow, Envelope::STRICT);
            assert!(own == slow && strict.is_strict());
        }
        // Clean fins also need the friction, which has no such limit.
        let clean = louver_project(2);
        let (d, air) = (clean.validate_rating().unwrap(), inlet(&clean));
        let (own, envelope) =
            lane_film_flow(&clean, d, &IdealMoistAir, air, 1e-3, Envelope::QUIET).unwrap();
        assert_eq!(own, 1e-3);
        let lane = predict_at(
            &clean,
            d,
            &IdealMoistAir,
            air,
            own,
            air.temperature_k,
            envelope,
        );
        assert!(lane.is_err());
    }

    /// Measured comparison. Nasuta (2017), Table 9 and Appendices D and F:
    /// eight 5.2 mm slit coils at 16 °C inlet air. Each value is the mean of
    /// the three water flows at one air velocity. The films were reduced with
    /// a Schmidt fin efficiency and without fin conduction between tubes.
    /// They also show why the 2001 slit equations are kept to larger tubes.
    /// Nasuta calculated their pressure drops with other software, and found
    /// them 37% too low on average with a standard deviation of 11%.
    #[test]
    fn measured_slit_coils_bound_the_film_estimate_and_friction() {
        // Pl, Pt, rows, fins per inch, thickness, slit height (mm).
        let coils = [
            (11.60, 19.5, 2, 23.2, 0.105, 0.7),
            (11.60, 19.5, 1, 23.4, 0.105, 0.7),
            (11.60, 19.5, 2, 16.9, 0.105, 0.7),
            (11.60, 19.5, 1, 17.9, 0.105, 0.7),
            (13.86, 16.0, 1, 22.0, 0.098, 0.5),
            (13.86, 16.0, 2, 22.0, 0.098, 0.5),
            (13.86, 16.0, 1, 29.8, 0.098, 0.5),
            (13.86, 16.0, 2, 29.8, 0.098, 0.5),
        ];
        // Collar Reynolds number and film in W/(m²·K).
        let films = [
            [(1266.5, 112.57), (1953.5, 125.60), (527.2, 87.06)],
            [(1306.8, 98.93), (2022.6, 110.49), (557.4, 80.64)],
            [(1238.1, 103.84), (1914.7, 120.05), (515.2, 81.61)],
            [(1262.3, 103.09), (1953.2, 116.55), (528.0, 81.66)],
            [(1389.9, 145.37), (2160.0, 169.01), (569.6, 107.20)],
            [(1351.8, 146.17), (2080.6, 169.16), (567.5, 106.27)],
            [(1429.4, 159.77), (2218.9, 185.42), (585.4, 116.83)],
            [(1411.6, 161.22), (2170.8, 192.51), (588.7, 90.11)],
        ];
        // Collar Reynolds number and air pressure drop in Pa.
        let drops = [
            [(1302.8, 54.57), (2016.0, 105.58), (552.5, 16.41)],
            [(1306.8, 31.89), (2022.6, 62.59), (557.4, 9.12)],
            [(1262.7, 36.55), (1954.4, 73.73), (536.9, 10.01)],
            [(1275.8, 20.39), (1970.2, 41.45), (543.4, 5.24)],
            [(1387.3, 28.49), (2152.4, 54.83), (567.1, 8.30)],
            [(1389.3, 47.94), (2167.0, 91.67), (557.7, 15.12)],
            [(1429.4, 44.28), (2218.9, 80.93), (585.4, 14.60)],
            [(2162.6, 159.11), (1447.5, 91.92), (613.7, 30.68)],
        ];
        let mm = |value: f64| LengthM(value / 1000.0);
        let (mut production, mut prototype) = (vec![], vec![]);
        let (mut drop_errors, mut small_tube_drop_errors) = (vec![], vec![]);
        for (index, (pl, pt, rows, fpi, thickness, height)) in coils.into_iter().enumerate() {
            let mut p = Project::illustrative_predicted_airside(false);
            let g = &mut p.geometry;
            g.rows = rows;
            g.outside_diameter_m = mm(5.2);
            g.inside_diameter_m = mm(4.8);
            g.longitudinal_pitch_m = mm(pl);
            g.transverse_pitch_m = mm(pt);
            let fin = g.fin.as_mut().unwrap();
            fin.pitch_m = mm(25.4 / fpi);
            fin.thickness_m = mm(thickness);
            fin.slit = Some(FinSlits {
                height_m: mm(height),
                count_per_row: 5,
                width_m: Some(mm(1.0)),
                both_sides: false,
            });
            p.air.dry_bulb_k = TemperatureK(289.15);
            let d = p.derive_geometry().unwrap();
            let inlet = IdealMoistAir
                .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
                .unwrap();
            let drop = |r: AirsidePerformance| {
                let density = (1.0 + inlet.humidity_ratio_kg_kgda) / inlet.volume_m3_kgda;
                r.surface_friction_factor * (d.primary_area_m2 + d.secondary_area_m2)
                    / r.minimum_free_flow_area_m2
                    * r.inlet_moist_air_mass_flux_kg_m2s.powi(2)
                    / (2.0 * density)
            };
            p.setup.airside_model = AirsideModel::NasutaSlitDry;
            for (re, film) in films[index] {
                let error = at_reynolds(&p, re, Envelope::STRICT).unwrap().film_w_m2k / film - 1.0;
                if index < 4 {
                    prototype.push(error);
                } else {
                    production.push(error);
                }
            }
            for (re, measured) in drops[index] {
                let r = at_reynolds(&p, re, Envelope::STRICT).unwrap();
                drop_errors.push(drop(r) / measured - 1.0);
            }
            p.setup.airside_model = AirsideModel::WangSlitDry;
            for (re, measured) in drops[index] {
                assert!(at_reynolds(&p, re, Envelope::STRICT).is_err());
                let r = at_reynolds(&p, re, Envelope::QUIET).unwrap();
                small_tube_drop_errors.push(drop(r) / measured - 1.0);
            }
        }
        let mean = |e: &[f64]| e.iter().sum::<f64>() / e.len() as f64;
        let spread = |e: &[f64]| e.iter().fold(0.0_f64, |m, e| m.max(e.abs()));
        let absolute = |e: &[f64]| e.iter().map(|e| e.abs()).sum::<f64>() / e.len() as f64;
        for (name, e) in [
            ("production film", &production),
            ("prototype film", &prototype),
            ("pressure drop", &drop_errors),
            ("pressure drop, 2001 equations", &small_tube_drop_errors),
        ] {
            println!(
                "{name}: mean {:+.3}, mean absolute {:.3}, largest {:.3}",
                mean(e),
                absolute(e),
                spread(e)
            );
        }
        assert!(mean(&production).abs() < 0.05);
        assert!(absolute(&production) < 0.10);
        assert!((0.15..0.45).contains(&mean(&prototype)));
        assert!(absolute(&drop_errors) < 0.10 && spread(&drop_errors) < 0.25);
        let low = mean(&small_tube_drop_errors);
        let scatter = small_tube_drop_errors.iter().map(|e| (e - low).powi(2));
        let deviation = (scatter.sum::<f64>() / small_tube_drop_errors.len() as f64).sqrt();
        assert!((-0.42..-0.34).contains(&low), "{low}");
        assert!((0.08..0.14).contains(&deviation), "{deviation}");
        assert!(small_tube_drop_errors.iter().all(|e| *e < -0.15));
    }

    /// The performance at a collar Reynolds number of the project's inlet air.
    fn at_reynolds(p: &Project, re: f64, envelope: Envelope) -> Result<AirsidePerformance> {
        let mut p = p.clone();
        let d = p.derive_geometry()?;
        let inlet =
            IdealMoistAir.at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)?;
        let viscosity = IdealMoistAir.transport(inlet)?.viscosity_pa_s;
        p.air.dry_air_mass_flow_kg_s = MassFlowKgS(
            re * viscosity * minimum_area(&p, d)?
                / (d.airside_tube_diameter_m * (1.0 + inlet.humidity_ratio_kg_kgda)),
        );
        let coolant = inlet.temperature_k;
        let predicted = predict(&p, d, &IdealMoistAir, inlet, coolant, envelope)?;
        Ok(predicted.expect("a calculated air film"))
    }

    /// Slits that stay inside the tests of Wang, Lee and Sheu (2001).
    fn slits(height_m: f64, width_m: f64, count_per_row: u32, both_sides: bool) -> FinSlits {
        FinSlits {
            height_m: LengthM(height_m),
            count_per_row,
            width_m: Some(LengthM(width_m)),
            both_sides,
        }
    }

    /// Illustrative coil with a 10.23 mm collar on a 25.4 × 22 mm pitch. No
    /// measured slit film or pressure drop of it is compared.
    fn slit_project(rows: u32, slits: FinSlits) -> Project {
        let mut p = Project::illustrative_predicted_airside(false);
        p.geometry.rows = rows;
        p.setup.airside_model = AirsideModel::WangSlitDry;
        p.geometry.fin.as_mut().unwrap().slit = Some(slits);
        p
    }

    #[test]
    fn analytical_slit_equations_match_the_printed_form() {
        let (fs, pt, pl, dc) = (0.0019_f64, 0.0254_f64, 0.022_f64, 0.01023_f64);
        for (slits, overall_height) in [
            (slits(0.000_99, 0.0022, 4, false), 0.000_99),
            // Strips on both sides count with their full span.
            (slits(0.0008, 0.001, 7, true), 0.0016),
        ] {
            let shape = slits.width_m.unwrap().0 / overall_height;
            let sn = f64::from(slits.count_per_row);
            for rows in [1, 2, 3, 6] {
                let p = slit_project(rows, slits);
                let d = p.validate_rating().unwrap();
                let n = f64::from(rows);
                // Eqs. (1)–(15) as printed, restated as exponentials of
                // summed logarithms.
                let low = |re: f64| {
                    let j1 = -0.2555 - 0.0312 / (fs / dc) - 0.0487 * n;
                    let j2 = 0.9703 - 0.0455 * re.sqrt() - 0.4986 * (pt / pl).ln().powi(2);
                    let j3 = 0.2405 - 0.003 * re + 5.5349 * (fs / dc);
                    (0.9047_f64.ln() + j1 * re.ln() + j2 * (fs / dc).ln() + j3 * (pt / pl).ln()
                        - 0.0305 * shape.ln()
                        + 0.0782 * n.ln())
                    .exp()
                };
                let high = |re: f64| {
                    let j4 = -0.535 + 0.017 * (pt / pl) - 0.0107 * n;
                    let j5 = 0.4115
                        + 5.5756 * (n / re).sqrt() * (n / re).ln()
                        + 24.2028 * (n / re).sqrt();
                    let j6 = 0.2646 + 1.0491 * shape * shape.ln() - 0.216 * shape.powi(3);
                    let j7 = 0.3749 + 0.0046 * re.sqrt() * re.ln() - 0.0433 * re.sqrt();
                    (1.0691_f64.ln()
                        + j4 * re.ln()
                        + j5 * (fs / dc).ln()
                        + j6 * shape.ln()
                        + j7 * n.ln())
                    .exp()
                };
                let friction = |re: f64| {
                    let f1 = -0.1401 + 0.2567 * (fs / dc).ln() + 4.399 * (-sn).exp();
                    let f2 = -0.383 + 0.7998 * (fs / dc).ln() + 5.1772 / sn;
                    let f3 = -1.7266 - 0.1102 * re.ln() - 1.4501 * (fs / dc);
                    let f4 = 0.4034 - 0.199 * (shape / shape.ln())
                        + 0.4208 * (shape.ln() / shape.powi(2));
                    let f5 = -9.0566 + 0.6199 * re.ln() + 32.8057 / re.ln() - 0.2881 / n.ln()
                        + 0.9583 / n.powf(1.5);
                    let f6 = -1.4994 + 1.209 * (pt / pl) + 1.4601 / sn;
                    // The printed exponent of one row divides by ln 1.
                    let depth = if rows == 1 { 0.0 } else { f5 * n.ln() };
                    (1.201_f64.ln()
                        + f1 * re.ln()
                        + f2 * (fs / dc).ln()
                        + f3 * (pt / pl).ln()
                        + f4 * shape.ln()
                        + depth
                        + f6 * sn.ln())
                    .exp()
                };
                for re in [300.0, 629.0, 700.0, 771.0, 1500.0, 5000.0] {
                    let j = match re {
                        _ if rows <= 2 => high(re),
                        700.0 => 0.5 * (low(re) + high(re)),
                        _ if re < 700.0 => low(re),
                        _ => high(re),
                    };
                    let r = at_reynolds(&p, re, Envelope::STRICT).unwrap();
                    assert_eq!(r.correlation_version, "wang-lee-sheu-slit-dry/1");
                    assert!((r.reynolds_collar - re).abs() < 1e-8);
                    assert!(
                        (r.colburn_j / j - 1.0).abs() < 1e-11,
                        "{rows} rows, Re {re}"
                    );
                    let f = r.surface_friction_factor / friction(re);
                    assert!((f - 1.0).abs() < 1e-11, "{rows} rows, Re {re}: {f}");
                }
                let step = slit_step(&p, d).unwrap();
                assert_eq!(step.is_some(), rows > 2);
                if let Some(step) = step {
                    assert!((step * low(700.0) / high(700.0) - 1.0).abs() < 1e-11);
                }
            }
        }
    }

    /// The printed equations jump at a Reynolds number of 700 and divide by
    /// zero where the slit is as wide as it is high.
    #[test]
    fn analytical_slit_film_and_friction_have_no_jump() {
        let at = |p: &Project, re: f64| {
            let r = at_reynolds(p, re, Envelope::STRICT).unwrap();
            [r.colburn_j, r.surface_friction_factor]
        };
        let close =
            |a: [f64; 2], b: [f64; 2]| a.iter().zip(b).all(|(a, b)| (a / b - 1.0).abs() < 1e-4);
        for rows in [3, 6] {
            let p = slit_project(rows, slits(0.000_99, 0.0022, 4, false));
            for re in [630.0, 700.0, 770.0] {
                assert!(
                    close(at(&p, re - 0.001), at(&p, re + 0.001)),
                    "{rows} rows, Re {re}"
                );
            }
        }
        let [below, equal, above] = [0.001 - 1e-9, 0.001, 0.001 + 1e-9]
            .map(|height| at(&slit_project(2, slits(height, 0.001, 6, false)), 1500.0));
        assert!(close(below, equal) && close(equal, above));
    }

    /// The exponents of the slit shape and of a low slit count run away
    /// outside the tests, so the equations hold the nearest tested value. The
    /// excursion still gives the entered one.
    #[test]
    fn analytical_slit_shape_and_count_are_held_outside_the_tests() {
        let at = |slits: FinSlits| {
            let log =
                std::cell::RefCell::new(thermocoil_core::correlation::ExcursionLog::default());
            let p = slit_project(2, slits);
            let r = at_reynolds(&p, 1500.0, Envelope::recording(&log)).unwrap();
            let strict = at_reynolds(&p, 1500.0, Envelope::STRICT);
            assert_eq!(strict.is_err(), !log.borrow().entries().is_empty());
            let entries = log.borrow().entries().to_vec();
            ([r.colburn_j, r.surface_friction_factor], entries)
        };
        for (entered, tested, quantity, value) in [
            // Four times as wide as high.
            (
                slits(0.001, 0.004, 4, false),
                slits(0.000_99, 0.0022, 4, false),
                "slit width over height",
                4.0,
            ),
            // A quarter as wide as high.
            (
                slits(0.001, 0.0005, 4, true),
                slits(0.001, 0.001, 4, true),
                "slit width over height",
                0.25,
            ),
            (
                slits(0.001, 0.002, 2, false),
                slits(0.001, 0.002, 4, false),
                "slits per row",
                2.0,
            ),
        ] {
            let (held, entries) = at(entered);
            let (reference, none) = at(tested);
            assert!(none.is_empty(), "{none:?}");
            for (held, reference) in held.iter().zip(reference) {
                assert!((held / reference - 1.0).abs() < 1e-12, "{quantity}");
            }
            let entry = entries.iter().find(|e| e.quantity == quantity).unwrap();
            assert!((entry.maximum - value).abs() < 1e-12, "{entry:?}");
        }
        // More slits than the tests had are extrapolated, not held.
        let [seven, eight] = [7, 8].map(|count| at(slits(0.001, 0.001, count, false)));
        assert!(seven.1.is_empty() && !eight.1.is_empty());
        assert_ne!(seven.0, eight.0);
        // Three slits were tested on 16 mm tubes only.
        let mut large = slit_project(2, slits(0.001, 0.002, 3, false));
        assert!(at_reynolds(&large, 1500.0, Envelope::STRICT).is_err());
        let g = &mut large.geometry;
        (g.outside_diameter_m, g.inside_diameter_m) = (LengthM(0.016), LengthM(0.015));
        (g.transverse_pitch_m, g.longitudinal_pitch_m) = (LengthM(0.038), LengthM(0.033));
        let fin = g.fin.as_mut().unwrap();
        (fin.pitch_m, fin.thickness_m) = (LengthM(0.002), LengthM(0.000_15));
        assert!(at_reynolds(&large, 1500.0, Envelope::STRICT).is_ok());
    }

    /// Analytical. On collars below 8 mm the paper tested strips on both sides
    /// only. With one-sided strips on its 21 × 12.7 mm pitch the friction falls
    /// below that of plain fins.
    #[test]
    fn analytical_one_sided_slits_on_small_tubes_are_flagged() {
        let mm = |value: f64| LengthM(value / 1000.0);
        for both_sides in [false, true] {
            let mut p = slit_project(2, slits(0.001, 0.001, 6, both_sides));
            let g = &mut p.geometry;
            (g.outside_diameter_m, g.inside_diameter_m) = (mm(7.37), mm(6.67));
            (g.transverse_pitch_m, g.longitudinal_pitch_m) = (mm(21.0), mm(12.7));
            let fin = g.fin.as_mut().unwrap();
            (fin.pitch_m, fin.thickness_m) = (mm(1.81), mm(0.115));
            let d = p.derive_geometry().unwrap();
            let collar = d.airside_tube_diameter_m;
            assert_eq!(slits_lower_than_tested(&p.geometry, collar), !both_sides);
            assert_eq!(
                at_reynolds(&p, 1500.0, Envelope::STRICT).is_ok(),
                both_sides
            );
            let r = at_reynolds(&p, 1500.0, Envelope::QUIET).unwrap();
            assert_eq!(slits_below_plain(&p.geometry, d, &r), !both_sides);
        }
        // On 10 mm collars the paper tested one-sided strips as well.
        let p = slit_project(2, slits(0.001, 0.002, 4, false));
        let d = p.derive_geometry().unwrap();
        assert!(!slits_lower_than_tested(
            &p.geometry,
            d.airside_tube_diameter_m
        ));
        let r = at_reynolds(&p, 1500.0, Envelope::STRICT).unwrap();
        assert!(!slits_below_plain(&p.geometry, d, &r));
    }

    /// Measured comparison. Wang, Lee and Sheu (2001), coils 1–6 of Table 1:
    /// 7.6 mm collars on a 21 × 12.7 mm pitch, with strips of 1 mm on both
    /// sides of the fin. The points are read from the small graph of their
    /// Fig. 2. That figure counts about a third more area than the uncut fin,
    /// a factor taken from their Figs. 3, 4 and 6, which do not depend on it.
    /// The equations were fitted to these six and 50 other coils.
    #[test]
    fn measured_7_mm_slit_coils_match_their_correlation() {
        // Fin pitch (mm), rows, area of Fig. 2 over the area of the uncut fin.
        let coils = [
            (1.27, 1, 1.33),
            (1.81, 1, 1.32),
            (1.21, 2, 1.33),
            (1.81, 2, 1.32),
            (1.27, 3, 1.33),
            (1.81, 3, 1.32),
        ];
        // Collar Reynolds number and Colburn j.
        let films: [&[(f64, f64)]; 6] = [
            &[
                (260.0, 0.0591),
                (432.0, 0.0461),
                (600.0, 0.0380),
                (918.0, 0.0289),
                (1280.0, 0.0225),
                (5630.0, 0.0078),
            ],
            &[
                (258.0, 0.0618),
                (420.0, 0.0454),
                (2110.0, 0.0146),
                (2930.0, 0.0114),
                (3770.0, 0.0095),
                (4620.0, 0.0083),
                (5410.0, 0.0074),
            ],
            &[
                (266.0, 0.0300),
                (439.0, 0.0314),
                (610.0, 0.0299),
                (945.0, 0.0246),
                (1310.0, 0.0213),
                (2180.0, 0.0159),
                (3040.0, 0.0125),
                (3910.0, 0.0107),
            ],
            &[
                (255.0, 0.0549),
                (416.0, 0.0444),
                (588.0, 0.0360),
                (904.0, 0.0271),
                (1260.0, 0.0219),
                (2080.0, 0.0156),
                (2900.0, 0.0124),
                (3740.0, 0.0107),
                (4600.0, 0.0095),
                (5390.0, 0.0087),
            ],
            &[
                (266.0, 0.0219),
                (434.0, 0.0237),
                (615.0, 0.0250),
                (926.0, 0.0228),
                (1310.0, 0.0208),
                (2170.0, 0.0155),
                (3060.0, 0.0126),
                (3910.0, 0.0110),
                (4790.0, 0.0096),
                (5700.0, 0.0089),
            ],
            &[
                (250.0, 0.0322),
                (413.0, 0.0338),
                (576.0, 0.0305),
                (882.0, 0.0246),
                (1230.0, 0.0208),
                (2070.0, 0.0151),
                (2870.0, 0.0121),
                (3710.0, 0.0107),
                (4560.0, 0.0095),
                (5340.0, 0.0087),
            ],
        ];
        // Collar Reynolds number and Fanning friction factor.
        let frictions: [&[(f64, f64)]; 6] = [
            &[
                (260.0, 0.3217),
                (432.0, 0.2158),
                (600.0, 0.1733),
                (918.0, 0.1233),
                (1280.0, 0.1020),
                (2120.0, 0.0765),
                (2950.0, 0.0652),
                (3880.0, 0.0588),
                (4750.0, 0.0558),
                (5630.0, 0.0526),
            ],
            &[(258.0, 0.2559), (420.0, 0.1856), (590.0, 0.1513)],
            &[(266.0, 0.3296), (439.0, 0.2147), (5560.0, 0.0408)],
            &[
                (255.0, 0.2726),
                (416.0, 0.1939),
                (588.0, 0.1527),
                (904.0, 0.1081),
                (1260.0, 0.0898),
                (2080.0, 0.0701),
                (2900.0, 0.0600),
                (3740.0, 0.0547),
                (4600.0, 0.0513),
            ],
            &[
                (266.0, 0.3377),
                (434.0, 0.2179),
                (615.0, 0.1700),
                (926.0, 0.1215),
                (1310.0, 0.0971),
                (2170.0, 0.0708),
                (3060.0, 0.0609),
                (3910.0, 0.0555),
                (5700.0, 0.0482),
            ],
            &[
                (250.0, 0.3155),
                (413.0, 0.1987),
                (576.0, 0.1527),
                (882.0, 0.1092),
                (1230.0, 0.0890),
                (2070.0, 0.0661),
                (2870.0, 0.0566),
                (3710.0, 0.0523),
                (4560.0, 0.0499),
                (5340.0, 0.0468),
            ],
        ];
        let mm = |value: f64| LengthM(value / 1000.0);
        let (mut film, mut friction) = (vec![], vec![]);
        for (index, (pitch, rows, area)) in coils.into_iter().enumerate() {
            let mut p = slit_project(rows, slits(0.001, 0.001, 6, true));
            let g = &mut p.geometry;
            (g.outside_diameter_m, g.inside_diameter_m) = (mm(7.37), mm(6.67));
            (g.transverse_pitch_m, g.longitudinal_pitch_m) = (mm(21.0), mm(12.7));
            let fin = g.fin.as_mut().unwrap();
            (fin.pitch_m, fin.thickness_m) = (mm(pitch), mm(0.115));
            let at = |re| at_reynolds(&p, re, Envelope::STRICT).unwrap();
            let error = |re: f64, model: f64, read: f64| (re, model / (read * area) - 1.0);
            for &(re, j) in films[index] {
                film.push(error(re, at(re).colburn_j, j));
            }
            for &(re, f) in frictions[index] {
                friction.push(error(re, at(re).surface_friction_factor, f));
            }
        }
        for (name, errors, limits) in [
            ("film", &film, [0.12, 0.08]),
            ("friction", &friction, [0.10, 0.07]),
        ] {
            // All points, and those at the air speeds of most condensers.
            for (range, limit) in [(0.0..1e4, limits[0]), (600.0..3100.0, limits[1])] {
                let e: Vec<f64> = errors
                    .iter()
                    .filter(|(re, _)| range.contains(re))
                    .map(|(_, e)| *e)
                    .collect();
                let points = e.len() as f64;
                let mean = e.iter().sum::<f64>() / points;
                let absolute = e.iter().map(|e| e.abs()).sum::<f64>() / points;
                let worst = e.iter().fold(0.0_f64, |m, e| m.max(e.abs()));
                println!(
                    "{name}, Re {range:?}, {points} points: mean {mean:+.3}, mean absolute {absolute:.3}, largest {worst:.3}"
                );
                assert!(
                    mean.abs() < 0.06 && absolute < limit,
                    "{name}, Re {range:?}"
                );
            }
        }
    }

    /// Measured comparison. Slit and plain coils of two rows in Figs. 3 and 4
    /// of Wang, Lee and Sheu (2001): surface conductance against friction
    /// power, both per core volume at 35 °C, so that the counted area cancels.
    /// The plain coils are those of Wang and Chi (2000). The fins are taken as
    /// aluminum of 204 W/(m·K).
    #[test]
    fn measured_gain_of_slit_over_plain_fins_follows_the_paper() {
        // Fin pitch (mm), then friction power (W/m³) and conductance
        // (kW/(m³·K)), of the slit coil and of the plain one.
        type Curve<'a> = (f64, &'a [(f64, f64)]);
        let figures: [[Curve; 2]; 2] = [
            [
                (
                    1.21,
                    &[
                        (63.4, 46.0),
                        (181.0, 76.2),
                        (366.0, 99.3),
                        (958.0, 121.9),
                        (2070.0, 144.6),
                        (6950.0, 173.0),
                        (16200.0, 190.0),
                        (30200.0, 206.7),
                        (50400.0, 217.4),
                        (70500.0, 233.6),
                    ],
                ),
                (
                    1.22,
                    &[
                        (59.2, 51.1),
                        (138.0, 71.1),
                        (264.0, 80.6),
                        (538.0, 91.1),
                        (1330.0, 101.4),
                        (4130.0, 114.4),
                        (9380.0, 127.2),
                        (18500.0, 139.7),
                        (30000.0, 151.2),
                        (47000.0, 164.5),
                    ],
                ),
            ],
            [
                (
                    1.81,
                    &[
                        (32.5, 53.8),
                        (98.4, 70.2),
                        (209.0, 79.0),
                        (560.0, 90.3),
                        (1230.0, 99.7),
                        (4350.0, 116.1),
                        (10200.0, 126.7),
                        (19700.0, 137.7),
                        (33800.0, 148.3),
                        (52100.0, 157.3),
                    ],
                ),
                (
                    1.78,
                    &[
                        (31.6, 40.8),
                        (69.4, 44.9),
                        (134.0, 48.7),
                        (287.0, 52.8),
                        (764.0, 59.6),
                        (2880.0, 72.5),
                        (6520.0, 82.3),
                        (13000.0, 92.1),
                        (21600.0, 100.7),
                        (34700.0, 108.6),
                    ],
                ),
            ],
        ];
        let mm = |value: f64| LengthM(value / 1000.0);
        let conductance = |model: AirsideModel, pitch: f64, power: f64| {
            let mut p = slit_project(2, slits(0.001, 0.001, 6, true));
            p.setup.airside_model = model;
            p.air.dry_bulb_k = TemperatureK(308.15);
            let plain = model == AirsideModel::WangDry;
            let g = &mut p.geometry;
            g.outside_diameter_m = mm(if plain { 7.30 } else { 7.37 });
            g.inside_diameter_m = mm(6.67);
            (g.transverse_pitch_m, g.longitudinal_pitch_m) = (mm(21.0), mm(12.7));
            let fin = g.fin.as_mut().unwrap();
            (fin.pitch_m, fin.thickness_m) = (mm(pitch), mm(0.115));
            fin.material.conductivity_w_mk = 204.0;
            if plain {
                fin.slit = None;
            }
            let g = &p.geometry;
            let d = p.derive_geometry().unwrap();
            let area = d.primary_area_m2 + d.secondary_area_m2;
            let volume = d.frontal_area_m2 * f64::from(g.rows) * g.longitudinal_pitch_m.0;
            let inlet = IdealMoistAir
                .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
                .unwrap();
            let density = (1.0 + inlet.humidity_ratio_kg_kgda) / inlet.volume_m3_kgda;
            let at = |re: f64| {
                let r = at_reynolds(&p, re, Envelope::QUIET).unwrap();
                let flux = r.inlet_moist_air_mass_flux_kg_m2s;
                let friction = r.surface_friction_factor * area * flux.powi(3);
                (friction / (2.0 * density.powi(2) * volume), r.film_w_m2k)
            };
            let (mut low, mut high) = (150.0_f64, 12_000.0_f64);
            for _ in 0..50 {
                let re = (low * high).sqrt();
                if at(re).0 < power {
                    low = re;
                } else {
                    high = re;
                }
            }
            let film = at(low).1;
            let fins = crate::dry_fin::efficiency(g, d, film);
            let surface = 1.0 - d.secondary_area_m2 / area * (1.0 - fins);
            surface * film * area / volume / 1000.0
        };
        // Relative errors of each model against the measured conductances.
        let (mut new, mut estimate, mut flat) = (vec![], vec![], vec![]);
        for [(slit_pitch, slit), (plain_pitch, plain)] in figures {
            for &(power, measured) in slit {
                // The plain curve at the same friction power.
                let Some(pair) = plain
                    .windows(2)
                    .find(|w| (w[0].0..=w[1].0).contains(&power))
                else {
                    continue;
                };
                let weight = (power / pair[0].0).ln() / (pair[1].0 / pair[0].0).ln();
                let reference = pair[0].1 * (pair[1].1 / pair[0].1).powf(weight);
                let [wang, nasuta] = [AirsideModel::WangSlitDry, AirsideModel::NasutaSlitDry]
                    .map(|model| conductance(model, slit_pitch, power));
                let bare = conductance(AirsideModel::WangDry, plain_pitch, power);
                new.push((power, wang / measured - 1.0));
                estimate.push((power, nasuta / measured - 1.0));
                flat.push((power, bare / reference - 1.0));
                println!(
                    "pitch {slit_pitch} mm, {power} W/m³: gain over plain fins measured {:+.2}, calculated {:+.2}, by the estimate {:+.2}",
                    measured / reference - 1.0,
                    wang / bare - 1.0,
                    nasuta / bare - 1.0,
                );
            }
        }
        // From 500 W/m³, which is a face velocity of about 1 m/s.
        let summary = |name: &str, errors: &[(f64, f64)], from: f64| {
            let e: Vec<f64> = errors
                .iter()
                .filter(|(power, _)| *power >= from)
                .map(|(_, e)| e.abs())
                .collect();
            let absolute = e.iter().sum::<f64>() / e.len() as f64;
            let largest = e.iter().fold(0.0_f64, |m, e| m.max(*e));
            println!(
                "{name}, from {from} W/m³, {} points: mean absolute {absolute:.3}, largest {largest:.3}",
                e.len()
            );
            [absolute, largest]
        };
        let [slit, slit_faster] = [0.0, 500.0].map(|from| summary("slit conductance", &new, from));
        let [old, _] = [0.0, 500.0].map(|from| summary("slit estimate", &estimate, from));
        let [_, plain_faster] = [0.0, 500.0].map(|from| summary("plain", &flat, from));
        assert!(slit[0] < 0.08 && slit_faster[1] < 0.10);
        assert!(plain_faster[1] < 0.13);
        assert!(slit[0] < 0.5 * old[0]);
    }

    #[test]
    fn analytical_plain_fin_channel_matches_an_independent_scalar_calculation() {
        // Illustrative inline plain-fin bank. No measured film is compared.
        let mut p = Project::illustrative();
        p.setup.airside_model = AirsideModel::FinChannel;
        let d = p.validate_rating().unwrap();
        let inlet = IdealMoistAir
            .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
            .unwrap();
        let transport = IdealMoistAir.transport(inlet).unwrap();
        let result = channel(&p, d, &IdealMoistAir, inlet, Envelope::STRICT).unwrap();

        // Restate each step with the project inputs.
        let g = &p.geometry;
        let fin = g.fin.as_ref().unwrap();
        let s = fin.pitch_m.0 - fin.thickness_m.0;
        let collar = g.outside_diameter_m.0 + 2.0 * fin.thickness_m.0;
        let height = f64::from(g.tubes_per_row) * g.transverse_pitch_m.0;
        let depth = f64::from(g.rows) * g.longitudinal_pitch_m.0;
        let face = height * g.finned_length_m.0;
        let tubes = f64::from(g.rows * g.tubes_per_row);
        let open = (face * depth
            - tubes * std::f64::consts::PI / 4.0 * collar * collar * g.finned_length_m.0)
            * s
            / fin.pitch_m.0
            / depth;
        let volume = p.air.dry_air_mass_flow_kg_s.0 * inlet.volume_m3_kgda;
        let rho = (1.0 + inlet.humidity_ratio_kg_kgda) / inlet.volume_m3_kgda;
        let cp = inlet.cp_j_kgda_k / (1.0 + inlet.humidity_ratio_kg_kgda);
        let re = rho * (volume / open) * 2.0 * s / transport.viscosity_pa_s;
        let pr = cp * transport.viscosity_pa_s / transport.conductivity_w_mk;
        let x = depth / (2.0 * s * re * pr);
        let nu = 7.55 + 0.024 / x.powf(1.14) / (1.0 + 0.0358 * pr.powf(0.17) / x.powf(0.64));
        let h = nu * transport.conductivity_w_mk / (2.0 * s);

        assert_eq!(d.airside_tube_diameter_m, collar);
        assert!((result.face_velocity_m_s - volume / face).abs() < 1e-12);
        assert!((result.reynolds_hydraulic - re).abs() < 1e-9 * re);
        assert!((result.nusselt - nu).abs() < 1e-12 * nu);
        assert!((result.film_w_m2k - h).abs() < 1e-12 * h);
        // Laminar and developing: above the fully developed plate value.
        assert!((300.0..2300.0).contains(&result.reynolds_hydraulic));
        assert!(result.nusselt > 7.55 && result.film_w_m2k > 0.0);
        // Very long channels approach the fully developed parallel-plate limit.
        let developed = thermocoil_core::correlation::stephan_plate_nusselt(1e9, pr).unwrap();
        assert!((developed - 7.55).abs() < 1e-6);
        // Turbulent channels are an excursion in extended ratings and an error in published ones.
        p.air.dry_air_mass_flow_kg_s.0 *= 6.0;
        assert!(channel(&p, d, &IdealMoistAir, inlet, Envelope::STRICT).is_err());
        let log = std::cell::RefCell::new(thermocoil_core::correlation::ExcursionLog::default());
        channel(&p, d, &IdealMoistAir, inlet, Envelope::recording(&log)).unwrap();
        assert_eq!(
            log.borrow().entries()[0].quantity,
            "channel Reynolds number"
        );
    }

    /// Heat of `project` with the film of `model`, over the heat with outlet
    /// air at the tube temperature, which is the same in all tubes. The film
    /// inside the tubes is `tube_film` in W/(m²·K). Only the channel film may
    /// leave its own range, as `channel_range` says.
    fn heat_share(
        project: &Project,
        model: AirsideModel,
        inlet: AirState,
        tube_film: f64,
        channel_range: Envelope,
    ) -> Result<f64> {
        let mut p = project.clone();
        p.setup.airside_model = model;
        let d = p.derive_geometry()?;
        let film = if model == AirsideModel::FinChannel {
            channel(&p, d, &IdealMoistAir, inlet, channel_range)?.film_w_m2k
        } else {
            let t = inlet.temperature_k;
            let predicted = predict(&p, d, &IdealMoistAir, inlet, t, Envelope::STRICT)?;
            predicted.unwrap().film_w_m2k
        };
        let fins = crate::dry_fin::efficiency(&p.geometry, d, film);
        let outside = film * (d.primary_area_m2 + fins * d.secondary_area_m2);
        let conductance = (outside.recip() + (tube_film * d.internal_area_m2).recip()).recip();
        let capacity = p.air.dry_air_mass_flow_kg_s.0 * inlet.cp_j_kgda_k;
        Ok(1.0 - (-conductance / capacity).exp())
    }

    /// Excess of heat with the channel film over that with Wang's correlation,
    /// in percent, each with its face velocity in 0.1 m/s. The tubes are
    /// staggered and have a wall of 0.5 mm. `tube` gives their diameter and
    /// both pitches in mm, and `fin` the pitch and the thickness.
    fn channel_film_excess(
        tube: [f64; 3],
        rows: u32,
        fin: [f64; 2],
        channel_range: Envelope,
    ) -> Vec<(u32, f64)> {
        let mut p = Project::illustrative();
        let inlet = IdealMoistAir
            .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
            .unwrap();
        let mm = |value: f64| LengthM(value / 1000.0);
        let g = &mut p.geometry;
        g.arrangement = Arrangement::Staggered;
        g.rows = rows;
        g.outside_diameter_m = mm(tube[0]);
        g.inside_diameter_m = mm(tube[0] - 1.0);
        g.transverse_pitch_m = mm(tube[1]);
        g.longitudinal_pitch_m = mm(tube[2]);
        let plate = g.fin.as_mut().unwrap();
        plate.pitch_m = mm(fin[0]);
        plate.thickness_m = mm(fin[1]);
        let face = p.derive_geometry().unwrap().frontal_area_m2;
        let mut found = Vec::new();
        for tenths in 3..70 {
            let volume_flow = f64::from(tenths) / 10.0 * face;
            p.air.dry_air_mass_flow_kg_s = MassFlowKgS(volume_flow / inlet.volume_m3_kgda);
            // From a weak film in the tubes to one without resistance.
            for tube_film in [1000.0, 5000.0, f64::INFINITY] {
                let heat = |model| heat_share(&p, model, inlet, tube_film, channel_range);
                // Fast air is turbulent between widely spaced fins.
                if let (Ok(wang), Ok(channel)) =
                    (heat(AirsideModel::WangDry), heat(AirsideModel::FinChannel))
                {
                    found.push((tenths, 100.0 * (channel / wang - 1.0)));
                }
            }
        }
        found
    }

    /// The channel film is no safe estimate: against Wang's correlation it
    /// gives too much heat as well as too little. The notes on it give the
    /// numbers that are calculated here, for 80 coils at the face velocities
    /// that both films cover. None of them is measured.
    #[test]
    fn illustrative_plain_fin_channel_differs_from_wang_as_its_notes_say() {
        let mut found: Vec<(u32, f64)> = Vec::new();
        for tube in [
            [7.0, 21.0, 12.7],
            [7.94, 22.0, 19.05],
            [9.52, 25.4, 22.0],
            [12.7, 31.75, 27.5],
        ] {
            for rows in [1, 2, 3, 4, 6] {
                for pitch in [1.3, 1.6, 2.0, 2.6] {
                    let fin = [pitch, 0.15];
                    found.extend(channel_film_excess(tube, rows, fin, Envelope::STRICT));
                }
            }
        }
        assert_eq!(found.len(), 3 * 4220);
        let velocities = found.iter().map(|(tenths, _)| *tenths);
        let range = (velocities.clone().min(), velocities.max());
        assert_eq!(range, (Some(3), Some(63)));
        // The share of coils with more heat, and the least and greatest excess.
        let between = |from: u32, to: u32| {
            let group = found.iter().filter(|(v, _)| (from..to).contains(v));
            let excess: Vec<f64> = group.map(|(_, excess)| *excess).collect();
            let more = excess.iter().filter(|e| **e > 0.0).count();
            let least = excess.iter().copied().fold(f64::INFINITY, f64::min);
            let most = excess.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            (more as f64 / excess.len() as f64, least, most)
        };
        assert_eq!(between(0, 10).0, 1.0, "below 1 m/s always more");
        let (slow, fast) = (between(0, 20), between(26, 70));
        assert!((0.80..0.90).contains(&slow.0), "{slow:?}");
        assert!((0.20..0.30).contains(&fast.0), "{fast:?}");
        let numbers = format!(
            "on 80 illustrative coils with staggered tubes and fins 1.3 to 2.6 mm apart, it mostly gave more heat below 2 m/s face velocity, by up to {:.0}%, and less above 2.5 m/s, by up to {:.0}%.",
            slow.2, -fast.1
        );
        for note in crate::FIN_CHANNEL_NOTES {
            assert!(note.contains(&numbers), "{numbers}\n{note}");
        }
        let listed = REGISTRY.iter().find(|c| c.id == FIN_CHANNEL_ID).unwrap();
        let short = "can be too high, mostly below 2 m/s face velocity, or too low, mostly in faster air and with fins 4 mm or more apart.";
        assert!(
            listed.applicability.contains(short),
            "{}",
            listed.applicability
        );
    }

    /// With widely spaced fins the channel film falls short in slower air
    /// already. The notes on it give the numbers that are calculated here. The
    /// paper behind Wang's correlation tested such fins on four rows of
    /// 13.335 mm tubes, so the coils have those dimensions. None is measured.
    /// The comparison covers every airflow of that correlation. In faster air
    /// the flow between the fins is no longer laminar, and a rating lists the
    /// channel film as extrapolated.
    #[test]
    fn illustrative_plain_fin_channel_falls_short_between_wide_fins_as_its_notes_say() {
        let excess = |channel_range: Envelope| -> Vec<(u32, f64)> {
            [3.81, 5.75, 8.7]
                .into_iter()
                .flat_map(|pitch| {
                    let fin = [pitch, 0.152];
                    channel_film_excess([13.335, 31.75, 27.5], 4, fin, channel_range)
                })
                .collect()
        };
        let shortfall = |found: &[(u32, f64)]| {
            let least = found.iter().map(|(_, excess)| *excess);
            -least.fold(f64::INFINITY, f64::min)
        };
        let (all, laminar) = (excess(Envelope::QUIET), excess(Envelope::STRICT));
        assert!(laminar.len() < all.len());
        // Every coil gives less heat from the first face velocity after this.
        let more = all.iter().filter(|(_, excess)| *excess >= 0.0);
        let last = more.map(|(tenths, _)| *tenths).max().unwrap();
        let numbers = format!(
            "On four-row coils with fins 3.8 to 8.7 mm apart, it gave less heat from {:.1} m/s on, by up to {:.0}%.",
            f64::from(last + 1) / 10.0,
            shortfall(&all)
        );
        for note in crate::FIN_CHANNEL_NOTES {
            assert!(note.contains(&numbers), "{numbers}\n{note}");
        }
        // The largest shortfall where the flow between the fins is laminar.
        assert_eq!(format!("{:.0}%", shortfall(&laminar)), "42%");
    }

    #[test]
    fn analytical_herringbone_geometry_and_factors() {
        let mut p = Project::illustrative_herringbone_airside(None);
        let inlet = IdealMoistAir
            .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
            .unwrap();
        let water = WaterTable
            .flash("Water", p.fluid.state)
            .unwrap()
            .temperature_k;
        let viscosity = IdealMoistAir.transport(inlet).unwrap().viscosity_pa_s;
        let area = 0.071_661_854_4;
        // Independent scalar calculation with an explicit log-product form.
        for (re, j, f) in [
            (1000.0, 0.021_525_809_033_614_493, 0.089_204_219_308_285_9),
            (4000.0, 0.010_902_740_956_803_64, 0.057_650_788_519_406_46),
        ] {
            p.air.dry_air_mass_flow_kg_s = MassFlowKgS(
                re * area * viscosity / (0.00976 * (1.0 + inlet.humidity_ratio_kg_kgda)),
            );
            let d = p.validate_rating().unwrap();
            let result = predict(&p, d, &IdealMoistAir, inlet, water, Envelope::STRICT)
                .unwrap()
                .unwrap();
            assert!((result.minimum_free_flow_area_m2 - area).abs() < 1e-14);
            assert!((result.hydraulic_diameter_m - 0.003_112_303_555_314_099_2).abs() < 1e-14);
            assert!((result.reynolds_collar - re).abs() < 1e-8);
            assert!((result.colburn_j - j).abs() < 1e-13);
            assert!((result.surface_friction_factor - f).abs() < 1e-13);
        }
        p.air.dry_air_mass_flow_kg_s.0 *= 2.1;
        assert!(
            predict(
                &p,
                p.validate_rating().unwrap(),
                &IdealMoistAir,
                inlet,
                water,
                Envelope::STRICT
            )
            .is_err()
        );
    }

    /// A fan is searched between the slowest and the fastest air that the
    /// correlation accepts. For plain fins the tube size decides whether a
    /// Reynolds number or a face velocity ends the range.
    #[test]
    fn analytical_fan_flow_limits_match_each_dry_correlation() {
        #[derive(Debug, Clone, Copy)]
        enum End {
            Re(f64),
            FaceVelocity(f64),
        }
        use End::{FaceVelocity, Re};
        for (project, range) in [
            // On small tubes a collar Reynolds number of 5000 is above 6 m/s.
            (plain_project(7.0), [Re(300.0), Re(5000.0)]),
            (plain_project(8.4), [Re(300.0), FaceVelocity(6.0)]),
            (plain_project(10.1), [FaceVelocity(0.3), Re(7000.0)]),
            (plain_project(12.7), [Re(800.0), Re(7000.0)]),
            (plain_project(13.335), [Re(800.0), Re(7000.0)]),
            (
                Project::illustrative_herringbone_airside(None),
                [Re(300.0), Re(8000.0)],
            ),
            (louver_project(4), [Re(300.0), Re(7000.0)]),
            (
                slit_project(4, slits(0.001, 0.002, 4, false)),
                [Re(250.0), Re(5700.0)],
            ),
        ] {
            let geometry = project.validate_rating().unwrap();
            let inlet = IdealMoistAir
                .at_temperature(
                    project.air.pressure_pa,
                    project.air.dry_bulb_k,
                    project.air.humidity,
                )
                .unwrap();
            let viscosity = IdealMoistAir.transport(inlet).unwrap().viscosity_pa_s;
            let area = geometry.tube_plane_free_area_m2;
            let flow = |end| match end {
                Re(re) => {
                    re * viscosity / geometry.airside_tube_diameter_m * area * inlet.volume_m3_kgda
                        / (1.0 + inlet.humidity_ratio_kg_kgda)
                }
                FaceVelocity(velocity) => velocity * geometry.frontal_area_m2,
            };
            let accepted = |volume_flow: f64| {
                let mut p = project.clone();
                p.air.dry_air_mass_flow_kg_s = MassFlowKgS(volume_flow / inlet.volume_m3_kgda);
                let coolant = inlet.temperature_k;
                predict(
                    &p,
                    geometry,
                    &IdealMoistAir,
                    inlet,
                    coolant,
                    Envelope::STRICT,
                )
                .is_ok()
            };
            let limits = volume_limits(&project, geometry, &IdealMoistAir, inlet).unwrap();
            for (limit, end, inward) in [(limits[0], range[0], 1.0), (limits[1], range[1], -1.0)] {
                let inside = inward * (limit / flow(end) - 1.0);
                assert!((0.0..1e-12).contains(&inside), "{end:?}: {inside}");
                // The correlation accepts just this range.
                assert!(accepted(limit), "{end:?}");
                assert!(!accepted(limit * (1.0 - inward * 1e-6)), "{end:?}");
            }
        }
    }

    #[test]
    fn analytical_measured_side_allowance_remains_open_at_diagonal_throat() {
        let mut p = Project::illustrative_predicted_airside(false);
        p.geometry.transverse_pitch_m = LengthM(0.03175);
        p.geometry.longitudinal_pitch_m = LengthM(0.0124);
        p.geometry.envelope = Some(RoundEnvelope {
            height_m: LengthM(0.202),
            depth_m: LengthM(0.060),
        });
        let geom = p.validate_rating().unwrap();
        let air = IdealMoistAir
            .at_temperature(p.air.pressure_pa, p.air.dry_bulb_k, p.air.humidity)
            .unwrap();
        let water = WaterTable
            .flash("Water", p.fluid.state)
            .unwrap()
            .temperature_k;
        let performance = predict(&p, geom, &IdealMoistAir, air, water, Envelope::STRICT)
            .unwrap()
            .unwrap();
        let collar = 0.01023;
        let open_span = 0.48 - geom.fin_count as f64 * 0.00013;
        let bank_width = 0.03175 * 6.0;
        let first_row_diagonal_gap = 2.0 * (0.0124_f64.hypot(0.03175 / 2.0) - collar);
        let expected = open_span * (0.202 - bank_width + 6.0 * first_row_diagonal_gap);
        assert!(expected < geom.tube_plane_free_area_m2);
        assert!((performance.minimum_free_flow_area_m2 - expected).abs() < 1e-14);
    }
}
