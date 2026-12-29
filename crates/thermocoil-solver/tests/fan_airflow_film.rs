//! Air films that follow the airflow of a cabinet or a face map on coils whose
//! air pressure loss is not predicted: fouled fins, one louvered row, and flat
//! tubes with louvers outside the Kim and Bullard family.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data. The checks hold for any correlation: a vanishing fouling changes
//! nothing, and each face lane has the film of a separate coil that gets
//! exactly that lane's air.

use thermocoil_core::{
    Error,
    application::Application,
    cabinet::{AirflowGrid, Cabinet, FanPosition, KnownCoilDrop},
    circuit::{AirFaceMap, CircuitLayout, FaceTile},
    geometry::{FinCut, FinSlits},
    model::{AirsideModel, Applicability, HumidityInput, Project},
    segments::{SecondSegment, SegmentPlacement, SegmentSplit},
    units::{LengthM, MassFlowKgS},
};
use thermocoil_properties::{IdealMoistAir, providers_for};
use thermocoil_solver::{
    CabinetAirflow, Rating, rate,
    selection::{AirFilm, AirFilmMode, Selection, configure},
};

fn solve(project: &Project) -> Result<Rating, Error> {
    let providers = providers_for(project, None).unwrap();
    rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
}

fn select(project: &mut Project) -> Selection {
    let application = Application::of_model(project.setup.model);
    configure(project, application, AirFilmMode::Automatic, &IdealMoistAir)
}

fn airflow(rating: &Rating) -> &CabinetAirflow {
    rating.cabinet_airflow.as_ref().unwrap()
}

fn warned(rating: &Rating, text: &str) -> bool {
    rating.warnings.iter().any(|w| w.contains(text))
}

/// The front-fan example on a coarse mesh and airflow grid.
fn front() -> Project {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/r410a-front-fan-cabinet.thermocoil.json"
    ))
    .unwrap();
    project.setup.segments_per_leg = 6;
    project.cabinet.as_mut().unwrap().grid = AirflowGrid::Coarse;
    project
}

fn known_drop(project: &mut Project, pressure_drop_pa: f64) {
    project.cabinet.as_mut().unwrap().known_coil_drop = Some(KnownCoilDrop {
        pressure_drop_pa,
        face_velocity_m_s: 1.2,
    });
}

const LOUVER: FinCut = FinCut {
    height_m: LengthM(0.0011),
    pitch_m: LengthM(0.0024),
};

fn louvered() -> Project {
    let mut project = front();
    project.geometry.fin.as_mut().unwrap().louver = Some(LOUVER);
    project
}

/// One louvered row of 28 tubes in two circuits. It has no friction equation,
/// so the cabinet takes an illustrative known pressure drop.
fn one_louvered_row() -> Project {
    let mut project = louvered();
    (project.geometry.rows, project.geometry.tubes_per_row) = (1, 28);
    let mut layout = CircuitLayout::parallel(&project.geometry, 2).unwrap();
    layout.reverse_flow();
    project.circuit_layout = Some(layout);
    known_drop(&mut project, 12.0);
    project
}

fn slit() -> Project {
    let mut project = front();
    project.geometry.fin.as_mut().unwrap().slit = Some(FinSlits {
        height_m: LengthM(0.0010),
        count_per_row: 5,
        width_m: Some(LengthM(0.0015)),
        both_sides: false,
    });
    project
}

/// The coil with an equal one beside it, under fans of twice the airflow.
fn two_segments() -> Project {
    let mut project = front();
    project.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::SideBySide {
            gap_m: LengthM(0.0),
        },
        own: None,
        split: SegmentSplit::Equal,
    });
    project.fluid.mass_flow_kg_s.0 *= 2.0;
    for point in &mut project.fan_system.as_mut().unwrap().points {
        point.volume_flow_m3_s *= 2.0;
    }
    let mut cabinet = Cabinet::around(project.coil_size().unwrap(), FanPosition::Front);
    cabinet.grid = AirflowGrid::Coarse;
    project.cabinet = Some(cabinet);
    project
}

/// A flat-tube condenser under a small top fan. Louvers at 30° leave the Kim
/// and Bullard family, so the cabinet takes an illustrative known drop.
fn flat_tubes(louver_angle_deg: f64) -> Project {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/r410a-full-microchannel-condenser.thermocoil.json"
    ))
    .unwrap();
    let core = project.microchannel.as_mut().unwrap();
    core.generate_passes(32, 2).unwrap();
    core.louver_fin.as_mut().unwrap().angle_deg = louver_angle_deg;
    project.fluid.mass_flow_kg_s.0 = 0.0286;
    project.setup.segments_per_leg = 12;
    let top: Project = serde_json::from_str(include_str!(
        "../../../examples/r410a-top-fan-cabinet.thermocoil.json"
    ))
    .unwrap();
    project.fan_system = top.fan_system;
    for point in &mut project.fan_system.as_mut().unwrap().points {
        point.volume_flow_m3_s *= 0.4;
    }
    let mut cabinet = Cabinet::around(project.coil_size().unwrap(), FanPosition::Top);
    cabinet.grid = AirflowGrid::Coarse;
    project.cabinet = Some(cabinet);
    if louver_angle_deg > 27.0 {
        known_drop(&mut project, 30.0);
    }
    project
}

fn fouled(mut project: Project, m2k_w: f64) -> Project {
    project.setup.air_fouling_m2k_w = m2k_w;
    project
}

/// Relative mass flux rising from `low` at the bottom tiles to `2 − low` at
/// the top.
fn face_map(low: f64) -> AirFaceMap {
    AirFaceMap {
        x_tiles: 1,
        y_tiles: 4,
        tiles: (0..4)
            .map(|row| FaceTile {
                mass_flux_weight: low + 2.0 * (1.0 - low) * f64::from(row) / 3.0,
                dry_bulb_k: None,
                humidity: None,
            })
            .collect(),
    }
}

/// The largest relative difference between the film of a face lane and the film
/// that the selector calculates for a flat coil without a cabinet, whose whole
/// face gets exactly that lane's air.
fn largest_film_difference(project: &Project, rating: &Rating) -> f64 {
    let lanes = &rating.air_face_lanes;
    assert!(!lanes.is_empty());
    let flat = project.setup.model.is_microchannel();
    let last = lanes.iter().map(|lane| lane.position).max().unwrap();
    // The outer tubes of a finned flat-tube core face half an air gap.
    let share = |position| {
        if flat && (position == 0 || position == last) {
            0.5
        } else {
            1.0
        }
    };
    let whole: f64 = lanes.iter().map(|lane| share(lane.position)).sum();
    let mut largest = 0.0_f64;
    for lane in lanes.iter().step_by(11) {
        let mut alone = project.clone();
        alone.cabinet = None;
        alone.fan_system = None;
        alone.air_face_map = None;
        alone.air.volume_flow_m3_s = None;
        alone.air.dry_air_mass_flow_kg_s =
            MassFlowKgS(lane.dry_air_mass_flow_kg_s * whole / share(lane.position));
        alone.air.pressure_pa = lane.air_in.pressure_pa;
        alone.air.dry_bulb_k = lane.air_in.temperature_k;
        alone.air.humidity = HumidityInput::HumidityRatio(lane.air_in.humidity_ratio_kg_kgda);
        let film = select(&mut alone).air_film.film_w_m2k();
        largest = largest.max((lane.air_film_w_m2k / film - 1.0).abs());
    }
    largest
}

#[test]
fn analytical_vanishing_fouling_keeps_the_heat_of_clean_fins_in_a_cabinet() {
    // Fouling of 1e-12 m²·K/W is far below a millionth of the film resistance.
    // Were the film held at an assumed airflow, the heat would move by up to
    // 4.2%.
    std::thread::scope(|scope| {
        for (name, clean) in [
            ("plain", front()),
            ("louvered", louvered()),
            ("slit", slit()),
            ("two segments", two_segments()),
        ] {
            scope.spawn(move || {
                let mut heat = [0.0; 3];
                for (heat, fouling) in heat.iter_mut().zip([0.0, 1e-12, 1e-4]) {
                    let mut project = fouled(clean.clone(), fouling);
                    let selection = select(&mut project);
                    assert!(selection.is_ready(), "{name}: {:?}", selection.issues);
                    assert!(matches!(selection.air_film, AirFilm::Predicted { .. }));
                    assert!(!project.setup.airside_model.is_prescribed());
                    let rating = solve(&project).unwrap();
                    let foul = fouling > 0.0;
                    assert_eq!(rating.air_pressure_loss_pa.is_none(), foul, "{name}");
                    assert_eq!(warned(&rating, "pressure drop of clean fins"), foul);
                    assert_eq!(warned(&rating, "entered air fouling"), foul);
                    assert_eq!(
                        airflow(&rating).coil_loss_source.label(),
                        if foul {
                            "clean fin correlation"
                        } else {
                            "fin correlation"
                        }
                    );
                    *heat = rating.heat_to_air_w;
                }
                let [clean, trace, dirty] = heat;
                assert!((trace / clean - 1.0).abs() < 5e-4, "{name}: {heat:?}");
                assert!(dirty < trace, "{name}: {heat:?}");
            });
        }
    });
}

#[test]
fn illustrative_face_lanes_have_the_film_of_a_coil_with_their_own_air() {
    std::thread::scope(|scope| {
        for (name, project, model) in [
            (
                "louvered",
                fouled(louvered(), 1e-4),
                AirsideModel::WangLouverDry,
            ),
            (
                "one louvered row",
                one_louvered_row(),
                AirsideModel::WangLouverDry,
            ),
            (
                "flat tubes",
                fouled(flat_tubes(25.0), 1e-4),
                AirsideModel::ChangWangLouverDry,
            ),
            (
                "steep louvers",
                flat_tubes(30.0),
                AirsideModel::ChangWangLouverDry,
            ),
        ] {
            scope.spawn(move || {
                let mut project = project;
                let selection = select(&mut project);
                assert!(selection.is_ready(), "{name}: {:?}", selection.issues);
                assert_eq!(project.setup.airside_model, model, "{name}");
                assert!(
                    selection
                        .notes
                        .iter()
                        .any(|n| n.contains("recalculates it"))
                );
                let rating = solve(&project).unwrap();
                assert!(rating.air_pressure_loss_pa.is_none(), "{name}");
                let largest = largest_film_difference(&project, &rating);
                assert!(largest < 1e-12, "{name}: {largest}");
                // The fans settle at another airflow than the assumed one.
                let assumed = selection.air_film.film_w_m2k();
                let mean = rating.mean_lane_film_w_m2k().unwrap();
                assert!((mean / assumed - 1.0).abs() > 0.02, "{name}: {mean}");
            });
        }
    });
}

#[test]
fn illustrative_entered_film_stays_fixed_and_a_fan_curve_flags_it() {
    let mut project = front();
    project.setup.airside_model = AirsideModel::Prescribed;
    project.setup.air_film_w_m2k = 55.0;
    let fixed = "does not follow the airflow of the fans";
    let rating = solve(&project).unwrap();
    assert!(
        rating
            .air_face_lanes
            .iter()
            .all(|l| l.air_film_w_m2k == 55.0)
    );
    assert!(rating.mean_lane_film_w_m2k().is_none());
    assert!(warned(&rating, fixed), "{:?}", rating.warnings);
    // An entered airflow is the one that the film was entered for.
    let volume = rating.fan_operating_point.unwrap().volume_flow_m3_s;
    project.fan_system = None;
    project.air.volume_flow_m3_s = Some(volume);
    project.air.dry_air_mass_flow_kg_s = project
        .air_mass_from_volume(&IdealMoistAir)
        .unwrap()
        .unwrap();
    assert!(!warned(&solve(&project).unwrap(), fixed));
}

#[test]
fn analytical_uniform_face_map_keeps_the_film_calculated_for_the_whole_face() {
    let round = |rows, louver| {
        let mut project = Project::illustrative_predicted_airside(false);
        project.setup.applicability = Applicability::Extended;
        project.geometry.rows = rows;
        project.geometry.fin.as_mut().unwrap().louver = louver;
        project
    };
    let mut steep = Project::illustrative_louvered_microchannel();
    let core = steep.microchannel.as_mut().unwrap();
    core.louver_fin.as_mut().unwrap().angle_deg = 30.0;
    for (name, project) in [
        ("fouled plain", fouled(round(4, None), 1e-4)),
        ("fouled louvered", fouled(round(4, Some(LOUVER)), 1e-4)),
        ("one louvered row", round(1, Some(LOUVER))),
        ("steep louvers", steep.clone()),
        ("fouled steep louvers", fouled(steep, 1e-4)),
    ] {
        // Even air: the film is one number, entered for the whole face.
        let mut even = project.clone();
        let selection = select(&mut even);
        assert!(selection.is_ready(), "{name}: {:?}", selection.issues);
        let AirFilm::Calculated { model, film_w_m2k } = selection.air_film else {
            panic!("{name}: {:?}", selection.air_film);
        };
        assert!(even.setup.airside_model.is_prescribed(), "{name}");
        assert_eq!(even.setup.air_film_w_m2k, film_w_m2k);
        // Under a face map the lanes calculate it.
        let mut mapped = project;
        mapped.air_face_map = Some(face_map(1.0));
        assert!(select(&mut mapped).is_ready());
        assert_eq!(mapped.setup.airside_model, model, "{name}");
        let lanes = solve(&mapped).unwrap();
        for lane in &lanes.air_face_lanes {
            assert!((lane.air_film_w_m2k / film_w_m2k - 1.0).abs() < 1e-12);
        }
        let mut entered = even.clone();
        entered.air_face_map = mapped.air_face_map.clone();
        for reference in [solve(&even).unwrap(), solve(&entered).unwrap()] {
            let change = lanes.heat_to_air_w / reference.heat_to_air_w - 1.0;
            assert!(change.abs() < 1e-9, "{name}: {change}");
            assert!(reference.air_pressure_loss_pa.is_none());
        }
        assert!(lanes.air_pressure_loss_pa.is_none(), "{name}");
        // The same rule without a map: the rating evaluates the correlation.
        let mut stated = even;
        stated.setup.airside_model = model;
        stated.setup.air_film_w_m2k = 0.0;
        let heat = solve(&stated).unwrap().heat_to_air_w;
        assert!((heat / lanes.heat_to_air_w - 1.0).abs() < 1e-9, "{name}");
    }
}

#[test]
fn illustrative_lanes_with_little_air_keep_the_least_film_of_cut_fins() {
    // A twentieth of the mean flux leaves the bottom tiles below a collar
    // Reynolds number of 150, where the cut-fin equations are not evaluated.
    let mut project = Project::illustrative_predicted_airside(false);
    project.setup.applicability = Applicability::Extended;
    project.geometry.fin.as_mut().unwrap().louver = Some(LOUVER);
    project.air_face_map = Some(face_map(0.05));
    let mut one_row = project.clone();
    one_row.geometry.rows = 1;
    for mut project in [fouled(project.clone(), 1e-4), one_row] {
        let selection = select(&mut project);
        assert!(selection.is_ready(), "{:?}", selection.issues);
        let rating = solve(&project).unwrap();
        let films = rating.air_face_lanes.iter().map(|l| l.air_film_w_m2k);
        let least = films.clone().fold(f64::INFINITY, f64::min);
        assert!(least > 0.0 && films.clone().any(|film| film > 1.5 * least));
        // The rating lists the flow of the lane, not the one of its film.
        let listed = rating
            .extrapolations
            .iter()
            .find(|e| e.quantity == "collar Reynolds number")
            .unwrap_or_else(|| panic!("{:?}", rating.extrapolations));
        assert!(listed.minimum < 150.0, "{listed}");
        project.setup.applicability = Applicability::Published;
        let error = solve(&project).unwrap_err().to_string();
        assert!(error.contains("collar Reynolds number"), "{error}");
    }
    // Clean fins also need the friction of that lane, so they stop.
    assert!(select(&mut project).is_ready());
    let error = solve(&project).unwrap_err().to_string();
    assert!(error.contains("at least 150"), "{error}");
}

#[test]
fn illustrative_wet_one_row_louver_follows_a_face_map() {
    let mut project = Project::illustrative_predicted_airside(true);
    project.setup.applicability = Applicability::Extended;
    project.geometry.rows = 1;
    project.geometry.fin.as_mut().unwrap().louver = Some(LOUVER);
    project.air.humidity = HumidityInput::RelativeHumidity(0.7);
    project.air_face_map = Some(face_map(0.6));
    let selection = select(&mut project);
    assert!(selection.is_ready(), "{:?}", selection.issues);
    assert!(matches!(
        selection.air_film,
        AirFilm::DrySurfaceEstimate {
            model: AirsideModel::WangLouverDry,
            ..
        }
    ));
    let rating = solve(&project).unwrap();
    assert!(rating.air_pressure_loss_pa.is_none());
    assert!(warned(&rating, "sensible film"), "{:?}", rating.warnings);
    assert!(
        rating
            .airside_condensation
            .unwrap()
            .transfer
            .condensate_kg_s
            > 0.0
    );
    let films = rating.air_face_lanes.iter().map(|l| l.air_film_w_m2k);
    let least = films.clone().fold(f64::INFINITY, f64::min);
    assert!(films.fold(0.0, f64::max) > 1.1 * least);
}

#[test]
fn illustrative_fan_without_a_cabinet_still_needs_a_predicted_pressure_loss() {
    let example: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-r32-condenser-fan.thermocoil.json"
    ))
    .unwrap();
    let mut one_row = example.clone();
    one_row.geometry.rows = 1;
    one_row.geometry.fin.as_mut().unwrap().louver = Some(LOUVER);
    for project in [fouled(example, 1e-4), one_row] {
        let mut selected = project.clone();
        let selection = select(&mut selected);
        assert!(
            selection
                .issues
                .iter()
                .any(|issue| issue.message.contains("fan operating point")),
            "{:?}",
            selection.issues
        );
        // Stating the correlation does not help, because it gives the film only.
        for model in [AirsideModel::WangDry, AirsideModel::WangLouverDry] {
            let mut stated = project.clone();
            stated.setup.airside_model = model;
            assert!(matches!(solve(&stated), Err(Error::Unsupported(_))));
        }
    }
}
