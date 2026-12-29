//! A project saved with its results opens with them.
//!
//! Analytical: documented examples are rated with the shipped property
//! tables, saved beside a project file and read back. The checks are that
//! the rating, the cabinet airflow field, the study setup and the study come
//! back unchanged. No measured data is involved.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use thermocoil_core::model::Project;
use thermocoil_io::{
    ResultsToSave, is_results_file, load_project_results, read_json, results_path,
    save_project_for_editing, save_project_results,
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{
    Rating, rate,
    study::{Axis, Domain, Level, Sampling, Study, StudyControl, StudyReport, StudySpec, Variable},
};

fn example(name: &str) -> Project {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(format!("{name}.thermocoil.json"));
    read_json(&path).unwrap()
}

fn rated(project: &Project) -> Rating {
    let providers = providers_for(project, None).unwrap();
    rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap()
}

fn folder(name: &str) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("thermocoil-results-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn study_of(project: &Project) -> (StudySpec, StudyReport) {
    let spec = StudySpec {
        sampling: Sampling::Factorial,
        axes: vec![Axis {
            variable: Variable::FinPitchM,
            domain: Domain::Levels {
                values: vec![Level::Number(0.0021), Level::Number(0.0025)],
            },
        }],
        objectives: vec![],
        constraints: vec![],
        manufacturing: Default::default(),
        cost: None,
        verification: None,
        keep_air_film: false,
        notes: String::new(),
    };
    let providers = providers_for(project, None).unwrap();
    let study = Study::prepare(
        project,
        &spec,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
    )
    .unwrap();
    let mut report = study.empty_report();
    let cancelled = AtomicBool::new(false);
    let control = StudyControl {
        cancelled: &cancelled,
        workers: 2,
        budget_mib: 64,
        rated: None,
    };
    study.run(&mut report, &control, |_| Ok(())).unwrap();
    (spec, report)
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap()
}

fn save(path: &Path, project: &Project, results: ResultsToSave<'_>) {
    save_project_for_editing(path, project).unwrap();
    save_project_results(path, results).unwrap();
}

#[test]
fn analytical_rating_and_study_open_with_the_project() {
    let folder = folder("study");
    let project = example("dry-hot-water");
    let rating = rated(&project);
    let (spec, report) = study_of(&project);
    assert_eq!(report.cases.len(), 2);
    let path = folder.join("Hot water.json");
    save(
        &path,
        &project,
        ResultsToSave {
            rating: Some(&rating),
            study_setup: Some(&spec),
            study: Some(&report),
        },
    );
    let file = results_path(&path);
    assert_eq!(file, folder.join("Hot water.results.json"));
    assert!(is_results_file(&file));

    let back = load_project_results(&path).unwrap().unwrap();
    let back_rating = back.rating.unwrap();
    assert_eq!(json(back_rating.as_ref()), json(&rating));
    assert_eq!(json(&back.study_setup.unwrap()), json(&spec));
    assert_eq!(json(&back.study.unwrap()), json(&report));

    // A project saved without results loses the earlier ones.
    save(&path, &project, ResultsToSave::default());
    assert!(!file.exists());
    assert!(load_project_results(&path).unwrap().is_none());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn analytical_cabinet_airflow_field_opens_with_the_project() {
    let folder = folder("cabinet");
    let project = example("r410a-front-fan-cabinet");
    let rating = rated(&project);
    let field = rating
        .cabinet_airflow
        .as_ref()
        .and_then(|flow| flow.field.clone())
        .expect("a cabinet rating keeps its field");
    let path = folder.join("Cabinet.json");
    save(
        &path,
        &project,
        ResultsToSave {
            rating: Some(&rating),
            ..ResultsToSave::default()
        },
    );
    let back = load_project_results(&path).unwrap().unwrap();
    assert!(back.study.is_none() && back.study_setup.is_none());
    let back = back.rating.unwrap();
    assert_eq!(json(back.as_ref()), json(&rating));
    let back_field = back
        .cabinet_airflow
        .as_ref()
        .and_then(|flow| flow.field.clone())
        .expect("the field is restored");
    assert!(!Arc::ptr_eq(&back_field, &field));
    assert_eq!(back_field.counts(), field.counts());
    assert_eq!(back_field.planes(), field.planes());
    let size = field.size();
    let middle = [0.5 * size[0], 0.5 * size[1], 0.5 * size[2]];
    assert_eq!(back_field.sample(middle), field.sample(middle));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn analytical_a_damaged_results_file_is_reported() {
    let folder = folder("damaged");
    let path = folder.join("Coil.json");
    std::fs::write(
        results_path(&path),
        b"{\"format\":\"thermocoil-results/99\"}",
    )
    .unwrap();
    let error = load_project_results(&path).err().unwrap().to_string();
    assert!(error.contains("thermocoil-results/99"), "{error}");
    std::fs::remove_dir_all(folder).unwrap();
}
