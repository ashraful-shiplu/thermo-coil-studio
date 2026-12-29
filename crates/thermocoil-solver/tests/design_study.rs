use std::{
    ops::Range,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use thermocoil_core::{
    Error,
    circuit::CircuitLayout,
    model::{FluidBackend, FluidInput, FluidProperties, FluidState, Project},
};
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::{
    rate,
    study::{
        Axis, Constraint, Domain, Goal, Level, Metric, Objective, Sampling, Status, Study,
        StudyControl, StudyReport, StudySpec, Variable, Verification,
    },
};

fn control(cancelled: &AtomicBool, workers: usize) -> StudyControl<'_> {
    StudyControl {
        cancelled,
        workers,
        budget_mib: 32,
        rated: None,
    }
}

#[test]
fn illustrative_parallel_grid_recommends_only_full_solver_feasible_nondominated_candidates() {
    let p = Project::illustrative();
    let s = StudySpec::illustrative();
    let study = Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).unwrap();
    let stop = AtomicBool::new(false);
    let mut one = study.empty_report();
    let mut four = study.empty_report();
    study.run(&mut one, &control(&stop, 1), |_| Ok(())).unwrap();
    study
        .run(&mut four, &control(&stop, 4), |_| Ok(()))
        .unwrap();
    assert_eq!(one, four);
    assert_eq!(four.cases.len(), 20);
    assert!(!four.verified_front.is_empty());
    assert!(four.cases.iter().any(|c| c.status == Status::Infeasible));
    for &id in &four.verified_front {
        let candidate = four.recommended_project(id).unwrap();
        let full = rate(&candidate, &WaterTable, &IdealMoistAir, None).unwrap();
        let v = four.verified.iter().find(|c| c.id == id).unwrap();
        assert_eq!(full.heat_to_air_w, v.rating.as_ref().unwrap().heat_to_air_w);
        assert!(full.heat_to_air_w >= 3400.0 && full.total_fluid_pressure_loss_pa <= 65_000.0);
        assert!(full.energy_residual_w.abs() < 1e-7);
        assert_eq!(candidate.setup.segments_per_leg, 64);
        assert!(!four.verified.iter().any(|other| {
            let Some(a) = other.metric(Metric::TotalCost) else {
                return false;
            };
            let Some(b) = other.metric(Metric::HeatToAirW) else {
                return false;
            };
            let cost = v.metric(Metric::TotalCost).unwrap();
            other.status == Status::Feasible
                && a <= cost
                && b >= full.heat_to_air_w
                && (a < cost || b > full.heat_to_air_w)
        }));
    }
    assert!(four.recommended_project(0).is_err());
}

/// The water table, counting its state solves.
struct Counting(AtomicUsize);

impl FluidProperties for Counting {
    fn provider_id(&self) -> FluidBackend {
        WaterTable.provider_id()
    }
    fn version(&self) -> &str {
        WaterTable.version()
    }
    fn flash(&self, name: &str, input: FluidInput) -> thermocoil_core::Result<FluidState> {
        self.0.fetch_add(1, Ordering::Relaxed);
        WaterTable.flash(name, input)
    }
}

#[test]
fn illustrative_the_open_design_is_rated_once() {
    // A level that repeats the open design takes the baseline result.
    let p = Project::illustrative();
    let mut s = StudySpec::illustrative();
    let now = p.geometry.finned_length_m.0;
    s.objectives.clear();
    s.constraints.clear();
    s.verification = None;
    let stop = AtomicBool::new(false);
    let run = |levels: &[f64]| {
        let mut s = s.clone();
        s.axes = vec![Axis {
            variable: Variable::LengthM,
            domain: Domain::Levels {
                values: levels.iter().copied().map(Level::Number).collect(),
            },
        }];
        let water = Counting(AtomicUsize::new(0));
        let study = Study::prepare(&p, &s, &water, &IdealMoistAir).unwrap();
        let mut report = study.empty_report();
        study
            .run(&mut report, &control(&stop, 2), |_| Ok(()))
            .unwrap();
        (report, water.0.load(Ordering::Relaxed))
    };
    let water = Counting(AtomicUsize::new(0));
    rate(&p, &water, &IdealMoistAir, None).unwrap();
    let one_rating = water.0.load(Ordering::Relaxed);
    let (same, solves) = run(&[now]);
    assert_eq!(solves, one_rating);
    let baseline = same.baseline.as_ref().unwrap();
    assert_eq!((same.cases[0].id, baseline.id), (1, 0));
    assert_eq!(same.cases[0].levels, [Level::Number(now)]);
    assert_eq!(same.cases[0].rating, baseline.rating);
    // Any other design is rated.
    let (both, solves) = run(&[now, 1.1 * now]);
    assert!(solves > one_rating);
    assert_eq!(both.cases[0].rating, baseline.rating);
    assert_ne!(both.cases[1].rating, baseline.rating);
}

#[test]
fn illustrative_seeded_latin_hypercube_round_trips_and_resumes_a_cancelled_batch() {
    let p = Project::illustrative();
    let mut s = StudySpec::illustrative();
    s.sampling = Sampling::LatinHypercube {
        cases: 8,
        seed: 6849,
    };
    s.axes = vec![Axis {
        variable: Variable::LengthM,
        domain: Domain::Continuous {
            min: 0.40,
            max: 0.80,
        },
    }];
    s.constraints.clear();
    s.objectives.clear();
    s.verification = None;
    let stop = AtomicBool::new(false);
    let stop_copy = &stop;
    let study = Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).unwrap();
    let mut partial = study.empty_report();
    let cancel = study.run(&mut partial, &control(&stop, 2), |r| {
        if r.cases.len() == 2 {
            stop_copy.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    });
    assert!(matches!(cancel, Err(Error::Cancelled)));
    // Designs that finish while the stop takes effect are kept too.
    assert!(
        (2..8).contains(&partial.cases.len()),
        "{}",
        partial.cases.len()
    );
    assert!(!partial.complete);
    let encoded = serde_json::to_vec(&partial).unwrap();
    let mut resumed = serde_json::from_slice(&encoded).unwrap();
    stop.store(false, std::sync::atomic::Ordering::Relaxed);
    study
        .run(&mut resumed, &control(&stop, 3), |_| Ok(()))
        .unwrap();
    let mut fresh = study.empty_report();
    study
        .run(&mut fresh, &control(&stop, 1), |_| Ok(()))
        .unwrap();
    assert_eq!(resumed, fresh);
    let mut strata: Vec<_> = fresh
        .cases
        .iter()
        .map(|c| {
            let Level::Number(n) = c.levels[0] else {
                unreachable!()
            };
            ((n - 0.40) / 0.40 * 8.0).floor() as usize
        })
        .collect();
    strata.sort_unstable();
    assert_eq!(strata, (0..8).collect::<Vec<_>>());
    let mut altered = fresh;
    altered.fluid_provider_version.push('x');
    assert!(
        study
            .run(&mut altered, &control(&stop, 1), |_| Ok(()))
            .is_err()
    );
}

#[test]
fn analytical_stock_cost_sensitivity_matches_the_closed_form_bare_tube_result() {
    let mut p = Project::illustrative();
    p.geometry.fin = None;
    let g = &p.geometry;
    let kg_per_m =
        f64::from(g.rows * g.tubes_per_row) * g.tube_material.density_kg_m3 * std::f64::consts::PI
            / 4.0
            * (g.outside_diameter_m.0 - g.inside_diameter_m.0)
            * (g.outside_diameter_m.0 + g.inside_diameter_m.0);
    let mut s = StudySpec::illustrative();
    s.sampling = Sampling::LocalSensitivity;
    s.axes = vec![Axis {
        variable: Variable::LengthM,
        domain: Domain::Levels {
            values: vec![0.54.into(), 0.66.into()],
        },
    }];
    s.constraints.clear();
    s.objectives = vec![Objective {
        metric: Metric::TotalCost,
        goal: Goal::Minimize,
    }];
    let stop = AtomicBool::new(false);
    let study = Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).unwrap();
    let mut report = study.empty_report();
    study
        .run(&mut report, &control(&stop, 2), |_| Ok(()))
        .unwrap();
    let c = report.baseline.as_ref().unwrap().cost.as_ref().unwrap();
    let expected_derivative = 11.0 * kg_per_m / 0.95;
    assert!((c.total - expected_derivative * 0.6 - (6.0 + 23.0 * 0.33)).abs() < 1e-10);
    assert!(
        (report.sensitivity[0].derivative_per_si_unit.unwrap() - expected_derivative).abs() < 1e-10
    );
    assert_eq!(
        report
            .baseline
            .as_ref()
            .unwrap()
            .fabrication
            .unwrap()
            .minimum_return_radius_m,
        Some(0.011)
    );
}

#[test]
fn illustrative_inapplicable_metrics_and_manufacturing_rejections_cannot_be_recommended() {
    let p = Project::illustrative();
    let mut s = StudySpec::illustrative();
    s.axes.truncate(1);
    s.manufacturing.max_length_m = Some(0.56);
    s.constraints = vec![Constraint {
        metric: Metric::AirPressureLossPa,
        min: None,
        max: Some(100.0),
    }];
    let study = Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).unwrap();
    let mut report = study.empty_report();
    study
        .run(
            &mut report,
            &control(&AtomicBool::new(false), 2),
            |_| Ok(()),
        )
        .unwrap();
    assert!(
        report.cases[..2]
            .iter()
            .all(|c| c.rating.is_some() && c.status == Status::Infeasible)
    );
    assert!(
        report.cases[2..]
            .iter()
            .all(|c| c.rating.is_none() && c.status == Status::Infeasible)
    );
    assert!(report.verified_front.is_empty());
}

/// A measured fin pack, staggered rows and parallel circuits follow the
/// varied tube counts, also on a coil with slit fins and volumetric airflow.
#[test]
fn illustrative_rows_and_circuits_rebuild_the_bank_of_a_slit_fin_coil() {
    use thermocoil_core::{
        circuit::CircuitLayout,
        geometry::{FinSlits, RoundEnvelope},
        model::AirsideModel,
        units::LengthM,
    };
    let mut p = Project::illustrative_predicted_airside(false);
    p.setup.airside_model = AirsideModel::NasutaSlitDry;
    p.setup.segments_per_leg = 4;
    p.air.volume_flow_m3_s = Some(0.16);
    let g = &mut p.geometry;
    g.fin.as_mut().unwrap().slit = Some(FinSlits {
        height_m: LengthM(0.0009),
        count_per_row: 5,
        width_m: None,
        both_sides: false,
    });
    let (height, depth) = g.envelope_dimensions();
    g.envelope = Some(RoundEnvelope {
        height_m: LengthM(height + 0.01),
        depth_m: LengthM(depth),
    });
    p.circuit_layout = Some(CircuitLayout::parallel(&p.geometry, 2).unwrap());
    let rows = f64::from(p.geometry.rows);
    let levels = |variable, values: &[f64]| Axis {
        variable,
        domain: Domain::Levels {
            values: values.iter().copied().map(Level::Number).collect(),
        },
    };
    let mut s = StudySpec {
        sampling: Sampling::Factorial,
        axes: vec![
            levels(Variable::Rows, &[rows - 1.0, rows]),
            levels(Variable::SlitHeightM, &[0.0006, 0.0009]),
            levels(Variable::AirVolumeFlowM3S, &[0.14, 0.16]),
        ],
        objectives: vec![],
        constraints: vec![],
        manufacturing: Default::default(),
        cost: None,
        verification: None,
        keep_air_film: false,
        notes: String::new(),
    };
    assert_eq!(s.case_count(&p).unwrap(), 8);
    let stop = AtomicBool::new(false);
    let run = |p: &Project, s: &StudySpec| {
        let study = Study::prepare(p, s, &WaterTable, &IdealMoistAir).unwrap();
        let mut report = study.empty_report();
        study
            .run(&mut report, &control(&stop, 2), |_| Ok(()))
            .unwrap();
        report
    };
    let report = run(&p, &s);
    for case in &report.cases {
        assert_eq!(case.status, Status::Feasible, "{:?}", case.reasons);
    }
    let smaller = report.candidate_project(1).unwrap();
    let (h, d) = smaller.geometry.envelope_dimensions();
    assert!((h - height - 0.01).abs() < 1e-12);
    assert!((d - depth + p.geometry.longitudinal_pitch_m.0).abs() < 1e-12);
    let layout = smaller.circuit_layout.as_ref().unwrap();
    assert_eq!(layout.branches.len(), 2);
    layout.validate(&smaller.geometry).unwrap();
    // The unchanged point reproduces the baseline rating.
    let (baseline, last) = (report.baseline.as_ref().unwrap(), &report.cases[7]);
    assert_eq!(
        baseline.metric(Metric::HeatToAirW),
        last.metric(Metric::HeatToAirW)
    );
    assert!(report.candidate_project(9).is_err());
    // More parallel circuits lose less tube-side pressure.
    s.axes = vec![levels(Variable::ParallelCircuits, &[1.0, 2.0, 3.0])];
    let report = run(&p, &s);
    let drops: Vec<f64> = report
        .cases
        .iter()
        .map(|c| c.metric(Metric::FluidPressureLossPa).unwrap())
        .collect();
    assert!(drops[0] > drops[1] && drops[1] > drops[2], "{drops:?}");
    // The two airflow inputs exclude each other.
    s.axes = vec![
        levels(Variable::AirVolumeFlowM3S, &[0.14]),
        levels(Variable::DryAirMassFlowKgS, &[0.14]),
    ];
    assert!(s.case_count(&p).is_err());

    // The slit width varies once the coil has one.
    s.axes = vec![levels(Variable::SlitWidthM, &[0.0012, 0.002])];
    assert!(Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).is_err());
    let slits = p.geometry.fin.as_mut().unwrap().slit.as_mut().unwrap();
    (slits.height_m, slits.width_m) = (LengthM(0.001), Some(LengthM(0.002)));
    p.setup.airside_model = AirsideModel::WangSlitDry;
    let report = run(&p, &s);
    let narrow = report.candidate_project(1).unwrap();
    let slits = narrow.geometry.fin.unwrap().slit.unwrap();
    assert_eq!(slits.width_m, Some(LengthM(0.0012)));
    let loss = |case: usize| report.cases[case].metric(Metric::AirPressureLossPa);
    assert_eq!(
        report
            .baseline
            .as_ref()
            .unwrap()
            .metric(Metric::AirPressureLossPa),
        loss(1)
    );
    assert!(loss(0).is_some() && loss(0) != loss(1));
}

/// NSGA-II (Deb et al., 2002) on the illustrative water coil: length, circuit
/// count and the circuit length ratio, for the least cost and the most heat.
/// No measured data; the test checks the search, not the coil.
#[test]
fn illustrative_genetic_search_improves_on_its_first_generation_and_resumes() {
    use std::sync::atomic::Ordering::Relaxed;
    let p = Project::illustrative();
    let mut s = StudySpec::illustrative();
    s.sampling = Sampling::Nsga2 {
        population: 8,
        generations: 4,
        seed: 21,
    };
    s.axes = vec![
        Axis {
            variable: Variable::LengthM,
            domain: Domain::Continuous {
                min: 0.45,
                max: 0.85,
            },
        },
        Axis {
            variable: Variable::ParallelCircuits,
            domain: Domain::Levels {
                values: [1.0, 2.0, 3.0].map(Level::Number).to_vec(),
            },
        },
        Axis {
            variable: Variable::CircuitLengthRatio,
            domain: Domain::Continuous { min: 0.5, max: 3.0 },
        },
    ];
    assert_eq!(s.case_count(&p).unwrap(), 32);
    let stop = AtomicBool::new(false);
    let study = Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).unwrap();
    let mut fresh = study.empty_report();
    study
        .run(&mut fresh, &control(&stop, 3), |_| Ok(()))
        .unwrap();
    assert!(fresh.complete && fresh.cases.len() == 32);
    assert_eq!(s.generation(8), Some(1));
    assert_eq!(s.generation(9), Some(2));

    // Stopped partway through the second generation, saved and continued.
    let mut partial = study.empty_report();
    let stop_at = &stop;
    let cancel = study.run(&mut partial, &control(&stop, 2), |r| {
        if r.cases.len() >= 10 {
            stop_at.store(true, Relaxed);
        }
        Ok(())
    });
    assert!(matches!(cancel, Err(Error::Cancelled)));
    assert!((10..32).contains(&partial.cases.len()));
    let mut resumed = serde_json::from_slice(&serde_json::to_vec(&partial).unwrap()).unwrap();
    stop.store(false, Relaxed);
    study
        .run(&mut resumed, &control(&stop, 4), |_| Ok(()))
        .unwrap();
    assert_eq!(resumed, fresh);

    // Later generations meet the limits more often and supply the best designs.
    let feasible = |generation: usize| {
        fresh.cases[8 * (generation - 1)..8 * generation]
            .iter()
            .filter(|c| c.status == Status::Feasible)
            .count()
    };
    assert!(
        feasible(4) >= feasible(1),
        "{} {}",
        feasible(1),
        feasible(4)
    );
    assert!(
        fresh
            .verified_front
            .iter()
            .any(|&id| s.generation(id) > Some(1)),
        "{:?}",
        fresh.verified_front
    );
    // Ratios that round to the same whole hairpins are confirmed once.
    let confirmed: Vec<_> = fresh
        .verified
        .iter()
        .map(|v| fresh.candidate_project(v.id).unwrap())
        .collect();
    for (i, a) in confirmed.iter().enumerate() {
        assert!(confirmed[i + 1..].iter().all(|b| a != b));
    }
    // Any design rebuilds from the saved study, its circuits as rated.
    for case in &fresh.cases {
        let design = fresh.candidate_project(case.id).unwrap();
        let (Level::Number(count), Level::Number(ratio)) = (case.levels[1], case.levels[2]) else {
            unreachable!()
        };
        match &design.circuit_layout {
            None => assert_eq!(count, 1.0),
            Some(layout) => {
                assert_eq!(layout.branches.len(), count as usize);
                let expected = thermocoil_core::circuit::CircuitLayout::tapered(
                    &design.geometry,
                    count as usize,
                    ratio,
                )
                .unwrap();
                assert_eq!(*layout, expected);
            }
        }
    }
    // A search needs a goal, an even population and at least two generations.
    let mut wrong = s.clone();
    wrong.objectives.clear();
    wrong.verification = None;
    assert!(wrong.case_count(&p).is_err());
    for (population, generations) in [(7, 4), (2, 4), (8, 1), (200, 30)] {
        wrong = s.clone();
        wrong.sampling = Sampling::Nsga2 {
            population,
            generations,
            seed: 1,
        };
        assert!(wrong.case_count(&p).is_err(), "{population} {generations}");
    }
}

/// The water table, which crashes while armed at pressures within a range.
/// Every design of the studies below has its own inlet pressure, so the range
/// picks one design, some way into its circuits.
struct Crashing {
    pressure_pa: Range<f64>,
    armed: AtomicBool,
}

impl Crashing {
    /// Just below the inlet pressure of one design.
    fn below(inlet_pa: f64, armed: bool) -> Self {
        Self {
            pressure_pa: inlet_pa - 1_000.0..inlet_pa - 1.0,
            armed: AtomicBool::new(armed),
        }
    }
}

impl FluidProperties for Crashing {
    fn provider_id(&self) -> FluidBackend {
        WaterTable.provider_id()
    }
    fn version(&self) -> &str {
        WaterTable.version()
    }
    fn flash(&self, name: &str, input: FluidInput) -> thermocoil_core::Result<FluidState> {
        let state = WaterTable.flash(name, input)?;
        let crash =
            self.armed.load(Ordering::Relaxed) && self.pressure_pa.contains(&state.pressure_pa.0);
        assert!(!crash, "injected crash");
        Ok(state)
    }
}

/// Five water coils of two circuits that differ in inlet pressure. The third
/// is the open design, and all are confirmed on a finer mesh.
fn pressure_sweep() -> (Project, StudySpec) {
    let mut p = Project::illustrative();
    p.circuit_layout = Some(CircuitLayout::parallel(&p.geometry, 2).unwrap());
    let mut s = StudySpec::illustrative();
    s.axes = vec![Axis {
        variable: Variable::FluidInletPressurePa,
        domain: Domain::Levels {
            values: [2.0e5, 2.5e5, 3.0e5, 3.5e5, 4.0e5]
                .map(Level::Number)
                .to_vec(),
        },
    }];
    s.constraints.clear();
    s.verification = Some(Verification {
        segments_per_leg: 32,
        shortlist: 5,
    });
    (p, s)
}

/// Runs a study, and `each` after every design it keeps.
fn finish(
    p: &Project,
    s: &StudySpec,
    water: &Crashing,
    workers: usize,
    mut each: impl FnMut(&StudyReport),
) -> StudyReport {
    let study = Study::prepare(p, s, water, &IdealMoistAir).unwrap();
    let mut report = study.empty_report();
    let stop = AtomicBool::new(false);
    study
        .run(&mut report, &control(&stop, workers), |r| {
            each(r);
            Ok(())
        })
        .unwrap();
    assert!(report.complete);
    report
}

/// Runs `test` on a thread of its own and fails when it takes over a minute:
/// a study that waits for a lost design never ends.
fn within_a_minute(test: impl FnOnce() + Send + 'static) {
    let (done, ended) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        test();
        let _ = done.send(());
    });
    if ended.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout) {
        panic!("the study did not end");
    }
    if let Err(failure) = worker.join() {
        std::panic::resume_unwind(failure);
    }
}

const CRASHED: &str = "Numerical failure: a program error stopped this design: injected crash";

#[test]
fn illustrative_a_design_that_crashes_is_reported_and_the_others_are_rated() {
    within_a_minute(|| {
        let (p, s) = pressure_sweep();
        let clean = finish(&p, &s, &Crashing::below(4.0e5, false), 2, |_| {});
        assert!(clean.cases.iter().all(|c| c.status == Status::Feasible));
        assert_eq!(clean.verified.len(), 5);
        // The design that the study would recommend crashes.
        let best = clean.verified_front[0];
        let Level::Number(inlet_pa) = clean.cases[best - 1].levels[0] else {
            unreachable!()
        };
        assert_ne!(inlet_pa, 3.0e5);
        for workers in [1, 2, 5] {
            let water = Crashing::below(inlet_pa, true);
            let report = finish(&p, &s, &water, workers, |_| {});
            assert_eq!(report.baseline, clean.baseline);
            assert_eq!(report.cases.len(), 5);
            for (case, expected) in report.cases.iter().zip(&clean.cases) {
                if case.id == best {
                    assert_eq!(case.status, Status::Failed);
                    assert_eq!(case.rating, None);
                    assert_eq!(case.reasons, [CRASHED]);
                } else {
                    assert_eq!(case, expected);
                }
            }
            // The other four are confirmed as before, and one is recommended.
            assert_eq!(report.verified.len(), 4);
            for case in &report.verified {
                assert!(clean.verified.contains(case), "{}", case.id);
            }
            assert!(!report.verified_front.is_empty());
            assert!(!report.verified_front.contains(&best));
        }
    });
}

#[test]
fn illustrative_a_crash_of_the_open_design_fails_only_that_design() {
    within_a_minute(|| {
        let (p, s) = pressure_sweep();
        let clean = finish(&p, &s, &Crashing::below(3.0e5, false), 2, |_| {});
        let report = finish(&p, &s, &Crashing::below(3.0e5, true), 2, |_| {});
        // The third design equals the open one and takes its result.
        for case in [report.baseline.as_ref().unwrap(), &report.cases[2]] {
            assert_eq!((case.status, &case.rating), (Status::Failed, &None));
            assert_eq!(case.reasons, [CRASHED]);
        }
        for i in [0, 1, 3, 4] {
            assert_eq!(report.cases[i], clean.cases[i]);
        }
    });
}

#[test]
fn illustrative_a_crash_while_confirming_a_design_fails_only_that_design() {
    within_a_minute(|| {
        let (p, s) = pressure_sweep();
        let clean = finish(&p, &s, &Crashing::below(4.0e5, false), 2, |_| {});
        let best = clean.verified_front[0];
        let Level::Number(inlet_pa) = clean.cases[best - 1].levels[0] else {
            unreachable!()
        };
        // Crashes on the finer mesh only.
        let water = Crashing::below(inlet_pa, false);
        let report = finish(&p, &s, &water, 2, |r| {
            water.armed.store(r.cases.len() == 5, Ordering::Relaxed);
        });
        assert_eq!(report.cases, clean.cases);
        assert_eq!(report.verified.len(), 5);
        for (case, expected) in report.verified.iter().zip(&clean.verified) {
            if case.id == best {
                assert_eq!((case.status, &case.rating), (Status::Failed, &None));
                assert_eq!(case.reasons, [CRASHED]);
            } else {
                assert_eq!(case, expected);
            }
        }
        assert!(!report.verified_front.is_empty());
        assert!(!report.verified_front.contains(&best));
    });
}

#[test]
fn illustrative_a_study_with_a_crash_stops_and_continues() {
    within_a_minute(|| {
        let (p, s) = pressure_sweep();
        let water = Crashing::below(2.5e5, true);
        let whole = finish(&p, &s, &water, 2, |_| {});
        assert_eq!(whole.cases[1].reasons, [CRASHED]);

        // Stopped with the crashed design among the finished ones.
        let study = Study::prepare(&p, &s, &water, &IdealMoistAir).unwrap();
        let (stop, rated) = (AtomicBool::new(false), AtomicUsize::new(0));
        let mut partial = study.empty_report();
        let control = StudyControl {
            rated: Some(&rated),
            ..control(&stop, 1)
        };
        let stopped = study.run(&mut partial, &control, |r| {
            stop.store(r.cases.len() >= 2, Ordering::Relaxed);
            Ok(())
        });
        assert!(matches!(stopped, Err(Error::Cancelled)));
        assert_eq!(partial.cases, whole.cases[..2]);
        // The app shows this count as designs done.
        assert_eq!(rated.load(Ordering::Relaxed), 2);

        // Saved, opened and continued, it ends as the uninterrupted study.
        let mut resumed = serde_json::from_slice(&serde_json::to_vec(&partial).unwrap()).unwrap();
        stop.store(false, Ordering::Relaxed);
        study.run(&mut resumed, &control, |_| Ok(())).unwrap();
        assert_eq!(resumed, whole);
    });
}

/// The caller of a study can end it with an error, for example when it cannot
/// save the study. The designs being rated at that moment finish and are kept.
#[test]
fn illustrative_a_study_that_its_caller_ends_keeps_every_rated_design() {
    within_a_minute(|| {
        let (p, s) = pressure_sweep();
        let study = Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).unwrap();
        let stop = AtomicBool::new(false);
        let mut whole = study.empty_report();
        study
            .run(&mut whole, &control(&stop, 1), |_| Ok(()))
            .unwrap();
        let refuse = || Err(Error::Input("no space left".into()));
        // The least number of designs and of confirmations at which the caller
        // ends the study.
        for (workers, designs, confirmed) in [
            (1, 0, 0),
            (1, 2, 0),
            (2, 2, 0),
            (5, 2, 0),
            (1, 5, 2),
            (2, 5, 2),
            (5, 5, 1),
        ] {
            let rated = AtomicUsize::new(0);
            let control = StudyControl {
                rated: Some(&rated),
                ..control(&stop, workers)
            };
            let mut partial = study.empty_report();
            let ended = study.run(&mut partial, &control, |r| {
                if r.cases.len() >= designs && r.verified.len() >= confirmed {
                    refuse()
                } else {
                    Ok(())
                }
            });
            let tag = format!("{workers} at once, {designs} and {confirmed}");
            let message = ended.unwrap_err().to_string();
            assert_eq!(message, "Invalid input: no space left", "{tag}");
            assert!(partial.ahead.is_empty(), "{tag}");
            let (kept, checked) = (partial.cases.len(), partial.verified.len());
            assert_eq!(kept, rated.load(Ordering::Relaxed), "{tag}");
            assert_eq!(partial.cases, whole.cases[..kept], "{tag}");
            assert_eq!(partial.verified, whole.verified[..checked], "{tag}");
            // All five start at once with as many workers.
            if workers == 5 {
                assert_eq!(if confirmed == 0 { kept } else { checked }, 5, "{tag}");
            }
            // Continued, the study ends as the uninterrupted one.
            study.run(&mut partial, &control, |_| Ok(())).unwrap();
            assert_eq!(partial, whole, "{tag}");
        }

        // A continued study is shown to its caller before a design is rated,
        // so a file that cannot be written is found at once.
        let mut partial = study.empty_report();
        partial.baseline.clone_from(&whole.baseline);
        partial.cases = whole.cases[..2].to_vec();
        let rated = AtomicUsize::new(0);
        let control = StudyControl {
            rated: Some(&rated),
            ..control(&stop, 5)
        };
        assert!(study.run(&mut partial, &control, |_| refuse()).is_err());
        assert_eq!((partial.cases.len(), rated.into_inner()), (2, 0));
    });
}

/// The water table, which holds up one design of the pressure sweep.
struct Holding {
    pressure_pa: Range<f64>,
    held: AtomicBool,
}

impl Holding {
    fn new(inlet_pa: f64, held: bool) -> Self {
        Self {
            pressure_pa: inlet_pa - 1_000.0..inlet_pa - 1.0,
            held: AtomicBool::new(held),
        }
    }
}

impl FluidProperties for Holding {
    fn provider_id(&self) -> FluidBackend {
        WaterTable.provider_id()
    }
    fn version(&self) -> &str {
        WaterTable.version()
    }
    fn flash(&self, name: &str, input: FluidInput) -> thermocoil_core::Result<FluidState> {
        let state = WaterTable.flash(name, input)?;
        let held = self.pressure_pa.contains(&state.pressure_pa.0);
        while held && self.held.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(state)
    }
}

/// A caller that could not save a design tries again while the next one is
/// being rated, however long that takes.
#[test]
fn illustrative_a_slow_design_does_not_keep_the_caller_waiting() {
    within_a_minute(|| {
        let (p, s) = pressure_sweep();
        let clean = finish(&p, &s, &Crashing::below(4.0e5, false), 2, |_| {});
        // The fourth design waits until the caller has seen the third twice.
        let water = Holding::new(3.5e5, true);
        let study = Study::prepare(&p, &s, &water, &IdealMoistAir).unwrap();
        let stop = AtomicBool::new(false);
        let (mut report, mut seen) = (study.empty_report(), 0);
        study
            .run(&mut report, &control(&stop, 1), |r| {
                seen += usize::from(r.cases.len() == 3);
                water.held.store(seen < 2, Ordering::Release);
                Ok(())
            })
            .unwrap();
        assert_eq!(report, clean);
    });
}

/// A stop keeps every design that was rated, also those behind a slower one.
#[test]
fn illustrative_a_stopped_study_keeps_the_designs_behind_a_slower_one() {
    within_a_minute(|| {
        let (p, s) = pressure_sweep();
        let clean = finish(&p, &s, &Crashing::below(4.0e5, false), 2, |_| {});
        let first = clean.verified[0].id;
        let Level::Number(first_pa) = clean.cases[first - 1].levels[0] else {
            unreachable!()
        };
        let saved = |r: &StudyReport| -> StudyReport {
            serde_json::from_slice(&serde_json::to_vec(r).unwrap()).unwrap()
        };

        // The first design is held up while the other four are rated. Then the
        // study is stopped, and only then does the first one go on.
        let water = Holding::new(2.0e5, true);
        let study = Study::prepare(&p, &s, &water, &IdealMoistAir).unwrap();
        let (stop, rated) = (AtomicBool::new(false), AtomicUsize::new(0));
        let five = StudyControl {
            rated: Some(&rated),
            ..control(&stop, 5)
        };
        let mut partial = study.empty_report();
        let stopped = study.run(&mut partial, &five, |r| {
            if r.ahead.len() == 4 {
                stop.store(true, Ordering::Relaxed);
                water.held.store(false, Ordering::Release);
            }
            Ok(())
        });
        assert!(matches!(stopped, Err(Error::Cancelled)));
        assert!(partial.cases.is_empty() && partial.verified.is_empty());
        let mut ids: Vec<_> = partial.designs().map(|c| c.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, [2, 3, 4, 5]);
        assert_eq!(
            (partial.result_count(), rated.load(Ordering::Relaxed)),
            (4, 4)
        );
        // Each of them opens as a project.
        assert_eq!(
            partial.candidate_project(4).unwrap(),
            clean.candidate_project(4).unwrap()
        );
        assert!(partial.candidate_project(1).is_err());
        // A file whose results do not fit their place in the study is refused.
        let refused = |wrong: &StudyReport| {
            let ended = study.run(&mut wrong.clone(), &control(&stop, 5), |_| Ok(()));
            matches!(ended, Err(Error::Input(_)))
        };
        stop.store(false, Ordering::Relaxed);
        let spoiled: [fn(&mut StudyReport, &StudyReport); 6] = [
            |r, _| r.ahead.push(r.ahead[0].clone()),
            |r, _| r.ahead[0].segments_per_leg = 32,
            |r, _| r.ahead[0].levels = vec![Level::Number(9.0e5)],
            |r, _| r.ahead[0].id = 6,
            |r, _| r.baseline = None,
            // The next design in turn does not wait.
            |r, clean| r.ahead.push(clean.cases[0].clone()),
        ];
        for (i, spoil) in spoiled.into_iter().enumerate() {
            let mut wrong = partial.clone();
            spoil(&mut wrong, &clean);
            assert!(refused(&wrong), "{i}");
        }
        let mut wrong = clean.clone();
        wrong.ahead.push(clean.cases[0].clone());
        assert!(refused(&wrong));

        // Only the first design is rated after that. While the designs are
        // confirmed, the first of those is held up in the same way.
        let water = Holding::new(first_pa, false);
        let study = Study::prepare(&p, &s, &water, &IdealMoistAir).unwrap();
        let mut partial = saved(&partial);
        rated.store(0, Ordering::Relaxed);
        let stopped = study.run(&mut partial, &five, |r| {
            if r.cases.len() == 5 && r.ahead.is_empty() {
                water.held.store(true, Ordering::Release);
            } else if r.cases.len() == 5 && r.ahead.len() == 4 {
                stop.store(true, Ordering::Relaxed);
                water.held.store(false, Ordering::Release);
            }
            Ok(())
        });
        assert!(matches!(stopped, Err(Error::Cancelled)));
        assert_eq!(rated.load(Ordering::Relaxed), 1);
        assert_eq!(partial.cases, clean.cases);
        assert!(partial.verified.is_empty());
        assert_eq!((partial.ahead.len(), partial.designs().count()), (4, 5));

        // It ends as the undisturbed study.
        let mut resumed = saved(&partial);
        stop.store(false, Ordering::Relaxed);
        study.run(&mut resumed, &five, |_| Ok(())).unwrap();
        assert_eq!(resumed, clean);
        assert_eq!(rated.load(Ordering::Relaxed), 1);
        // Confirmations with a design missing are refused.
        partial.cases.pop();
        assert!(matches!(
            study.run(&mut partial, &five, |_| Ok(())),
            Err(Error::Input(_))
        ));
    });
}

/// The fourth design needs more memory than the study may use. The three
/// before it are being rated when it is reached.
#[test]
fn illustrative_a_design_beyond_the_memory_limit_costs_no_rated_design() {
    within_a_minute(|| {
        let p = Project::illustrative();
        let mut s = StudySpec::illustrative();
        s.axes = vec![Axis {
            variable: Variable::TubesPerRow,
            domain: Domain::Levels {
                values: [4.0, 8.0, 12.0, 4000.0].map(Level::Number).to_vec(),
            },
        }];
        (s.constraints, s.objectives) = (vec![], vec![]);
        s.verification = None;
        let study = Study::prepare(&p, &s, &WaterTable, &IdealMoistAir).unwrap();
        let stop = AtomicBool::new(false);
        let small = StudyControl {
            budget_mib: 1,
            ..control(&stop, 4)
        };
        let mut report = study.empty_report();
        let message = study
            .run(&mut report, &small, |_| Ok(()))
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("case 4 exceeds the study mesh budget"),
            "{message}"
        );
        assert_eq!(report.cases.len(), 3);
        assert!(report.cases.iter().all(|c| c.rating.is_some()));
    });
}
