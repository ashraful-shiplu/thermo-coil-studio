use std::{f64::consts::PI, sync::atomic::AtomicBool};

use thermocoil_core::{
    Error, Result,
    model::{AirsideModel, Project},
};
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::{
    rate,
    validation::{
        Calibration, Campaign, ComparisonScope, Dataset, Evidence, FORMAT, Factor, Observation,
        Providers, Quantity, TestCase, Tolerance, calibrate, compare_airside, validate,
    },
};

fn providers(_: &Project) -> Result<Providers> {
    Ok((Box::new(WaterTable), Box::new(IdealMoistAir)))
}

fn observation(metric: Quantity, measured: f64) -> Observation {
    Observation {
        metric,
        measured,
        standard_uncertainty: None,
    }
}

#[test]
fn published_taylor_coil_compares_the_air_duty_outlet_temperatures_and_core_loss() {
    let dataset: Dataset = serde_json::from_str(include_str!(
        "../../../examples/validation/taylor-2004/dry.json"
    ))
    .unwrap();
    assert_eq!(dataset.campaign.evidence, Evidence::Experimental);
    assert_eq!(
        dataset.campaign.scope,
        Some(ComparisonScope::ReconstructedCoil)
    );
    let report = validate(&dataset, &[], providers, &AtomicBool::new(false)).unwrap();
    assert_eq!(report.tests.len(), 1);
    let test = &report.tests[0];
    assert_eq!(test.failure, None);
    assert_eq!(
        test.model_version,
        Some("dry-water-cross-counterflow-circuits/2")
    );
    assert_eq!(test.comparisons.len(), 4);
    for point in &test.comparisons {
        assert!(point.predicted.is_some_and(|value| value.is_finite()));
        assert!(point.observation.standard_uncertainty.is_none());
    }
    let pressure = test
        .comparisons
        .iter()
        .find(|p| p.observation.metric == Quantity::AirPressureLossPa)
        .unwrap();
    assert!((100.0..120.0).contains(&pressure.observation.measured));
    assert!(pressure.predicted.unwrap() > 0.0);
}

fn campaign(id: &str, evidence: Evidence, projects: Vec<Project>) -> Dataset {
    Dataset {
        format: FORMAT.into(),
        campaign: Campaign {
            id: id.into(),
            evidence,
            scope: None,
            source: "ThermoCoil Studio verification fixtures".into(),
            protocol: "Generated values for verification only.".into(),
        },
        cases: projects
            .into_iter()
            .enumerate()
            .map(|(i, project)| TestCase {
                id: format!("{id}-{i}"),
                source_record: format!("{id}-{i}"),
                regime: "dry".into(),
                notes: String::new(),
                project,
                observations: Vec::new(),
            })
            .collect(),
    }
}

#[test]
fn illustrative_pressure_components_compare_serial_paths_and_report_missing_circuit_predictions() {
    let serial = Project::illustrative();
    let network = Project::illustrative_balanced_circuits();
    let baseline = rate(&serial, &WaterTable, &IdealMoistAir, None).unwrap();
    let mut dataset = campaign(
        "pressure-components",
        Evidence::Illustrative,
        vec![serial, network],
    );
    for case in &mut dataset.cases {
        case.observations = vec![
            observation(
                Quantity::TubeStraightFrictionLossPa,
                baseline.pressure.friction_pa,
            ),
            observation(
                Quantity::TubeAccelerationPressureChangePa,
                baseline.pressure.acceleration_pa,
            ),
        ];
    }
    let report = validate(&dataset, &[], providers, &AtomicBool::new(false)).unwrap();
    assert!(report.tests.iter().all(|result| result.failure.is_none()));
    for component in &report.tests[0].comparisons {
        assert_eq!(component.error, Some(0.0));
    }
    for component in &report.tests[1].comparisons {
        assert_eq!(component.predicted, None);
    }
}

#[test]
fn illustrative_statistics_preserve_missing_predictions_and_zero_observations() {
    let p = Project::illustrative();
    let q = rate(&p, &WaterTable, &IdealMoistAir, None)
        .unwrap()
        .heat_to_air_w;
    let mut ds = campaign(
        "comparison",
        Evidence::Illustrative,
        vec![p.clone(), p.clone(), p],
    );
    for (check, offset) in ds.cases.iter_mut().zip([100.0, -200.0, 300.0]) {
        let mut duty = observation(Quantity::HeatToAirW, q - offset);
        duty.standard_uncertainty = Some(150.0);
        check.observations = vec![
            duty,
            observation(Quantity::CondensateKgS, 0.0),
            observation(Quantity::TotalChargeKg, 0.2),
        ];
    }
    ds.cases[2].project.setup.iteration_limit = 1;
    let report = validate(
        &ds,
        &[Tolerance {
            metric: Quantity::HeatToAirW,
            absolute: 100.0,
            relative: 0.0,
            percentage_floor: 0.0,
        }],
        providers,
        &AtomicBool::new(false),
    )
    .unwrap();
    let metric = |q| {
        report
            .summary
            .iter()
            .find(|s| s.regime.is_none() && s.metric == q)
            .unwrap()
    };
    let duty = metric(Quantity::HeatToAirW);
    assert_eq!(
        (
            duty.available,
            duty.total,
            duty.tolerance_count,
            duty.within_tolerance
        ),
        (2, 3, 2, 1)
    );
    assert_eq!(duty.bias, Some(-50.0));
    assert_eq!(duty.mae, Some(150.0));
    assert!((duty.rmse.unwrap() - 25_000.0_f64.sqrt()).abs() < 1e-12);
    assert_eq!(duty.maximum_absolute_error, Some(200.0));
    let percentage = 50.0 * (100.0 / (q - 100.0) + 200.0 / (q + 200.0));
    assert!((duty.mape_percent.unwrap() - percentage).abs() < 1e-12);
    assert_eq!(
        (duty.uncertainty_count, duty.within_standard_uncertainty),
        (2, 1)
    );
    assert_eq!(metric(Quantity::CondensateKgS).mape_percent, None);
    assert_eq!(metric(Quantity::TotalChargeKg).available, 0);
    assert!(report.tests[2].failure.is_some());
}

#[test]
fn analytical_bend_fit_recovers_the_hagen_poiseuille_reference_without_holdout_leakage() {
    let project = |case| serde_json::from_str::<Project>(case).unwrap();
    let p1 = project(include_str!(
        "../../../examples/validation/fit-1.thermocoil.json"
    ));
    let p2 = project(include_str!(
        "../../../examples/validation/fit-2.thermocoil.json"
    ));
    let p3 = project(include_str!(
        "../../../examples/validation/holdout-1.thermocoil.json"
    ));
    let mut fit = campaign("fit", Evidence::Analytical, vec![p1, p2]);
    let mut independent = campaign("independent", Evidence::Analytical, vec![p3]);
    for (i, case) in fit
        .cases
        .iter_mut()
        .chain(independent.cases.iter_mut())
        .enumerate()
    {
        let density = 992.360_840_328_1;
        let viscosity = 0.000_654_598_131_635_82;
        let diameter = case.project.geometry.inside_diameter_m.0;
        let area = PI * diameter.powi(2) / 4.0;
        let flow = case.project.fluid.mass_flow_kg_s.0;
        let friction = 128.0 * viscosity * 2.0 * (flow / density) / (PI * diameter.powi(4));
        let return_loss = 3.0 * 2.0 * (flow / area).powi(2) / (2.0 * density);
        case.observations = vec![Observation {
            metric: Quantity::TubePressureLossPa,
            measured: friction + return_loss,
            standard_uncertainty: Some(if i == 0 { 0.05 } else { 0.1 }),
        }];
    }
    let spec: Calibration =
        serde_json::from_str(include_str!("../../../examples/validation/settings.json")).unwrap();
    let stop = AtomicBool::new(false);
    let result = calibrate(&fit, &independent, &spec, providers, &stop).unwrap();
    assert!(
        (result.fitted_multiplier - 1.25).abs() < 0.0003,
        "fitted multiplier {}",
        result.fitted_multiplier
    );
    assert!(!result.at_bound);
    assert!(result.effective_bracket_width <= spec.multiplier_tolerance);
    assert!(result.independent_fitted.summary[0].rmse.unwrap() < 0.003);
    assert!(result.independent_baseline.summary[0].rmse.unwrap() > 5.0);
    independent.cases[0].observations[0].measured += 20.0;
    let altered = calibrate(&fit, &independent, &spec, providers, &stop).unwrap();
    assert_eq!(result.fitted_multiplier, altered.fitted_multiplier);
    independent.cases[0].source_record = fit.cases[0].source_record.clone();
    assert!(
        matches!(calibrate(&fit, &independent, &spec, providers, &stop),
        Err(Error::Input(message)) if message.contains("both campaigns"))
    );
    fit.cases[0].observations[0].standard_uncertainty = None;
    independent.cases[0].source_record = "different".into();
    assert!(
        matches!(calibrate(&fit, &independent, &spec, providers, &stop),
        Err(Error::Input(message)) if message.contains("uncertainties"))
    );
}

#[test]
fn illustrative_prescribed_film_calibration_uses_full_rating_and_rejects_an_unapplied_factor() {
    let mut projects = vec![Project::illustrative(); 3];
    for (i, p) in projects.iter_mut().enumerate() {
        p.setup.segments_per_leg = 4;
        p.air.dry_air_mass_flow_kg_s.0 += i as f64 * 0.012;
    }
    let mut independent = campaign("film-check", Evidence::Illustrative, projects.split_off(2));
    let mut fit = campaign("film-fit", Evidence::Illustrative, projects);
    for case in fit.cases.iter_mut().chain(independent.cases.iter_mut()) {
        let mut p = case.project.clone();
        Factor::PrescribedAirFilm.apply(&mut p, 1.17).unwrap();
        let r = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
        case.observations = vec![observation(Quantity::HeatToAirW, r.heat_to_air_w)];
    }
    let s = Calibration {
        factor: Factor::PrescribedAirFilm,
        lower: 0.85,
        upper: 1.4,
        bounds_basis: "illustrative".into(),
        multiplier_tolerance: 0.0001,
        uncertainty_weighted: false,
        tolerances: Vec::new(),
    };
    let stop = AtomicBool::new(false);
    let result = calibrate(&fit, &independent, &s, providers, &stop).unwrap();
    assert!((result.fitted_multiplier - 1.17).abs() < 0.0001);
    assert!(result.independent_fitted.summary[0].rmse.unwrap() < 0.1);
    assert!(
        Factor::PrescribedAirFilm
            .apply(&mut Project::illustrative_predicted_airside(false), 1.1)
            .is_err()
    );
    assert!(matches!(
        validate(&fit, &[], providers, &AtomicBool::new(true)),
        Err(Error::Cancelled)
    ));
}

#[test]
fn illustrative_paired_airside_assessment_preserves_observations_and_reports_unavailable_pressure()
{
    let mut p = Project::illustrative_predicted_airside(false);
    let original = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let pressure = original.air_pressure_loss_pa.unwrap();
    p.setup.air_film_w_m2k = original.airside_performance.unwrap().film_w_m2k;
    let mut dataset = campaign("paired", Evidence::Illustrative, vec![p]);
    dataset.cases[0].observations = vec![
        observation(Quantity::HeatToAirW, original.heat_to_air_w),
        observation(Quantity::AirPressureLossPa, pressure),
    ];
    let report = compare_airside(
        &dataset,
        &[],
        AirsideModel::Prescribed,
        providers,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        report.baseline.tests[0].comparisons[1].predicted,
        Some(pressure)
    );
    assert_eq!(
        report.alternate.tests[0].comparisons[1]
            .observation
            .measured,
        pressure
    );
    assert_eq!(report.alternate.tests[0].comparisons[1].predicted, None);
    assert_eq!(
        report.alternate.tests[0].comparisons[0].predicted,
        Some(original.heat_to_air_w)
    );
}

#[test]
fn saglia_measured_campaigns_keep_component_and_reconstructed_evidence_distinct() {
    use thermocoil_solver::validation::ComparisonScope;
    let read = |data| serde_json::from_str::<Dataset>(data).unwrap();
    let dry = read(include_str!(
        "../../../examples/validation/saglia-2018/dry.json"
    ));
    let wet = read(include_str!(
        "../../../examples/validation/saglia-2018/wet.json"
    ));
    let stop = AtomicBool::new(false);
    let report = validate(&dry, &[], providers, &stop).unwrap();
    assert_eq!(report.campaign.evidence, Evidence::Experimental);
    assert_eq!(report.campaign.scope, Some(ComparisonScope::Component));
    assert_eq!(report.summary[0].available, 7);
    assert_eq!(report.summary[0].metric, Quantity::DryEffectiveAirFilm);
    assert!(report.summary[0].rmse.unwrap() > 0.0);
    for (i, test) in report.tests.iter().enumerate() {
        assert_eq!(test.inputs.derive_geometry().unwrap().fin_count, 117);
        assert_eq!(
            test.comparisons[0].observation.measured,
            [24.0, 33.0, 44.0, 48.0, 54.0, 62.0, 71.0][i]
        );
        assert!(
            test.comparisons[0]
                .observation
                .standard_uncertainty
                .is_none()
        );
    }
    let report = validate(&wet, &[], providers, &stop).unwrap();
    assert_eq!(
        report.campaign.scope,
        Some(ComparisonScope::ReconstructedCoil)
    );
    assert_eq!(report.summary[0].available, 4);
    assert_eq!(report.summary[0].metric, Quantity::HeatToAirW);
    for (i, test) in report.tests.iter().enumerate() {
        assert_eq!(test.inputs.setup.wet_lewis_factor(), 0.5);
        assert_eq!(
            test.comparisons[0].observation.measured,
            -[919.0, 1496.0, 2020.0, 2143.0][i]
        );
        assert!(test.comparisons[0].predicted.unwrap() < 0.0);
    }
}
