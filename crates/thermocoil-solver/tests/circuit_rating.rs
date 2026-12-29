use thermocoil_core::{
    Error, Result,
    circuit::{AirFaceMap, Circuit, CircuitLayout, FaceTile, TubePass},
    model::{
        AirProperties, FluidBackend, FluidInput, FluidProperties, FluidState, HumidityInput, Phase,
        Project, Transport,
    },
    units::{EnthalpyJKg, MassFlowKgS, TemperatureK},
};
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::rate;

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

#[test]
fn analytical_parallel_laminar_paths_match_hagen_poiseuille() {
    // Constant properties define an analytical comparison, with neither fittings nor heat duty.
    let mut project = Project::illustrative();
    project.geometry.rows = 1;
    project.geometry.tubes_per_row = 12;
    project.fluid.mass_flow_kg_s = MassFlowKgS(0.016);
    project.setup.bend_loss_k = 0.0;
    project.setup.segments_per_leg = 4;
    if let FluidInput::Pt { temperature_k, .. } = &mut project.fluid.state {
        *temperature_k = project.air.dry_bulb_k;
    }
    // One, two and three hairpins: two, four and six legs.
    project.circuit_layout = Some(CircuitLayout {
        branches: [(0, 2), (2, 6), (6, 12)]
            .into_iter()
            .map(|(first, end)| {
                Circuit::single(
                    0.0,
                    (first..end)
                        .enumerate()
                        .map(|(i, position)| TubePass {
                            row: 0,
                            position,
                            reverse_axial: i % 2 != 0,
                        })
                        .collect(),
                )
            })
            .collect(),
    });
    let r = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
    let c = r.circuits.unwrap();
    let expected_first = 0.016 * 6.0 / 11.0;
    for (index, branch) in c.branches.iter().enumerate() {
        assert!((branch.mass_flow_kg_s - expected_first / (index + 1) as f64).abs() < 5e-7);
    }
    let expected_drop = 128.0 * 0.001 * 2.0 * project.geometry.finned_length_m.0 * expected_first
        / (1000.0 * std::f64::consts::PI * project.geometry.inside_diameter_m.0.powi(4));
    assert!((r.total_fluid_pressure_loss_pa - expected_drop).abs() < 0.01);
    assert!(c.outlet_pressure_spread_pa < 0.01);
    assert!(r.heat_to_air_w.abs() < 1e-9);
}

#[test]
fn analytical_two_row_cross_counterflow_matches_the_coupled_cell_equations() {
    use std::f64::consts::PI;

    let mut p = Project::illustrative();
    p.geometry.rows = 2;
    p.geometry.tubes_per_row = 2;
    p.geometry.fin = None;
    p.setup.segments_per_leg = 1;
    p.setup.bend_loss_k = 0.0;
    p.fluid.mass_flow_kg_s = MassFlowKgS(0.013);
    p.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.07);
    p.air.humidity = HumidityInput::HumidityRatio(0.0);
    // One hairpin per row, entered in the downstream row:
    // row 2 tube 1, row 2 tube 2, then a U-joint to row 1 tube 2, row 1 tube 1.
    let mut layout = CircuitLayout::parallel(&p.geometry, 1).unwrap();
    let passes = &mut layout.branches[0].passes;
    passes.reverse();
    for pass in passes.iter_mut() {
        pass.reverse_axial = !pass.reverse_axial;
    }
    p.circuit_layout = Some(layout);

    let r = rate(&p, &ConstantWater, &IdealMoistAir, None).unwrap();
    let length = p.geometry.finned_length_m.0;
    let od = p.geometry.outside_diameter_m.0;
    let id = p.geometry.inside_diameter_m.0;
    let outside = 1.0 / (p.setup.air_film_w_m2k * PI * od * length);
    let wall = (od / id).ln() / (2.0 * PI * p.geometry.tube_material.conductivity_w_mk * length);
    let inside = 1.0 / (3.66 * 0.6 * PI * length);
    // Each tube position carries half the air.
    let ca = 0.5 * p.air.dry_air_mass_flow_kg_s.0 * r.air_in.cp_j_kgda_k;
    let cw = p.fluid.mass_flow_kg_s.0 * 4180.0;
    let ntu = 1.0 / ((outside + wall + inside) * ca);
    let ratio = ca / cw;
    let effectiveness =
        1.0 - ((ntu.powf(0.22) / ratio) * ((-ratio * ntu.powf(0.78)).exp() - 1.0)).exp();
    let g = effectiveness * ca;
    // Cell duties q1–q4 in fluid order. Each is g times the difference of
    // its entering fluid and air temperatures: q1 and q2 in the downstream
    // row meet the air that left q4 and q3, which meet the inlet air.
    let dt = r.fluid_in.temperature_k.0 - r.air_in.temperature_k.0;
    let mut q = [0.0_f64; 4];
    for _ in 0..500 {
        q = [
            g * (dt - q[3] / ca),
            g * (dt - q[0] / cw - q[2] / ca),
            g * (dt - (q[0] + q[1]) / cw),
            g * (dt - (q[0] + q[1] + q[2]) / cw),
        ];
    }
    let rows: Vec<u32> = r.segments.iter().map(|s| s.row).collect();
    assert_eq!(rows, [1, 1, 0, 0]);
    for (segment, expected) in r.segments.iter().zip(q) {
        assert!((segment.heat_to_air_w - expected).abs() < 1e-6);
    }
    // Four cells, each within 1e-6 W.
    assert!((r.heat_to_air_w - q.iter().sum::<f64>()).abs() < 4e-6);
    assert!(r.energy_residual_w.abs() < 1e-8);
    let coupling = r.circuits.unwrap().air_coupling.unwrap();
    assert!(coupling.sweeps > 1);
    // The solver accepts 1e-8 J/kg dry air plus four times the cells' heat
    // balance resolution. At 0.035 kg/s per lane, 1e-7 J/kg moves a cell duty
    // by under 1e-8 W, far inside the analytical comparison above.
    assert!(coupling.maximum_interface_residual_j_kgda <= 1e-7);
}

#[test]
fn illustrative_interlaced_circuits_conserve_the_non_aligned_air_map_and_mixing_junction() {
    let mut project = Project::illustrative_balanced_circuits();
    project.setup.segments_per_leg = 7;
    let layout = project.circuit_layout.as_mut().unwrap();
    // Exchange one second-row hairpin between the circuits.
    let (a, b) = layout.branches.split_at_mut(1);
    for pass in 4..6 {
        std::mem::swap(
            &mut a[0].passes[pass].position,
            &mut b[0].passes[pass].position,
        );
    }
    let tiles = (0..9)
        .map(|i| FaceTile {
            mass_flux_weight: 0.5 + 0.2 * f64::from(i),
            dry_bulb_k: Some(TemperatureK::from_celsius(17.0 + f64::from(i))),
            humidity: Some(HumidityInput::RelativeHumidity(0.25 + 0.04 * f64::from(i))),
        })
        .collect();
    project.air_face_map = Some(AirFaceMap {
        x_tiles: 3,
        y_tiles: 3,
        tiles,
    });
    let r = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let c = r.circuits.as_ref().unwrap();
    assert!(c.outlet_pressure_spread_pa < 0.011);
    assert!(c.tube_mass_residual_kg_s.abs() < 1e-13);
    assert!(c.air_mass_residual_kg_s.abs() < 1e-13);
    assert!(c.air_vapor_residual_kg_s.abs() < 1e-13);
    assert!(r.energy_residual_w.abs() < 1e-7);
    assert!(
        (c.branches
            .iter()
            .map(|b| b.mass_flow_kg_s * b.fluid_out.enthalpy_j_kg.0)
            .sum::<f64>()
            / project.fluid.mass_flow_kg_s.0
            - r.fluid_out.enthalpy_j_kg.0)
            .abs()
            < 1e-9
    );
    assert_eq!(r.segments.len(), 24 * 7);
    assert_eq!(r.air_face_lanes.len(), 8 * 7);
    assert!(
        r.segments
            .windows(2)
            .all(|s| s[0].circuit_index != s[1].circuit_index
                || s[0].path_distance_m < s[1].path_distance_m)
    );
    let mut sum = [0.0; 3];
    for tile in &project.air_face_map.as_ref().unwrap().tiles {
        let inlet = IdealMoistAir
            .at_temperature(
                project.air.pressure_pa,
                tile.dry_bulb_k.unwrap(),
                tile.humidity.unwrap(),
            )
            .unwrap();
        sum[0] += tile.mass_flux_weight;
        sum[1] += tile.mass_flux_weight * inlet.enthalpy_j_kgda;
        sum[2] += tile.mass_flux_weight * inlet.humidity_ratio_kg_kgda;
    }
    assert!((r.air_in.enthalpy_j_kgda - sum[1] / sum[0]).abs() < 1e-8);
    assert!((r.air_in.humidity_ratio_kg_kgda - sum[2] / sum[0]).abs() < 1e-14);
    assert!(
        (r.segments.iter().map(|s| s.heat_to_air_w).sum::<f64>() - r.heat_to_air_w).abs() < 1e-8
    );

    let mut reordered = project.clone();
    reordered
        .circuit_layout
        .as_mut()
        .unwrap()
        .branches
        .reverse();
    let alternate = rate(&reordered, &WaterTable, &IdealMoistAir, None).unwrap();
    assert!((r.heat_to_air_w - alternate.heat_to_air_w).abs() < 1e-4);
    assert!(
        (c.branches[0].mass_flow_kg_s - alternate.circuits.unwrap().branches[1].mass_flow_kg_s)
            .abs()
            < 1e-8
    );
}

#[test]
fn illustrative_uniform_face_and_one_circuit_agree_with_the_serial_route() {
    let mut project = Project::illustrative();
    let reference = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    project.air_face_map = Some(AirFaceMap {
        x_tiles: 3,
        y_tiles: 5,
        tiles: vec![FaceTile::default(); 15],
    });
    let network = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    assert!((reference.heat_to_air_w - network.heat_to_air_w).abs() < 4e-4);
    assert!(
        (reference.total_fluid_pressure_loss_pa - network.total_fluid_pressure_loss_pa).abs()
            < 0.01
    );
    assert_eq!(network.circuits.unwrap().branches.len(), 1);
}

#[test]
fn illustrative_rejects_duplicate_missing_and_disconnected_tubes_and_invalid_face_data() {
    let mut project = Project::illustrative_balanced_circuits();
    let original = project.circuit_layout.clone().unwrap();
    for failure in ["duplicate", "exactly once", "axial end", "out-of-bounds"] {
        let mut layout = original.clone();
        let passes = &mut layout.branches[0].passes;
        match failure {
            "duplicate" => passes[1].position = passes[0].position,
            "exactly once" => {
                passes.pop();
            }
            "axial end" => passes[1].reverse_axial = passes[0].reverse_axial,
            _ => passes[1].row = project.geometry.rows,
        }
        project.circuit_layout = Some(layout);
        assert!(
            matches!(project.validate_rating(), Err(Error::Input(message)) if message.contains(failure))
        );
    }
    project.circuit_layout = Some(original);
    project.air_face_map.as_mut().unwrap().tiles[0].mass_flux_weight = 0.0;
    assert!(
        matches!(project.validate_rating(), Err(Error::Input(message)) if message.contains("relative mass flux"))
    );
}

#[test]
fn illustrative_circuit_rejects_a_change_in_air_row_direction_within_a_branch() {
    let mut p = Project::illustrative_balanced_circuits();
    let passes = &mut p.circuit_layout.as_mut().unwrap().branches[0].passes;
    passes.swap(0, 4);
    assert!(
        p.validate_rating()
            .unwrap_err()
            .to_string()
            .contains("one direction")
    );
}
