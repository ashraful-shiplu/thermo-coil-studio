//! Files that keep the designs of a study: the progress file while it runs,
//! and a last resort when its results cannot be written.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use thermocoil_solver::study::StudyReport;

use crate::{Result, write_json};

/// How long a save waits for another program to let go of the file, such as a
/// virus scanner or a backup: before and after a study, and while it runs.
const PATIENT: Duration = Duration::from_secs(2);
const BRIEF: Duration = Duration::from_millis(250);
/// The next save waits this many times as long as the last one took, so that
/// saving takes at most a twentieth of the study.
const SPACING: u32 = 20;

/// Keeps the progress file of a study while it runs.
///
/// Every save writes the whole study, so one that succeeds makes up for all
/// that were left out or failed before it. The last good file stays until
/// then. Call [`save`](Self::save) whenever [`Study::run`] shows the study,
/// and [`finish`](Self::finish) once the study has ended for any reason.
///
/// [`Study::run`]: thermocoil_solver::study::Study::run
pub struct ProgressFile {
    path: PathBuf,
    /// The results in the file and whether the study is complete there, once
    /// this run has written it.
    saved: Option<(usize, bool)>,
    next: Instant,
    problem: Option<String>,
}

impl ProgressFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            saved: None,
            next: Instant::now(),
            problem: None,
        }
    }

    /// Saves what the file lacks of a running study, unless the last save was
    /// just before.
    ///
    /// Only the first save returns an error, so that a file that cannot be
    /// written is found before the study takes its time. Later ones are tried
    /// again, and [`problem`](Self::problem) tells of them meanwhile.
    pub fn save(&mut self, study: &StudyReport) -> thermocoil_core::Result<()> {
        if self.saved.is_none() {
            return self
                .write(study, PATIENT)
                .map_err(thermocoil_core::Error::Input);
        }
        if self.lacks(study) && Instant::now() >= self.next {
            // `problem` keeps the reason.
            let _ = self.write(study, BRIEF);
        }
        Ok(())
    }

    /// Saves what the file still lacks after the study. Returns why it cannot.
    pub fn finish(&mut self, study: &StudyReport) -> std::result::Result<(), String> {
        if self.lacks(study) {
            self.write(study, PATIENT)
        } else {
            Ok(())
        }
    }

    /// Whether `study` went on since the last save. A study whose first save
    /// failed did not go on.
    fn lacks(&self, study: &StudyReport) -> bool {
        self.saved.is_some_and(|saved| saved != extent(study))
    }

    /// Why the last save failed.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    fn write(
        &mut self,
        study: &StudyReport,
        patience: Duration,
    ) -> std::result::Result<(), String> {
        let start = Instant::now();
        let saved = loop {
            match write_json(&self.path, study) {
                Err(_) if start.elapsed() < patience => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                saved => break saved,
            }
        };
        self.next = Instant::now() + SPACING * start.elapsed();
        match saved {
            Ok(()) => {
                (self.saved, self.problem) = (Some(extent(study)), None);
                Ok(())
            }
            Err(error) => {
                let problem = format!(
                    "the progress cannot be saved to {}: {error}",
                    self.path.display()
                );
                self.problem = Some(problem.clone());
                Err(problem)
            }
        }
    }
}

fn extent(study: &StudyReport) -> (usize, bool) {
    (study.result_count(), study.complete)
}

/// Writes a study whose results file `wanted` was not written, so that its
/// designs are not lost: to a new file beside that one, or else to the folder
/// for temporary files. Returns where it is.
pub fn rescue_study(wanted: &Path, study: &StudyReport) -> Result<PathBuf> {
    let stem = wanted.file_stem().unwrap_or_default().to_string_lossy();
    let write = |folder: &Path| -> Result<PathBuf> {
        let path = (1..)
            .map(|n| match n {
                1 => folder.join(format!("{stem}.rescued.json")),
                _ => folder.join(format!("{stem}.rescued-{n}.json")),
            })
            .find(|path| !path.exists())
            .expect("a free name");
        write_json(&path, study)?;
        Ok(path)
    };
    let beside = wanted.parent().unwrap_or(Path::new(""));
    write(beside).or_else(|_| write(&std::env::temp_dir()))
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::atomic::AtomicBool};

    use thermocoil_core::model::Project;
    use thermocoil_properties::{IdealMoistAir, WaterTable};
    use thermocoil_solver::study::{Study, StudyControl, StudySpec};

    use super::*;
    use crate::read_json;

    /// An empty folder of its own for one test.
    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("thermocoil-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        path
    }

    /// The illustrative study, after each design and when it is complete.
    fn stages() -> Vec<StudyReport> {
        let (project, spec) = (Project::illustrative(), StudySpec::illustrative());
        let study = Study::prepare(&project, &spec, &WaterTable, &IdealMoistAir).unwrap();
        let cancelled = AtomicBool::new(false);
        let control = StudyControl {
            cancelled: &cancelled,
            workers: 2,
            budget_mib: 32,
            rated: None,
        };
        let (mut report, mut stages) = (study.empty_report(), Vec::new());
        study
            .run(&mut report, &control, |r| {
                // A slow design shows the same study again.
                if stages.last() != Some(r) {
                    stages.push(r.clone());
                }
                Ok(())
            })
            .unwrap();
        assert!(stages.last().unwrap().complete);
        stages
    }

    fn saved(path: &Path) -> StudyReport {
        read_json(path).unwrap()
    }

    #[test]
    fn analytical_a_study_goes_on_while_its_progress_file_cannot_be_written() {
        let stages = stages();
        let folder = folder("progress");
        let path = folder.join("away").join("study.json");
        let away = path.parent().unwrap();

        // No folder yet: the first save fails, before the study has begun.
        let mut file = ProgressFile::new(path.clone());
        let refused = file.save(&stages[0]).unwrap_err().to_string();
        assert!(refused.contains("the progress cannot be saved to"));
        assert!(refused.contains("study.json"), "{refused}");
        assert_eq!(file.finish(&stages[0]), Ok(()));

        fs::create_dir(away).unwrap();
        file.save(&stages[0]).unwrap();
        assert_eq!((file.problem(), saved(&path)), (None, stages[0].clone()));

        // The folder goes, like a drive that is unplugged.
        fs::rename(away, folder.join("gone")).unwrap();
        file.next = Instant::now();
        file.save(&stages[1]).unwrap();
        assert!(file.problem().unwrap().contains("study.json"));
        // Not tried again at once, and the last good file is untouched.
        let tried = file.next;
        file.save(&stages[2]).unwrap();
        assert_eq!(file.next, tried);
        assert!(file.problem().is_some());
        let left: Vec<_> = fs::read_dir(folder.join("gone")).unwrap().collect();
        assert_eq!(left.len(), 1);
        assert_eq!(saved(&folder.join("gone").join("study.json")), stages[0]);

        // The folder is back, and one save holds every design, also when the
        // study has no new one.
        fs::rename(folder.join("gone"), away).unwrap();
        file.next = Instant::now();
        file.save(&stages[2]).unwrap();
        assert_eq!((file.problem(), saved(&path)), (None, stages[2].clone()));

        // A save so soon after another waits, until a later one or the end.
        let later = Instant::now() + Duration::from_secs(3600);
        file.next = later;
        file.save(&stages[3]).unwrap();
        assert_eq!(saved(&path), stages[2]);
        file.next = Instant::now();
        file.save(&stages[3]).unwrap();
        assert_eq!(saved(&path), stages[3]);
        // So is a design that waits for an earlier one.
        let last = stages.last().unwrap();
        let mut waiting = stages[3].clone();
        waiting.ahead.push(last.cases[9].clone());
        file.next = Instant::now();
        file.save(&waiting).unwrap();
        assert_eq!(saved(&path), waiting);
        file.next = later;
        file.save(last).unwrap();
        assert_eq!(saved(&path), waiting);
        assert_eq!(file.finish(last), Ok(()));
        assert_eq!(saved(&path), *last);
        // Nothing is left to save.
        fs::remove_file(&path).unwrap();
        file.next = Instant::now();
        file.save(last).unwrap();
        assert_eq!(file.finish(last), Ok(()));
        assert!(!path.exists());

        fs::remove_dir_all(folder).unwrap();
    }

    /// Another program has the file open, as a virus scanner does for a moment
    /// and some viewers for as long as they show it.
    #[cfg(windows)]
    #[test]
    fn analytical_a_progress_file_that_another_program_holds_is_saved_later() {
        use std::os::windows::fs::OpenOptionsExt;
        // Others may read the file, but not replace it.
        let hold = |path: &Path| fs::OpenOptions::new().read(true).share_mode(1).open(path);

        let stages = stages();
        let folder = folder("held");
        let path = folder.join("study.json");
        let mut file = ProgressFile::new(path.clone());
        file.save(&stages[0]).unwrap();

        // For a moment only: the save waits for it.
        let held = hold(&path).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        file.next = Instant::now();
        file.save(&stages[1]).unwrap();
        release.join().unwrap();
        file.finish(&stages[1]).unwrap();
        assert_eq!((file.problem(), saved(&path)), (None, stages[1].clone()));

        // For longer: the last good file stays readable, without leftovers.
        let held = hold(&path).unwrap();
        file.next = Instant::now();
        file.save(&stages[2]).unwrap();
        assert!(file.problem().is_some());
        assert_eq!(saved(&path), stages[1]);
        assert!(file.finish(&stages[2]).unwrap_err().contains("study.json"));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        drop(held);
        assert_eq!(file.finish(&stages[2]), Ok(()));
        assert_eq!((file.problem(), saved(&path)), (None, stages[2].clone()));

        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn analytical_a_study_without_a_results_file_is_rescued_beside_it() {
        let study = stages().pop().unwrap();
        let folder = folder("rescue");
        let wanted = folder.join("condenser study.json");
        for name in [
            "condenser study.rescued.json",
            "condenser study.rescued-2.json",
        ] {
            let path = rescue_study(&wanted, &study).unwrap();
            assert_eq!(path, folder.join(name));
            assert_eq!(saved(&path), study);
        }
        fs::remove_dir_all(&folder).unwrap();

        // Its folder is gone too.
        let path = rescue_study(&wanted, &study).unwrap();
        assert!(path.starts_with(std::env::temp_dir()));
        assert_eq!(saved(&path), study);
        fs::remove_file(path).unwrap();
    }
}
