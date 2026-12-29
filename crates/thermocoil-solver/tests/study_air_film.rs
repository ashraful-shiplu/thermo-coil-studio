//! Design studies of coils whose air film automatic selection stores as a
//! number: wet coils, and coils with fouled fins.
//!
//! Every case here is illustrative. None compares with measured coil data: the
//! checks are that a design gets the film of the correlation at its own fins,
//! rows and airflow, which is the film that automatic selection gives the same
//! design when it is rated alone, and that a measured film stays as it is.

use std::sync::atomic::{AtomicBool, Ordering};

use thermocoil_core::{
    Error,
    application::Application,
    correlation::Excursion,
    geometry::Arrangement,
    model::{
        AirBackend, AirProperties, AirState, AirTransport, AirsideModel, Applicability,
        CondenserFluid, HumidityInput, LiquidWaterInterface, Project,
    },
    segments::SecondSegment,
    units::{PressurePa, TemperatureK},
};
use thermocoil_properties::{IdealMoistAir, WaterTable, providers_for};
use thermocoil_solver::{
    Rating, rate,
    selection::{self, AirFilmMode},
    study::{
        Axis, Case, Domain, Goal, Level, Metric, Objective, RatedMetrics, Sampling, Status, Study,
        StudyControl, StudyReport, StudySpec, Variable, Verification,
    },
};

const NUMBER: &str =
    "Air film coefficient is supplied by the project. Air pressure loss is unavailable.";

/// `project` as automatic selection stores it, with its film as a number.
fn stored(mut project: Project) -> Project {
    let application = Application::of_model(project.setup.model);
    let selection = selection::configure(
        &mut project,
        application,
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    assert!(selection.is_ready(), "{:?}", selection.issues);
    assert!(project.setup.airside_model.is_prescribed());
    project
}

/// The illustrative chilled-water coil, which condenses water from the air.
fn wet() -> Project {
    let example = include_str!("../../../examples/grooved-chilled-water.thermocoil.json");
    let mut project: Project = serde_json::from_str(example).unwrap();
    project.setup.segments_per_leg = 4;
    stored(project)
}

/// `project` with an assumed fouling of its fins.
fn with_fouling(mut project: Project) -> Project {
    project.setup.air_fouling_m2k_w = 1e-4;
    project.setup.segments_per_leg = 4;
    stored(project)
}

/// The illustrative hot-water coil with fouled fins.
fn fouled() -> Project {
    with_fouling(Project::illustrative_predicted_airside(false))
}

fn levels(variable: Variable, values: &[f64]) -> Axis {
    Axis {
        variable,
        domain: Domain::Levels {
            values: values.iter().copied().map(Level::Number).collect(),
        },
    }
}

fn factorial(axes: Vec<Axis>) -> StudySpec {
    StudySpec {
        sampling: Sampling::Factorial,
        axes,
        objectives: vec![],
        constraints: vec![],
        manufacturing: Default::default(),
        cost: None,
        verification: None,
        keep_air_film: false,
        notes: String::new(),
    }
}

/// Fin pitch, rows and airflow, each below its value in `open` and equal to it.
fn sweep(open: &Project) -> StudySpec {
    let g = &open.geometry;
    let (pitch, rows) = (fin_pitch(open), f64::from(g.rows));
    let air = open.air.dry_air_mass_flow_kg_s.0;
    factorial(vec![
        levels(Variable::FinPitchM, &[0.9 * pitch, pitch]),
        levels(Variable::Rows, &[rows - 1.0, rows]),
        levels(Variable::DryAirMassFlowKgS, &[0.8 * air, air]),
    ])
}

fn fin_pitch(project: &Project) -> f64 {
    project.geometry.fin.as_ref().unwrap().pitch_m.0
}

fn control(cancelled: &AtomicBool) -> StudyControl<'_> {
    StudyControl {
        cancelled,
        workers: 2,
        budget_mib: 64,
        rated: None,
    }
}

fn finish(study: &Study<'_>, report: &mut StudyReport) {
    let stop = AtomicBool::new(false);
    study.run(report, &control(&stop), |_| Ok(())).unwrap();
    assert!(report.complete);
}

fn run(project: &Project, spec: &StudySpec) -> StudyReport {
    let with = providers_for(project, None).unwrap();
    let study = Study::prepare(project, spec, with.fluid.as_ref(), with.air.as_ref()).unwrap();
    let mut report = study.empty_report();
    finish(&study, &mut report);
    report
}

fn alone(project: &Project) -> Rating {
    let with = providers_for(project, None).unwrap();
    rate(project, with.fluid.as_ref(), with.air.as_ref(), None).unwrap()
}

/// The rating of a design that meets every limit.
fn rated(case: &Case) -> &RatedMetrics {
    assert_eq!(case.status, Status::Feasible, "{:?}", case.reasons);
    case.rating.as_ref().unwrap()
}

#[test]
fn illustrative_each_design_is_rated_with_the_air_film_of_its_own_coil() {
    // Automatic selection takes the airflow of both segments for the film.
    let mut pair = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    pair.second_segment = Some(SecondSegment::copy_for(&pair));
    let origin = format!(
        "Air film calculated for this design by {} at inlet air.",
        AirsideModel::WangDry.label()
    );
    for open in [wet(), fouled(), with_fouling(pair)] {
        let report = run(&open, &sweep(&open));
        assert_eq!(report.air_film_model, Some(AirsideModel::WangDry));
        let mut films = Vec::new();
        for case in &report.cases {
            let (film, metrics) = (case.air_film_w_m2k.unwrap(), rated(case));
            let design = report.candidate_project(case.id).unwrap();
            assert_eq!(design.setup.air_film_w_m2k, film);
            assert!(design.notes.ends_with(&origin), "{}", design.notes);
            // Automatic selection gives the design the same film without
            // knowing it, and the same rating.
            let mut unknown = design.clone();
            unknown.setup.air_film_w_m2k = 1.0;
            assert_eq!(stored(unknown), design);
            let rating = alone(&design);
            assert_eq!(metrics.heat_to_air_w, rating.heat_to_air_w);
            assert_eq!(
                metrics.fluid_pressure_loss_pa,
                rating.total_fluid_pressure_loss_pa
            );
            // That rating has the film as a number. The study knows its origin.
            assert!(rating.warnings.contains(&NUMBER), "{:?}", rating.warnings);
            assert!(!metrics.warnings.iter().any(|note| note == NUMBER));
            let note = format!("{origin} Air pressure loss is unavailable.");
            assert!(metrics.warnings.contains(&note), "{:?}", metrics.warnings);
            films.push(film);
        }
        films.sort_by(f64::total_cmp);
        films.dedup();
        assert_eq!(films.len(), 8, "every design has a film of its own");
        // The last design is the open coil, which keeps its rating.
        let (baseline, last) = (report.baseline.as_ref().unwrap(), &report.cases[7]);
        assert_eq!(baseline.air_film_w_m2k, Some(open.setup.air_film_w_m2k));
        assert_eq!(baseline.air_film_w_m2k, last.air_film_w_m2k);
        assert_eq!(baseline.rating, last.rating);
        assert_eq!(rated(baseline).heat_to_air_w, alone(&open).heat_to_air_w);
    }
}

#[test]
fn illustrative_a_measured_or_kept_air_film_stays_in_every_design() {
    let calculated = fouled();
    let mut measured = calculated.clone();
    measured.setup.air_film_w_m2k = 61.3;
    for (open, keep) in [(calculated, true), (measured, false)] {
        let mut spec = sweep(&open);
        spec.keep_air_film = keep;
        let report = run(&open, &spec);
        assert_eq!(report.air_film_model, None);
        for case in &report.cases {
            assert_eq!(case.air_film_w_m2k, None);
            let design = report.candidate_project(case.id).unwrap();
            assert_eq!(design.setup.air_film_w_m2k, open.setup.air_film_w_m2k);
            assert!(!design.notes.contains("Air film calculated"));
            let (rating, metrics) = (alone(&design), rated(case));
            assert_eq!(metrics.heat_to_air_w, rating.heat_to_air_w);
            assert!(metrics.warnings.iter().any(|note| note == NUMBER));
        }
        // The film is in the file once, with the open project.
        let file = serde_json::to_string(&report).unwrap();
        assert_eq!(file.matches("\"air_film_w_m2k\"").count(), 1);
        assert!(!file.contains("air_film_model"));
        assert_eq!(file.contains("keep_air_film"), keep);
    }
}

/// The limits stop a design before it is rated, but it has its film.
#[test]
fn illustrative_a_design_outside_the_manufacturing_limits_has_its_air_film_too() {
    let open = fouled();
    let mut spec = sweep(&open);
    let films = |report: &StudyReport| -> Vec<Option<f64>> {
        let cases = report.baseline.iter().chain(&report.cases);
        cases.map(|case| case.air_film_w_m2k).collect()
    };
    let within = films(&run(&open, &spec));
    assert!(within.iter().all(Option::is_some));
    spec.manufacturing.max_length_m = Some(0.1);
    let report = run(&open, &spec);
    for case in &report.cases {
        assert_eq!(case.status, Status::Infeasible);
        assert!(case.rating.is_none());
        let design = report.candidate_project(case.id).unwrap();
        assert_eq!(Some(design.setup.air_film_w_m2k), case.air_film_w_m2k);
    }
    assert_eq!(films(&report), within);
}

/// The mass flow that belongs to an entered volume flow sets the film.
#[test]
fn illustrative_the_air_film_follows_a_varied_volume_flow() {
    let mut open = wet();
    open.air.volume_flow_m3_s = Some(0.2);
    let open = stored(open);
    let spec = factorial(vec![levels(Variable::AirVolumeFlowM3S, &[0.16, 0.2])]);
    let report = run(&open, &spec);
    let [less, same] = &report.cases[..] else {
        panic!("two designs")
    };
    assert_eq!(same.air_film_w_m2k, Some(open.setup.air_film_w_m2k));
    let design = stored(report.candidate_project(1).unwrap());
    assert_eq!(less.air_film_w_m2k, Some(design.setup.air_film_w_m2k));
    assert!(less.air_film_w_m2k < same.air_film_w_m2k);
    assert_eq!(rated(less).heat_to_air_w, alone(&design).heat_to_air_w);
}

#[test]
fn illustrative_a_design_outside_the_film_data_is_extrapolated_only_when_allowed() {
    let mut open = fouled();
    // The closest fins that Wang tested are 1.19 mm apart.
    let spec = factorial(vec![levels(
        Variable::FinPitchM,
        &[0.001, fin_pitch(&open)],
    )]);
    let report = run(&open, &spec);
    let (close, tested) = (rated(&report.cases[0]), rated(&report.cases[1]));
    // The rating of the clean coil evaluates the correlation by itself.
    let mut clean = report.candidate_project(1).unwrap();
    clean.setup.airside_model = AirsideModel::WangDry;
    clean.setup.air_fouling_m2k_w = 0.0;
    let clean = alone(&clean);
    let film = clean.airside_performance.unwrap().film_w_m2k;
    let own = report.cases[0].air_film_w_m2k.unwrap();
    assert!((own / film - 1.0).abs() < 1e-12, "{own} {film}");
    let film_data = |list: &[Excursion]| -> Vec<Excursion> {
        let of_film = list.iter().filter(|e| e.correlation.contains("plain fin"));
        of_film.cloned().collect()
    };
    let outside = film_data(&close.extrapolations);
    assert_eq!(outside, film_data(&clean.extrapolations));
    assert_eq!(outside.len(), 1);
    assert_eq!(
        (outside[0].quantity, outside[0].minimum),
        ("fin pitch", 1.0)
    );
    let doubt = |rating: &RatedMetrics| {
        let start = "Some correlations were evaluated outside the range of their source data.";
        let count = rating.warnings.iter().filter(|w| w.starts_with(start));
        (count.count(), rating.extrapolations.len())
    };
    assert_eq!(doubt(close), (1, close.extrapolations.len()));
    assert_eq!(doubt(tested), (0, 0));
    // The cold water of this coil is outside the data for grooved tubes. The
    // close fins are one more entry in the list, under the same warning.
    let cold = wet();
    let pitches = levels(Variable::FinPitchM, &[0.001, fin_pitch(&cold)]);
    let cold = run(&cold, &factorial(vec![pitches]));
    let [both, water] = [0, 1].map(|at| doubt(rated(&cold.cases[at])));
    assert_eq!(water.0, 1);
    assert_eq!(both, (1, water.1 + 1));
    // Automatic selection has another correlation for such fins, so the film of
    // the study counts as an entered one when the design is opened.
    let opened = [1, 2].map(|id| {
        let design = report.candidate_project(id).unwrap();
        let application = Application::of_model(design.setup.model);
        selection::unchanged(&design, application, &IdealMoistAir)
    });
    let expected = [AirFilmMode::Entered, AirFilmMode::Automatic].map(Some);
    assert_eq!(opened, expected);

    // With published ranges only that design fails, and says why.
    open.setup.applicability = Applicability::Published;
    let report = run(&open, &spec);
    let close = &report.cases[0];
    assert_eq!((close.status, close.air_film_w_m2k), (Status::Failed, None));
    assert!(
        close.reasons[0].contains("fin pitch"),
        "{:?}",
        close.reasons
    );
    let refused = report.candidate_project(1).unwrap_err().to_string();
    assert!(refused.contains("no air film for this design"), "{refused}");
    rated(&report.cases[1]);

    // The correlation of this staggered coil does not cover inline tubes.
    open.setup.applicability = Applicability::Extended;
    let both = [Arrangement::Inline, Arrangement::Staggered].map(Level::Arrangement);
    let spec = factorial(vec![Axis {
        variable: Variable::Arrangement,
        domain: Domain::Levels {
            values: both.to_vec(),
        },
    }]);
    let report = run(&open, &spec);
    let inline = &report.cases[0];
    assert_eq!(inline.status, Status::Failed);
    let reason = "covers staggered tube banks only";
    assert!(inline.reasons[0].contains(reason), "{:?}", inline.reasons);
    rated(&report.cases[1]);
}

/// A genetic search repeats designs, and its later designs depend on the
/// results of the earlier ones.
#[test]
fn illustrative_a_study_with_calculated_films_stops_and_continues() {
    let open = wet();
    let mut spec = factorial(vec![
        levels(Variable::FinPitchM, &[0.0016, 0.002, 0.0024]),
        levels(Variable::Rows, &[3.0, 4.0]),
        levels(Variable::DryAirMassFlowKgS, &[0.2, 0.25]),
    ]);
    spec.sampling = Sampling::Nsga2 {
        population: 6,
        generations: 3,
        seed: 5,
    };
    spec.objectives = [
        (Metric::CoolingDutyW, Goal::Maximize),
        (Metric::MetalMassKg, Goal::Minimize),
    ]
    .map(|(metric, goal)| Objective { metric, goal })
    .to_vec();
    spec.verification = Some(Verification {
        segments_per_leg: 8,
        shortlist: 3,
    });
    let study = Study::prepare(&open, &spec, &WaterTable, &IdealMoistAir).unwrap();
    let mut whole = study.empty_report();
    finish(&study, &mut whole);

    let stop = AtomicBool::new(false);
    let mut begun = study.empty_report();
    let ended = study.run(&mut begun, &control(&stop), |report| {
        stop.store(report.cases.len() >= 8, Ordering::Relaxed);
        Ok(())
    });
    assert!(matches!(ended, Err(Error::Cancelled)));
    assert!((8..18).contains(&begun.cases.len()));
    let file = serde_json::to_vec(&begun).unwrap();
    let mut continued: StudyReport = serde_json::from_slice(&file).unwrap();
    assert_eq!(continued, begun);
    finish(&study, &mut continued);
    assert_eq!(continued, whole);

    // A confirmed design opens with its film, at the finer mesh.
    let id = whole.verified_front[0];
    let best = whole.recommended_project(id).unwrap();
    let confirmed = whole.verified.iter().find(|case| case.id == id).unwrap();
    assert_eq!(confirmed.air_film_w_m2k, Some(best.setup.air_film_w_m2k));
    assert_eq!(rated(confirmed).heat_to_air_w, alone(&best).heat_to_air_w);
    assert_eq!(best.setup.segments_per_leg, 8);
    assert!(best.notes.contains("Air film calculated for this design"));

    // A study that kept the film of the open coil is another study.
    begun.air_film_model = None;
    let refused = study.run(&mut begun, &control(&stop), |_| Ok(()));
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("checkpoint does not match"), "{refused}");
}

/// The ideal humid air under the name of the other provider, with another
/// conductivity.
struct OtherAir;

impl AirProperties for OtherAir {
    fn provider_id(&self) -> AirBackend {
        AirBackend::CoolProp
    }

    fn version(&self) -> &str {
        "illustrative"
    }

    fn at_temperature(
        &self,
        pressure: PressurePa,
        temperature: TemperatureK,
        humidity: HumidityInput,
    ) -> thermocoil_core::Result<AirState> {
        IdealMoistAir.at_temperature(pressure, temperature, humidity)
    }

    fn at_enthalpy(
        &self,
        pressure: PressurePa,
        enthalpy_j_kgda: f64,
        humidity_ratio: f64,
    ) -> thermocoil_core::Result<AirState> {
        IdealMoistAir.at_enthalpy(pressure, enthalpy_j_kgda, humidity_ratio)
    }

    fn transport(&self, state: AirState) -> thermocoil_core::Result<AirTransport> {
        let mut transport = IdealMoistAir.transport(state)?;
        transport.conductivity_w_mk *= 1.01;
        Ok(transport)
    }

    fn liquid_water_interface(
        &self,
        pressure: PressurePa,
        temperature: TemperatureK,
    ) -> thermocoil_core::Result<LiquidWaterInterface> {
        IdealMoistAir.liquid_water_interface(pressure, temperature)
    }
}

/// Automatic selection calculates its films with the ideal humid air, also
/// for a project whose ratings use another provider.
#[test]
fn illustrative_the_air_film_uses_the_air_of_automatic_selection() {
    let mut open = fouled();
    open.air.backend = AirBackend::CoolProp;
    let open = stored(open);
    assert_eq!(open.air.backend, AirBackend::CoolProp);
    let spec = sweep(&open);
    let study = Study::prepare(&open, &spec, &WaterTable, &OtherAir).unwrap();
    // The other air gives another number, so the film looks like a measured one.
    assert_eq!(study.air_film_model(), None);
    let study = study.with_film_air(&IdealMoistAir);
    assert_eq!(study.air_film_model(), Some(AirsideModel::WangDry));
    let mut report = study.empty_report();
    finish(&study, &mut report);
    for case in &report.cases {
        rated(case);
        let mut design = report.candidate_project(case.id).unwrap();
        design.setup.air_film_w_m2k = 1.0;
        let film = stored(design).setup.air_film_w_m2k;
        assert_eq!(case.air_film_w_m2k, Some(film));
    }
}
