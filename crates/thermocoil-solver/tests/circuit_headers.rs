//! Round-tube circuits with sized inlet and outlet headers.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are the limit of ideal junctions, the momentum
//! balance through the headers, and the direction in which a lossy header
//! shifts the flow.

use thermocoil_core::{
    circuit::{CircuitHeaders, CircuitLayout, HeaderEnd},
    model::{CondenserFluid, Project},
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

fn with_circuits(mut project: Project, count: usize) -> Project {
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, count).unwrap());
    project
}

fn masses(rating: &Rating) -> Vec<f64> {
    let circuits = rating.circuits.as_ref().unwrap();
    circuits.branches.iter().map(|b| b.mass_flow_kg_s).collect()
}

/// The header records agree with the circuits and with the coil totals.
fn assert_consistent(rating: &Rating) {
    let circuits = rating.circuits.as_ref().unwrap();
    let headers = circuits.headers.as_ref().expect("header rating");
    let inlet = rating.fluid_in.pressure_pa.0;
    let outlet = rating.fluid_out.pressure_pa.0;
    let drop = inlet - outlet;
    assert!((rating.momentum_residual_pa).abs() < 1e-6 * drop.max(1.0));
    assert!((rating.total_fluid_pressure_loss_pa - drop).abs() < 1e-9 * drop.max(1.0));
    for (branch, ends) in circuits.branches.iter().zip(&headers.branches) {
        // Each circuit's own loss runs from its inlet header branch point...
        let own = ends.inlet_header_pa - branch.fluid_out.pressure_pa.0;
        if branch.tee.is_none() {
            assert!((own - branch.pressure.total()).abs() < 1e-3, "{own}");
        }
        // ...to the outlet header pressure where it joins.
        assert!((branch.fluid_out.pressure_pa.0 - ends.outlet_header_pa).abs() < 0.2);
        assert!(ends.outlet_header_pa >= outlet - 1e-9);
    }
}

#[test]
fn analytical_wide_headers_approach_ideal_junctions() {
    let project = with_circuits(Project::illustrative(), 4);
    let ideal = solve(&project);
    assert!(ideal.circuits.as_ref().unwrap().headers.is_none());
    let mut wide = project.clone();
    wide.geometry.headers = Some(CircuitHeaders::illustrative(0.4, 0.4));
    let rating = solve(&wide);
    assert_consistent(&rating);
    let relative = (rating.heat_to_air_w / ideal.heat_to_air_w - 1.0).abs();
    assert!(relative < 1e-6, "{relative}");
    let added = rating.total_fluid_pressure_loss_pa - ideal.total_fluid_pressure_loss_pa;
    assert!(
        added.abs() < 1e-3 * ideal.total_fluid_pressure_loss_pa,
        "{added}"
    );
    for (a, b) in masses(&rating).iter().zip(masses(&ideal)) {
        assert!((a / b - 1.0).abs() < 1e-4);
    }
}

#[test]
fn analytical_lossy_inlet_header_starves_the_far_circuits() {
    let mut project = with_circuits(Project::illustrative(), 4);
    // A narrow inlet header with lossy junctions and a wide outlet header.
    let mut headers = CircuitHeaders::illustrative(0.012, 0.4);
    headers.inlet.run_loss_k = 2.0;
    project.geometry.headers = Some(headers);
    let bottom = solve(&project);
    assert_consistent(&bottom);
    let flows = masses(&bottom);
    // Circuit 1 holds the lowest tubes, circuit 4 the highest.
    assert!(flows[0] > flows[3], "{flows:?}");
    let ideal = solve(&with_circuits(Project::illustrative(), 4));
    assert!(bottom.total_fluid_pressure_loss_pa > ideal.total_fluid_pressure_loss_pa);
    headers.inlet.connection = HeaderEnd::Top;
    project.geometry.headers = Some(headers);
    let top = solve(&project);
    assert_consistent(&top);
    let flows = masses(&top);
    assert!(flows[3] > flows[0], "{flows:?}");
}

#[test]
fn illustrative_condenser_headers_carry_vapor_in_and_liquid_out() {
    let mut project = with_circuits(Project::illustrative_condenser(), 2);
    project.geometry.headers = Some(CircuitHeaders::illustrative(0.012, 0.008));
    let rating = solve(&project);
    assert_consistent(&rating);
    let headers = rating.circuits.as_ref().unwrap().headers.as_ref().unwrap();
    assert_eq!(
        headers.inlet_fluid.density_kg_m3,
        rating.fluid_in.density_kg_m3
    );
    assert!(headers.outlet_fluid.density_kg_m3 > 5.0 * headers.inlet_fluid.density_kg_m3);
    assert!(
        rating
            .warnings
            .iter()
            .any(|w| w.contains("sized inlet header"))
    );
}

#[test]
fn illustrative_two_phase_inlet_header_uses_the_mcadams_viscosity() {
    // The illustrative R134a evaporator, two hairpins wide: two circuits,
    // each with the original refrigerant flow.
    let mut wide = Project::illustrative_full_evaporator(CondenserFluid::R134a);
    let scale = 4.0 / f64::from(wide.geometry.tubes_per_row);
    wide.geometry.tubes_per_row = 4;
    wide.fluid.mass_flow_kg_s.0 *= 2.0;
    wide.air.dry_air_mass_flow_kg_s.0 *= scale;
    let mut project = with_circuits(wide, 2);
    let ideal = solve(&project);
    assert!(ideal.fluid_in.transport.is_none(), "two-phase inlet");
    project.geometry.headers = Some(CircuitHeaders::illustrative(0.022, 0.028));
    let rating = solve(&project);
    assert_consistent(&rating);
    let headers = rating.circuits.as_ref().unwrap().headers.as_ref().unwrap();
    let viscosity = headers.inlet_fluid.viscosity_pa_s;
    // Between the vapor and liquid viscosities of R134a at 590 kPa, and
    // nearer the vapor's at quality 0.65.
    assert!((1e-5..5e-5).contains(&viscosity), "{viscosity}");
    // The dividing inlet header slows and recovers static pressure; the
    // combining outlet header speeds up and loses it.
    assert!(headers.inlet_header_pressure.acceleration_pa < 0.0);
    assert!(headers.outlet_header_pressure.acceleration_pa > 0.0);
    assert!(headers.inlet_header_pressure.friction_pa > 0.0);
    let (ideal, sized) = (masses(&ideal), masses(&rating));
    assert!((ideal[0] - ideal[1]).abs() < 1e-9 * ideal[0]);
    assert!((sized[0] - sized[1]).abs() > 1e-4 * sized[0], "{sized:?}");
}

#[test]
fn analytical_headers_need_a_circuit_layout() {
    let mut project = Project::illustrative();
    project.geometry.headers = Some(CircuitHeaders::illustrative(0.02, 0.02));
    assert!(project.validate_rating().is_err());
    let mut bad = with_circuits(Project::illustrative(), 2);
    bad.geometry.headers = Some(CircuitHeaders::illustrative(0.0, 0.02));
    assert!(bad.validate_rating().is_err());
    bad.geometry.headers = Some(CircuitHeaders::illustrative(0.02, 0.02));
    bad.validate_rating().unwrap();
    let text = serde_json::to_string(&bad).unwrap();
    let back: Project = serde_json::from_str(&text).unwrap();
    assert_eq!(back.geometry.headers, bad.geometry.headers);
}
