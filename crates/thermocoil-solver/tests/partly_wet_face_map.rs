//! The Pirompugd, Wang and Wongwises (2007) partly wet plain-fin correlation
//! on face-mapped banks: every face lane is rated as a slice of a four-row
//! bank at its own inlet state, face mass flux and wet area.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are the correlation's own wet-area exponent between
//! lanes, conservation, and consistency with the bank-average rating.

use thermocoil_core::{
    circuit::{AirFaceMap, FaceTile},
    model::Project,
    units::TemperatureK,
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{Rating, rate};

fn run(project: &Project) -> thermocoil_core::Result<Rating> {
    let providers = providers_for(project, None).unwrap();
    rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
}

fn partly_wet() -> Project {
    let mut project = Project::illustrative_partly_wet_airside();
    project.setup.segments_per_leg = 4;
    project
}

/// Relative face mass flux from `low` on the bottom row of tiles to `high`
/// on the top, with optional dry bulbs per tile row.
fn skewed(
    x_tiles: u32,
    y_tiles: u32,
    (low, high): (f64, f64),
    dry_bulb: Option<(f64, f64)>,
) -> AirFaceMap {
    let tiles = (0..x_tiles * y_tiles)
        .map(|index| {
            let y = f64::from(index / x_tiles) / f64::from((y_tiles - 1).max(1));
            FaceTile {
                mass_flux_weight: low + (high - low) * y,
                dry_bulb_k: dry_bulb.map(|(a, b)| TemperatureK(a + (b - a) * y + 273.15)),
                humidity: None,
            }
        })
        .collect();
    AirFaceMap {
        x_tiles,
        y_tiles,
        tiles,
    }
}

fn assert_balances(r: &Rating) {
    let balance = r.airside_condensation.unwrap();
    assert!(balance.transfer.condensate_kg_s > 0.0);
    assert!(balance.moisture_residual_kg_s.abs() < 1e-12);
    assert!(
        r.relative_energy_residual.unwrap().abs() < 1e-6,
        "{:?}",
        r.relative_energy_residual
    );
    let air = r
        .air_face_lanes
        .iter()
        .map(|l| l.dry_air_mass_flow_kg_s)
        .sum::<f64>();
    assert!((air / r.inputs.air.dry_air_mass_flow_kg_s.0 - 1.0).abs() < 1e-12);
    assert!(r.air_pressure_loss_pa.is_none());
}

#[test]
fn analytical_uniform_face_lanes_follow_the_wet_area_exponent() {
    let bank = run(&partly_wet()).unwrap();
    let mut project = partly_wet();
    project.air_face_map = Some(skewed(1, 1, (1.0, 1.0), None));
    let r = run(&project).unwrap();
    assert_balances(&r);
    let performance = r.partly_wet_airside_performance.unwrap();
    let lanes = &r.air_face_lanes;
    assert_eq!(performance.face_lanes, Some(lanes.len()));
    assert!(performance.wet_area_residual.abs() <= 1e-6);
    // Equal lanes share Re and Pr, so their sensible films differ only by the
    // wet-area factor A_wet^(0.03322 N − 0.3148), with N = 4 rows.
    let power = 0.03322 * 4.0 - 0.3148;
    let reference = &lanes[0];
    let reference_area = reference.wet_area_fraction.unwrap();
    for lane in lanes {
        let area = lane.wet_area_fraction.unwrap();
        assert!((0.44..1.0).contains(&area), "{area}");
        let expected = reference.air_film_w_m2k * (area / reference_area).powf(power);
        // Each film was set at its wet-area guess, within 1e-6 of the area.
        assert!((lane.air_film_w_m2k / expected - 1.0).abs() < 1e-5);
    }
    // The coolant warms along its path, so the lanes are not equally wet.
    let (low, high) = lanes
        .iter()
        .map(|l| l.wet_area_fraction.unwrap())
        .fold((1.0_f64, 0.0_f64), |(lo, hi), a| (lo.min(a), hi.max(a)));
    assert!(high - low > 1e-3, "{low} {high}");
    // Resolving the lanes keeps the bank duty close to the bank-average one.
    let change = r.heat_to_air_w / bank.heat_to_air_w - 1.0;
    assert!(change.abs() < 0.02, "{change}");
    let bank_area = bank
        .partly_wet_airside_performance
        .unwrap()
        .wet_area_fraction;
    assert!((performance.wet_area_fraction - bank_area).abs() < 0.02);
}

#[test]
fn illustrative_skewed_face_wets_and_films_each_lane_by_its_own_flow() {
    let even = {
        let mut project = partly_wet();
        project.air_face_map = Some(skewed(1, 1, (1.0, 1.0), None));
        run(&project).unwrap()
    };
    let mut project = partly_wet();
    project.air_face_map = Some(skewed(2, 4, (0.8, 1.2), None));
    let r = run(&project).unwrap();
    assert_balances(&r);
    let performance = r.partly_wet_airside_performance.unwrap();
    assert!(performance.wet_area_residual.abs() <= 1e-6);
    let lanes = &r.air_face_lanes;
    assert!(lanes.iter().all(|l| l.wet_area_fraction.is_some()));
    let tubes = project.geometry.tubes_per_row as usize;
    let nx = project.setup.segments_per_leg as usize;
    let film = |position: usize| {
        lanes[position * nx..(position + 1) * nx]
            .iter()
            .map(|l| l.air_film_w_m2k)
            .sum::<f64>()
            / nx as f64
    };
    // More face mass flux at the top tubes raises their films.
    assert!(film(tubes - 1) > film(0), "{} {}", film(tubes - 1), film(0));
    let change = r.heat_to_air_w / even.heat_to_air_w - 1.0;
    assert!(change.abs() < 0.05, "{change}");
    assert!(
        r.warnings
            .iter()
            .any(|w| w.starts_with("Each face lane uses the partly wet"))
    );
}

#[test]
fn illustrative_lane_outside_the_test_air_range_is_named() {
    let mut project = partly_wet();
    project.air_face_map = Some(skewed(1, 2, (1.0, 1.0), Some((26.0, 27.0))));
    let error = run(&project).unwrap_err().to_string();
    assert!(error.contains("air face lane at tube 1"), "{error}");
    assert!(error.contains("26.5–27.5 °C"), "{error}");
}
