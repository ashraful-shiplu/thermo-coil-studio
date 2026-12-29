//! Hairpin circuits: every tube is one leg of a hairpin that joins tubes
//! 1–2, 3–4, … of a row at the far end. Inlets, outlets, U-joints and
//! Y-joints are at the header end. Two circuits may join at a Y-joint, after
//! a middle row or at the outlet, where their flows balance to one pressure.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are laminar flow resistance, fitting losses, the
//! pressure balance at the Y-joint, conservation and the path rules.

use thermocoil_core::{
    Error, Result,
    circuit::{
        Circuit, CircuitLayout, CoilEnd, Connector, SecondInlet, Subcooling, SubcoolingRow,
        TubePass, YJoin,
    },
    fabrication::Fabrication,
    model::{
        Applicability, CondenserFluid, FluidBackend, FluidInput, FluidProperties, FluidState,
        Phase, Project, Transport,
    },
    units::{EnthalpyJKg, LengthM, MassFlowKgS, TemperatureK},
};
use thermocoil_properties::{IdealMoistAir, providers_for};
use thermocoil_solver::{Rating, rate};

/// Water with constant properties, for analytical flow resistance.
struct ConstantWater;
impl FluidProperties for ConstantWater {
    fn provider_id(&self) -> FluidBackend {
        FluidBackend::WaterTable
    }
    fn version(&self) -> &str {
        "analytical constant water"
    }
    fn flash(&self, _: &str, input: FluidInput) -> Result<FluidState> {
        let (p, t, h) = match input {
            FluidInput::Pt {
                pressure_pa,
                temperature_k,
            } => (
                pressure_pa,
                temperature_k,
                EnthalpyJKg(4180.0 * temperature_k.celsius()),
            ),
            FluidInput::Ph {
                pressure_pa,
                enthalpy_j_kg,
            } => (
                pressure_pa,
                TemperatureK::from_celsius(enthalpy_j_kg.0 / 4180.0),
                enthalpy_j_kg,
            ),
            _ => panic!("analytical test uses P–T and P–H"),
        };
        Ok(FluidState {
            pressure_pa: p,
            temperature_k: t,
            enthalpy_j_kg: h,
            entropy_j_kgk: 0.0,
            density_kg_m3: 1000.0,
            phase: Phase::Liquid,
            molar_quality: None,
            transport: Some(Transport {
                viscosity_pa_s: 0.001,
                conductivity_w_mk: 0.6,
                cp_j_kgk: 4180.0,
            }),
        })
    }
}

fn pass(position: u32, reverse_axial: bool) -> TubePass {
    TubePass {
        row: 0,
        position,
        reverse_axial,
    }
}

/// Hairpins at positions `first..end` of row 0, in order.
fn hairpins(first: u32, end: u32) -> Vec<TubePass> {
    (first..end)
        .map(|position| pass(position, (position - first) % 2 == 1))
        .collect()
}

/// A one-row adiabatic water coil: inlet water at the air temperature,
/// laminar flow and no fitting losses.
fn laminar(tubes: u32) -> Project {
    let mut project = Project::illustrative();
    project.geometry.rows = 1;
    project.geometry.tubes_per_row = tubes;
    project.fluid.mass_flow_kg_s = MassFlowKgS(0.016);
    project.setup.bend_loss_k = 0.0;
    project.setup.segments_per_leg = 4;
    if let FluidInput::Pt { temperature_k, .. } = &mut project.fluid.state {
        *temperature_k = project.air.dry_bulb_k;
    }
    project
}

fn solve(project: &Project) -> Rating {
    let p = providers_for(project, None).unwrap();
    rate(project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap()
}

#[test]
fn analytical_two_inlet_tee_balances_laminar_paths() {
    // Circuit 1: inlet 1 is one hairpin (tubes 1–2), inlet 2 two hairpins
    // (tubes 3–6), and one hairpin (tubes 7–8) follows the tee. Circuit 2 is
    // two hairpins (tubes 9–12). Laminar loss is r·legs·ṁ on every path:
    // 2ṁ₁ = 4ṁ₂ at the tee, and 2ṁ₁ + 2(ṁ₁ + ṁ₂) = 4ṁ₃ at the outlet.
    // With ṁ₁ + ṁ₂ + ṁ₃ = M: ṁ₁ = 4M/11, ṁ₂ = 2M/11, ṁ₃ = 5M/11.
    let mut project = laminar(12);
    let mut first = hairpins(0, 2);
    first.extend(hairpins(6, 8));
    project.circuit_layout = Some(CircuitLayout {
        branches: vec![
            Circuit {
                inlet_loss_k: 0.0,
                passes: first,
                second_inlet: Some(SecondInlet {
                    inlet_loss_k: 0.0,
                    passes: hairpins(2, 6),
                    joins_at_pass: 2,
                }),
                subcooling: false,
            },
            Circuit::single(0.0, hairpins(8, 12)),
        ],
    });
    let r = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
    let c = r.circuits.as_ref().unwrap();
    let m = project.fluid.mass_flow_kg_s.0;
    let tee = c.branches[0].tee.unwrap();
    assert!((tee.first_inlet_mass_flow_kg_s - 4.0 * m / 11.0).abs() < 5e-7);
    assert!((tee.second_inlet_mass_flow_kg_s - 2.0 * m / 11.0).abs() < 5e-7);
    assert!((c.branches[0].mass_flow_kg_s - 6.0 * m / 11.0).abs() < 5e-7);
    assert!((c.branches[1].mass_flow_kg_s - 5.0 * m / 11.0).abs() < 5e-7);
    let total = c.branches.iter().map(|b| b.mass_flow_kg_s).sum::<f64>();
    assert!((total - m).abs() < 1e-15);
    // Hagen–Poiseuille on circuit 2: 128 μ L ṁ / (ρ π d⁴) per leg.
    let g = &project.geometry;
    let r_leg = 128.0 * 0.001 * g.finned_length_m.0
        / (1000.0 * std::f64::consts::PI * g.inside_diameter_m.0.powi(4));
    assert!((r.total_fluid_pressure_loss_pa - 4.0 * r_leg * 5.0 * m / 11.0).abs() < 0.01);
    let at_tee = |fluid: FluidState| project_inlet(&r) - fluid.pressure_pa.0;
    assert!((at_tee(tee.first_inlet_fluid) - 2.0 * r_leg * 4.0 * m / 11.0).abs() < 0.01);
    assert!((at_tee(tee.first_inlet_fluid) - at_tee(tee.second_inlet_fluid)).abs() < 0.011);
    assert!(c.outlet_pressure_spread_pa < 0.011);
    assert!(r.heat_to_air_w.abs() < 1e-9);
    // Inlet 2's own cells are reported with their own path distance.
    let second: Vec<_> = r.segments.iter().filter(|s| s.second_inlet).collect();
    assert_eq!(second.len(), 4 * 4);
    assert!(second.iter().all(|s| s.circuit_index == Some(0)));
    assert!(
        r.warnings
            .iter()
            .any(|w| w.starts_with("Circuits joined at Y-joints"))
    );
}

/// Makes the circuit's second hairpin a second path from the header that
/// joins the first after its first hairpin, as the old split did.
fn split_first_hairpins(circuit: &mut Circuit) {
    let passes: Vec<_> = circuit.passes.drain(2..4).collect();
    circuit.second_inlet = Some(SecondInlet {
        inlet_loss_k: 0.0,
        passes,
        joins_at_pass: 2,
    });
}

fn project_inlet(r: &Rating) -> f64 {
    r.fluid_in.pressure_pa.0
}

#[test]
fn analytical_hairpin_bends_and_u_joints_use_their_own_coefficients() {
    // Four tubes in one row: two hairpin bends and one U-joint, at equal
    // velocity and density, so the fitting loss is (2 K_h + K_u) G² / (2ρ).
    for explicit in [false, true] {
        let mut project = laminar(4);
        project.setup.bend_loss_k = 0.8;
        project.setup.u_joint_loss_k = Some(2.5);
        if explicit {
            project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 1).unwrap());
        }
        let r = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
        let g = &project.geometry;
        let area = std::f64::consts::PI * g.inside_diameter_m.0.powi(2) / 4.0;
        let flux = project.fluid.mass_flow_kg_s.0 / area;
        let expected = (2.0 * 0.8 + 2.5) * flux * flux / 2000.0;
        assert!(
            (r.pressure.bends_pa - expected).abs() < 1e-6 * expected,
            "explicit {explicit}: {} vs {expected}",
            r.pressure.bends_pa
        );
    }
    // Without a U-joint coefficient, U-joints use the hairpin coefficient.
    let mut project = laminar(4);
    project.setup.bend_loss_k = 0.8;
    let r = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
    let area = std::f64::consts::PI * project.geometry.inside_diameter_m.0.powi(2) / 4.0;
    let flux = project.fluid.mass_flow_kg_s.0 / area;
    let expected = 3.0 * 0.8 * flux * flux / 2000.0;
    assert!((r.pressure.bends_pa - expected).abs() < 1e-6 * expected);
}

#[test]
fn illustrative_two_inlet_r410a_condenser_balances_its_tee() {
    let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 2).unwrap());
    // Each inlet carries about a quarter of the supply: twice the supply keeps
    // the inlet hairpins in Shah's regime I at the saturated-vapor end.
    project.fluid.mass_flow_kg_s.0 *= 2.0;
    let single = solve(&project);
    // Circuit 1's first two hairpins, in the air-inlet row, become two inlets.
    let layout = project.circuit_layout.as_mut().unwrap();
    split_first_hairpins(&mut layout.branches[0]);
    project.validate_rating().unwrap();
    let r = solve(&project);
    let c = r.circuits.as_ref().unwrap();
    let tee = c.branches[0].tee.expect("tee rating");
    let supply = project.fluid.mass_flow_kg_s.0;
    let total = c.branches.iter().map(|b| b.mass_flow_kg_s).sum::<f64>();
    assert!((total / supply - 1.0).abs() < 1e-12);
    let inlets = tee.first_inlet_mass_flow_kg_s + tee.second_inlet_mass_flow_kg_s;
    assert!((inlets / c.branches[0].mass_flow_kg_s - 1.0).abs() < 1e-12);
    let mismatch = tee.first_inlet_fluid.pressure_pa.0 - tee.second_inlet_fluid.pressure_pa.0;
    assert!(mismatch.abs() < 0.11, "{mismatch}");
    assert!(c.outlet_pressure_spread_pa < 0.11);
    // Each inlet carries half the circuit's flow through one hairpin, so
    // equal paths in the same row share it nearly equally.
    let ratio = tee.first_inlet_mass_flow_kg_s / tee.second_inlet_mass_flow_kg_s;
    assert!((ratio - 1.0).abs() < 0.05, "{ratio}");
    // The mix lies between the two inlet enthalpies.
    let (a, b) = (
        tee.first_inlet_fluid.enthalpy_j_kg.0,
        tee.second_inlet_fluid.enthalpy_j_kg.0,
    );
    let h = tee.mixed_fluid.enthalpy_j_kg.0;
    assert!(h >= a.min(b) - 1e-9 && h <= a.max(b) + 1e-9);
    assert!(
        r.relative_energy_residual.unwrap().abs() < 1e-6,
        "{:?}",
        r.relative_energy_residual
    );
    let branch_heat = c.branches.iter().map(|b| b.heat_to_air_w).sum::<f64>();
    assert!((branch_heat / r.heat_to_air_w - 1.0).abs() < 1e-6);
    // Inlet 2's cells (a zone boundary may split one) cover its hairpin.
    let mut tubes: Vec<_> = r
        .segments
        .iter()
        .filter(|s| s.second_inlet)
        .map(|s| (s.row, s.position))
        .collect();
    tubes.dedup();
    assert_eq!(tubes, [(0, 2), (0, 3)]);
    // Halving the flow in the first hairpins changes the duty only a little.
    let change = r.heat_to_air_w / single.heat_to_air_w - 1.0;
    assert!(change.abs() < 0.05, "{change}");
    // Six hairpins per circuit. The tee replaces circuit 1's second U-joint,
    // and its first is gone: each inlet now starts at the header.
    let f = Fabrication::from_geometry(&project, r.geometry);
    assert_eq!((f.hairpin_count, f.u_joint_count, f.tee_count), (12, 8, 1));
    assert_eq!(f.round_return_count, 20);
}

fn rejection(project: &Project) -> String {
    match project.validate_rating() {
        Err(Error::Input(message) | Error::Unsupported(message)) => message,
        other => panic!("expected a layout error, got {other:?}"),
    }
}

#[test]
fn illustrative_layouts_that_are_not_hairpin_circuits_are_named_and_rejected() {
    let base = Project::illustrative_balanced_circuits();
    let edit = |change: &dyn Fn(&mut CircuitLayout)| {
        let mut project = base.clone();
        change(project.circuit_layout.as_mut().unwrap());
        rejection(&project)
    };
    // Inlet and outlet at the far end.
    let message = edit(&|l| {
        for pass in &mut l.branches[1].passes {
            pass.reverse_axial = !pass.reverse_axial;
        }
    });
    assert!(message.contains("circuit 2 must enter its first tube from the header end"));
    // A far-end bend between tubes 1 and 3: not a hairpin.
    let message = edit(&|l| {
        let passes = &mut l.branches[0].passes;
        passes[1].position = 2;
        passes[2].position = 1;
    });
    assert!(
        message.contains("circuit 1: row 1, tube 1 must continue through its hairpin to tube 2"),
        "{message}"
    );
    // A tee in the middle of a hairpin.
    let message = edit(&|l| {
        let circuit = &mut l.branches[0];
        split_first_hairpins(circuit);
        circuit.second_inlet.as_mut().unwrap().joins_at_pass = 3;
    });
    assert!(
        message.contains("Y-joint must be at the header end"),
        "{message}"
    );
    // A Y-joint beyond the circuit's outlet.
    let message = edit(&|l| {
        let circuit = &mut l.branches[0];
        split_first_hairpins(circuit);
        circuit.second_inlet.as_mut().unwrap().joins_at_pass = circuit.passes.len() + 2;
    });
    assert!(
        message.contains("within the circuit or at its outlet"),
        "{message}"
    );
    // Hairpins need an even number of tubes per row.
    let mut odd = Project::illustrative();
    odd.geometry.tubes_per_row = 7;
    odd.circuit_layout = Some(CircuitLayout::serpentine(&odd.geometry).unwrap());
    assert!(rejection(&odd).contains("even number of tubes per row"));
    assert!(CircuitLayout::parallel(&odd.geometry, 1).is_err());
    // A return bend across rows at the far end, as in a cross-row coil.
    let mut cross = Project::illustrative();
    cross.geometry.rows = 2;
    cross.geometry.tubes_per_row = 2;
    let across = |position| {
        Circuit::single(
            0.0,
            vec![
                TubePass {
                    row: 0,
                    position,
                    reverse_axial: false,
                },
                TubePass {
                    row: 1,
                    position,
                    reverse_axial: true,
                },
            ],
        )
    };
    cross.circuit_layout = Some(CircuitLayout {
        branches: vec![across(0), across(1)],
    });
    assert!(rejection(&cross).contains("must continue through its hairpin"));
}

#[test]
fn illustrative_hairpin_edits_keep_the_layout_valid() {
    let project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    let geometry = &project.geometry;
    let mut layout = CircuitLayout::parallel(geometry, 2).unwrap();
    // Generated bands: whole hairpins, header-end inlets and outlets.
    layout.validate(geometry).unwrap();
    let original = layout.clone();
    let circuit = &mut layout.branches[0];
    circuit.swap_hairpin_legs(false, 1);
    assert_eq!(
        (circuit.passes[0].position, circuit.passes[1].position),
        (1, 0)
    );
    layout.shift_hairpin(geometry, 0, false, 0, true).unwrap();
    assert!(layout.shift_hairpin(geometry, 0, false, 0, false).is_err());
    layout.validate(geometry).unwrap();
    // Split into two paths, check, and separate.
    let circuit = &mut layout.branches[1];
    let before = circuit.clone();
    split_first_hairpins(circuit);
    assert_eq!(circuit.tube_count(), before.tube_count());
    layout.validate(geometry).unwrap();
    let (c, second, index) = layout.locate(0, 6).unwrap();
    assert_eq!((c, second, index), (1, true, 0));
    // An inlet keeps its only hairpin.
    assert!(layout.branches[1].take_hairpin(true, 0).is_none());
    layout.separate(1).unwrap();
    assert_eq!(layout.branches.len(), 3);
    assert_eq!(
        layout.branches[1].tube_count() + layout.branches[2].tube_count(),
        before.tube_count()
    );
    layout.validate(geometry).unwrap();
    // Path 1 keeps the joined hairpins and path 2 became circuit 3.
    let path_2 = layout.branches.remove(2);
    layout.branches[1].insert_hairpin([path_2.passes[0], path_2.passes[1]]);
    assert_eq!(layout.branches[1].tube_count(), before.tube_count());
    // A hairpin moves between circuits in air-row order.
    let hairpin = layout.branches[0].take_hairpin(false, 6).unwrap();
    layout.branches[1].insert_hairpin(hairpin);
    layout.validate(geometry).unwrap();
    assert_eq!(layout.branches[1].tube_count(), 14);
    assert_ne!(layout, original);
}

/// The illustrative 3-row, 8-tube R134a condenser with four circuits of one
/// hairpin per row, entering in row 3 against the air. Four times the supply
/// gives each circuit the flow of the one-circuit original, in the range of
/// its condensing model.
fn four_counterflow_circuits() -> Project {
    let mut project = Project::illustrative_condenser();
    project.fluid.mass_flow_kg_s.0 *= 4.0;
    project.air.dry_air_mass_flow_kg_s.0 *= 4.0;
    assert_eq!(
        (project.geometry.rows, project.geometry.tubes_per_row),
        (3, 8)
    );
    let mut layout = CircuitLayout::parallel(&project.geometry, 4).unwrap();
    layout.reverse_flow();
    project.circuit_layout = Some(layout);
    project
}

#[test]
fn analytical_y_joint_after_the_middle_row_keeps_each_circuit_until_the_joint() {
    // Two circuits of one hairpin per row join after row 2, as on a coil
    // where both enter in row 3, cross row 2 and join at a Y-joint, and the
    // joined flow takes both hairpins of row 1.
    let project = four_counterflow_circuits();
    let g = &project.geometry;
    let mut layout = project.circuit_layout.clone().unwrap();
    layout.join_pairs(g, YJoin::AfterRow(1)).unwrap();
    assert_eq!(layout.branches.len(), 2);
    let c = &layout.branches[0];
    let rows = |passes: &[TubePass]| passes.iter().map(|p| p.row).collect::<Vec<_>>();
    let positions = |passes: &[TubePass]| passes.iter().map(|p| p.position).collect::<Vec<_>>();
    let second = c.second_inlet.as_ref().unwrap();
    assert_eq!(second.joins_at_pass, 4);
    assert_eq!(rows(&c.passes), [2, 2, 1, 1, 0, 0, 0, 0]);
    assert_eq!(rows(&second.passes), [2, 2, 1, 1]);
    // Each path keeps its own tubes; the joined flow takes both row-1 hairpins.
    assert!(positions(&c.passes[..4]).iter().all(|&p| p < 2));
    assert!(
        positions(&second.passes)
            .iter()
            .all(|&p| (2..4).contains(&p))
    );
    let mut joined = positions(&c.passes[4..]);
    joined.sort_unstable();
    assert_eq!(joined, [0, 1, 2, 3]);
    assert_eq!(c.connector(false, 4), Connector::YJoint);
    layout.validate(g).unwrap();
    // The joint must be after a middle row: not the row where the circuits
    // enter, nor the last row.
    for row in [0, 2] {
        let mut l = project.circuit_layout.clone().unwrap();
        let message = l
            .join_y(g, 0, 1, YJoin::AfterRow(row))
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("needs both circuits to enter"),
            "{message}"
        );
        assert_eq!(l, *project.circuit_layout.as_ref().unwrap());
    }
    // Circuits crossing the rows in opposite directions cannot join.
    let mut l = project.circuit_layout.clone().unwrap();
    let forward = CircuitLayout::parallel(g, 4).unwrap();
    l.branches[1] = forward.branches[1].clone();
    let message = l.join_y(g, 0, 1, YJoin::Outlet).unwrap_err().to_string();
    assert!(message.contains("same direction"), "{message}");
    // At the outlet both circuits keep every hairpin.
    let mut l = project.circuit_layout.clone().unwrap();
    l.join_y(g, 2, 3, YJoin::Outlet).unwrap();
    let c = &l.branches[2];
    assert!(c.joins_at_outlet());
    assert_eq!(
        (
            c.passes.len(),
            c.second_inlet.as_ref().unwrap().passes.len()
        ),
        (6, 6)
    );
    // Separating gives back the two circuits.
    l.separate(2).unwrap();
    assert_eq!(l, *project.circuit_layout.as_ref().unwrap());
}

#[test]
fn analytical_y_joint_at_the_outlet_adds_its_loss_on_the_joined_flow() {
    // Two equal one-row paths of two hairpins join at the outlet. Each takes
    // half the flow, the laminar loss of 4 legs at m/2, and the Y-joint adds
    // K G² / (2ρ) on the joined flow. Without a Y loss the pair rates as two
    // separate circuits.
    let mut project = laminar(8);
    let separate = CircuitLayout {
        branches: vec![
            Circuit::single(0.0, hairpins(0, 4)),
            Circuit::single(0.0, hairpins(4, 8)),
        ],
    };
    project.circuit_layout = Some(separate.clone());
    let two = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
    let mut joined = separate;
    joined
        .join_y(&project.geometry, 0, 1, YJoin::Outlet)
        .unwrap();
    project.circuit_layout = Some(joined);
    project.setup.y_joint_loss_k = Some(0.0);
    let free = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
    assert!(
        (free.total_fluid_pressure_loss_pa / two.total_fluid_pressure_loss_pa - 1.0).abs() < 1e-6
    );
    let y = free.circuits.as_ref().unwrap().branches[0].tee.unwrap();
    let m = project.fluid.mass_flow_kg_s.0;
    assert!((y.first_inlet_mass_flow_kg_s / (m / 2.0) - 1.0).abs() < 1e-6);
    assert!((y.second_inlet_mass_flow_kg_s / (m / 2.0) - 1.0).abs() < 1e-6);
    project.setup.y_joint_loss_k = Some(2.0);
    let lossy = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
    let g = &project.geometry;
    let area = std::f64::consts::PI * g.inside_diameter_m.0.powi(2) / 4.0;
    let expected = 2.0 * (m / area).powi(2) / 2000.0;
    let added = lossy.total_fluid_pressure_loss_pa - free.total_fluid_pressure_loss_pa;
    assert!(
        (added / expected - 1.0).abs() < 1e-6,
        "{added} vs {expected}"
    );
    assert!((lossy.pressure.bends_pa - free.pressure.bends_pa - expected).abs() < 1e-6 * expected);
    assert!(
        lossy
            .warnings
            .iter()
            .any(|w| w.starts_with("Circuits joined at Y-joints"))
    );
}

/// Rates two bands of a three-row coil, each cut into two circuits after
/// `cut` rows, and then the same with every pair of circuits in different
/// rows joined at the outlet by a Y-joint without a loss, either one selected
/// first. The joint changes neither the flow of a path nor the heat.
fn joined_rows_rate_as_separate_circuits(mut project: Project, tolerance: f64) {
    let g = project.geometry.clone();
    assert_eq!(g.rows, 3);
    project.setup.y_joint_loss_k = Some(0.0);
    for (cut, against) in [(1, false), (1, true), (2, false), (2, true)] {
        let mut branches = Vec::new();
        for band in CircuitLayout::parallel(&g, 2).unwrap().branches {
            let (near, far): (Vec<_>, Vec<_>) =
                band.passes.into_iter().partition(|pass| pass.row < cut);
            branches.extend([near, far].map(|passes| Circuit::single(0.0, passes)));
        }
        let mut layout = CircuitLayout { branches };
        if against {
            layout.reverse_flow();
        }
        project.circuit_layout = Some(layout.clone());
        let separate = solve(&project);
        let own = &separate.circuits.as_ref().unwrap().branches;
        for (first, second) in [(0, 1), (1, 0), (0, 3), (3, 0)] {
            let tag = format!("cut {cut}, against {against}, {first} and {second}");
            let mut joined = layout.clone();
            joined.join_y(&g, first, second, YJoin::Outlet).unwrap();
            project.circuit_layout = Some(joined);
            let r = solve(&project);
            let c = r.circuits.as_ref().unwrap();
            let y = c.branches[first.min(second)].tee.unwrap();
            for (value, expected) in [
                (y.first_inlet_mass_flow_kg_s, own[first].mass_flow_kg_s),
                (y.second_inlet_mass_flow_kg_s, own[second].mass_flow_kg_s),
                (y.second_inlet_heat_to_air_w, own[second].heat_to_air_w),
                (r.heat_to_air_w, separate.heat_to_air_w),
                (
                    r.total_fluid_pressure_loss_pa,
                    separate.total_fluid_pressure_loss_pa,
                ),
            ] {
                let error = value / expected - 1.0;
                assert!(error.abs() < tolerance, "{tag}: {value}, not {expected}");
            }
            // Only a path that crosses rows against the air needs sweeps.
            assert_eq!(c.air_coupling.is_some(), against, "{tag}");
        }
    }
}

#[test]
fn analytical_circuits_in_different_rows_rate_the_same_joined_or_separate() {
    // Hot water: every row but the first receives air that other circuits
    // have warmed, some of it from the other path of the same joint.
    joined_rows_rate_as_separate_circuits(Project::illustrative_balanced_circuits(), 1e-6);
}

#[test]
fn illustrative_condenser_circuits_in_different_rows_rate_the_same_joined_or_separate() {
    let mut project = Project::illustrative_condenser();
    project.fluid.mass_flow_kg_s.0 *= 4.0;
    project.air.dry_air_mass_flow_kg_s.0 *= 4.0;
    joined_rows_rate_as_separate_circuits(project, 1e-5);
}

#[test]
fn illustrative_generated_pairs_beside_subcooling_circuits_rate_as_separate_circuits() {
    // Two rows, entering against the air. The subcooling circuit takes the
    // hairpin of circuit 1 in one row, so circuit 1 stays in the other, and
    // circuit 2, which it joins at the outlet, crosses both.
    let mut project = Project::illustrative_condenser();
    project.geometry.rows = 2;
    project.fluid.mass_flow_kg_s.0 *= 4.0;
    project.air.dry_air_mass_flow_kg_s.0 *= 4.0;
    project.setup.y_joint_loss_k = Some(0.0);
    let g = project.geometry.clone();
    for row in [SubcoolingRow::AirInlet, SubcoolingRow::AirOutlet] {
        let mut layout = CircuitLayout::parallel(&g, 4).unwrap();
        let spec = Subcooling {
            circuits: 1,
            row,
            end: CoilEnd::Bottom,
        };
        layout.reserve_subcooling(&g, spec).unwrap();
        layout.reverse_flow();
        layout.join_pairs_or_at_outlet(&g, YJoin::Outlet).unwrap();
        assert_eq!(layout.branches.len(), 3);
        let own = &layout.branches[0];
        assert_eq!(own.passes.len(), 2);
        assert_eq!(own.second_inlet.as_ref().unwrap().passes.len(), 4);
        project.circuit_layout = Some(layout.clone());
        let joined = solve(&project);
        // The same tubes in the same order, with both joints taken apart.
        layout.separate(1).unwrap();
        layout.separate(0).unwrap();
        assert_eq!(layout.branches.len(), 5);
        project.circuit_layout = Some(layout);
        let separate = solve(&project);
        for (value, expected) in [
            (joined.heat_to_air_w, separate.heat_to_air_w),
            (
                joined.total_fluid_pressure_loss_pa,
                separate.total_fluid_pressure_loss_pa,
            ),
        ] {
            let error = value / expected - 1.0;
            assert!(error.abs() < 1e-5, "{row:?}: {value}, not {expected}");
        }
    }
}

#[test]
fn illustrative_y_joined_r134a_condenser_balances_both_paths() {
    // Four circuits joined in two pairs after row 2, then at the outlet.
    let base = four_counterflow_circuits();
    let single = solve(&base);
    for at in [YJoin::AfterRow(1), YJoin::Outlet] {
        let mut project = base.clone();
        let layout = project.circuit_layout.as_mut().unwrap();
        layout.join_pairs(&base.geometry, at).unwrap();
        project.validate_rating().unwrap();
        let r = solve(&project);
        let c = r.circuits.as_ref().unwrap();
        assert_eq!(c.branches.len(), 2);
        let supply = project.fluid.mass_flow_kg_s.0;
        let total = c.branches.iter().map(|b| b.mass_flow_kg_s).sum::<f64>();
        assert!((total / supply - 1.0).abs() < 1e-12);
        for branch in &c.branches {
            let y = branch.tee.expect("Y-joint rating");
            let paths = y.first_inlet_mass_flow_kg_s + y.second_inlet_mass_flow_kg_s;
            assert!((paths / branch.mass_flow_kg_s - 1.0).abs() < 1e-12);
            let mismatch = y.first_inlet_fluid.pressure_pa.0 - y.second_inlet_fluid.pressure_pa.0;
            assert!(mismatch.abs() < 0.11, "{at:?}: {mismatch}");
        }
        assert!(c.outlet_pressure_spread_pa < 0.11);
        assert!(r.relative_energy_residual.unwrap().abs() < 1e-6);
        let branch_heat = c.branches.iter().map(|b| b.heat_to_air_w).sum::<f64>();
        assert!((branch_heat / r.heat_to_air_w - 1.0).abs() < 1e-6);
        // Path 2's cells cover its own tubes only.
        let path_2 = r.segments.iter().filter(|s| s.second_inlet).count();
        let legs = if at == YJoin::Outlet { 6 } else { 4 };
        assert!(path_2 >= 2 * legs * project.setup.segments_per_leg as usize);
        // At the outlet the Y-joint only adds its loss: the duty is that of
        // the four separate circuits within the effect of the outlet pressure.
        if at == YJoin::Outlet {
            let change = r.heat_to_air_w / single.heat_to_air_w - 1.0;
            assert!(change.abs() < 0.01, "{change}");
            assert!(r.total_fluid_pressure_loss_pa > single.total_fluid_pressure_loss_pa);
        }
    }
}

#[test]
fn illustrative_subcooling_hairpins_follow_the_liquid_header() {
    // Four circuits leave to a liquid header that feeds two one-hairpin
    // subcooling circuits at the bottom of the air outlet row, then of the
    // air inlet row, where the two stages are rated in turn.
    let mut base = Project::illustrative_condenser();
    base.fluid.mass_flow_kg_s.0 *= 4.0;
    base.air.dry_air_mass_flow_kg_s.0 *= 4.0;
    let g = base.geometry.clone();
    let plain = solve(&{
        let mut p = base.clone();
        let mut layout = CircuitLayout::parallel(&g, 4).unwrap();
        layout.reverse_flow();
        p.circuit_layout = Some(layout);
        p
    });
    for row in [SubcoolingRow::AirOutlet, SubcoolingRow::AirInlet] {
        let spec = Subcooling {
            circuits: 2,
            row,
            end: CoilEnd::Bottom,
        };
        let mut layout = CircuitLayout::parallel(&g, 4).unwrap();
        layout.reserve_subcooling(&g, spec).unwrap();
        layout.reverse_flow();
        assert_eq!(layout.subcooling(&g), Some(spec));
        let subcooling: Vec<usize> = (0..layout.branches.len())
            .filter(|&i| layout.branches[i].subcooling)
            .collect();
        assert_eq!(subcooling.len(), 2);
        let mut project = base.clone();
        project.circuit_layout = Some(layout.clone());
        project.validate_rating().unwrap();
        let r = solve(&project);
        let c = r.circuits.as_ref().unwrap();
        let header = c.liquid_header.expect("liquid header");
        assert_eq!(header.subcooling_row, row.index(g.rows));
        if row == SubcoolingRow::AirOutlet {
            assert_eq!(header.main_stage_ratings, 1);
        } else {
            assert!(header.main_stage_ratings >= 2);
        }
        assert_eq!(c.branches.len(), layout.branches.len());
        let supply = project.fluid.mass_flow_kg_s.0;
        let main: f64 = c
            .branches
            .iter()
            .filter(|b| !b.subcooling)
            .map(|b| b.mass_flow_kg_s)
            .sum();
        let sub: f64 = c
            .branches
            .iter()
            .filter(|b| b.subcooling)
            .map(|b| b.mass_flow_kg_s)
            .sum();
        assert!((main / supply - 1.0).abs() < 1e-12, "{main}");
        assert!((sub / supply - 1.0).abs() < 1e-12, "{sub}");
        for (index, branch) in c.branches.iter().enumerate() {
            assert_eq!(branch.circuit_index as usize, index);
            assert_eq!(branch.subcooling, subcooling.contains(&index));
        }
        // The subcooling circuits cool the liquid further.
        assert!(r.fluid_out.enthalpy_j_kg.0 < header.fluid.enthalpy_j_kg.0);
        assert!(r.relative_energy_residual.unwrap().abs() < 1e-6);
        let branch_heat = c.branches.iter().map(|b| b.heat_to_air_w).sum::<f64>();
        assert!(
            (branch_heat / r.heat_to_air_w - 1.0).abs() < 1e-6,
            "{branch_heat}"
        );
        // The same tubes as the plain four circuits: the duty is comparable.
        let change = r.heat_to_air_w / plain.heat_to_air_w - 1.0;
        assert!(change.abs() < 0.1, "{row:?}: {change}");
        assert!(
            r.warnings
                .iter()
                .any(|w| w.starts_with("Subcooling circuits"))
        );
    }
}

/// The bundled grooved R410A condenser with `main` circuits against the air
/// and `sub` subcooling hairpins at the bottom of the air inlet row.
fn inlet_row_subcooling(rows: u32, tubes: u32, main: usize, sub: usize) -> Project {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/grooved-r410a-condenser.thermocoil.json"
    ))
    .unwrap();
    project.setup.applicability = Applicability::Extended;
    project.geometry.rows = rows;
    project.geometry.tubes_per_row = tubes;
    let g = &project.geometry;
    let mut layout = CircuitLayout::parallel(g, main).unwrap();
    layout
        .reserve_subcooling(
            g,
            Subcooling {
                circuits: sub,
                row: SubcoolingRow::AirInlet,
                end: CoilEnd::Bottom,
            },
        )
        .unwrap();
    layout.reverse_flow();
    project.circuit_layout = Some(layout);
    project
}

#[test]
fn illustrative_slowly_settling_liquid_headers_are_rated() {
    // Two coils that need more than eight ratings of the other circuits: a
    // two-row coil, and a small three-row coil in slow air, whose rounds hand
    // back most of the last change.
    let mut ordinary = inlet_row_subcooling(2, 24, 6, 3);
    ordinary.fluid.mass_flow_kg_s = MassFlowKgS(0.03);
    ordinary.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.8);
    ordinary.setup.segments_per_leg = 6;
    let mut slow = inlet_row_subcooling(3, 8, 1, 3);
    slow.geometry.finned_length_m = LengthM(1.2);
    slow.fluid.mass_flow_kg_s = MassFlowKgS(0.007566);
    slow.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.11217);
    slow.setup.segments_per_leg = 3;
    for project in [ordinary, slow] {
        let r = solve(&project);
        let c = r.circuits.as_ref().unwrap();
        let header = c.liquid_header.expect("liquid header");
        assert!(header.main_stage_ratings > 8, "{header:?}");
        assert!(r.relative_energy_residual.unwrap().abs() < 2e-6);
        // The liquid feeding the subcooling circuits is the liquid that the
        // other circuits deliver: their heat takes the inlet to that state.
        let supply = project.fluid.mass_flow_kg_s.0;
        let main_heat: f64 = c
            .branches
            .iter()
            .filter(|b| !b.subcooling)
            .map(|b| b.heat_to_air_w)
            .sum();
        let lost = supply * (r.fluid_in.enthalpy_j_kg.0 - header.fluid.enthalpy_j_kg.0);
        assert!(
            (main_heat - lost).abs() < 3e-6 * r.heat_to_air_w,
            "{main_heat} {lost}"
        );
    }
}

#[test]
fn analytical_subcooling_circuits_stay_in_an_outer_row() {
    let project = Project::illustrative_condenser();
    let g = &project.geometry;
    let mut layout = CircuitLayout::parallel(g, 4).unwrap();
    layout
        .reserve_subcooling(
            g,
            Subcooling {
                circuits: 1,
                row: SubcoolingRow::AirInlet,
                end: CoilEnd::Top,
            },
        )
        .unwrap();
    // Moved into the middle row, the subcooling hairpin is refused.
    let mut middle = layout.clone();
    for pass in &mut middle.branches.last_mut().unwrap().passes {
        pass.row = 1;
    }
    assert!(middle.validate(g).is_err());
    // Subcooling circuits do not join at Y-joints.
    let last = layout.branches.len() - 1;
    assert!(
        layout
            .clone()
            .join_y(g, last - 1, last, YJoin::Outlet)
            .is_err()
    );
    // Reversing a plain circuit swaps its inlet and outlet.
    let before = layout.branches[0].clone();
    layout.reverse_circuit(g, 0).unwrap();
    let after = &layout.branches[0];
    assert_eq!(
        after.passes.first().unwrap().position,
        before.passes.last().unwrap().position
    );
    assert_eq!(
        after.passes.first().unwrap().row,
        before.passes.last().unwrap().row
    );
    layout.validate(g).unwrap();
}

#[test]
fn analytical_reversing_a_y_joined_circuit_mirrors_its_rows() {
    // A pair joined after row 2 enters in row 3 and leaves in row 1;
    // reversed, it enters in row 1 and leaves in row 3, joint unchanged.
    let project = four_counterflow_circuits();
    let g = &project.geometry;
    let mut layout = project.circuit_layout.clone().unwrap();
    layout.join_pairs(g, YJoin::AfterRow(1)).unwrap();
    let before = layout.branches[0].clone();
    layout.reverse_circuit(g, 0).unwrap();
    let after = &layout.branches[0];
    let last = g.rows - 1;
    for (a, b) in before.passes.iter().zip(&after.passes) {
        assert_eq!(
            (b.row, b.position, b.reverse_axial),
            (last - a.row, a.position, a.reverse_axial)
        );
    }
    assert_eq!(
        after.second_inlet.as_ref().unwrap().joins_at_pass,
        before.second_inlet.as_ref().unwrap().joins_at_pass
    );
    layout.validate(g).unwrap();
}

#[test]
fn analytical_last_hairpins_move_and_tidy_into_a_serpentine() {
    // As on a coil whose circuit next to a full one was left with one hairpin
    // in rows 2 and 3 and two one-hairpin circuits beside it: moving those
    // hairpins in, tidying and reversing gives the same pattern as its
    // neighbour, entering in row 3 at its lowest tube and leaving in row 2.
    let project = Project::illustrative_condenser();
    let g = &project.geometry;
    let at = |row: u32, position: u32, reverse_axial: bool| TubePass {
        row,
        position,
        reverse_axial,
    };
    let path = |tubes: &[(u32, u32)]| -> Vec<TubePass> {
        tubes
            .iter()
            .enumerate()
            .map(|(i, &(row, position))| at(row, position, i % 2 == 1))
            .collect()
    };
    let mut branches = vec![
        Circuit::single(
            0.0,
            path(&[
                (2, 0),
                (2, 1),
                (2, 2),
                (2, 3),
                (1, 3),
                (1, 2),
                (1, 1),
                (1, 0),
            ]),
        ),
        Circuit::single(0.0, path(&[(1, 4), (1, 5), (2, 5), (2, 4)])),
        Circuit::single(0.0, path(&[(2, 6), (2, 7)])),
        Circuit::single(0.0, path(&[(1, 7), (1, 6)])),
    ];
    for k in 0..4 {
        branches.push(Circuit::single(0.0, path(&[(0, 2 * k), (0, 2 * k + 1)])));
    }
    let mut layout = CircuitLayout { branches };
    layout.validate(g).unwrap();
    // The last hairpin of circuits 3 and then 4, renumbered 3, moves into 2.
    assert_eq!(layout.move_hairpin(g, 2, false, 0, Some(1)).unwrap(), 1);
    assert_eq!(layout.branches.len(), 7);
    assert_eq!(layout.move_hairpin(g, 2, false, 0, Some(1)).unwrap(), 1);
    assert_eq!(layout.branches.len(), 6);
    layout.tidy_circuit(g, 1).unwrap();
    layout.reverse_circuit(g, 1).unwrap();
    assert_eq!(
        layout.branches[1].passes,
        path(&[
            (2, 4),
            (2, 5),
            (2, 6),
            (2, 7),
            (1, 7),
            (1, 6),
            (1, 5),
            (1, 4)
        ])
    );
    // A circuit cannot receive its own hairpin; the layout is unchanged.
    let before = layout.clone();
    assert!(layout.move_hairpin(g, 1, false, 0, Some(1)).is_err());
    assert_eq!(layout, before);
    // Path 2 of a Y-joint losing its only hairpin leaves a plain circuit.
    let mut joined = four_counterflow_circuits().circuit_layout.unwrap();
    joined.join_y(g, 0, 1, YJoin::Outlet).unwrap();
    let paths = joined.branches.len();
    let only = joined.branches[0]
        .second_inlet
        .as_ref()
        .unwrap()
        .passes
        .len();
    let mut taken = 0;
    while joined.branches[0].second_inlet.is_some() {
        joined.move_hairpin(g, 0, true, 0, None).unwrap();
        taken += 1;
    }
    assert_eq!(taken, only / 2);
    assert_eq!(joined.branches.len(), paths + taken);
    joined.validate(g).unwrap();
}
