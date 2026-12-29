//! Header mass flow split among parallel refrigerant circuits, and the
//! condensing-temperature loss that the refrigerant pressure drop causes.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are mass conservation at the supply junction and the
//! dew temperatures at the rated inlet and outlet pressures.

use thermocoil_core::{
    circuit::CircuitLayout,
    model::{CondenserFluid, Project},
    units::TemperatureK,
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

/// The illustrative R410A condenser (embedded table, 2–3 MPa absolute) on
/// one circuit at `scale` times its supply flow, with inlet air at `air_c`.
fn condenser(circuits: usize, scale: f64, air_c: f64) -> Project {
    let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, circuits).unwrap());
    project.fluid.mass_flow_kg_s.0 *= scale;
    project.air.dry_bulb_k = TemperatureK(air_c + 273.15);
    project
}

fn notes(rating: &Rating) -> (bool, bool) {
    (
        rating
            .warnings
            .iter()
            .any(|w| w.starts_with("Refrigerant pressure drop lowers")),
        rating
            .warnings
            .iter()
            .any(|w| w.starts_with("At the refrigerant outlet pressure")),
    )
}

#[test]
fn analytical_header_flow_is_split_among_uneven_circuits() {
    // Four hairpins per row in three circuits: one, one and two per row.
    let project = condenser(3, 3.0, 22.0);
    let layout = project.circuit_layout.as_ref().unwrap();
    let sizes: Vec<usize> = layout.branches.iter().map(|b| b.passes.len()).collect();
    assert_eq!(sizes, [6, 6, 12]);
    let r = solve(&project);
    let branches = &r.circuits.as_ref().unwrap().branches;
    let supply = project.fluid.mass_flow_kg_s.0;
    let total = branches.iter().map(|b| b.mass_flow_kg_s).sum::<f64>();
    assert!((total / supply - 1.0).abs() < 1e-12, "{total} {supply}");
    // The entered flow is the header total, not a per-circuit flow: the
    // shorter circuits, with less resistance, carry more than an equal share.
    assert!(branches[0].mass_flow_kg_s > supply / 3.0);
    assert!(branches[2].mass_flow_kg_s < supply / 3.0);
    assert!((branches[0].mass_flow_kg_s / branches[1].mass_flow_kg_s - 1.0).abs() < 0.05);
}

#[test]
fn illustrative_condensing_temperatures_follow_the_rated_pressures() {
    let r = solve(&condenser(1, 1.0, 22.0));
    let c = r.condensing.expect("condenser dew temperatures");
    let air = r.air_in.temperature_k.0;
    assert!((c.inlet_temperature_difference_k - (c.inlet_dew_temperature_k - air)).abs() < 1e-12);
    let share =
        (c.inlet_dew_temperature_k - c.outlet_dew_temperature_k) / c.inlet_temperature_difference_k;
    assert!((c.pressure_drop_share - share).abs() < 1e-12);
    // A lower outlet pressure has a lower dew temperature.
    assert!(r.fluid_out.pressure_pa.0 < r.fluid_in.pressure_pa.0);
    assert!(c.outlet_dew_temperature_k < c.inlet_dew_temperature_k);
    assert!(c.pressure_drop_share < 0.05, "{}", c.pressure_drop_share);
    assert_eq!(notes(&r), (false, false));
}

#[test]
fn illustrative_pressure_drop_that_takes_most_of_the_difference_is_noted() {
    // Triple the flow on one circuit: the drop costs about 7 K of dew
    // temperature, more than half of a 10.5 K inlet difference to 30 °C air.
    let r = solve(&condenser(1, 3.0, 30.0));
    let c = r.condensing.unwrap();
    assert!(
        c.pressure_drop_share > 0.5 && c.pressure_drop_share < 1.0,
        "{}",
        c.pressure_drop_share
    );
    assert_eq!(notes(&r), (true, false));
    // More circuits carry the same total flow at a lower mass flux.
    let split = solve(&condenser(2, 3.0, 30.0));
    assert!(split.condensing.unwrap().pressure_drop_share < 0.2);
    assert_eq!(notes(&split), (false, false));
    assert!(split.heat_to_air_w > r.heat_to_air_w);
}

#[test]
fn illustrative_dew_temperature_below_the_air_is_noted() {
    // The outlet dew temperature falls below 36 °C inlet air. The finer mesh
    // resolves the desuperheating vapor that nears the warmed second-row air.
    let mut project = condenser(1, 3.0, 36.0);
    project.setup.segments_per_leg = 48;
    let r = solve(&project);
    let c = r.condensing.unwrap();
    assert!(c.outlet_dew_temperature_k <= r.air_in.temperature_k.0);
    assert!(c.pressure_drop_share >= 1.0, "{}", c.pressure_drop_share);
    assert_eq!(notes(&r), (false, true));
}
