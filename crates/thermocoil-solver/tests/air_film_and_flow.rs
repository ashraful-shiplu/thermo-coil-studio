//! Calculated air films and volumetric airflow input.
//!
//! All cases are illustrative or analytical. None is compared with measured
//! coil data.

use thermocoil_core::{
    application::{Application, CoilFamily, Duty},
    model::{AirProperties, AirsideModel, Applicability, Project},
};
use thermocoil_properties::{IdealMoistAir, providers_for};
use thermocoil_solver::{
    Rating, rate,
    selection::{AirFilm, AirFilmMode, configure},
};

fn solve(project: &Project) -> Rating {
    let p = providers_for(project, None).unwrap();
    rate(project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap()
}

#[test]
fn analytical_volume_flow_gives_the_same_rating_as_the_equivalent_mass_flow() {
    let by_mass = Project::illustrative();
    let inlet = IdealMoistAir
        .at_temperature(
            by_mass.air.pressure_pa,
            by_mass.air.dry_bulb_k,
            by_mass.air.humidity,
        )
        .unwrap();
    let mut by_volume = by_mass.clone();
    // V̇ = ṁ_da · v, with v the inlet volume per kilogram of dry air.
    let volume = by_mass.air.dry_air_mass_flow_kg_s.0 * inlet.volume_m3_kgda;
    by_volume.air.volume_flow_m3_s = Some(volume);
    by_volume.air.dry_air_mass_flow_kg_s.0 = 0.0; // ignored when a volume is entered
    let a = solve(&by_mass);
    let b = solve(&by_volume);
    let derived = b.inputs.air.dry_air_mass_flow_kg_s.0;
    assert!((derived - by_mass.air.dry_air_mass_flow_kg_s.0).abs() < 1e-14);
    assert!((a.heat_to_air_w - b.heat_to_air_w).abs() < 1e-9 * a.heat_to_air_w.abs());
    // A warmer, more humid inlet at the same volume carries less dry air.
    let mut humid = by_volume.clone();
    humid.air.dry_bulb_k.0 += 10.0;
    let lighter = solve(&humid).inputs.air.dry_air_mass_flow_kg_s.0;
    assert!(lighter < derived);
    by_volume.air.volume_flow_m3_s = Some(-1.0);
    let p = providers_for(&by_volume, None).unwrap();
    assert!(rate(&by_volume, p.fluid.as_ref(), p.air.as_ref(), None).is_err());
}

#[test]
fn illustrative_inline_plain_fins_get_a_calculated_channel_film() {
    let mut project = Project::illustrative_condenser();
    project.setup.air_film_w_m2k = 0.0;
    let application = Application::new(CoilFamily::FinTube, Duty::Condenser);
    let s = configure(
        &mut project,
        application,
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    assert!(s.is_ready(), "{:?}", s.issues);
    assert_eq!(project.setup.airside_model, AirsideModel::FinChannel);
    let AirFilm::Predicted { model, film_w_m2k } = s.air_film else {
        panic!("expected a calculated film, got {:?}", s.air_film);
    };
    assert_eq!(model, AirsideModel::FinChannel);
    // The film is no safe estimate, and the setup page and the rating say so.
    let short = "can be too high, mostly below 2 m/s face velocity, or too low, mostly in faster air and with fins 4 mm or more apart.";
    let setup = s.notes.iter().find(|n| n.contains("Re_Dh")).unwrap();
    assert!(setup.contains(short), "{setup}");
    let r = solve(&project);
    let start = "The air film treats the plain fins as continuous parallel plates";
    let note = r.warnings.iter().find(|n| n.starts_with(start)).unwrap();
    assert!(note.contains("can be too high or too low"), "{note}");
    let c = r.channel_airside_performance.unwrap();
    assert!((c.film_w_m2k - film_w_m2k).abs() < 1e-9 * film_w_m2k);
    assert!(
        r.segments
            .iter()
            .all(|seg| seg.air_film_w_m2k == c.film_w_m2k)
    );
    assert!(r.segments.iter().all(|seg| seg.fluid_film_w_m2k > 0.0));
    assert!(r.air_pressure_loss_pa.is_none());
    assert_eq!(r.model_version, "dry-r134a-condenser/2");

    // Published mode keeps the published correlations only.
    let mut published = Project::illustrative_condenser();
    published.setup.applicability = Applicability::Published;
    let s = configure(
        &mut published,
        application,
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    assert!(matches!(s.air_film, AirFilm::Entered { .. }));
}

#[test]
fn illustrative_wet_inline_coil_uses_the_channel_film_as_its_sensible_film() {
    let mut project = Project::illustrative_wet_chilled_water();
    let application = Application::new(CoilFamily::FinTube, Duty::WaterCoil);
    // The bare-tube example has no implemented air film correlation.
    let s = configure(
        &mut project.clone(),
        application,
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    assert!(matches!(s.air_film, AirFilm::Entered { .. }));
    // Plain plate fins on the same inline bank give a calculated sensible film.
    project.geometry.fin = Project::illustrative().geometry.fin;
    project.geometry.arrangement = thermocoil_core::geometry::Arrangement::Inline;
    let s = configure(
        &mut project,
        application,
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    let AirFilm::DrySurfaceEstimate { model, film_w_m2k } = s.air_film else {
        panic!("expected the dry-surface estimate, got {:?}", s.air_film);
    };
    assert_eq!(model, AirsideModel::FinChannel);
    assert_eq!(project.setup.airside_model, AirsideModel::Prescribed);
    assert_eq!(project.setup.air_film_w_m2k, film_w_m2k);
    assert!(s.is_ready(), "{:?}", s.issues);
    let r = solve(&project);
    assert!(r.segments.iter().all(|seg| seg.fluid_film_w_m2k > 0.0));
}
