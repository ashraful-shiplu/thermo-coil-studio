use std::{cell::Cell, f64::consts::PI, sync::Arc};

use thermocoil_core::{
    geometry::{RoundDerived, RoundTube},
    model::{AirProperties, LiquidWaterInterface},
    units::{PressurePa, TemperatureK},
};

use super::{Error, Result, positive};

pub(super) const RADIAL_NODES: usize = 24;
pub(super) type PlateFin = AnnularFin<RADIAL_NODES>;

#[derive(Clone, Copy, Default)]
pub(super) struct SurfaceTransfer {
    pub base_k: f64,
    pub sensible_w: f64,
    pub condensate_kg_s: f64,
    pub vapor_enthalpy_w: f64,
    pub drain_enthalpy_w: f64,
    pub fin_wet_fraction: f64,
    pub fin_heat_w: f64,
    pub isothermal_fin_heat_w: f64,
}

#[derive(Clone, Copy)]
struct Flux {
    sensible: f64,
    mass: f64,
    vapor_h: f64,
    liquid_h: f64,
    margin: f64,
    negative_slope: f64,
}

impl Flux {
    fn coolant_heat(self) -> f64 {
        self.sensible + self.mass * (self.vapor_h - self.liquid_h)
    }
}

const INTERFACE_POINTS: usize = 241;
const MIN_INTERFACE_K: f64 = 273.16;
const MAX_INTERFACE_K: f64 = 333.15;
const INTERFACE_STEP_K: f64 = (MAX_INTERFACE_K - MIN_INTERFACE_K) / (INTERFACE_POINTS - 1) as f64;

#[derive(Clone)]
struct LiquidWaterTable([LiquidWaterInterface; INTERFACE_POINTS]);

impl LiquidWaterTable {
    fn new(provider: &dyn AirProperties, pressure: PressurePa) -> Result<Self> {
        let first = provider.liquid_water_interface(pressure, TemperatureK(MIN_INTERFACE_K))?;
        let mut samples = [first; INTERFACE_POINTS];
        for (i, sample) in samples.iter_mut().enumerate().skip(1) {
            let t = (MIN_INTERFACE_K + INTERFACE_STEP_K * i as f64).min(MAX_INTERFACE_K);
            *sample = provider.liquid_water_interface(pressure, TemperatureK(t))?;
        }
        Ok(Self(samples))
    }

    fn at(&self, t: f64) -> Result<LiquidWaterInterface> {
        if !(MIN_INTERFACE_K..=MAX_INTERFACE_K).contains(&t) {
            return Err(Error::Unsupported(
                "fin interface temperature must be 0.01–60 °C".into(),
            ));
        }
        let coordinate = (t - MIN_INTERFACE_K) / INTERFACE_STEP_K;
        let i = (coordinate as usize).min(INTERFACE_POINTS - 2);
        let x = coordinate - i as f64;
        let a = self.0[i];
        let b = self.0[i + 1];
        // Cubic Hermite interpolation preserves the sampled saturation slopes.
        let delta = b.saturation_humidity_ratio - a.saturation_humidity_ratio;
        let d0 = a.saturation_slope_per_k * INTERFACE_STEP_K;
        let d1 = b.saturation_slope_per_k * INTERFACE_STEP_K;
        let c2 = 3.0 * delta - 2.0 * d0 - d1;
        let c3 = -2.0 * delta + d0 + d1;
        let lerp = |low, high| low + x * (high - low);
        Ok(LiquidWaterInterface {
            saturation_humidity_ratio: a.saturation_humidity_ratio + x * (d0 + x * (c2 + x * c3)),
            saturation_slope_per_k: (d0 + x * (2.0 * c2 + x * 3.0 * c3)) / INTERFACE_STEP_K,
            vapor_enthalpy_j_kg: lerp(a.vapor_enthalpy_j_kg, b.vapor_enthalpy_j_kg),
            liquid_enthalpy_j_kg: lerp(a.liquid_enthalpy_j_kg, b.liquid_enthalpy_j_kg),
            latent_enthalpy_slope_j_kgk: a.latent_enthalpy_slope_j_kgk,
        })
    }
}

struct LocalAir<'a> {
    saturation: &'a LiquidWaterTable,
    air_k: f64,
    humidity_ratio: f64,
    film: f64,
    mass_film: f64,
}

impl LocalAir<'_> {
    fn flux(&self, t: f64) -> Result<Flux> {
        let LiquidWaterInterface {
            saturation_humidity_ratio,
            saturation_slope_per_k,
            latent_enthalpy_slope_j_kgk,
            vapor_enthalpy_j_kg,
            liquid_enthalpy_j_kg,
        } = self.saturation.at(t)?;
        let margin = self.humidity_ratio - saturation_humidity_ratio;
        let mass = self.mass_film * margin.max(0.0);
        let latent_slope = if margin > 0.0 {
            self.mass_film * saturation_slope_per_k * (vapor_enthalpy_j_kg - liquid_enthalpy_j_kg)
                - mass * latent_enthalpy_slope_j_kgk
        } else {
            0.0
        };
        Ok(Flux {
            sensible: self.film * (self.air_k - t),
            mass,
            vapor_h: vapor_enthalpy_j_kg,
            liquid_h: liquid_enthalpy_j_kg,
            margin,
            negative_slope: self.film + latent_slope,
        })
    }
}

#[derive(Clone)]
pub(super) struct AnnularFin<const N: usize> {
    tube_area: f64,
    fin_area: f64,
    root_radius: f64,
    outer_radius: f64,
    log_step: f64,
    weights: [f64; N],
    dry_shape: [f64; N],
    dry_efficiency: f64,
    radial_conductance: f64,
    /// The fin area and radial conductance the fin was built with. Both grow
    /// with the number of fins in the cell.
    built: [f64; 2],
    film: f64,
    mass_film: Option<f64>,
    /// Shared by the per-lane copies of a face-mapped bank.
    saturation: Arc<LiquidWaterTable>,
}

struct FinGeometry {
    root_radius: f64,
    outer_radius: f64,
    thickness: f64,
    conductivity: f64,
    tube_area: f64,
    fin_area: f64,
    film: f64,
}

fn radial_area_weights<const N: usize>(log_span: f64, log_step: f64) -> [f64; N] {
    let last = (N - 1) as f64;
    let scaled_span = (2.0 * log_span).exp_m1();
    std::array::from_fn(|i| {
        let low = (i as f64 - 0.5).max(0.0);
        let high = (i as f64 + 0.5).min(last);
        (2.0 * low * log_step).exp() * (2.0 * (high - low) * log_step).exp_m1() / scaled_span
    })
}

/// The dry fin temperature shape and efficiency under a uniform air film.
fn dry_profile<const N: usize>(
    c: f64,
    film: f64,
    fin_area: f64,
    weights: &[f64; N],
) -> Result<([f64; N], f64)> {
    let diagonal = std::array::from_fn(|i| {
        (if i == N - 1 { c } else { 2.0 * c }) + film * fin_area * weights[i]
    });
    let mut rhs = [0.0; N];
    rhs[1] = c;
    let mut dry_shape = tridiagonal(diagonal, rhs, c, 1)?;
    dry_shape[0] = 1.0;
    let dry_efficiency = weights.iter().zip(dry_shape).map(|(w, t)| w * t).sum();
    Ok((dry_shape, dry_efficiency))
}

fn tridiagonal<const N: usize>(
    mut diagonal: [f64; N],
    mut rhs: [f64; N],
    coupling: f64,
    first: usize,
) -> Result<[f64; N]> {
    for i in first + 1..N {
        let multiplier = coupling / diagonal[i - 1];
        diagonal[i] -= multiplier * coupling;
        rhs[i] += multiplier * rhs[i - 1];
    }
    positive("fin conduction pivot", diagonal[N - 1])?;
    rhs[N - 1] /= diagonal[N - 1];
    for i in (first..N - 1).rev() {
        rhs[i] = (rhs[i] + coupling * rhs[i + 1]) / diagonal[i];
    }
    if rhs[first..].iter().any(|f| !f.is_finite()) {
        return Err(Error::Numerical(
            "non-finite fin temperature correction".into(),
        ));
    }
    Ok(rhs)
}

impl<const N: usize> AnnularFin<N> {
    pub(super) fn from_geometry(
        tube: &RoundTube,
        d: RoundDerived,
        cells: usize,
        film: f64,
        air: &dyn AirProperties,
        pressure: PressurePa,
    ) -> Result<Option<Self>> {
        let Some(fin) = &tube.fin else {
            return Ok(None);
        };
        // Equal annular and rectangular plate area after subtracting the common tube hole.
        let geometry = FinGeometry {
            root_radius: d.airside_tube_diameter_m * 0.5,
            outer_radius: (tube.gross_fin_area_per_tube_m2() / PI).sqrt(),
            thickness: fin.thickness_m.0,
            conductivity: fin.material.conductivity_w_mk,
            tube_area: d.primary_area_m2 / cells as f64,
            fin_area: d.secondary_area_m2 / cells as f64,
            film,
        };
        Self::new(geometry, LiquidWaterTable::new(air, pressure)?).map(Some)
    }

    fn new(geometry: FinGeometry, saturation: LiquidWaterTable) -> Result<Self> {
        let FinGeometry {
            root_radius,
            outer_radius,
            thickness,
            conductivity,
            tube_area,
            fin_area,
            film,
        } = geometry;
        assert!(N > 1);
        let radial_span = outer_radius - root_radius;
        let log_span = (radial_span / root_radius).ln_1p();
        let log_step = log_span / (N - 1) as f64;
        positive("annular fin radial span", log_step)?;
        let r2_span = radial_span * (outer_radius + root_radius);
        let weights = radial_area_weights(log_span, log_step);
        let fin_count = fin_area / (2.0 * PI * r2_span);
        let c = 2.0 * PI * conductivity * thickness * fin_count / log_step;
        positive("annular fin radial conductance", c)?;
        let (dry_shape, dry_efficiency) = dry_profile(c, film, fin_area, &weights)?;
        Ok(Self {
            tube_area,
            fin_area,
            root_radius,
            outer_radius,
            log_step,
            weights,
            dry_shape,
            dry_efficiency,
            radial_conductance: c,
            built: [fin_area, c],
            film,
            mass_film: None,
            saturation: Arc::new(saturation),
        })
    }

    /// The same fin under another sensible air film, as in one lane of a
    /// face-mapped bank. The saturation table is shared.
    pub(super) fn with_film(&self, film: f64) -> Result<Self> {
        positive("lane air film", film)?;
        let (dry_shape, dry_efficiency) =
            dry_profile(self.radial_conductance, film, self.fin_area, &self.weights)?;
        Ok(Self {
            dry_shape,
            dry_efficiency,
            film,
            ..self.clone()
        })
    }

    /// Sets the bare tube area and the fin area of the cell. A bend lengthens
    /// or shortens a row's tube between the same fins, and rows of their own
    /// length have cells of their own size. The dry fin profile depends on
    /// neither.
    pub(super) fn set_areas(&mut self, tube_area: f64, fin_area: f64) {
        let [built_area, built_conductance] = self.built;
        self.tube_area = tube_area;
        self.fin_area = fin_area;
        self.radial_conductance = built_conductance * (fin_area / built_area);
    }

    pub(super) fn set_mass_film(&mut self, mass_film: f64) {
        self.mass_film = Some(mass_film);
    }

    pub(super) fn dry_efficiency(&self) -> f64 {
        self.dry_efficiency
    }

    pub(super) fn dry_conductance(&self) -> f64 {
        self.film * (self.tube_area + self.fin_area * self.dry_efficiency)
    }

    pub(super) fn isothermal_conductance(&self) -> f64 {
        self.film * (self.tube_area + self.fin_area)
    }

    pub(super) fn tube_area_fraction(&self) -> f64 {
        self.tube_area / (self.tube_area + self.fin_area)
    }

    pub(super) fn dry_fin_share(&self) -> f64 {
        self.film * self.fin_area * self.dry_efficiency / self.dry_conductance()
    }

    fn temperatures(
        &self,
        air: &LocalAir<'_>,
        coolant: f64,
        resistance: f64,
        dry_base: f64,
        guess: Option<[f64; N]>,
    ) -> Result<([f64; N], [Flux; N])> {
        let dry = self
            .dry_shape
            .map(|theta| air.air_k - theta * (air.air_k - dry_base));
        if air.flux(dry_base)?.margin <= 0.0 {
            return Ok((dry, self.flux_profile(air, dry)?));
        }
        if let Some(guess) = guess {
            let start = guess.map(|t| t.clamp(coolant, air.air_k));
            if let Ok(solution) = self.newton(air, coolant, resistance, start) {
                return Ok(solution);
            }
        }
        self.newton(air, coolant, resistance, dry)
    }

    fn newton(
        &self,
        air: &LocalAir<'_>,
        coolant: f64,
        resistance: f64,
        mut t: [f64; N],
    ) -> Result<([f64; N], [Flux; N])> {
        let c = self.radial_conductance;
        let g_in = resistance.recip();
        for _ in 0..24 {
            let flux = self.flux_profile(air, t)?;
            let mut diagonal = [0.0; N];
            let mut rhs = [0.0; N];
            for i in 0..N {
                let left = if i == 0 { g_in } else { c };
                let t_left = if i == 0 { coolant } else { t[i - 1] };
                let right = if i == N - 1 { 0.0 } else { c };
                let t_right = if i == N - 1 { t[i] } else { t[i + 1] };
                let area =
                    self.fin_area * self.weights[i] + if i == 0 { self.tube_area } else { 0.0 };
                diagonal[i] = left + right + area * flux[i].negative_slope;
                rhs[i] = area * flux[i].coolant_heat()
                    + left * (t_left - t[i])
                    + right * (t_right - t[i]);
            }
            let correction = tridiagonal(diagonal, rhs, c, 0)?;
            if correction.iter().all(|dt| dt.abs() <= 1e-9) {
                return Ok((t, flux));
            }
            for (temperature, dt) in t.iter_mut().zip(correction) {
                *temperature = (*temperature + dt).clamp(coolant, air.air_k);
            }
        }
        Err(Error::Numerical(
            "nonlinear wet annular fin did not converge".into(),
        ))
    }

    fn flux_profile(&self, air: &LocalAir<'_>, t: [f64; N]) -> Result<[Flux; N]> {
        let mut flux = [air.flux(t[0])?; N];
        for i in 1..N {
            flux[i] = air.flux(t[i])?;
        }
        Ok(flux)
    }

    fn wet_fraction(&self, flux: [Flux; N]) -> f64 {
        if flux[0].margin <= 0.0 {
            return 0.0;
        }
        let Some((i, pair)) = flux
            .windows(2)
            .enumerate()
            .find(|(_, pair)| pair[1].margin <= 0.0)
        else {
            return 1.0;
        };
        let f = pair[0].margin / (pair[0].margin - pair[1].margin);
        let r = self.root_radius * ((i as f64 + f) * self.log_step).exp();
        ((r.powi(2) - self.root_radius.powi(2))
            / (self.outer_radius.powi(2) - self.root_radius.powi(2)))
        .clamp(0.0, 1.0)
    }

    /// Heat and mass transfer of the finned surface. `profile` carries the fin
    /// temperatures from one air state to the next as a starting guess.
    pub(super) fn surface(
        &self,
        input: FinBoundary,
        profile: &Cell<Option<[f64; N]>>,
    ) -> Result<SurfaceTransfer> {
        let air = LocalAir {
            saturation: &self.saturation,
            air_k: input.air_k,
            humidity_ratio: input.humidity_ratio,
            film: self.film,
            mass_film: self
                .mass_film
                .unwrap_or_else(|| (self.film / input.cp) / input.lewis_factor),
        };
        let (temperature, flux) = self.temperatures(
            &air,
            input.coolant_k,
            input.resistance,
            input.dry_base_k,
            profile.get(),
        )?;
        profile.set(Some(temperature));
        let mut transfer = SurfaceTransfer {
            base_k: temperature[0],
            fin_wet_fraction: self.wet_fraction(flux),
            isothermal_fin_heat_w: self.fin_area * flux[0].coolant_heat(),
            ..SurfaceTransfer::default()
        };
        for (i, f) in flux.into_iter().enumerate() {
            let fin_area = self.fin_area * self.weights[i];
            let area = fin_area + if i == 0 { self.tube_area } else { 0.0 };
            transfer.sensible_w += area * f.sensible;
            transfer.condensate_kg_s += area * f.mass;
            transfer.vapor_enthalpy_w += area * f.mass * f.vapor_h;
            transfer.drain_enthalpy_w += area * f.mass * f.liquid_h;
            transfer.fin_heat_w += fin_area * f.coolant_heat();
        }
        let from_surface =
            transfer.sensible_w + transfer.vapor_enthalpy_w - transfer.drain_enthalpy_w;
        let into_tube = (temperature[0] - input.coolant_k) / input.resistance;
        if !super::close(from_surface - into_tube, from_surface, 1e-7) {
            return Err(Error::Numerical(
                "annular fin and tube base energy balance did not close".into(),
            ));
        }
        Ok(transfer)
    }
}

pub(super) struct FinBoundary {
    pub air_k: f64,
    pub humidity_ratio: f64,
    pub cp: f64,
    pub lewis_factor: f64,
    pub coolant_k: f64,
    pub resistance: f64,
    pub dry_base_k: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermocoil_core::model::HumidityInput;
    use thermocoil_properties::IdealMoistAir;

    #[test]
    fn analytical_annular_weights_retain_a_radial_span_one_float_wide() {
        let root = 0.005_f64;
        let outer = root.next_up();
        let log_span = ((outer - root) / root).ln_1p();
        let step = log_span / (RADIAL_NODES - 1) as f64;
        let weights = radial_area_weights::<RADIAL_NODES>(log_span, step);
        assert!((weights.iter().sum::<f64>() - 1.0).abs() < 1e-14);
        for (index, weight) in weights.into_iter().enumerate() {
            let width = if index == 0 || index + 1 == RADIAL_NODES {
                0.5
            } else {
                1.0
            };
            assert!((weight - width / (RADIAL_NODES - 1) as f64).abs() < 1e-15);
        }
    }

    fn geometry() -> FinGeometry {
        FinGeometry {
            root_radius: 0.00476,
            outer_radius: 0.01334,
            thickness: 0.00012,
            conductivity: 193.0,
            tube_area: 0.012,
            fin_area: 0.10,
            film: 60.0,
        }
    }

    fn run_reference<const N: usize>(rh: f64) -> (SurfaceTransfer, f64) {
        let pressure = PressurePa(101_325.0);
        let air = IdealMoistAir
            .at_temperature(
                pressure,
                TemperatureK(300.15),
                HumidityInput::RelativeHumidity(rh),
            )
            .unwrap();
        let fin = AnnularFin::<N>::new(
            geometry(),
            LiquidWaterTable::new(&IdealMoistAir, pressure).unwrap(),
        )
        .unwrap();
        let resistance = 0.08;
        let coolant_k = 280.15;
        let ua = (fin.dry_conductance().recip() + resistance).recip();
        let boundary = FinBoundary {
            air_k: air.temperature_k.0,
            humidity_ratio: air.humidity_ratio_kg_kgda,
            cp: air.cp_j_kgda_k,
            lewis_factor: 1.0,
            coolant_k,
            resistance,
            dry_base_k: coolant_k + (air.temperature_k.0 - coolant_k) * ua * resistance,
        };
        let air = LocalAir {
            saturation: &fin.saturation,
            air_k: boundary.air_k,
            humidity_ratio: boundary.humidity_ratio,
            film: fin.film,
            mass_film: fin.film / boundary.cp,
        };
        let (t, _) = fin
            .temperatures(&air, coolant_k, resistance, boundary.dry_base_k, None)
            .unwrap();
        (
            fin.surface(boundary, &Cell::new(Some(t))).unwrap(),
            t[N - 1],
        )
    }

    #[test]
    fn analytical_radial_fin_agrees_with_independent_shooting_solution_in_all_regimes() {
        // Analytical-model verification, with an independent RK4 radial
        // shooting solution using 3000 intervals and the same ideal-air laws.
        let refs = [
            (0.18, 286.401_746_780, 289.436_927_472, 0.0, 0.827_354_711),
            (
                0.49,
                286.615_517_859,
                289.620_037_488,
                0.230_722_533,
                0.689_139_837,
            ),
            (0.62, 287.749_402_744, 291.148_801_904, 1.0, 0.641_635_147),
        ];
        for (rh, reference_base_k, reference_tip_k, reference_wet, reference_efficiency) in refs {
            let (current, tip) = run_reference::<RADIAL_NODES>(rh);
            let (fine, fine_tip) = run_reference::<96>(rh);
            let efficiency = current.fin_heat_w / current.isothermal_fin_heat_w;
            assert!((current.base_k - reference_base_k).abs() < 0.003);
            assert!((tip - reference_tip_k).abs() < 0.005);
            assert!((current.fin_wet_fraction - reference_wet).abs() < 0.002);
            assert!((efficiency - reference_efficiency).abs() < 0.0005);
            assert!((fine_tip - reference_tip_k).abs() < 0.0004);
            assert!((fine.base_k - reference_base_k).abs() < 0.0003);
        }
    }

    #[test]
    fn analytical_interface_table_matches_direct_ashrae_calls_between_nodes() {
        for pressure in [
            PressurePa(60_000.0),
            PressurePa(101_325.0),
            PressurePa(110_000.0),
        ] {
            let table = LiquidWaterTable::new(&IdealMoistAir, pressure).unwrap();
            for i in 0..INTERFACE_POINTS - 1 {
                let k = MIN_INTERFACE_K + (i as f64 + 0.5) * INTERFACE_STEP_K;
                let direct = IdealMoistAir
                    .liquid_water_interface(pressure, TemperatureK(k))
                    .unwrap();
                let interpolated = table.at(k).unwrap();
                assert!(
                    (interpolated.saturation_humidity_ratio - direct.saturation_humidity_ratio)
                        .abs()
                        < 1e-9
                );
                assert!(
                    (interpolated.saturation_slope_per_k - direct.saturation_slope_per_k).abs()
                        < 1e-8
                );
                assert!(
                    (interpolated.liquid_enthalpy_j_kg - direct.liquid_enthalpy_j_kg).abs() < 1e-8
                );
                assert!(interpolated.saturation_slope_per_k > 0.0);
            }
        }
    }
}
