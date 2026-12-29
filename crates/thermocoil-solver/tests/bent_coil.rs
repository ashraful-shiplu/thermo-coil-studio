//! Bent (L, U, G and wraparound) coils: developed row lengths through the
//! bends and bend air flow factors, on serial and parallel round-tube coils
//! and on a louvered flat-tube slab.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are the bend geometry, conservation of tube length
//! and airflow, and consistency with the flat-coil rating.

use std::f64::consts::FRAC_PI_2;

use thermocoil_core::{
    circuit::CircuitLayout,
    model::{CondenserFluid, Project},
    shape::{AirInletSide, CoilBend, CoilShape, ShapePreset},
    units::LengthM,
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{Rating, rate};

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

/// Tube length rated in each row (m).
fn row_lengths(project: &Project, rating: &Rating) -> Vec<f64> {
    let mut rows = vec![0.0; project.geometry.rows as usize];
    for segment in &rating.segments {
        rows[segment.row as usize] += segment.length_m;
    }
    rows
}

fn assert_rows_follow_the_bends(project: &Project, rating: &Rating) {
    let shape = project.coil_shape.as_ref().unwrap();
    let (length, depth) = project.face_extent().unwrap();
    let g = &project.geometry;
    let legs = f64::from(g.tubes_per_row);
    let rows = row_lengths(project, rating);
    for (row, rated) in rows.iter().enumerate() {
        let z = g.tube_center_yz(row as u32, 0)[1];
        let expected = legs * shape.row_length_m(length, depth, z);
        assert!(
            (rated / expected - 1.0).abs() < 1e-12,
            "row {row}: {rated} m rated, {expected} m expected"
        );
    }
    let total = rows.iter().sum::<f64>();
    let flat = legs * f64::from(g.rows) * length;
    assert!((total / flat - 1.0).abs() < 1e-12);
}

/// One bend of `cells` whole axial cells, starting on a cell boundary.
fn aligned_bend(project: &Project, first_cell: u32, factor: f64) -> CoilBend {
    let (length, depth) = project.face_extent().unwrap();
    let dx = length / f64::from(project.setup.segments_per_leg);
    let cells = (1..)
        .find(|&n| f64::from(n) * dx / FRAC_PI_2 > depth)
        .unwrap();
    CoilBend {
        start_m: LengthM(f64::from(first_cell) * dx),
        angle_rad: FRAC_PI_2,
        inner_radius_m: LengthM(f64::from(cells) * dx / FRAC_PI_2 - 0.5 * depth),
        air_flow_factor: factor,
    }
}

#[test]
fn analytical_single_row_bend_keeps_the_flat_rating() {
    let mut project = Project::illustrative();
    project.geometry.rows = 1;
    let flat = solve(&project);
    let (length, depth) = project.face_extent().unwrap();
    project.coil_shape = Some(CoilShape::preset(
        ShapePreset::G,
        length,
        depth,
        0.03,
        AirInletSide::Outside,
    ));
    let bent = solve(&project);
    // A single centered row lies on the mid-depth line.
    assert!((bent.heat_to_air_w / flat.heat_to_air_w - 1.0).abs() < 1e-12);
    assert_rows_follow_the_bends(&project, &bent);
}

#[test]
fn analytical_bent_rows_follow_their_developed_lengths() {
    let mut project = Project::illustrative();
    let flat = solve(&project);
    let (length, depth) = project.face_extent().unwrap();
    project.coil_shape = Some(CoilShape::preset(
        ShapePreset::L,
        length,
        depth,
        0.03,
        AirInletSide::Outside,
    ));
    let outside = solve(&project);
    assert_rows_follow_the_bends(&project, &outside);
    let rows = row_lengths(&project, &outside);
    // The air-inlet row is 22 mm outside mid-depth: π/2 × 22 mm longer per tube.
    let extra = 8.0 * FRAC_PI_2 * 0.022;
    assert!((rows[0] - 8.0 * length - extra).abs() < 1e-12);
    assert!((rows[2] - 8.0 * length + extra).abs() < 1e-12);
    assert!(outside.relative_energy_residual.unwrap().abs() < 1e-8);
    assert!(outside.warnings.iter().any(|w| w.starts_with("Bent coil")));
    let change = outside.heat_to_air_w / flat.heat_to_air_w - 1.0;
    assert!(change != 0.0 && change.abs() < 0.02, "{change}");

    project.coil_shape.as_mut().unwrap().air_inlet = AirInletSide::Inside;
    let inside = solve(&project);
    assert_rows_follow_the_bends(&project, &inside);
    let rows = row_lengths(&project, &inside);
    assert!((rows[0] - 8.0 * length + extra).abs() < 1e-12);
}

#[test]
fn illustrative_parallel_r410a_condenser_rates_bent_rows() {
    let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 2).unwrap());
    let flat = solve(&project);
    let (length, depth) = project.face_extent().unwrap();
    project.coil_shape = Some(CoilShape::preset(
        ShapePreset::U,
        length,
        depth,
        0.04,
        AirInletSide::Outside,
    ));
    let bent = solve(&project);
    assert_rows_follow_the_bends(&project, &bent);
    assert!(bent.warnings.iter().any(|w| w.starts_with("Bent coil")));
    let change = bent.heat_to_air_w / flat.heat_to_air_w - 1.0;
    assert!(change.abs() < 0.02, "{change}");
}

#[test]
fn analytical_bend_air_factor_moves_air_to_the_straight_faces() {
    let mut project = Project::illustrative();
    let bend = aligned_bend(&project, 8, 0.4);
    let cells = 8..8 + (bend.angle_rad * (bend.inner_radius_m.0 + 0.033) / 0.0375).round() as u32;
    project.coil_shape = Some(CoilShape {
        air_inlet: AirInletSide::Outside,
        bends: vec![CoilBend {
            air_flow_factor: 1.0,
            ..bend
        }],
    });
    let even = solve(&project);
    assert!(even.air_face_lanes.is_empty());
    project.coil_shape.as_mut().unwrap().bends[0].air_flow_factor = 0.4;
    let r = solve(&project);
    assert!(r.inputs.air_face_map.is_none());
    assert_rows_follow_the_bends(&project, &r);
    let lanes = &r.air_face_lanes;
    let total = lanes.iter().map(|l| l.dry_air_mass_flow_kg_s).sum::<f64>();
    let mass = project.air.dry_air_mass_flow_kg_s.0;
    assert!((total / mass - 1.0).abs() < 1e-12);
    let straight = lanes[0].dry_air_mass_flow_kg_s;
    for lane in lanes {
        let ratio = lane.dry_air_mass_flow_kg_s / straight;
        let expected = if cells.contains(&lane.axial_index) {
            0.4
        } else {
            1.0
        };
        assert!((ratio - expected).abs() < 1e-9, "{lane:?}");
    }
    // `n` of 16 cells pass 0.4: each straight cell carries 16 / (16 − 0.6 n).
    let lane_mass = mass / lanes.len() as f64;
    let bent_cells = f64::from(cells.end - cells.start);
    assert!((straight / lane_mass - 16.0 / (16.0 - 0.6 * bent_cells)).abs() < 1e-9);
    assert!(r.warnings.iter().any(|w| w.starts_with("Bend air flow")));
    assert!(r.heat_to_air_w < even.heat_to_air_w);
    assert!(r.relative_energy_residual.unwrap().abs() < 1e-8);
}

#[test]
fn illustrative_bent_louvered_slab_keeps_tube_length_and_weights_its_strips() {
    let mut project = Project::illustrative_louvered_microchannel();
    let flat = solve(&project);
    let bend = aligned_bend(&project, 4, 0.5);
    project.coil_shape = Some(CoilShape {
        air_inlet: AirInletSide::Outside,
        bends: vec![bend],
    });
    let r = solve(&project);
    let total = |rating: &Rating| rating.segments.iter().map(|s| s.length_m).sum::<f64>();
    assert!((total(&r) / total(&flat) - 1.0).abs() < 1e-12);
    let lanes = &r.air_face_lanes;
    assert!(!lanes.is_empty());
    let mass = lanes.iter().map(|l| l.dry_air_mass_flow_kg_s).sum::<f64>();
    assert!((mass / project.air.dry_air_mass_flow_kg_s.0 - 1.0).abs() < 1e-12);
    // An interior tube: the first bend cell carries half a straight cell's air.
    let tube: Vec<_> = lanes.iter().filter(|l| l.position == 1).collect();
    let ratio = tube[4].dry_air_mass_flow_kg_s / tube[0].dry_air_mass_flow_kg_s;
    assert!((ratio - 0.5).abs() < 1e-9, "{ratio}");
    assert!(r.warnings.iter().any(|w| w.starts_with("Bent flat-tube")));
    assert!(r.heat_to_air_w.abs() < flat.heat_to_air_w.abs());
}

#[test]
fn illustrative_bends_are_checked_against_the_coil_and_the_air_models() {
    let mut project = Project::illustrative();
    let (length, depth) = project.face_extent().unwrap();
    let mut shape = CoilShape::preset(ShapePreset::L, length, depth, 0.03, AirInletSide::Outside);
    shape.bends[0].start_m = LengthM(length);
    project.coil_shape = Some(shape);
    assert!(project.validate_run().is_err());

    let mut fan = Project::illustrative_condenser_fan(CondenserFluid::R410a, false);
    let (length, depth) = fan.face_extent().unwrap();
    let mut shape = CoilShape::preset(ShapePreset::L, length, depth, 0.03, AirInletSide::Outside);
    fan.coil_shape = Some(shape.clone());
    assert!(fan.validate_run().is_ok());
    shape.bends[0].air_flow_factor = 0.7;
    fan.coil_shape = Some(shape);
    let error = fan.validate_run().unwrap_err().to_string();
    assert!(error.contains("uniform inlet air"), "{error}");

    // The partly wet correlation rates bend air lane by lane.
    let mut wet = Project::illustrative_partly_wet_airside();
    wet.setup.segments_per_leg = 4;
    let (length, depth) = wet.face_extent().unwrap();
    let mut shape = CoilShape::preset(ShapePreset::L, length, depth, 0.03, AirInletSide::Outside);
    shape.bends[0].air_flow_factor = 0.7;
    wet.coil_shape = Some(shape);
    let r = solve(&wet);
    assert!(r.inputs.air_face_map.is_none());
    let lanes = r.partly_wet_airside_performance.unwrap().face_lanes;
    assert_eq!(lanes, Some(r.air_face_lanes.len()));
    assert!(
        r.warnings
            .iter()
            .any(|w| w.starts_with("Bend air flow factors"))
    );
}
