//! Parallel circuits for refrigerant, evaporator and wet-coil ratings.
//!
//! Every case here is illustrative: it checks conservation, the pressure
//! balance between circuits and the extrapolation record against the solver's
//! own equations. None is compared with measured coil data.

use thermocoil_core::{
    circuit::{CircuitLayout, MAX_CIRCUITS},
    model::{Applicability, CondenserFluid, Phase, Project},
    units::{LengthM, MassFlowKgS},
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{Rating, rate};

fn solve(project: &Project) -> thermocoil_core::Result<Rating> {
    let p = providers_for(project, None).unwrap();
    rate(project, p.fluid.as_ref(), p.air.as_ref(), None)
}

fn with_circuits(mut project: Project, count: usize) -> Project {
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, count).unwrap());
    project
}

/// Checks the split, the common outlet pressure and the branch sums.
fn assert_balanced(project: &Project, r: &Rating, count: usize) {
    let c = r.circuits.as_ref().expect("circuit rating");
    assert_eq!(c.branches.len(), count);
    let total = project.fluid.mass_flow_kg_s.0;
    let split: f64 = c.branches.iter().map(|b| b.mass_flow_kg_s).sum();
    assert!((split - total).abs() < 1e-12, "split {split} vs {total}");
    assert!(c.branches.iter().all(|b| b.mass_flow_kg_s > 0.0));
    assert!(
        c.outlet_pressure_spread_pa < 0.1,
        "{}",
        c.outlet_pressure_spread_pa
    );
    let branch_heat: f64 = c.branches.iter().map(|b| b.heat_to_air_w).sum();
    assert!((branch_heat - r.heat_to_air_w).abs() < 1e-6 * r.heat_to_air_w.abs().max(1.0));
    assert!(
        r.energy_residual_w.abs() < 1e-3 * r.heat_to_air_w.abs().max(1.0),
        "energy residual {} W",
        r.energy_residual_w
    );
}

#[test]
fn illustrative_one_generated_circuit_matches_the_serial_condenser() {
    let serial = Project::illustrative_refrigerant_condenser(CondenserFluid::R410a);
    let one = with_circuits(serial.clone(), 1);
    let a = solve(&serial).unwrap();
    let b = solve(&one).unwrap();
    let relative = (a.heat_to_air_w - b.heat_to_air_w).abs() / a.heat_to_air_w.abs();
    assert!(
        relative < 1e-6,
        "serial {} W, one circuit {} W",
        a.heat_to_air_w,
        b.heat_to_air_w
    );
    assert!(
        (a.total_fluid_pressure_loss_pa - b.total_fluid_pressure_loss_pa).abs() < 1.0,
        "serial {} Pa, one circuit {} Pa",
        a.total_fluid_pressure_loss_pa,
        b.total_fluid_pressure_loss_pa
    );
    assert_eq!(a.fluid_out.phase, b.fluid_out.phase);
}

/// The serial R410A condenser repeated `count` times over the coil height.
fn repeated_condenser(count: usize) -> Project {
    let mut project = Project::illustrative_refrigerant_condenser(CondenserFluid::R410a);
    project.geometry.tubes_per_row *= count as u32;
    project.fluid.mass_flow_kg_s.0 *= count as f64;
    project.air.dry_air_mass_flow_kg_s.0 *= count as f64;
    with_circuits(project, count)
}

#[test]
fn analytical_repeated_circuits_each_rate_as_the_single_coil() {
    let single = solve(&Project::illustrative_refrigerant_condenser(
        CondenserFluid::R410a,
    ))
    .unwrap();
    for count in [18, 27, MAX_CIRCUITS] {
        let project = repeated_condenser(count);
        let r = solve(&project).unwrap();
        assert_balanced(&project, &r, count);
        let heat = r.heat_to_air_w / count as f64;
        assert!(
            (heat / single.heat_to_air_w - 1.0).abs() < 1e-6,
            "{count} circuits: {heat} W each, {} W alone",
            single.heat_to_air_w
        );
        assert!((r.total_fluid_pressure_loss_pa - single.total_fluid_pressure_loss_pa).abs() < 1.0);
    }
}

#[test]
fn illustrative_many_unequal_circuits_balance() {
    let mut project = repeated_condenser(27);
    let branches = &mut project.circuit_layout.as_mut().unwrap().branches;
    for (index, circuit) in branches.iter_mut().enumerate() {
        circuit.inlet_loss_k = (index % 5) as f64;
    }
    let r = solve(&project).unwrap();
    assert_balanced(&project, &r, 27);
    let branches = &r.circuits.as_ref().unwrap().branches;
    // A larger inlet loss leaves a circuit less of the header flow.
    for pair in branches[..5].windows(2) {
        assert!(pair[0].mass_flow_kg_s > pair[1].mass_flow_kg_s);
    }
}

#[test]
fn analytical_circuit_count_is_limited() {
    let mut geometry = Project::illustrative().geometry;
    geometry.tubes_per_row = 2 * (MAX_CIRCUITS as u32 + 1);
    let layout = CircuitLayout::parallel(&geometry, MAX_CIRCUITS).unwrap();
    layout.validate(&geometry).unwrap();
    let error = CircuitLayout::parallel(&geometry, MAX_CIRCUITS + 1).unwrap_err();
    assert!(error.to_string().contains("1–64 circuits"), "{error}");
}

#[test]
fn illustrative_balancing_trials_report_progress_before_the_recorded_sweep() {
    use std::{
        cell::{Cell, RefCell},
        sync::atomic::AtomicBool,
    };
    use thermocoil_solver::{Control, Progress};
    let mut project = with_circuits(
        Project::illustrative_refrigerant_condenser(CondenserFluid::R410a),
        3,
    );
    project.fluid.mass_flow_kg_s.0 *= 3.0;
    let p = providers_for(&project, None).unwrap();
    let cancelled = AtomicBool::new(false);
    let samples = RefCell::new(Vec::<Progress>::new());
    let last_trial = Cell::new(0);
    let r = rate(
        &project,
        p.fluid.as_ref(),
        p.air.as_ref(),
        Some(Control {
            cancelled: &cancelled,
            progress: &|sample| {
                assert!(sample.complete <= sample.total);
                // Trials count up; the recorded sweep (trial 0) comes last.
                assert!(sample.trial == 0 || sample.trial >= last_trial.get());
                last_trial.set(sample.trial);
                samples.borrow_mut().push(sample);
            },
        }),
    )
    .unwrap();
    assert_balanced(&project, &r, 3);
    // The opening sample announces the rating before any trial runs.
    let samples = samples.into_inner();
    assert_eq!((samples[0].complete, samples[0].trial), (0, 0));
    let samples = &samples[1..];
    let first_recorded = samples.iter().position(|s| s.trial == 0).unwrap();
    assert!(first_recorded > 0, "balancing reported no progress");
    assert!(samples[first_recorded..].iter().all(|s| s.trial == 0));
    let last = samples.last().unwrap();
    assert_eq!(last.complete, last.total);
}

#[test]
fn illustrative_circuit_groups_rate_identically_on_one_thread_and_many() {
    // Air-independent circuit groups run on every core unless the rating is
    // itself inside a parallel worker. Both must give the same report, bit for bit.
    for counterflow in [false, true] {
        let mut project = with_circuits(
            Project::illustrative_refrigerant_condenser(CondenserFluid::R410a),
            3,
        );
        project.fluid.mass_flow_kg_s.0 *= 3.0;
        if counterflow {
            // Entering at the warm air-leaving row needs a finer mesh here.
            project.setup.segments_per_leg *= 2;
            for circuit in &mut project.circuit_layout.as_mut().unwrap().branches {
                circuit.passes.reverse();
                for pass in &mut circuit.passes {
                    pass.reverse_axial = !pass.reverse_axial;
                }
            }
        }
        let report = |r: Rating| serde_json::to_string(&r).unwrap();
        let parallel = report(solve(&project).unwrap());
        let serial = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| report(solve(&project).unwrap()));
        assert!(
            parallel == serial,
            "counterflow {counterflow}: reports differ"
        );
        if counterflow {
            assert!(parallel.contains("\"air_coupling\""));
        }
    }
}

#[test]
fn illustrative_parallel_condensers_share_the_outlet_pressure_and_conserve_energy() {
    for fluid in [
        CondenserFluid::R134a,
        CondenserFluid::R32,
        CondenserFluid::R410a,
    ] {
        let base = Project::illustrative_refrigerant_condenser(fluid);
        for count in [2, 3] {
            let mut project = with_circuits(base.clone(), count);
            // Keep the per-circuit mass flux near the serial value.
            project.fluid.mass_flow_kg_s.0 *= count as f64;
            let r = solve(&project).unwrap_or_else(|e| panic!("{fluid:?} ×{count}: {e}"));
            assert_balanced(&project, &r, count);
            assert_eq!(r.fluid_in.phase, Phase::Gas);
            let condensed = r.refrigerant_condensed_kg_s.unwrap();
            assert!(condensed > 0.0 && condensed <= project.fluid.mass_flow_kg_s.0 + 1e-12);
            assert!(
                r.condenser_boundaries
                    .iter()
                    .all(|b| b.circuit_index.is_some_and(|i| (i as usize) < count))
            );
            assert!(r.warnings.iter().any(|w| w.contains("distributor")));
        }
    }
}

#[test]
fn illustrative_small_bore_high_flux_r410a_runs_extended_and_lists_extrapolations() {
    let mut project = Project::illustrative_refrigerant_condenser(CondenserFluid::R410a);
    let d = 0.0072;
    project.geometry.inside_diameter_m = LengthM(d);
    project.geometry.outside_diameter_m = LengthM(d + 0.0008);
    // One hairpin per circuit.
    let count = project.geometry.tubes_per_row as usize / 2;
    // 4249 kg/(m²·s) through one serial tube.
    project.fluid.mass_flow_kg_s = MassFlowKgS(4249.0 * std::f64::consts::FRAC_PI_4 * d * d);
    let project = with_circuits(project, count);
    let r = solve(&project).unwrap();
    assert_balanced(&project, &r, count);
    assert!(
        r.extrapolations.iter().any(|e| e.correlation
            == thermocoil_core::correlation::SHAH_CONDENSATION
            && e.quantity == "inside diameter"),
        "{:?}",
        r.extrapolations
    );
    assert!(r.warnings.iter().any(|w| w.contains("unvalidated")));
    let mut published = project;
    published.setup.applicability = Applicability::Published;
    assert!(matches!(
        solve(&published),
        Err(thermocoil_core::Error::Unsupported(_))
    ));
}

#[test]
fn illustrative_parallel_r134a_evaporator_reaches_one_outlet_pressure() {
    let base = Project::illustrative_evaporator();
    let mut project = with_circuits(base, 2);
    project.fluid.mass_flow_kg_s.0 *= 2.0;
    let r = solve(&project).unwrap();
    assert_balanced(&project, &r, 2);
    let evaporated = r.refrigerant_evaporated_kg_s.unwrap();
    assert!(evaporated > 0.0 && evaporated <= project.fluid.mass_flow_kg_s.0 + 1e-12);
    assert!(r.heat_to_air_w < 0.0);
}

#[test]
fn illustrative_parallel_wet_coil_closes_the_moisture_balance() {
    let base = Project::illustrative_wet_chilled_water();
    let project = with_circuits(base, 2);
    let r = solve(&project).unwrap();
    assert_balanced(&project, &r, 2);
    let airside = r.airside_condensation.as_ref().unwrap();
    let removed = project.air.dry_air_mass_flow_kg_s.0
        * (r.air_in.humidity_ratio_kg_kgda - r.air_out.humidity_ratio_kg_kgda);
    assert!((removed - airside.transfer.condensate_kg_s).abs() < 1e-12);
    assert!(airside.transfer.condensate_kg_s > 0.0);
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_parallel_full_path_evaporators_balance_dry_and_wet() {
    let native = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let provider = thermocoil_properties::CoolProp::open(std::path::Path::new(&native)).unwrap();
    for fluid in [CondenserFluid::R32, CondenserFluid::R410a] {
        for wet in [false, true] {
            let mut serial = Project::illustrative_full_evaporator(fluid);
            serial.setup.dehumidifying = wet;
            if wet {
                serial.air.humidity = thermocoil_core::model::HumidityInput::RelativeHumidity(0.28);
            }
            // The serial path folded into one hairpin of the same tube length.
            serial.geometry.tubes_per_row = 2;
            serial.geometry.finned_length_m.0 /= 2.0;
            let air = thermocoil_properties::IdealMoistAir;
            let single = rate(&serial, &provider, &air, None).unwrap();
            // Two identical hairpins side by side, each with the serial
            // refrigerant and air flow, so each circuit must reproduce it.
            let mut project = serial.clone();
            project.geometry.tubes_per_row = 4;
            project.fluid.mass_flow_kg_s.0 *= 2.0;
            project.air.dry_air_mass_flow_kg_s.0 *= 2.0;
            let project = with_circuits(project, 2);
            let r = rate(&project, &provider, &air, None)
                .unwrap_or_else(|e| panic!("{fluid:?} wet={wet}: {e}"));
            assert_balanced(&project, &r, 2);
            for branch in &r.circuits.as_ref().unwrap().branches {
                let relative = (branch.heat_to_air_w - single.heat_to_air_w).abs()
                    / single.heat_to_air_w.abs();
                assert!(
                    relative < 1e-4,
                    "{fluid:?} wet={wet}: branch {} W, serial {} W",
                    branch.heat_to_air_w,
                    single.heat_to_air_w
                );
                assert!(
                    (branch.fluid_out_superheat_k.unwrap() - single.fluid_out_superheat_k.unwrap())
                        .abs()
                        < 0.01
                );
            }
            let evaporated = r.refrigerant_evaporated_kg_s.unwrap();
            assert!((evaporated - project.fluid.mass_flow_kg_s.0).abs() < 1e-12);
            if wet {
                let airside = r.airside_condensation.as_ref().unwrap();
                assert!(airside.transfer.condensate_kg_s > 0.0);
                assert!(airside.moisture_residual_kg_s.abs() < 1e-12);
            }
        }
    }
}
