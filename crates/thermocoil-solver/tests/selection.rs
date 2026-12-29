//! Duty-based selection applied to the bundled illustrative examples.
//! These are analytical consistency checks. No measured data are involved.

use std::path::Path;

use thermocoil_core::{
    application::Application,
    circuit::{AirFaceMap, FaceTile},
    model::{AirsideModel, Project},
};
use thermocoil_properties::{IdealMoistAir, providers_for};
use thermocoil_solver::{
    rate,
    selection::{AirFilm, AirFilmMode, agrees_with, configure, unchanged},
};

fn examples() -> Vec<(String, Project)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut projects: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_name()?.to_str()?.to_owned();
            name.ends_with(".thermocoil.json").then(|| {
                let text = std::fs::read_to_string(&path).unwrap();
                (name, serde_json::from_str(&text).unwrap())
            })
        })
        .collect();
    projects.sort_by(|a, b| a.0.cmp(&b.0));
    projects
}

#[test]
#[ignore = "exploratory survey of every bundled example"]
fn illustrative_survey_examples() {
    for (name, original) in examples() {
        let application = Application::of_model(original.setup.model);
        let mut project = original.clone();
        let selection = configure(
            &mut project,
            application,
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        let library = std::env::var_os("THERMOCOIL_COOLPROP").map(std::path::PathBuf::from);
        let outcome = if selection.is_ready() {
            match providers_for(&project, library.as_deref()) {
                Ok(p) => match rate(&project, p.fluid.as_ref(), p.air.as_ref(), None) {
                    Ok(r) => format!("rated {:.3} kW", r.heat_to_air_w / 1000.0),
                    Err(e) => format!("RATE ERROR {e}"),
                },
                Err(e) => format!("no providers: {e}"),
            }
        } else {
            format!(
                "ISSUES {:?}",
                selection
                    .issues
                    .iter()
                    .map(|i| i.message.as_str())
                    .collect::<Vec<_>>()
            )
        };
        println!(
            "{name}: {} -> {} / {} | {outcome}",
            original.setup.model.label(),
            selection.model.label(),
            selection.airside_model.label()
        );
    }
}

#[test]
fn illustrative_whole_path_examples_rate_unchanged_after_selection() {
    // Examples already on whole-path models with dry surfaces keep their models
    // and produce the identical rating after automatic selection.
    for name in [
        "dry-predicted-airside.thermocoil.json",
        "dry-herringbone-water.thermocoil.json",
        "dry-r134a-staggered-condenser.thermocoil.json",
        "dry-r32-staggered-condenser.thermocoil.json",
        "dry-r410a-staggered-condenser.thermocoil.json",
        "dry-herringbone-r410a.thermocoil.json",
        "dry-r32-condenser-fan.thermocoil.json",
    ] {
        let (_, original) = examples()
            .into_iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("missing {name}"));
        let mut project = original.clone();
        let selection = configure(
            &mut project,
            Application::of_model(original.setup.model),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert!(selection.is_ready(), "{name}: {:?}", selection.issues);
        assert_eq!(project, original, "{name}: selection changed the project");
        assert_ne!(selection.airside_model, AirsideModel::Prescribed, "{name}");
        let p = providers_for(&project, None).unwrap();
        rate(&project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap();
    }
}

/// Rates a wet coil as its file describes it, with the correlation of the air
/// film, and after selection, with the film that follows from it.
fn film_of_the_named_correlation_rates_the_same(name: &str, library: Option<&Path>) {
    let (_, stored) = examples().into_iter().find(|(n, _)| n == name).unwrap();
    let application = Application::of_model(stored.setup.model);
    let mode = AirFilmMode::Automatic;
    assert!(agrees_with(&stored, application, mode, &IdealMoistAir));
    let mut chosen = stored.clone();
    configure(&mut chosen, application, mode, &IdealMoistAir);
    assert_ne!(chosen.setup.airside_model, stored.setup.airside_model);
    let [named, written] = [&stored, &chosen].map(|project| {
        let p = providers_for(project, library).unwrap();
        rate(project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap()
    });
    assert_eq!(named.heat_to_air_w, written.heat_to_air_w);
    assert_eq!(
        named.total_fluid_pressure_loss_pa,
        written.total_fluid_pressure_loss_pa
    );
    assert_eq!(named.air_pressure_loss_pa, None);
    assert_eq!(written.air_pressure_loss_pa, None);
}

#[test]
fn illustrative_wet_water_coil_rates_the_same_after_selection() {
    film_of_the_named_correlation_rates_the_same("grooved-chilled-water.thermocoil.json", None);
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_wet_evaporator_rates_the_same_after_selection() {
    let native = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    film_of_the_named_correlation_rates_the_same(
        "grooved-r410a-wet-evaporator.thermocoil.json",
        Some(Path::new(&native)),
    );
}

/// Automatic selection writes the film of these coils as a number. A stored
/// number that differs from it by rounding only stays, so that the project
/// remains the one that was rated. Any other one is replaced.
#[test]
fn illustrative_written_air_film_leaves_the_rounding_of_a_stored_one() {
    let example = |name: &str| {
        let file = format!("{name}.thermocoil.json");
        let found = examples().into_iter().find(|(n, _)| *n == file);
        found.unwrap_or_else(|| panic!("missing {file}")).1
    };
    let wet = example("grooved-chilled-water");
    let mut uneven = wet.clone();
    uneven.air_face_map = Some(AirFaceMap {
        x_tiles: 1,
        y_tiles: 2,
        tiles: [1.2, 0.8]
            .map(|mass_flux_weight| FaceTile {
                mass_flux_weight,
                ..FaceTile::default()
            })
            .to_vec(),
    });
    let mut fouled = example("dry-r410a-staggered-condenser");
    fouled.setup.air_fouling_m2k_w = 1e-4;
    let flat = example("r32-full-microchannel-condenser");
    // At its own airflow, no louver correlation covers this wet slab.
    let mut wet_flat = example("r410a-wet-microchannel-boiling");
    wet_flat.air.dry_air_mass_flow_kg_s.0 /= 30.0;
    for (coil, project, correlation) in [
        ("wet", wet, AirsideModel::WangDry),
        ("wet with uneven air", uneven, AirsideModel::WangDry),
        ("fouled", fouled, AirsideModel::WangDry),
        ("flat", flat, AirsideModel::ChangWangLouverDry),
        ("wet and flat", wet_flat, AirsideModel::KimBullardLouverDry),
    ] {
        let application = Application::of_model(project.setup.model);
        let mode = AirFilmMode::Automatic;
        let mut written = project;
        let film = configure(&mut written, application, mode, &IdealMoistAir).air_film;
        let (AirFilm::DrySurfaceEstimate { model, film_w_m2k }
        | AirFilm::Calculated { model, film_w_m2k }) = film
        else {
            panic!("{coil}: {film:?}");
        };
        assert_eq!(model, correlation, "{coil}");
        assert_eq!(written.setup.air_film_w_m2k, film_w_m2k, "{coil}");
        for (factor, stays) in [
            (1.0 - 1e-12, true),
            (1.0 + 1e-12, true),
            (1.0 - 1e-6, false),
            (1.0 + 1e-6, false),
        ] {
            let mut stored = written.clone();
            stored.setup.air_film_w_m2k *= factor;
            let goes_on = unchanged(&stored, application, &IdealMoistAir);
            assert_eq!(goes_on == Some(mode), stays, "{coil}");
            let mut again = stored.clone();
            configure(&mut again, application, mode, &IdealMoistAir);
            assert_eq!(
                again,
                if stays { stored } else { written.clone() },
                "{coil}"
            );
        }
    }
}

#[test]
fn analytical_fan_curve_airflow_chooses_the_air_film_without_a_stored_airflow() {
    // A fan curve sets the airflow, so a stored airflow of zero must neither
    // stop the predicted film from being chosen nor change the rating.
    let (_, original) = examples()
        .into_iter()
        .find(|(n, _)| n == "dry-r32-condenser-fan.thermocoil.json")
        .unwrap();
    let rated = |project: &Project| {
        let p = providers_for(project, None).unwrap();
        rate(project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap()
    };
    let reference = rated(&original);
    for volume in [None, Some(0.0)] {
        let mut project = original.clone();
        project.air.dry_air_mass_flow_kg_s.0 = 0.0;
        project.air.volume_flow_m3_s = volume;
        let stored = project.clone();
        let selection = configure(
            &mut project,
            Application::of_model(original.setup.model),
            AirFilmMode::Automatic,
            &IdealMoistAir,
        );
        assert!(selection.is_ready(), "{volume:?}: {:?}", selection.issues);
        assert_eq!(selection.airside_model, AirsideModel::WangDry, "{volume:?}");
        assert_eq!(project, stored, "{volume:?}: selection changed the project");
        let rating = rated(&project);
        assert_eq!(rating.heat_to_air_w, reference.heat_to_air_w, "{volume:?}");
    }
}
