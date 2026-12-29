use std::{
    hint::black_box,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use thermocoil_core::{Result, model::Project};
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::{
    rate,
    validation::{
        Calibration, Campaign, Dataset, Evidence, FORMAT, Factor, Observation, Providers, Quantity,
        TestCase, calibrate, validate,
    },
};

fn providers(_: &Project) -> Result<Providers> {
    Ok((Box::new(WaterTable), Box::new(IdealMoistAir)))
}

fn illustrative_campaign(id: &str, count: usize, initial_air_flow: f64) -> Dataset {
    let cases = (0..count)
        .map(|i| {
            let mut project = Project::illustrative();
            project.setup.segments_per_leg = 8;
            project.air.dry_air_mass_flow_kg_s.0 = initial_air_flow + 0.002 * i as f64;
            let mut reference = project.clone();
            Factor::PrescribedAirFilm
                .apply(&mut reference, 1.11)
                .unwrap();
            let measured = rate(&reference, &WaterTable, &IdealMoistAir, None)
                .unwrap()
                .heat_to_air_w;
            TestCase {
                id: format!("{id}-{i}"),
                source_record: format!("{id}-{i}"),
                regime: "dry".into(),
                notes: String::new(),
                project,
                observations: vec![Observation {
                    metric: Quantity::HeatToAirW,
                    measured,
                    standard_uncertainty: None,
                }],
            }
        })
        .collect();
    Dataset {
        format: FORMAT.into(),
        campaign: Campaign {
            id: id.into(),
            evidence: Evidence::Illustrative,
            scope: None,
            source: "ThermoCoil Studio computational benchmark".into(),
            protocol: "Illustrative solver-generated references for timing. No measurements."
                .into(),
        },
        cases,
    }
}

fn measure(name: &str, samples: usize, mut run: impl FnMut()) {
    let warmup = Instant::now();
    while warmup.elapsed() < Duration::from_secs(1) {
        run();
    }
    let mut times: Vec<_> = (0..samples)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed().as_secs_f64() * 1_000.0
        })
        .collect();
    times.sort_unstable_by(f64::total_cmp);
    let median = (times[(samples - 1) / 2] + times[samples / 2]) * 0.5;
    println!(
        "{name}: {median:.3} ms median ({:.3}–{:.3} ms; {samples} samples)",
        times[0],
        times[samples - 1]
    );
}

fn main() {
    let compare = illustrative_campaign("compared", 32, 0.19);
    let training = illustrative_campaign("fit", 12, 0.20);
    let independent = illustrative_campaign("independent", 4, 0.227);
    let settings = Calibration {
        factor: Factor::PrescribedAirFilm,
        lower: 0.85,
        upper: 1.40,
        multiplier_tolerance: 1e-4,
        bounds_basis: "Illustrative bracket around known reference multiplier".into(),
        uncertainty_weighted: false,
        tolerances: Vec::new(),
    };
    let stop = AtomicBool::new(false);
    measure("32-case comparison", 20, || {
        let report = validate(&compare, &[], providers, &stop).unwrap();
        assert_eq!(report.summary[0].available, 32);
        black_box(report);
    });
    measure(
        "12-case factor fit and 4-case independent check",
        12,
        || {
            let report = calibrate(&training, &independent, &settings, providers, &stop).unwrap();
            assert!((report.fitted_multiplier - 1.11).abs() < settings.multiplier_tolerance);
            assert_eq!(report.independent_fitted.summary[0].available, 4);
            black_box(report);
        },
    );
    let result = calibrate(&training, &independent, &settings, providers, &stop).unwrap();
    println!("Calibration objective trials: {}", result.trials.len());
}
