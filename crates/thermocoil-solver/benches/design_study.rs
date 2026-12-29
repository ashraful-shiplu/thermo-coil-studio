use std::{
    hint::black_box,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use thermocoil_core::model::Project;
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::study::{
    Axis, Domain, Sampling, Status, Study, StudyControl, StudyReport, StudySpec, Variable,
};

fn measure(name: &str, mut run: impl FnMut() -> StudyReport) {
    let warmup = Instant::now();
    while warmup.elapsed() < Duration::from_secs(1) {
        black_box(run());
    }
    let mut samples: Vec<_> = (0..20)
        .map(|_| {
            let start = Instant::now();
            black_box(run());
            start.elapsed().as_secs_f64() * 1_000.0
        })
        .collect();
    samples.sort_unstable_by(f64::total_cmp);
    let median = (samples[9] + samples[10]) * 0.5;
    println!(
        "{name}: {median:.3} ms median ({:.3}–{:.3} ms, 20 samples)",
        samples[0], samples[19]
    );
}

fn main() {
    let project = Project::illustrative();
    let mut s = StudySpec::illustrative();
    s.sampling = Sampling::LatinHypercube {
        cases: 64,
        seed: 2030,
    };
    s.axes = vec![
        Axis {
            variable: Variable::LengthM,
            domain: Domain::Continuous {
                min: 0.52,
                max: 0.70,
            },
        },
        Axis {
            variable: Variable::DryAirMassFlowKgS,
            domain: Domain::Continuous {
                min: 0.19,
                max: 0.26,
            },
        },
    ];
    s.objectives.clear();
    s.constraints.clear();
    s.verification = None;
    let stopped = AtomicBool::new(false);
    let sweep = Study::prepare(&project, &s, &WaterTable, &IdealMoistAir).unwrap();
    for workers in [1, 4] {
        measure(&format!("64-case sweep, {workers} workers"), || {
            let report = run(&sweep, &stopped, workers);
            assert_eq!(report.cases.len(), 64);
            assert!(report.cases.iter().all(|c| c.status == Status::Feasible));
            report
        });
    }
    let s = StudySpec::illustrative();
    let optimize = Study::prepare(&project, &s, &WaterTable, &IdealMoistAir).unwrap();
    measure("20-case grid and refinement, 4 workers", || {
        let report = run(&optimize, &stopped, 4);
        assert_eq!(report.cases.len(), 20);
        assert!(!report.verified_front.is_empty());
        report
    });
}

fn run(study: &Study<'_>, stopped: &AtomicBool, workers: usize) -> StudyReport {
    let mut report = study.empty_report();
    study
        .run(
            &mut report,
            &StudyControl {
                cancelled: stopped,
                workers,
                budget_mib: 128,
                rated: None,
            },
            |_| Ok(()),
        )
        .unwrap();
    report
}
