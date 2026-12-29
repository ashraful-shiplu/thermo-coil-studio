use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use thermocoil_core::model::{AirState, FluidState};

use super::{
    AirProperties, Control, Error, FluidProperties, Progress, Project, Rating, Result,
    RoundDerived, airside,
    network::face::{self, Lane},
    positive, rate_round, wet,
};

const MIN_WET_FRACTION: f64 = 0.44;
const WET_FRACTION_TOLERANCE: f64 = 1e-6;
const MAX_EVALUATIONS: usize = 32;
const CORRELATION: &str = "pirompugd-wang-wongwises-partly-wet/1";
const LANE_CORRELATION: &str = "pirompugd-wang-wongwises-partly-wet-face-lanes/1";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PartlyWetAirsidePerformance {
    #[serde(deserialize_with = "thermocoil_core::persist::text")]
    pub correlation_version: thermocoil_core::persist::Text,
    pub reynolds_collar: f64,
    pub prandtl: f64,
    pub minimum_free_flow_area_m2: f64,
    pub inlet_moist_air_mass_flux_kg_m2s: f64,
    pub heat_colburn_j: f64,
    pub sensible_film_w_m2k: f64,
    pub mass_film_kg_m2s: f64,
    pub heat_to_mass_ratio: f64,
    pub wet_area_fraction: f64,
    pub wet_area_residual: f64,
    pub evaluations: usize,
    /// Face lanes, each solved for its own wet area. The other quantities are
    /// then dry-air-mass-weighted means of the lanes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_lanes: Option<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct Films {
    heat_colburn_j: f64,
    pub sensible_w_m2k: f64,
    pub mass_kg_m2s: f64,
    heat_to_mass_ratio: f64,
}

/// The partly wet films applied to a rating: the bank films, and with a face
/// map each lane's own films, in face-lane order.
pub(super) struct Applied {
    pub bank: Films,
    pub lanes: Vec<Films>,
}

struct Correlation {
    free_area: f64,
    mass_flux: f64,
    reynolds: f64,
    prandtl: f64,
    cp_moist: f64,
    heat_factor: f64,
    heat_wet_power: f64,
    ratio_factor: f64,
    ratio_wet_power: f64,
}

/// Table 1, specimens 24–26 of Pirompugd et al. (2007). Interpolate within
/// their fin pitch range.
fn check_geometry(project: &Project, d: RoundDerived) -> Result<()> {
    let g = &project.geometry;
    let fin = g.fin.as_ref().ok_or_else(|| {
        Error::Unsupported("Pirompugd partly wet prediction requires plain plate fins".into())
    })?;
    let near = |actual: f64, expected: f64| (actual - expected).abs() <= 1e-8;
    if g.rows != 4
        || !near(d.airside_tube_diameter_m, 0.01023)
        || !near(g.transverse_pitch_m.0, 0.0254)
        || !near(g.longitudinal_pitch_m.0, 0.0220)
        || !near(fin.thickness_m.0, 0.00013)
        || !(0.00203..=0.00300).contains(&fin.pitch_m.0)
        || g.envelope.is_some()
    {
        return Err(Error::Unsupported(
            "Pirompugd partly wet prediction requires a regular four-row bank, 10.23 mm collar diameter, 25.4 × 22 mm tube pitch, 0.13 mm fin thickness and 2.03–3.00 mm fin pitch".into(),
        ));
    }
    Ok(())
}

/// The chilled-water inlet, inside the test range of the correlation.
fn coolant(project: &Project, d: RoundDerived, fluid: &dyn FluidProperties) -> Result<FluidState> {
    let water = fluid.flash(&project.fluid.name, project.fluid.state)?;
    wet::validate_coolant(water)?;
    let coolant_flux = project.fluid.mass_flow_kg_s.0 / d.flow_area_m2;
    let coolant_velocity = coolant_flux / water.density_kg_m3;
    let coolant_re = water.transport.map_or(f64::NAN, |transport| {
        coolant_flux * project.geometry.inside_diameter_m.0 / transport.viscosity_pa_s
    });
    if !(6.5..=7.5).contains(&water.temperature_k.celsius())
        || !(1.5..=1.7).contains(&coolant_velocity)
        || !(6900.0..=20_400.0).contains(&coolant_re)
    {
        return Err(Error::Unsupported(format!(
            "Pirompugd partly wet water limits are 6.5–7.5 °C at 1.5–1.7 m/s and Reynolds number 6900–20,400 (calculated water speed {coolant_velocity:.3} m/s, Re {coolant_re:.0})"
        )));
    }
    Ok(water)
}

impl Correlation {
    /// The correlation for a bank of the project's geometry whose inlet air
    /// is `inlet` at `dry_air_mass` (kg/s of dry air through the whole face).
    fn at(
        project: &Project,
        d: RoundDerived,
        air: &dyn AirProperties,
        inlet: AirState,
        dry_air_mass: f64,
    ) -> Result<Self> {
        let g = &project.geometry;
        let fin = g.fin.as_ref().ok_or_else(|| {
            Error::Unsupported("Pirompugd partly wet prediction requires plain plate fins".into())
        })?;
        let dc = d.airside_tube_diameter_m;
        let pt = g.transverse_pitch_m.0;
        let pl = g.longitudinal_pitch_m.0;
        let fp = fin.pitch_m.0;
        let thickness = fin.thickness_m.0;
        let face_velocity = dry_air_mass * inlet.volume_m3_kgda / d.frontal_area_m2;
        if !(100_000.0..=103_000.0).contains(&inlet.pressure_pa.0)
            || !(26.5..=27.5).contains(&inlet.temperature_k.celsius())
            || !(0.50 - 1e-12..=0.90 + 1e-12).contains(&inlet.relative_humidity)
            || !(0.3..=4.5).contains(&face_velocity)
        {
            return Err(Error::Unsupported(format!(
                "Pirompugd partly wet inlet limits are 100–103 kPa absolute, 26.5–27.5 °C air, 50–90% RH and 0.3–4.5 m/s face speed (calculated {:.3} kPa, {:.2} °C, {:.1}% RH, {face_velocity:.3} m/s)",
                inlet.pressure_pa.0 / 1000.0,
                inlet.temperature_k.celsius(),
                100.0 * inlet.relative_humidity
            )));
        }

        let free_area = airside::minimum_area(project, d)?;
        let mass_ratio = 1.0 + inlet.humidity_ratio_kg_kgda;
        let mass_flux = dry_air_mass * mass_ratio / free_area;
        let cp_moist = inlet.cp_j_kgda_k / mass_ratio;
        let transport = air.transport(inlet)?;
        positive("air viscosity", transport.viscosity_pa_s)?;
        positive("air conductivity", transport.conductivity_w_mk)?;
        let reynolds = mass_flux * dc / transport.viscosity_pa_s;
        let prandtl = cp_moist * transport.viscosity_pa_s / transport.conductivity_w_mk;
        positive("air Prandtl number", prandtl)?;
        if !(300.0 < reynolds && reynolds < 5500.0) {
            return Err(Error::Unsupported(format!(
                "Pirompugd partly wet prediction requires collar Reynolds number strictly between 300 and 5500 (calculated {reynolds:.0})"
            )));
        }

        // Pirompugd, Wang and Wongwises (2007). Eqs. (42), (44), (48),
        // (50), (51) and (53). Sp is the open spacing and ε is Ao / Ap,o.
        let spacing = (fp - thickness) / dc;
        let longitudinal = pl / dc;
        let transverse = pt / dc;
        let area_ratio = 1.0 + d.secondary_area_m2 / d.primary_area_m2;
        let rows = f64::from(g.rows);
        let heat_one_row = 0.5284
            * spacing.powf(0.5440)
            * area_ratio.powf(0.7519)
            * reynolds
                .powf(0.1001 * spacing - 0.06529 * longitudinal - 0.06752 * transverse - 0.3734);
        let ratio_one_row = 2.2822
            * spacing.powf(-0.8094)
            * area_ratio.powf(-0.4754)
            * reynolds
                .powf(0.2953 * spacing + 0.04795 * longitudinal - 0.001037 * transverse - 0.2842);
        let heat_fully_wet = heat_one_row
            * rows.powf(0.2310)
            * spacing.powf(-0.04426 * rows - 0.08561)
            * area_ratio.powf(-0.1407 * rows - 0.08005)
            * reynolds.powf(
                0.02940 * rows - 0.1308 * spacing + 0.03457 * longitudinal + 0.04793 * transverse
                    - 0.1560,
            );
        let ratio_fully_wet = ratio_one_row
            * rows.powf(0.2393)
            * spacing.powf(0.02390 * rows + 1.2426)
            * area_ratio.powf(0.03211 * rows + 0.5501)
            * reynolds.powf(
                -0.01833 * rows - 0.4047 * spacing - 0.05055 * longitudinal - 0.03018 * transverse
                    + 0.3260,
            );
        let heat_factor = heat_fully_wet
            * rows.powf(-0.07957)
            * spacing.powf(-0.06148 * rows + 0.07271)
            * reynolds.powf(
                -0.00885 * rows
                    + 0.06733 * spacing
                    + 0.006928 * longitudinal
                    + 0.005305 * transverse
                    - 0.02962,
            );
        let ratio_factor = ratio_fully_wet
            * rows.powf(-0.4103)
            * spacing.powf(0.09196 * rows - 0.4592)
            * reynolds.powf(
                0.03407 * rows + 0.01464 * spacing + 0.005748 * longitudinal
                    - 0.01564 * transverse
                    - 0.06849,
            );
        positive("Pirompugd partly wet heat factor", heat_factor)?;
        positive("Pirompugd partly wet heat-to-mass factor", ratio_factor)?;
        Ok(Self {
            free_area,
            mass_flux,
            reynolds,
            prandtl,
            cp_moist,
            heat_factor,
            heat_wet_power: 0.03322 * rows - 0.3148,
            ratio_factor,
            ratio_wet_power: -0.2132 * rows + 0.6466,
        })
    }

    fn films(&self, wet_fraction: f64) -> Films {
        let heat_colburn_j = self.heat_factor * wet_fraction.powf(self.heat_wet_power);
        let heat_to_mass_ratio = self.ratio_factor * wet_fraction.powf(self.ratio_wet_power);
        let sensible_w_m2k =
            heat_colburn_j * self.mass_flux * self.cp_moist * self.prandtl.powf(-2.0 / 3.0);
        // Eqs. (32) and (37), with h_d applied directly to a humidity-ratio difference.
        let mass_kg_m2s = sensible_w_m2k / (self.cp_moist * heat_to_mass_ratio);
        Films {
            heat_colburn_j,
            sensible_w_m2k,
            mass_kg_m2s,
            heat_to_mass_ratio,
        }
    }
}

fn report_progress(control: Option<&Control<'_>>, complete: usize) -> Result<()> {
    if let Some(c) = control {
        (c.progress)(Progress {
            complete,
            total: MAX_EVALUATIONS,
            trial: 0,
        });
        if c.cancelled.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
    }
    Ok(())
}

fn quiet<'a>(control: Option<&Control<'a>>) -> Option<Control<'a>> {
    control.map(|c| Control {
        cancelled: c.cancelled,
        progress: &|_| {},
    })
}

pub(super) fn rate(
    project: &Project,
    d: RoundDerived,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<Control<'_>>,
) -> Result<Rating> {
    if control
        .as_ref()
        .is_some_and(|c| c.cancelled.load(Ordering::Relaxed))
    {
        return Err(Error::Cancelled);
    }
    check_geometry(project, d)?;
    coolant(project, d, fluid)?;
    let inlet = air.at_temperature(
        project.air.pressure_pa,
        project.air.dry_bulb_k,
        project.air.humidity,
    )?;
    if let Some(map) = &project.air_face_map {
        let nx = project.setup.segments_per_leg;
        let lanes = face::remap_grid(
            project,
            map,
            air,
            inlet,
            nx,
            project.geometry.tubes_per_row,
            control.as_ref(),
        )?;
        return rate_lanes(project, d, fluid, air, control.as_ref(), &lanes);
    }
    let correlation =
        Correlation::at(project, d, air, inlet, project.air.dry_air_mass_flow_kg_s.0)?;
    let evaluate = |wet_guess: f64, evaluations: usize| -> Result<(f64, Rating, Films)> {
        let films = correlation.films(wet_guess);
        let applied = Applied {
            bank: films,
            lanes: Vec::new(),
        };
        let result = rate_round(
            project,
            d,
            fluid,
            air,
            quiet(control.as_ref()),
            Some(&applied),
            None,
        )?;
        report_progress(control.as_ref(), evaluations)?;
        let wet_area = result
            .airside_condensation
            .ok_or_else(|| Error::Numerical("partly wet bank has no wet-area balance".into()))?
            .transfer
            .wet_contact_fraction;
        Ok((wet_area - wet_guess, result, films))
    };
    let mut lower = MIN_WET_FRACTION;
    let mut upper = 1.0;
    // The open correlation bounds supply limiting values for the bracket.
    // Each discarded trial releases its full rating before the next one starts.
    let mut positive_residual = evaluate(lower, 1)?.0;
    let mut negative_residual = evaluate(upper, 2)?.0;
    if positive_residual <= WET_FRACTION_TOLERANCE || negative_residual >= -WET_FRACTION_TOLERANCE {
        return Err(Error::Unsupported(format!(
            "Pirompugd partly wet prediction requires a solved bank wet area strictly between 44% and 100% (limiting trials gave {:.2}% and {:.2}%)",
            100.0 * (lower + positive_residual),
            100.0 * (upper + negative_residual)
        )));
    }

    for evaluations in 3..=MAX_EVALUATIONS {
        let fraction = positive_residual / (positive_residual - negative_residual);
        let guess = lower + (upper - lower) * fraction.clamp(0.1, 0.9);
        let (residual, mut result, films) = evaluate(guess, evaluations)?;
        let area = guess + residual;
        if residual.abs() <= WET_FRACTION_TOLERANCE
            && MIN_WET_FRACTION + WET_FRACTION_TOLERANCE < area
            && area < 1.0 - WET_FRACTION_TOLERANCE
        {
            result.partly_wet_airside_performance = Some(PartlyWetAirsidePerformance {
                correlation_version: CORRELATION,
                reynolds_collar: correlation.reynolds,
                prandtl: correlation.prandtl,
                minimum_free_flow_area_m2: correlation.free_area,
                inlet_moist_air_mass_flux_kg_m2s: correlation.mass_flux,
                heat_colburn_j: films.heat_colburn_j,
                sensible_film_w_m2k: films.sensible_w_m2k,
                mass_film_kg_m2s: films.mass_kg_m2s,
                heat_to_mass_ratio: films.heat_to_mass_ratio,
                wet_area_fraction: area,
                wet_area_residual: residual,
                evaluations,
                face_lanes: None,
            });
            report_progress(control.as_ref(), MAX_EVALUATIONS)?;
            return Ok(result);
        }
        if residual > 0.0 {
            lower = guess;
            positive_residual = residual;
        } else {
            upper = guess;
            negative_residual = residual;
        }
    }
    Err(Error::Numerical(
        "Pirompugd partly wet bank area balance did not converge".into(),
    ))
}

/// Each lane's wet contact fraction, the length-weighted mean of its cells
/// through the rows.
fn lane_wet_areas(rating: &Rating, nx: usize, lanes: usize) -> Result<Vec<f64>> {
    let mut wet = vec![0.0; lanes];
    let mut length = vec![0.0; lanes];
    for segment in &rating.segments {
        let lane = segment.position as usize * nx + segment.axial_index as usize;
        let transfer = segment
            .airside_condensation
            .ok_or_else(|| Error::Numerical("partly wet cell has no wet-area balance".into()))?;
        wet[lane] += segment.length_m * transfer.wet_contact_fraction;
        length[lane] += segment.length_m;
    }
    wet.iter()
        .zip(&length)
        .map(|(w, l)| {
            positive("face lane rated length", *l)?;
            Ok((w / l).clamp(0.0, 1.0))
        })
        .collect()
}

/// A face-mapped bank: every face lane is rated as a slice of a four-row bank
/// with its own inlet state, face mass flux and wet area. The lane wet areas
/// are solved together by a secant step per lane; lanes couple only through
/// the shared coolant, so each lane's residual depends mostly on its own guess.
fn rate_lanes(
    project: &Project,
    d: RoundDerived,
    fluid: &dyn FluidProperties,
    air: &dyn AirProperties,
    control: Option<&Control<'_>>,
    lanes: &[Lane],
) -> Result<Rating> {
    let nx = project.setup.segments_per_leg as usize;
    let count = lanes.len();
    let total_mass = lanes.iter().map(|lane| lane.mass).sum::<f64>();
    let mut correlations = Vec::with_capacity(count);
    for (index, lane) in lanes.iter().enumerate() {
        if index.is_multiple_of(64) && control.is_some_and(|c| c.cancelled.load(Ordering::Relaxed))
        {
            return Err(Error::Cancelled);
        }
        correlations.push(
            Correlation::at(project, d, air, lane.inlet, lane.mass * count as f64)
                .map_err(|error| face::lane_error(error, index / nx, index % nx))?,
        );
    }
    let weight = |index: usize| lanes[index].mass / total_mass;
    let applied = |guesses: &[f64]| {
        let lanes: Vec<Films> = correlations
            .iter()
            .zip(guesses)
            .map(|(c, &w)| c.films(w))
            .collect();
        let mean = |field: fn(&Films) -> f64| {
            lanes
                .iter()
                .enumerate()
                .map(|(i, films)| weight(i) * field(films))
                .sum::<f64>()
        };
        Applied {
            bank: Films {
                heat_colburn_j: mean(|f| f.heat_colburn_j),
                sensible_w_m2k: mean(|f| f.sensible_w_m2k),
                mass_kg_m2s: mean(|f| f.mass_kg_m2s),
                heat_to_mass_ratio: mean(|f| f.heat_to_mass_ratio),
            },
            lanes,
        }
    };
    let evaluate = |guesses: &[f64], evaluations: usize| -> Result<(Vec<f64>, Rating, Applied)> {
        let films = applied(guesses);
        let result = rate_round(project, d, fluid, air, quiet(control), Some(&films), None)?;
        report_progress(control, evaluations)?;
        let areas = lane_wet_areas(&result, nx, count)?;
        let residuals = areas.iter().zip(guesses).map(|(a, g)| a - g).collect();
        Ok((residuals, result, films))
    };
    let located = |index: usize, reason: String| {
        face::lane_error(Error::Unsupported(reason), index / nx, index % nx)
    };
    // A fixed-point step from the middle of the range, then a secant step
    // per lane, held within the correlation's wet-area range.
    let mut guesses = vec![0.5 * (MIN_WET_FRACTION + 1.0); count];
    let (mut residuals, ..) = evaluate(&guesses, 1)?;
    let mut previous: Option<(Vec<f64>, Vec<f64>)> = None;
    let mut pinned = vec![0_u8; count];
    for evaluations in 2..=MAX_EVALUATIONS {
        let mut next = guesses.clone();
        for lane in 0..count {
            let (w, r) = (guesses[lane], residuals[lane]);
            let mut step = r;
            if let Some((w0, r0)) = previous.as_ref().map(|(g, r)| (g[lane], r[lane])) {
                let slope = (r - r0) / (w - w0);
                if slope.is_finite() && slope < -1e-6 {
                    step = -r / slope;
                }
            }
            next[lane] = (w + step).clamp(MIN_WET_FRACTION, 1.0);
        }
        previous = Some((guesses, residuals));
        guesses = next;
        let (lane_residuals, mut result, films) = evaluate(&guesses, evaluations)?;
        residuals = lane_residuals;
        for lane in 0..count {
            let (w, r) = (guesses[lane], residuals[lane]);
            let outside = (w <= MIN_WET_FRACTION && r < -WET_FRACTION_TOLERANCE)
                || (w >= 1.0 && r > WET_FRACTION_TOLERANCE);
            pinned[lane] = if outside { pinned[lane] + 1 } else { 0 };
            if pinned[lane] >= 2 {
                return Err(located(
                    lane,
                    format!(
                        "Pirompugd partly wet prediction requires each face lane's wet area strictly between 44% and 100% (this lane solves to {:.2}% at the {:.0}% limit)",
                        100.0 * (w + r),
                        100.0 * w
                    ),
                ));
            }
        }
        let worst = residuals
            .iter()
            .copied()
            .fold(0.0_f64, |m, r| if r.abs() > m.abs() { r } else { m });
        if worst.abs() > WET_FRACTION_TOLERANCE {
            continue;
        }
        let areas: Vec<f64> = guesses.iter().zip(&residuals).map(|(g, r)| g + r).collect();
        if let Some(lane) = areas.iter().position(|&a| {
            a <= MIN_WET_FRACTION + WET_FRACTION_TOLERANCE || a >= 1.0 - WET_FRACTION_TOLERANCE
        }) {
            return Err(located(
                lane,
                format!(
                    "Pirompugd partly wet prediction requires each face lane's wet area strictly between 44% and 100% (this lane solves to {:.2}%)",
                    100.0 * areas[lane]
                ),
            ));
        }
        let mean = |field: fn(&Correlation) -> f64| {
            correlations
                .iter()
                .enumerate()
                .map(|(i, c)| weight(i) * field(c))
                .sum::<f64>()
        };
        for (record, area) in result.air_face_lanes.iter_mut().zip(&areas) {
            record.wet_area_fraction = Some(*area);
        }
        let bank_area = result
            .airside_condensation
            .ok_or_else(|| Error::Numerical("partly wet bank has no wet-area balance".into()))?
            .transfer
            .wet_contact_fraction;
        result.partly_wet_airside_performance = Some(PartlyWetAirsidePerformance {
            correlation_version: LANE_CORRELATION,
            reynolds_collar: mean(|c| c.reynolds),
            prandtl: mean(|c| c.prandtl),
            minimum_free_flow_area_m2: correlations[0].free_area,
            inlet_moist_air_mass_flux_kg_m2s: mean(|c| c.mass_flux),
            heat_colburn_j: films.bank.heat_colburn_j,
            sensible_film_w_m2k: films.bank.sensible_w_m2k,
            mass_film_kg_m2s: films.bank.mass_kg_m2s,
            heat_to_mass_ratio: films.bank.heat_to_mass_ratio,
            wet_area_fraction: bank_area,
            wet_area_residual: worst,
            evaluations,
            face_lanes: Some(count),
        });
        report_progress(control, MAX_EVALUATIONS)?;
        return Ok(result);
    }
    Err(Error::Numerical(
        "Pirompugd partly wet face-lane wet areas did not converge".into(),
    ))
}
