//! Smooth-tube condensers whose vapor is too slow for Shah's Regime I at the
//! dew point. Their film follows the regimes of Shah (2022).
//!
//! The analytical checks evaluate the published equations here, apart from the
//! solver. Two checks compare the rated film with measured ones: R134a films of
//! Meyer and Ewim (2018) and R410A films of Jung et al. (2004), read from plots.
//! None compares with a measured coil.

use std::f64::consts::FRAC_PI_4;

use thermocoil_core::{
    model::{Applicability, CondenserFluid, FluidInput, Project, SaturationEndpoints},
    units::{EnthalpyJKg, LengthM, PressurePa, TemperatureK},
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{CondenserZone, Rating, SLOW_VAPOR_NOTE, rate};

const FLUIDS: [CondenserFluid; 3] = [
    CondenserFluid::R134a,
    CondenserFluid::R32,
    CondenserFluid::R410a,
];

/// The complete equations of Shah (2022), Inventions 7(4), 114, for a smooth
/// horizontal tube of more than 6 mm.
struct Shah {
    sat: SaturationEndpoints,
    diameter: f64,
    flux: f64,
}

impl Shah {
    fn new(project: &Project, pressure: f64, flux: f64) -> Self {
        let fluid = project.setup.model.condenser_fluid().unwrap();
        let sat = providers_for(project, None)
            .unwrap()
            .fluid
            .condenser_saturation(fluid, PressurePa(pressure))
            .unwrap()
            .endpoints;
        Self {
            sat,
            diameter: project.geometry.inside_diameter_m.0,
            flux,
        }
    }

    fn reduced_pressure(&self) -> f64 {
        self.sat.pressure_pa.0 / self.sat.critical_pressure_pa.0
    }

    fn z(&self, x: f64) -> f64 {
        ((1.0 - x) / x).powf(0.8) * self.reduced_pressure().powf(0.4)
    }

    /// The vapor velocity of Eq. (14) over the least one of Regime I, Eq. (19).
    fn regime_i_share(&self, x: f64) -> f64 {
        let (l, v) = (self.sat.liquid.density_kg_m3, self.sat.vapor.density_kg_m3);
        let velocity = x * self.flux / (9.80665 * self.diameter * v * (l - v)).sqrt();
        velocity / (0.98 * (self.z(x) + 0.263).powf(-0.62))
    }

    fn liquid_reynolds(&self, x: f64) -> f64 {
        (1.0 - x) * self.flux * self.diameter / self.sat.liquid.transport.viscosity_pa_s
    }

    /// The film of Regime I, Eqs. (7), (11) and (13).
    fn shear_film(&self, x: f64) -> f64 {
        let (l, v) = (self.sat.liquid.transport, self.sat.vapor.transport);
        let prandtl = l.viscosity_pa_s * l.cp_j_kgk / l.conductivity_w_mk;
        let liquid = 0.023 * self.liquid_reynolds(x).powf(0.8) * prandtl.powf(0.4);
        let viscosities = l.viscosity_pa_s / (14.0 * v.viscosity_pa_s);
        (1.0 + 3.8 / self.z(x).powf(0.95))
            * viscosities.powf(0.0058 + 0.557 * self.reduced_pressure())
            * liquid
            * l.conductivity_w_mk
            / self.diameter
    }

    /// The film of Regime II, Eqs. (8) and (10).
    fn sheared_gravity_film(&self, x: f64) -> f64 {
        let l = self.sat.liquid;
        let weight = l.density_kg_m3 * (l.density_kg_m3 - self.sat.vapor.density_kg_m3) * 9.80665;
        let conduction =
            weight * l.transport.conductivity_w_mk.powi(3) / l.transport.viscosity_pa_s.powi(2);
        self.shear_film(x) + 1.32 * (conduction / self.liquid_reynolds(x)).cbrt()
    }
}

fn solve(project: &Project) -> Rating {
    let providers = providers_for(project, None).unwrap();
    rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap()
}

/// `project` at a mass flux (kg/(m²·s)) of its one tube path.
fn at_flux(project: &Project, flux: f64) -> Project {
    let mut project = project.clone();
    let area = FRAC_PI_4 * project.geometry.inside_diameter_m.0.powi(2);
    project.fluid.mass_flow_kg_s.0 = flux * area;
    project
}

/// The least mass flux with Regime I at the dew point.
fn dew_point_flux(project: &Project) -> f64 {
    let FluidInput::Pt { pressure_pa, .. } = project.fluid.state else {
        panic!("the examples use a pressure–temperature inlet");
    };
    Shah::new(project, pressure_pa.0, 1.0)
        .regime_i_share(1.0)
        .recip()
}

fn is_slow(rating: &Rating) -> bool {
    rating.warnings.contains(&SLOW_VAPOR_NOTE)
}

/// The condensing zones along a serial coil, each once per stretch.
fn condensing_zones(rating: &Rating) -> Vec<CondenserZone> {
    let zones = rating.segments.iter().filter_map(|s| s.condenser_zone);
    let mut zones: Vec<_> = zones.filter(|zone| zone.is_condensing()).collect();
    zones.dedup();
    zones
}

#[test]
fn analytical_slow_vapor_film_follows_the_published_equations() {
    use CondenserZone::{CondensingRegimeI as I, CondensingRegimeII as II};
    for fluid in FLUIDS {
        let mut coil = Project::illustrative_refrigerant_condenser(fluid);
        coil.setup.bend_loss_k = 0.0;
        // Too slow for any Regime I, with a stretch of it, and with a stretch
        // that reaches the quality of 0.99.
        for (share, zones) in [
            (0.45, vec![II]),
            (0.93, vec![II, I, II]),
            (0.985, vec![I, II]),
        ] {
            let flux = share * dew_point_flux(&coil);
            let rating = solve(&at_flux(&coil, flux));
            assert!(is_slow(&rating));
            assert_eq!(condensing_zones(&rating), zones, "{fluid:?} at {share}");
            let mut inlet = rating.fluid_in;
            for segment in &rating.segments {
                let outlet = segment.fluid_out;
                let zone = segment.condenser_zone.unwrap();
                if zone.is_condensing() {
                    let middle = |a: f64, b: f64| 0.5 * (a + b);
                    let pressure = middle(inlet.pressure_pa.0, outlet.pressure_pa.0);
                    let shah = Shah::new(&coil, pressure, flux);
                    let quality =
                        |h: f64| shah.sat.quality_at_enthalpy(EnthalpyJKg(h)).clamp(0.0, 1.0);
                    let (h_in, h_out) = (inlet.enthalpy_j_kg.0, outlet.enthalpy_j_kg.0);
                    let (high, low) = (quality(h_in), quality(h_out));
                    let x = quality(middle(h_in, h_out));
                    let film = if zone == I || low >= 0.99 {
                        shah.shear_film(x)
                    } else if high <= 0.99 {
                        shah.sheared_gravity_film(x)
                    } else {
                        // Regime I above 0.99: the resistances add by heat.
                        let above = (high - 0.99) / (high - low);
                        let below = (1.0 - above) / shah.sheared_gravity_film(middle(0.99, low));
                        (above / shah.shear_film(middle(high, 0.99)) + below).recip()
                    };
                    let difference = segment.fluid_film_w_m2k / film - 1.0;
                    assert!(
                        difference.abs() < 2e-4,
                        "{fluid:?} at {share}, quality {x}: {difference}"
                    );
                    let velocity = shah.regime_i_share(x);
                    if x < 0.99 && (velocity - 1.0).abs() > 1e-3 {
                        assert_eq!(zone == I, velocity > 1.0, "{fluid:?} at {share}, {x}");
                    }
                }
                inlet = outlet;
            }
            assert!(rating.energy_residual_w.abs() < 1e-6);
            assert!(rating.momentum_residual_pa.abs() < 0.05);
        }
    }
}

/// The rated film of a long smooth tube over measured ones, minus one, with the
/// vapor quality of each. `readings` holds pairs of vapor quality and measured
/// film (W/(m²·K)) at one mass flux.
fn film_errors(tube: &Project, flux: f64, readings: &[f64]) -> Vec<(f64, f64)> {
    let mut tube = tube.clone();
    tube.geometry.roughness_m = LengthM(0.0);
    tube.setup.bend_loss_k = 0.0;
    tube.setup.segments_per_leg = 64;
    let rating = solve(&at_flux(&tube, flux));
    assert!(is_slow(&rating));
    let error = |&[quality, film]: &[f64; 2]| {
        let reached = |x: f64| x <= quality;
        let cells = &mut rating.segments.iter();
        let cell = cells.find(|s| s.fluid_out.molar_quality.is_some_and(reached));
        (quality, cell.unwrap().fluid_film_w_m2k / film - 1.0)
    };
    readings.as_chunks::<2>().0.iter().map(error).collect()
}

fn mean(values: impl ExactSizeIterator<Item = f64>) -> f64 {
    let count = values.len() as f64;
    values.sum::<f64>() / count
}

#[test]
fn published_low_flow_films_are_predicted() {
    // Meyer and Ewim (2018), Int. J. Multiphase Flow 99, 485–499, Figs. 12 and
    // 11: R134a at 40 °C in a smooth horizontal 8.38 mm tube, with the wall 3 to
    // 10 K colder. Vapor quality and film (W/(m²·K)), read from the plots.
    let measured: [(f64, &[f64]); 2] = [
        (
            75.0,
            &[
                0.229, 1510.0, 0.308, 1564.0, 0.433, 1609.0, 0.539, 1672.0, 0.616, 1731.0, 0.25,
                1392.0, 0.495, 1595.0, 0.641, 1655.0, 0.311, 1409.0, 0.462, 1454.0, 0.591, 1594.0,
            ],
        ),
        (
            100.0,
            &[
                0.095, 1475.0, 0.167, 1539.0, 0.255, 1599.0, 0.415, 1681.0, 0.453, 1736.0, 0.5,
                1820.0, 0.613, 1895.0, 0.743, 1966.0, 0.819, 2004.0, 0.16, 1405.0, 0.22, 1456.0,
                0.252, 1493.0, 0.3, 1528.0, 0.354, 1583.0, 0.377, 1590.0, 0.406, 1653.0, 0.504,
                1783.0, 0.536, 1794.0, 0.587, 1829.0, 0.253, 1450.0, 0.303, 1494.0, 0.365, 1527.0,
                0.409, 1589.0, 0.412, 1582.0, 0.499, 1631.0, 0.544, 1686.0, 0.621, 1731.0, 0.25,
                1419.0, 0.3, 1441.0, 0.354, 1461.0, 0.404, 1492.0, 0.445, 1515.0, 0.512, 1627.0,
                0.607, 1700.0,
            ],
        ),
    ];
    let mut tube = Project::illustrative_condenser();
    tube.geometry.inside_diameter_m = LengthM(0.00838);
    tube.geometry.outside_diameter_m = LengthM(0.00954);
    tube.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(1_016_600.0),
        molar_quality: 1.0,
    };
    let mut errors: Vec<_> = measured
        .iter()
        .flat_map(|(flux, readings)| film_errors(&tube, *flux, readings))
        .collect();
    assert_eq!(errors.len(), 45);
    let signed = mean(errors.iter().map(|(_, error)| *error));
    let size = mean(errors.iter().map(|(_, error)| error.abs()));
    assert!((0.02..0.04).contains(&signed), "{signed}");
    assert!(size < 0.095, "{size}");
    let within = |limit: f64| errors.iter().filter(|(_, e)| e.abs() < limit).count();
    assert_eq!(within(0.28), 45, "{errors:?}");
    assert!(within(0.2) >= 42, "{errors:?}");
    // The film is too high towards the dew point.
    errors.retain(|(quality, _)| *quality > 0.6);
    assert_eq!(errors.len(), 7);
    let high = mean(errors.iter().map(|(_, error)| *error));
    assert!((0.10..0.20).contains(&high), "{high}");
}

#[test]
fn published_low_flow_r410a_films_are_predicted() {
    // Jung, Cho and Park (2004), Int. J. Refrigeration 27, 25–32: R410A at 40 °C
    // in a smooth horizontal 8.8 mm tube, read from Fig. 8 of Shah (2009). That
    // figure does not state the mass flux. Its two calculated curves belong to
    // 100 kg/(m²·s), the lowest of these tests.
    let measured = [
        0.201, 1400.0, 0.291, 1596.0, 0.411, 1899.0, 0.501, 2001.0, 0.631, 2298.0, 0.802, 2503.0,
        0.942, 2750.0,
    ];
    let mut tube = Project::illustrative_refrigerant_condenser(CondenserFluid::R410a);
    tube.geometry.inside_diameter_m = LengthM(0.0088);
    tube.geometry.outside_diameter_m = LengthM(0.00952);
    tube.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(2_419_000.0),
        molar_quality: 1.0,
    };
    let errors = film_errors(&tube, 100.0, &measured);
    assert_eq!(errors.len(), 7);
    let signed = mean(errors.iter().map(|(_, error)| *error));
    assert!((-0.11..-0.09).contains(&signed), "{signed}: {errors:?}");
    assert!(
        errors.iter().all(|(_, e)| (-0.155..0.0).contains(e)),
        "{errors:?}"
    );
}

#[test]
fn analytical_ratings_do_not_jump_where_slow_vapor_changes_its_regimes() {
    use CondenserZone::{CondensingRegimeI as I, CondensingRegimeII as II};
    for fluid in FLUIDS {
        let coil = Project::illustrative_predicted_condenser(fluid);
        let limit = dew_point_flux(&coil);
        let rated = |share: f64| solve(&at_flux(&coil, share * limit));
        let regimes = |rating: &Rating| (condensing_zones(rating), is_slow(rating));
        let (mut last, mut before) = (0.75, rated(0.75));
        let mut order = vec![regimes(&before)];
        for step in 1..=16 {
            let share = 0.75 + 0.02 * f64::from(step);
            let next = rated(share);
            assert!(next.heat_to_air_w > before.heat_to_air_w);
            if regimes(&next) != regimes(&before) {
                let (mut low, mut high) = (last, share);
                for _ in 0..30 {
                    let middle = 0.5 * (low + high);
                    if regimes(&rated(middle)) == regimes(&before) {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                let (below, above) = (rated(low), rated(high));
                let heat = above.heat_to_air_w / below.heat_to_air_w - 1.0;
                let loss = above.total_fluid_pressure_loss_pa - below.total_fluid_pressure_loss_pa;
                assert!(
                    heat.abs() < 1e-7 && loss.abs() < 0.01,
                    "{fluid:?} at {low}: {heat:e} of the heat, {loss} Pa"
                );
                order.push(regimes(&next));
            }
            (last, before) = (share, next);
        }
        assert_eq!(
            order,
            [
                (vec![II], true),
                (vec![II, I, II], true),
                (vec![I, II], true),
                (vec![I, II], false),
            ]
        );
    }
}

#[test]
fn illustrative_slow_vapor_takes_heat_back_from_warmer_air() {
    use CondenserZone::{CondensingRegimeI as I, CondensingRegimeII as II};
    // Hot vapor and little air: the first tubes heat the air above the
    // saturation temperature, and it heats the condensing refrigerant further
    // on. The vapor quality rises again there, back into Regime I.
    let mut coil = Project::illustrative_refrigerant_condenser(CondenserFluid::R410a);
    coil.air.dry_bulb_k = TemperatureK::from_celsius(37.0);
    coil.air.dry_air_mass_flow_kg_s.0 = 0.2;
    coil.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(2_450_000.0),
        temperature_k: TemperatureK::from_celsius(85.0),
    };
    let rating = solve(&at_flux(&coil, 0.85 * dew_point_flux(&coil)));
    assert!(is_slow(&rating));
    assert_eq!(condensing_zones(&rating), [II, I, II, I]);
    for zone in [I, II] {
        let heated = rating.segments.iter();
        let heated = heated.filter(|s| s.condenser_zone == Some(zone) && s.heat_to_air_w < 0.0);
        assert!(heated.count() > 10, "{zone:?}");
    }
    for segment in rating.segments.iter().filter(|s| s.heat_to_air_w < 0.0) {
        // Air cools toward the refrigerant but not below it.
        assert!(
            segment.air_out.temperature_k.0 >= segment.fluid_out.temperature_k.0 - 0.05,
            "{segment:?}"
        );
    }
    let sum_heat: f64 = rating.segments.iter().map(|s| s.heat_to_air_w).sum();
    assert!((sum_heat - rating.heat_to_air_w).abs() < 1e-6);
    assert!(rating.energy_residual_w.abs() < 1e-6);
}

#[test]
fn illustrative_published_ranges_include_slow_vapor_from_100_kg_m2s() {
    for fluid in FLUIDS {
        let mut coil = Project::illustrative_refrigerant_condenser(fluid);
        coil.setup.applicability = Applicability::Published;
        let rating = solve(&at_flux(&coil, 101.0));
        assert!(is_slow(&rating));
        assert!(rating.extrapolations.is_empty());
    }
}
