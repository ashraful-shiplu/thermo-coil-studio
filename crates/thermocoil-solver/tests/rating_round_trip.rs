//! A rating written to JSON reads back unchanged, so a saved project keeps
//! its results.
//!
//! Analytical: every documented example is rated with the shipped property
//! tables, written, read back and written again, and the two texts must be
//! identical. No measured data is involved.

use std::path::PathBuf;

use thermocoil_core::model::{FluidBackend, Project};
use thermocoil_properties::providers_for;
use thermocoil_solver::{Rating, rate};

fn examples(coolprop: bool) -> Vec<(String, Project)> {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut list: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(".thermocoil.json"))
        .collect();
    list.sort();
    list.into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            let project: Project = serde_json::from_str(&text).unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, project)
        })
        .filter(|(_, p)| (p.fluid.backend == FluidBackend::CoolProp) == coolprop)
        .collect()
}

fn assert_round_trip(name: &str, project: &Project) {
    let library = std::env::var_os("THERMOCOIL_COOLPROP").map(PathBuf::from);
    let providers = providers_for(project, library.as_deref()).unwrap();
    let rating = rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    let written = serde_json::to_string(&rating).unwrap();
    let back: Rating = serde_json::from_str(&written).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(back.inputs, rating.inputs, "{name}");
    assert_eq!(back.segments.len(), rating.segments.len(), "{name}");
    assert_eq!(back.heat_to_air_w, rating.heat_to_air_w, "{name}");
    let again = serde_json::to_string(&back).unwrap();
    assert!(
        written == again,
        "{name}: the rating changed when read back"
    );
}

#[test]
fn analytical_ratings_of_the_examples_read_back_unchanged() {
    let list = examples(false);
    assert!(list.len() >= 30, "{}", list.len());
    for (name, project) in &list {
        assert_round_trip(name, project);
    }
}

/// The examples that use native CoolProp.
#[test]
#[ignore = "needs native CoolProp"]
fn analytical_coolprop_ratings_of_the_examples_read_back_unchanged() {
    let list = examples(true);
    assert!(!list.is_empty());
    for (name, project) in &list {
        assert_round_trip(name, project);
    }
}
