//! What the `study` command leaves behind when one of its files cannot be
//! written, or when the study ends early, and where it takes the air film from.

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

use thermocoil_core::{
    application::Application,
    model::{AirsideModel, Project},
};
use thermocoil_io::{read_json, save_project, write_json};
use thermocoil_properties::IdealMoistAir;
use thermocoil_solver::{
    selection::{AirFilmMode, configure},
    study::{Axis, Domain, Level, StudyReport, StudySpec, Variable},
};

/// A folder with the illustrative water coil and a study of it.
struct Folder(PathBuf);

impl Folder {
    fn new<const N: usize>(name: &str, axes: [(Variable, Vec<f64>); N]) -> Self {
        let name = format!("thermocoil-study-{name}-{}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        let _ = fs::remove_dir_all(&folder.0);
        fs::create_dir(&folder.0).unwrap();
        save_project(&folder.0.join("coil.json"), &Project::illustrative()).unwrap();
        let mut spec = StudySpec::illustrative();
        spec.axes = axes
            .map(|(variable, values)| Axis {
                variable,
                domain: Domain::Levels {
                    values: values.into_iter().map(Level::Number).collect(),
                },
            })
            .to_vec();
        (spec.constraints, spec.objectives) = (vec![], vec![]);
        spec.verification = None;
        write_json(&folder.0.join("spec.json"), &spec).unwrap();
        folder
    }

    /// The command that runs the study in this folder.
    fn study(&self, options: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_thermocoil"));
        command
            .current_dir(&self.0)
            .args(["study", "coil.json", "spec.json"])
            .args(options.split(' '));
        command
    }

    fn run(&self, options: &str) -> Output {
        self.study(options).output().unwrap()
    }

    /// The report of a study that nothing disturbs.
    fn undisturbed(&self) -> StudyReport {
        assert!(self.run("--json whole.json").status.success());
        let whole = self.report("whole.json");
        assert!(whole.complete);
        whole
    }

    fn report(&self, name: &str) -> StudyReport {
        read_json(&self.0.join(name)).unwrap()
    }

    fn has(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The fourth design needs more memory than the study may use, which ends it.
#[test]
fn illustrative_a_study_that_ends_early_keeps_its_designs_in_a_new_file() {
    let folder = Folder::new(
        "early",
        [(Variable::TubesPerRow, vec![4.0, 8.0, 12.0, 4000.0])],
    );
    let whole = folder.undisturbed();

    let ended = folder.run("--json results.json --budget-mib 1");
    let told = errors(&ended);
    assert_eq!(ended.status.code(), Some(1), "{told}");
    assert!(
        told.contains("case 4 exceeds the study mesh budget"),
        "{told}"
    );
    assert!(told.contains("3 of 4 designs are rated and kept"), "{told}");
    let options = "--checkpoint \"results.rescued.json\" --resume";
    assert!(told.contains(options), "{told}");
    assert!(!folder.has("results.json"));
    let kept = folder.report("results.rescued.json");
    assert_eq!(kept.cases, whole.cases[..3]);

    // With a progress file, its designs are there.
    let ended = folder.run("--json results.json --budget-mib 1 --checkpoint progress.json");
    let told = errors(&ended);
    assert_eq!(ended.status.code(), Some(1), "{told}");
    assert!(told.contains("kept in progress.json"), "{told}");
    assert_eq!(folder.report("progress.json").cases, whole.cases[..3]);
    assert!(!folder.has("results.rescued-2.json"));

    // Either goes on to the results of the undisturbed study.
    for file in ["progress.json", "results.rescued.json"] {
        let options = format!("--json results.json --checkpoint {file} --resume");
        let output = folder.run(&options);
        assert!(output.status.success(), "{}", errors(&output));
        assert_eq!(folder.report("results.json"), whole);
        fs::remove_file(folder.0.join("results.json")).unwrap();
    }
}

#[test]
fn illustrative_a_finished_study_is_kept_when_its_results_cannot_be_written() {
    let folder = Folder::new("results", [(Variable::TubesPerRow, vec![4.0, 8.0])]);
    let whole = folder.undisturbed();
    // A folder has the name of the file, so the file cannot be written.
    fs::create_dir(folder.0.join("results.json")).unwrap();
    let ended = folder.run("--json results.json");
    let told = errors(&ended);
    assert_eq!(ended.status.code(), Some(1), "{told}");
    assert!(told.contains("cannot be written to results.json"), "{told}");
    assert!(told.contains("kept in results.rescued.json"), "{told}");
    assert_eq!(folder.report("results.rescued.json"), whole);

    // A progress file that cannot be written is found before the designs are
    // rated, so there is nothing to keep.
    let ended = folder.run("--json other.json --checkpoint results.json");
    let told = errors(&ended);
    assert_eq!(ended.status.code(), Some(1), "{told}");
    assert!(
        told.contains("the progress cannot be saved to results.json"),
        "{told}"
    );
    assert!(!folder.has("other.json") && !folder.has("other.rescued.json"));
}

/// The film of the first coil is a number of its own. That of the second
/// follows from a correlation, because automatic selection calculated it.
#[test]
fn illustrative_the_command_says_where_the_air_film_of_the_designs_comes_from() {
    let folder = Folder::new("film", [(Variable::FinPitchM, vec![0.0018, 0.00203])]);
    let run = |name: &str| {
        let output = folder.run(&format!("--json {name}"));
        assert!(output.status.success(), "{}", errors(&output));
        let told = String::from_utf8_lossy(&output.stdout).into_owned();
        (told, folder.report(name))
    };
    let (told, report) = run("measured.json");
    let expected = "Air film 42.0 W/(m²·K) from the project in every design.";
    assert_eq!(told.lines().next(), Some(expected));
    assert_eq!(report.air_film_model, None);

    let mut fouled = Project::illustrative_predicted_airside(false);
    fouled.setup.air_fouling_m2k_w = 1e-4;
    let application = Application::of_model(fouled.setup.model);
    configure(
        &mut fouled,
        application,
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    save_project(&folder.0.join("coil.json"), &fouled).unwrap();
    let (told, report) = run("calculated.json");
    let model = AirsideModel::WangDry;
    let expected = format!("Air film calculated for each design by {}.", model.label());
    assert_eq!(told.lines().next(), Some(expected.as_str()));
    assert_eq!(report.air_film_model, Some(model));
    let films: Vec<_> = report.cases.iter().map(|c| c.air_film_w_m2k).collect();
    assert_ne!(films[0], films[1]);
    assert_eq!(films[1], Some(fouled.setup.air_film_w_m2k));
}

/// Another program opens the progress file while the study runs, as a virus
/// scanner, a backup or a viewer does, and does not let go of it.
#[cfg(windows)]
#[test]
fn illustrative_a_study_finishes_while_another_program_holds_its_progress_file() {
    use std::{os::windows::fs::OpenOptionsExt, process::Stdio, time::Duration};

    let step = |first: f64, by: f64| move |k: u32| first + by * f64::from(k);
    let folder = Folder::new(
        "held",
        [
            (Variable::LengthM, (0..12).map(step(0.4, 0.01)).collect()),
            (
                Variable::FinPitchM,
                (0..10).map(step(0.0018, 0.00002)).collect(),
            ),
        ],
    );
    let whole = folder.undisturbed();
    let progress = folder.0.join("progress.json");
    for _ in 0..10 {
        let mut running = folder
            .study("--json results.json --checkpoint progress.json --workers 2")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Others may read the file, but not replace it.
        let held = loop {
            let ended = running.try_wait().unwrap().is_some();
            let mut open = fs::OpenOptions::new();
            if let Ok(file) = open.read(true).share_mode(1).open(&progress) {
                break file;
            }
            assert!(!ended, "no progress file");
            std::thread::sleep(Duration::from_millis(1));
        };
        let ended = running.wait_with_output().unwrap();
        let told = errors(&ended);
        assert!(ended.status.success(), "{told}");
        assert_eq!(folder.report("results.json"), whole);
        let kept = folder.report("progress.json");
        drop(held);
        if kept.complete {
            // The study had ended before the file was held.
            fs::remove_file(&progress).unwrap();
            continue;
        }
        assert!(
            told.contains("the progress cannot be saved to progress.json"),
            "{told}"
        );
        assert!(told.contains("lacks the last designs"), "{told}");
        // The last good file is whole and goes on to the same results.
        assert_eq!(kept.cases, whole.cases[..kept.cases.len()]);
        let output = folder.run("--json again.json --checkpoint progress.json --resume");
        assert!(output.status.success(), "{}", errors(&output));
        assert_eq!(errors(&output), "");
        assert_eq!(folder.report("again.json"), whole);
        assert_eq!(folder.report("progress.json"), whole);
        // Only files with the names of the options are left.
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 6);
        return;
    }
    panic!("the study always ended before its progress file was held");
}
