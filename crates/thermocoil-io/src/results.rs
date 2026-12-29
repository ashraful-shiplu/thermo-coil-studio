//! Results kept beside a saved project, so that it opens with them.
//!
//! The project file holds only inputs: the command line rates it, and other
//! versions read it. The last rating and design study go to a second file
//! next to it, `<project>.results.json`.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use thermocoil_solver::{
    Field, Rating,
    study::{StudyReport, StudySpec},
};

use crate::{Error, Result, atomic_write, read_json};

pub const RESULTS_FORMAT: &str = "thermocoil-results/1";

/// What the desktop app saves with a project.
#[derive(Default)]
pub struct ProjectResults {
    /// The rating of the project as saved.
    pub rating: Option<Arc<Rating>>,
    /// The study set up on the Design Discovery page.
    pub study_setup: Option<StudySpec>,
    /// The last study run, with its results.
    pub study: Option<StudyReport>,
}

/// What is saved: the same parts as [ProjectResults], borrowed.
#[derive(Clone, Copy, Default)]
pub struct ResultsToSave<'a> {
    pub rating: Option<&'a Rating>,
    pub study_setup: Option<&'a StudySpec>,
    pub study: Option<&'a StudyReport>,
}

impl ResultsToSave<'_> {
    pub fn is_empty(&self) -> bool {
        self.rating.is_none() && self.study_setup.is_none() && self.study.is_none()
    }
}

#[derive(Serialize)]
struct Written<'a> {
    format: &'static str,
    software_version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rating: Option<&'a Rating>,
    /// The cabinet airflow in every cell, which the rating leaves out.
    #[serde(skip_serializing_if = "Option::is_none")]
    cabinet_field: Option<&'a Field>,
    #[serde(skip_serializing_if = "Option::is_none")]
    study_setup: Option<&'a StudySpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    study: Option<&'a StudyReport>,
}

#[derive(Deserialize)]
struct Read {
    format: String,
    #[serde(default)]
    rating: Option<Rating>,
    #[serde(default)]
    cabinet_field: Option<Field>,
    #[serde(default)]
    study_setup: Option<StudySpec>,
    #[serde(default)]
    study: Option<StudyReport>,
}

/// The results file of a project file: `coil.json` keeps its results in
/// `coil.results.json`.
pub fn results_path(project: &Path) -> PathBuf {
    let name = project
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = match name.len().checked_sub(5) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".json") => {
            &name[..cut]
        }
        _ => name.as_str(),
    };
    project.with_file_name(format!("{stem}.results.json"))
}

/// Whether a file is the results file of a project rather than a project.
pub fn is_results_file(path: &Path) -> bool {
    path.file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|n| n.ends_with(".results.json"))
}

/// Writes the results beside the project, or removes an earlier results
/// file when there are none, so the project never opens with stale ones.
pub fn save_project_results(project: &Path, results: ResultsToSave<'_>) -> Result<()> {
    let path = results_path(project);
    if results.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    let rating = results.rating;
    let written = Written {
        format: RESULTS_FORMAT,
        software_version: env!("CARGO_PKG_VERSION"),
        rating,
        cabinet_field: rating
            .and_then(|r| r.cabinet_airflow.as_ref())
            .and_then(|flow| flow.field.as_deref()),
        study_setup: results.study_setup,
        study: results.study,
    };
    atomic_write(&path, |out| {
        serde_json::to_writer(&mut *out, &written)?;
        out.write_all(b"\n")?;
        Ok(())
    })
}

/// Reads the results saved beside a project. `None` when it has none.
pub fn load_project_results(project: &Path) -> Result<Option<ProjectResults>> {
    let path = results_path(project);
    if !path.is_file() {
        return Ok(None);
    }
    let read: Read = read_json(&path)?;
    if read.format != RESULTS_FORMAT {
        return Err(Error::Domain(thermocoil_core::Error::Input(format!(
            "{} is in format {}, which this version cannot read",
            path.display(),
            read.format
        ))));
    }
    let rating = read.rating.map(|mut rating| {
        if let Some(flow) = rating.cabinet_airflow.as_mut() {
            flow.field = read.cabinet_field.map(Arc::new);
        }
        Arc::new(rating)
    });
    Ok(Some(ProjectResults {
        rating,
        study_setup: read.study_setup,
        study: read.study,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_results_file_sits_beside_the_project() {
        let folder = Path::new("coils");
        assert_eq!(
            results_path(&folder.join("coil.json")),
            folder.join("coil.results.json")
        );
        assert_eq!(
            results_path(&folder.join("pair.thermocoil.JSON")),
            folder.join("pair.thermocoil.results.json")
        );
        assert_eq!(
            results_path(&folder.join("odd")),
            folder.join("odd.results.json")
        );
        assert!(is_results_file(Path::new("a.Results.json")));
        assert!(!is_results_file(Path::new("a.json")));
    }
}
