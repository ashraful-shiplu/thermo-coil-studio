//! Nonuniform inlet air on staggered banks, calculated air films per face
//! lane, parallel paths and flat-tube cores.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are conservation, consistency with the uniform-air
//! rating, and the published correlations evaluated lane by lane.

use thermocoil_core::{
    circuit::{AirFaceMap, CircuitLayout, FaceTile},
    geometry::RoundTube,
    model::{AirsideModel, CondenserFluid, HumidityInput, Project},
    units::TemperatureK,
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{AirFaceLane, Rating, SLOW_VAPOR_NOTE, rate};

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

fn uniform(x_tiles: u32, y_tiles: u32) -> AirFaceMap {
    AirFaceMap {
        x_tiles,
        y_tiles,
        tiles: vec![FaceTile::default(); (x_tiles * y_tiles) as usize],
    }
}

/// Relative mass flux rising from 0.6 at the bottom row of tiles to 1.4 at
/// the top, with an optional dry-bulb spread of ±`spread_k`.
fn skewed(x_tiles: u32, y_tiles: u32, base: TemperatureK, spread_k: f64) -> AirFaceMap {
    skewed_between(x_tiles, y_tiles, (0.6, 1.4), base, spread_k)
}

fn skewed_between(
    x_tiles: u32,
    y_tiles: u32,
    (low, high): (f64, f64),
    base: TemperatureK,
    spread_k: f64,
) -> AirFaceMap {
    let tiles = (0..x_tiles * y_tiles)
        .map(|index| {
            let y = f64::from(index / x_tiles) / f64::from((y_tiles - 1).max(1));
            FaceTile {
                mass_flux_weight: low + (high - low) * y,
                dry_bulb_k: (spread_k != 0.0)
                    .then_some(TemperatureK(base.0 + spread_k * (2.0 * y - 1.0))),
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

/// Lanes carrying more air per face area must see a larger film. Round-tube
/// lanes have equal face areas, so their mass flow measures their flux.
fn assert_film_follows_mass(lanes: &[AirFaceLane]) {
    assert_film_follows_flux(lanes, |_| 1.0);
}

fn assert_film_follows_flux(lanes: &[AirFaceLane], area: impl Fn(&AirFaceLane) -> f64) {
    let mut sorted: Vec<_> = lanes
        .iter()
        .map(|lane| {
            (
                lane.dry_air_mass_flow_kg_s / area(lane),
                lane.air_film_w_m2k,
            )
        })
        .collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    for pair in sorted.windows(2) {
        if pair[1].0 > pair[0].0 * (1.0 + 1e-9) {
            assert!(
                pair[1].1 > pair[0].1,
                "film does not rise with flux: {pair:?}"
            );
        }
    }
    let (low, high) = (sorted[0], sorted[sorted.len() - 1]);
    assert!(
        high.1 > low.1 * 1.05,
        "lane films barely differ: {low:?} {high:?}"
    );
}

fn mass_weighted(lanes: &[AirFaceLane], value: impl Fn(&AirFaceLane) -> f64) -> f64 {
    let mass = lanes.iter().map(|l| l.dry_air_mass_flow_kg_s).sum::<f64>();
    lanes
        .iter()
        .map(|l| l.dry_air_mass_flow_kg_s * value(l))
        .sum::<f64>()
        / mass
}

#[test]
fn analytical_uniform_face_map_keeps_the_wang_bank_film_on_a_staggered_coil() {
    let mut project = Project::illustrative_predicted_airside(false);
    let reference = solve(&project);
    let bank = reference.airside_performance.unwrap();
    project.air_face_map = Some(uniform(2, 3));
    let mapped = solve(&project);
    assert_eq!(
        mapped.air_face_lanes.len(),
        (project.geometry.tubes_per_row * project.setup.segments_per_leg) as usize
    );
    for lane in &mapped.air_face_lanes {
        assert!((lane.air_film_w_m2k / bank.film_w_m2k - 1.0).abs() < 1e-12);
        let loss = lane.air_pressure_loss_pa.unwrap();
        assert!((loss / reference.air_pressure_loss_pa.unwrap() - 1.0).abs() < 1e-3);
    }
    assert!((mapped.heat_to_air_w / reference.heat_to_air_w - 1.0).abs() < 1e-6);
    let film = mapped.airside_performance.unwrap().film_w_m2k;
    assert!((film / bank.film_w_m2k - 1.0).abs() < 1e-12);
    assert!(
        (mapped.air_pressure_loss_pa.unwrap() / reference.air_pressure_loss_pa.unwrap() - 1.0)
            .abs()
            < 1e-3
    );
}

#[test]
fn illustrative_skewed_face_map_gives_each_staggered_lane_its_own_wang_film() {
    let mut project = Project::illustrative_predicted_airside(false);
    let uniform_rating = solve(&project);
    project.air_face_map = Some(skewed(2, 3, project.air.dry_bulb_k, 1.5));
    let r = solve(&project);
    let lanes = &r.air_face_lanes;
    assert_film_follows_mass(lanes);
    let circuits = r.circuits.as_ref().unwrap();
    assert!(circuits.air_mass_residual_kg_s.abs() < 1e-13);
    assert!(r.energy_residual_w.abs() < 1e-6 * r.heat_to_air_w.abs());
    // The reported bank values are the flow-weighted means of the lanes.
    let performance = r.airside_performance.unwrap();
    assert!(
        (performance.film_w_m2k / mass_weighted(lanes, |l| l.air_film_w_m2k) - 1.0).abs() < 1e-12
    );
    let mean_loss = mass_weighted(lanes, |l| l.air_pressure_loss_pa.unwrap());
    assert!((r.air_pressure_loss_pa.unwrap() / mean_loss - 1.0).abs() < 1e-12);
    // Segment films are the films of the lanes they sit in.
    let nx = project.setup.segments_per_leg;
    for segment in &r.segments {
        let lane = &lanes[(segment.position * nx + segment.axial_index) as usize];
        assert_eq!(segment.air_film_w_m2k, lane.air_film_w_m2k);
    }
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("half-pitch row offset"))
    );
    assert!((r.heat_to_air_w / uniform_rating.heat_to_air_w - 1.0).abs() < 0.05);
}

#[test]
fn illustrative_parallel_r410a_condenser_rates_a_skewed_face_on_a_staggered_wang_bank() {
    let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 2).unwrap());
    let base = project.air.dry_bulb_k;
    project.air_face_map = Some(skewed_between(1, 2, (0.8, 1.2), base, 0.0));
    let r = solve(&project);
    let circuits = r.circuits.as_ref().unwrap();
    assert_eq!(circuits.branches.len(), 2);
    assert!(circuits.outlet_pressure_spread_pa < 0.11);
    assert!(r.energy_residual_w.abs() <= 1e-3 * r.heat_to_air_w.abs());
    assert_film_follows_mass(&r.air_face_lanes);
    // The circuit in the faster air rejects more heat.
    let heat: Vec<_> = circuits.branches.iter().map(|b| b.heat_to_air_w).collect();
    assert!(heat[1] > heat[0]);
    assert!(r.air_pressure_loss_pa.is_some());

    // A stronger skew leaves the first circuit less refrigerant than Shah's
    // Regime I needs at its dew point, but not the second one.
    let mut starved = project.clone();
    starved.air_face_map = Some(skewed(1, 2, base, 0.0));
    let slow = |r: &Rating| r.warnings.contains(&SLOW_VAPOR_NOTE);
    let uneven = solve(&starved);
    assert!(slow(&uneven) && !slow(&r));
    let circuits = uneven.circuits.unwrap();
    assert!(circuits.branches[0].mass_flow_kg_s < 0.9 * circuits.branches[1].mass_flow_kg_s);
    assert!(circuits.outlet_pressure_spread_pa < 0.11);
}

#[test]
fn illustrative_fully_wet_face_map_evaluates_the_wang_wet_film_per_lane() {
    let mut project = Project::illustrative_predicted_airside(true);
    // A milder skew than the dry cases: slower lanes cool further, and the
    // slowest would otherwise reach saturation, outside the single-vapor air model.
    project.air_face_map = Some(skewed_between(
        1,
        3,
        (0.85, 1.15),
        project.air.dry_bulb_k,
        0.0,
    ));
    let r = solve(&project);
    assert_film_follows_mass(&r.air_face_lanes);
    let balance = r.airside_condensation.unwrap();
    assert!(balance.transfer.condensate_kg_s > 0.0);
    assert!(balance.moisture_residual_kg_s.abs() < 1e-10);
    assert!(r.air_pressure_loss_pa.is_some());
}

#[test]
fn illustrative_dry_correlation_on_a_wet_face_map_sets_only_the_sensible_film() {
    let mut project = Project::illustrative_predicted_airside(true);
    project.setup.airside_model = AirsideModel::WangDry;
    project.air.humidity = HumidityInput::RelativeHumidity(0.55);
    project.air_face_map = Some(skewed(1, 3, project.air.dry_bulb_k, 1.0));
    let r = solve(&project);
    assert_film_follows_mass(&r.air_face_lanes);
    assert!(r.air_pressure_loss_pa.is_none());
    assert!(
        r.air_face_lanes
            .iter()
            .all(|l| l.air_pressure_loss_pa.is_none())
    );
    assert!(r.airside_condensation.unwrap().transfer.condensate_kg_s > 0.0);
    assert!(r.warnings.iter().any(|w| w.contains("sensible film")));
}

#[test]
fn analytical_uniform_face_map_reproduces_the_louvered_microchannel() {
    let mut project = Project::illustrative_louvered_microchannel();
    let reference = solve(&project);
    project.air_face_map = Some(uniform(3, 2));
    let mapped = solve(&project);
    let core = project.microchannel.as_ref().unwrap();
    assert_eq!(
        mapped.air_face_lanes.len(),
        (core.tube_count * project.setup.segments_per_leg) as usize
    );
    let film = reference.louver_airside_performance.unwrap().film_w_m2k;
    for lane in &mapped.air_face_lanes {
        assert!((lane.air_film_w_m2k / film - 1.0).abs() < 1e-12);
    }
    assert!((mapped.heat_to_air_w / reference.heat_to_air_w - 1.0).abs() < 1e-9);
    // Strips leave at slightly different temperatures, so the mean of their
    // losses differs from the loss of the mixed stream by the curvature of
    // the outlet specific volume only.
    let (lanes, bank) = (
        mapped.air_pressure_loss_pa.unwrap(),
        reference.air_pressure_loss_pa.unwrap(),
    );
    assert!((lanes / bank - 1.0).abs() < 1e-6, "{lanes} vs {bank}");
    assert!((mapped.air_out.enthalpy_j_kgda - reference.air_out.enthalpy_j_kgda).abs() < 1e-6);
}

#[test]
fn illustrative_skewed_face_map_gives_each_flat_tube_strip_its_own_louver_film() {
    let mut project = Project::illustrative_louvered_microchannel();
    let uniform_rating = solve(&project);
    project.air_face_map = Some(skewed(2, 4, project.air.dry_bulb_k, 1.0));
    let r = solve(&project);
    let lanes = &r.air_face_lanes;
    let last = project.microchannel.as_ref().unwrap().tube_count - 1;
    // The outer tubes of a finned slab face one half gap.
    assert_film_follows_flux(lanes, |l| {
        if l.position == 0 || l.position == last {
            0.5
        } else {
            1.0
        }
    });
    let mass = lanes.iter().map(|l| l.dry_air_mass_flow_kg_s).sum::<f64>();
    assert!((mass / project.air.dry_air_mass_flow_kg_s.0 - 1.0).abs() < 1e-12);
    let louver = r.louver_airside_performance.unwrap();
    assert!((louver.film_w_m2k / mass_weighted(lanes, |l| l.air_film_w_m2k) - 1.0).abs() < 1e-12);
    let mean_loss = mass_weighted(lanes, |l| l.air_pressure_loss_pa.unwrap());
    assert!((r.air_pressure_loss_pa.unwrap() / mean_loss - 1.0).abs() < 1e-12);
    // The mixed lane outlets carry the whole air-side duty.
    let lane_heat = lanes
        .iter()
        .map(|l| l.dry_air_mass_flow_kg_s * (l.air_out.enthalpy_j_kgda - l.air_in.enthalpy_j_kgda))
        .sum::<f64>();
    assert!((lane_heat / r.heat_to_air_w - 1.0).abs() < 1e-9);
    assert!((r.heat_to_air_w / uniform_rating.heat_to_air_w - 1.0).abs() < 0.05);
}

#[test]
fn illustrative_microchannel_condenser_splits_tube_flow_under_a_skewed_face() {
    let mut project = Project::illustrative_condensing_microchannel(CondenserFluid::R410a);
    project.air_face_map = Some(skewed(1, 2, project.air.dry_bulb_k, 0.0));
    let r = solve(&project);
    let passes = &r.microchannel.as_ref().unwrap().passes;
    let flows: Vec<_> = passes[0].tubes.iter().map(|t| t.mass_flow_kg_s).collect();
    assert!(flows.iter().any(|&f| (f / flows[0] - 1.0).abs() > 1e-6));
    assert!(passes[0].outlet_pressure_spread_pa < 1e-3);
    assert!(r.relative_energy_residual.unwrap().abs() < 1e-6);
    // A prescribed film is shared by every strip.
    assert!(
        r.air_face_lanes
            .iter()
            .all(|l| l.air_film_w_m2k == project.setup.air_film_w_m2k)
    );
}

#[test]
fn illustrative_partly_wet_and_staggered_condenser_accept_a_face_map() {
    let mut project = Project::illustrative_partly_wet_airside();
    project.air_face_map = Some(uniform(1, 2));
    project.validate_rating().unwrap();
    let mut staggered = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    staggered.air_face_map = Some(uniform(1, 2));
    staggered.validate_rating().unwrap();
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_native_evaporators_rate_skewed_faces_with_calculated_films() {
    let native = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let provider = thermocoil_properties::CoolProp::open(std::path::Path::new(&native)).unwrap();
    let air = thermocoil_properties::IdealMoistAir;

    // A dehumidifying R410A evaporator: two plain-fin hairpins, one circuit
    // each, with the plain-fin channel film recalculated in every face lane.
    let mut round = Project::illustrative_full_evaporator(CondenserFluid::R410a);
    round.geometry.fin = RoundTube::illustrative().fin;
    round.geometry.tubes_per_row = 4;
    round.geometry.finned_length_m.0 = 2.0;
    round.fluid.mass_flow_kg_s.0 *= 2.0;
    round.air.dry_air_mass_flow_kg_s.0 *= 2.0;
    round.air.humidity = HumidityInput::RelativeHumidity(0.50);
    round.setup.dehumidifying = true;
    round.setup.airside_model = AirsideModel::FinChannel;
    round.circuit_layout = Some(CircuitLayout::parallel(&round.geometry, 2).unwrap());
    round.air_face_map = Some(skewed_between(1, 2, (0.8, 1.2), round.air.dry_bulb_k, 0.0));
    let r = rate(&round, &provider, &air, None).unwrap_or_else(|e| panic!("round: {e}"));
    let start = "Each face lane's air film treats the plain fins";
    let note = r.warnings.iter().find(|n| n.starts_with(start)).unwrap();
    assert!(note.contains("can be too high or too low"), "{note}");
    assert_film_follows_mass(&r.air_face_lanes);
    let circuits = r.circuits.as_ref().unwrap();
    assert!(circuits.outlet_pressure_spread_pa < 0.11);
    assert!(r.air_pressure_loss_pa.is_none());
    let balance = r.airside_condensation.as_ref().unwrap();
    assert!(balance.transfer.condensate_kg_s > 0.0);
    assert!(balance.moisture_residual_kg_s.abs() < 1e-10);
    assert!(r.channel_airside_performance.is_some());

    // A dry R410A microchannel boiling section with Kim–Bullard louvers.
    let mut flat = Project::illustrative_boiling_microchannel(CondenserFluid::R410a);
    flat.setup.airside_model = AirsideModel::KimBullardLouverDry;
    // The short illustrative slab needs far less air than the 0.14 kg/s of the
    // water example to stay inside the 100–600 louver Reynolds-number range
    // (about 480 here, 380–580 across the strips). Warmer air keeps the wall
    // heat flux above the 5 kW/m² boiling limit at that flow.
    flat.air.dry_air_mass_flow_kg_s.0 = 0.0059;
    flat.air.dry_bulb_k = TemperatureK::from_celsius(55.0);
    // Keep the dry example's water content, so the cold strips stay above dew.
    flat.air.humidity = HumidityInput::HumidityRatio(0.004);
    flat.air_face_map = Some(skewed_between(2, 3, (0.8, 1.2), flat.air.dry_bulb_k, 1.0));
    let r = rate(&flat, &provider, &air, None).unwrap_or_else(|e| panic!("flat: {e}"));
    let last = flat.microchannel.as_ref().unwrap().tube_count - 1;
    assert_film_follows_flux(&r.air_face_lanes, |l| {
        if l.position == 0 || l.position == last {
            0.5
        } else {
            1.0
        }
    });
    assert!(r.air_pressure_loss_pa.is_some());
    assert!(r.relative_energy_residual.unwrap().abs() < 1e-6);
}
