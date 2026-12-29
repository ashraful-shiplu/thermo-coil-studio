//! Coils in a cabinet with a calculated airflow, with the fan in front of the
//! coil and on top.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! face velocities: the checks are flow and pressure balances, symmetry and
//! consistency with ratings that enter the same airflow.

use std::sync::atomic::{AtomicBool, Ordering};

use thermocoil_core::{
    Error,
    cabinet::{
        AirDirection, AirflowGrid, Cabinet, CabinetBox, CabinetFan, FanPosition, KnownCoilDrop,
    },
    geometry::Arrangement,
    model::{AirsideModel, Applicability, Project},
    shape::{AirInletSide, CoilShape, ShapePreset},
    units::LengthM,
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{
    CabinetAirflow, CoilLossSource, Control, Progress, Rating, rate,
    study::{Axis, Domain, Level, Metric, Study, StudyControl, StudySpec, Variable},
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

fn front() -> Project {
    serde_json::from_str(include_str!(
        "../../../examples/r410a-front-fan-cabinet.thermocoil.json"
    ))
    .unwrap()
}

fn top() -> Project {
    serde_json::from_str(include_str!(
        "../../../examples/r410a-top-fan-cabinet.thermocoil.json"
    ))
    .unwrap()
}

fn airflow(rating: &Rating) -> &CabinetAirflow {
    rating.cabinet_airflow.as_ref().unwrap()
}

/// Mean velocity of the rows or columns of face tiles.
fn profile(airflow: &CabinetAirflow, upward: bool) -> Vec<f64> {
    let [nx, nz] = airflow.tiles.map(|n| n as usize);
    let v = &airflow.tile_velocities_m_s;
    if upward {
        (0..nz)
            .map(|j| v[j * nx..(j + 1) * nx].iter().sum::<f64>() / nx as f64)
            .collect()
    } else {
        (0..nx)
            .map(|i| (0..nz).map(|j| v[j * nx + i]).sum::<f64>() / nz as f64)
            .collect()
    }
}

/// Balances that hold for every cabinet.
fn assert_balanced(project: &Project, rating: &Rating) {
    let flow = airflow(rating);
    assert!(flow.converged, "{} iterations", flow.iterations);
    // The coupled airflow and coil solution reports its own settling.
    assert_eq!(
        flow.outlet_settled,
        flow.outlet_change <= 2e-3,
        "{}",
        flow.outlet_change
    );
    assert_eq!(
        !flow.outlet_settled,
        rating.warnings.iter().any(|w| w.contains("0.2%"))
    );
    let tiles = &flow.tile_velocities_m_s;
    let mean = tiles.iter().sum::<f64>() / tiles.len() as f64;
    assert!(
        (mean / flow.mean_face_velocity_m_s - 1.0).abs() < 0.01,
        "{mean} m/s over the tiles, {} m/s from the fans",
        flow.mean_face_velocity_m_s
    );
    assert!(rating.relative_energy_residual.unwrap().abs() < 1e-6);
    assert_eq!(&rating.inputs, project);
    let Some(point) = rating.fan_operating_point else {
        return;
    };
    // The fans deliver what the coil, the cabinet and the outlet take.
    assert!(
        point.pressure_residual_pa.abs() < 0.02 * point.fan_pressure_rise_pa,
        "{point:?}"
    );
    assert!(
        (point.volume_flow_m3_s / flow.inlet_volume_flow_m3_s - 1.0).abs() < 1e-12,
        "{point:?}"
    );
}

#[test]
fn illustrative_front_fan_draws_most_air_from_its_centre() {
    let project = front();
    let rating = solve(&project).unwrap();
    assert_balanced(&project, &rating);
    let flow = airflow(&rating);
    assert_eq!(flow.coil_loss_source, CoilLossSource::Correlation);
    let (up, along) = (profile(flow, true), profile(flow, false));
    // The fan centre is 0.40 m along the 0.85 m tubes and at half height.
    let n = up.len();
    assert!(along[15 * n / 32] > 1.05 * along[0].max(along[n - 1]));
    assert!(up[n / 2] > 1.05 * up[0].max(up[n - 1]));
    assert!(flow.velocity_variation < 0.1 && flow.starved_share == 0.0);
    // The same airflow spread evenly gives nearly the same heat.
    let mut even = project.clone();
    even.cabinet = None;
    even.fan_system = None;
    even.air.dry_air_mass_flow_kg_s.0 = rating.dry_air_mass_flow_kg_s();
    let even = solve(&even).unwrap();
    let share = rating.heat_to_air_w / even.heat_to_air_w;
    assert!((0.99..1.0).contains(&share), "{share}");
}

#[test]
fn illustrative_top_fan_starves_the_bottom_of_a_bent_coil() {
    let project = top();
    let rating = solve(&project).unwrap();
    assert_balanced(&project, &rating);
    let flow = airflow(&rating);
    let up = profile(flow, true);
    let fifth = up.len() / 5;
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    assert!(
        mean(&up[up.len() - fifth..]) > 1.5 * mean(&up[..fifth]),
        "{up:?}"
    );
    // The cabinet, the U coil and the fan are symmetric from left to right.
    let along = profile(flow, false);
    for (a, b) in along.iter().zip(along.iter().rev()) {
        assert!(
            (a - b).abs() < 0.04 * flow.mean_face_velocity_m_s,
            "{along:?}"
        );
    }
    assert!(flow.cabinet_pressure_loss_pa > 0.0);
    let sections = &flow.sections;
    assert_eq!([sections[0].plan, sections[1].plan], [false, true]);
    for section in sections {
        assert_eq!(
            section.velocities_m_s.len(),
            section.points[0] * section.points[1]
        );
    }
    let json = serde_json::to_value(&rating).unwrap();
    assert!(json["cabinet_airflow"]["tile_velocities_m_s"][0].is_number());
}

/// A coarse front-fan cabinet with an entered airflow.
fn entered_airflow() -> Project {
    let mut project = front();
    project.fan_system = None;
    project.air.volume_flow_m3_s = Some(0.8);
    project.setup.segments_per_leg = 8;
    let cabinet = project.cabinet.as_mut().unwrap();
    cabinet.grid = AirflowGrid::Coarse;
    project
}

#[test]
fn illustrative_entered_airflow_and_pressure_drop_set_the_fan_pressure() {
    let mut project = entered_airflow();
    let rating = solve(&project).unwrap();
    let flow = airflow(&rating);
    assert!(rating.fan_operating_point.is_none());
    assert!((flow.inlet_volume_flow_m3_s - 0.8).abs() < 1e-9);
    assert!((flow.fans[0].static_pressure_pa - flow.coil_pressure_loss_pa).abs() < 0.5);

    // 30 Pa at the mean velocity, with the same flow.
    let mean = flow.mean_face_velocity_m_s;
    project.cabinet.as_mut().unwrap().known_coil_drop = Some(KnownCoilDrop {
        pressure_drop_pa: 30.0,
        face_velocity_m_s: mean,
    });
    let known = solve(&project).unwrap();
    let known = airflow(&known);
    assert_eq!(known.coil_loss_source, CoilLossSource::Entered);
    assert!(
        (known.coil_pressure_loss_pa / 30.0 - 1.0).abs() < 0.02,
        "{}",
        known.coil_pressure_loss_pa
    );
    // A higher coil loss evens out the velocity.
    assert!(known.velocity_variation < flow.velocity_variation);
}

#[test]
fn illustrative_two_fans_share_the_flow_and_a_box_shades_the_coil() {
    let mut project = entered_airflow();
    project.fan_system = front().fan_system;
    project.air.volume_flow_m3_s = None;
    let cabinet = project.cabinet.as_mut().unwrap();
    cabinet.shroud.opening_diameter_m = LengthM(0.4);
    cabinet.fans = [0.225, 0.675]
        .map(|x| CabinetFan {
            from_left_m: LengthM(x),
            across_m: LengthM(0.38),
        })
        .to_vec();
    cabinet.coil_from_left_m = LengthM(0.025);
    let rating = solve(&project).unwrap();
    assert_balanced(&project, &rating);
    let [a, b] = airflow(&rating).fans[..] else {
        panic!("two fans")
    };
    assert!((a.volume_flow_m3_s / b.volume_flow_m3_s - 1.0).abs() < 2e-3);
    let total = a.volume_flow_m3_s + b.volume_flow_m3_s;
    assert!(total > 1.3 && total < 2.1, "{total}");

    // A box against the lower left corner of the coil.
    project.cabinet.as_mut().unwrap().boxes = vec![CabinetBox {
        name: "Electrical box".into(),
        from_left_m: LengthM(0.0),
        from_back_m: LengthM(0.0),
        from_floor_m: LengthM(0.0),
        width_m: LengthM(0.2),
        depth_m: LengthM(0.12),
        height_m: LengthM(0.3),
    }];
    let shaded = solve(&project).unwrap();
    assert_balanced(&project, &shaded);
    let flow = airflow(&shaded);
    // Eddies behind the box do not keep the solution from settling.
    assert!(flow.iterations < 1500, "{}", flow.iterations);
    // 0.175 m of 0.85 m along the tubes and 0.28 m of 0.711 m of the height.
    let expected = 0.175 / 0.85 * 0.28 / 0.7112;
    assert!(
        (flow.starved_share - expected).abs() < 0.02,
        "{}",
        flow.starved_share
    );
    assert!(shaded.warnings.iter().any(|w| w.contains("almost no air")));
    assert!(shaded.heat_to_air_w < rating.heat_to_air_w);
}

#[test]
fn illustrative_blowing_fan_feeds_the_coil_from_the_cabinet() {
    let mut project = entered_airflow();
    project.cabinet.as_mut().unwrap().air_direction = AirDirection::Blow;
    let rating = solve(&project).unwrap();
    let flow = airflow(&rating);
    // The inlet air fills the cabinet, so one pass settles the density.
    assert!((flow.cabinet_air_density_kg_m3 - 1.1698).abs() < 1e-3);
    // The jet of the fan helps, by less than its velocity pressure.
    let ring = project.cabinet.as_ref().unwrap().shroud.ring_area_m2();
    let jet = 0.5 * flow.cabinet_air_density_kg_m3 * (0.8 / ring).powi(2);
    assert!(
        flow.cabinet_pressure_loss_pa < 0.0 && flow.cabinet_pressure_loss_pa > -jet,
        "{} Pa, jet {jet} Pa",
        flow.cabinet_pressure_loss_pa
    );
    let drawn = {
        project.cabinet.as_mut().unwrap().air_direction = AirDirection::Draw;
        solve(&project).unwrap()
    };
    // The fan jet makes the face velocity less even than suction does.
    assert!(flow.velocity_variation > airflow(&drawn).velocity_variation);
}

#[test]
fn illustrative_unusable_cabinets_are_refused() {
    let reason = |edit: &dyn Fn(&mut Project)| {
        let mut project = entered_airflow();
        edit(&mut project);
        solve(&project).unwrap_err().to_string()
    };
    // Boxes from wall to wall between the coil and the fan.
    let text = reason(&|p| {
        p.cabinet.as_mut().unwrap().boxes = vec![CabinetBox {
            name: "Wall".into(),
            from_left_m: LengthM(0.0),
            from_back_m: LengthM(0.05),
            from_floor_m: LengthM(0.0),
            width_m: LengthM(0.9),
            depth_m: LengthM(0.05),
            height_m: LengthM(0.75),
        }];
    });
    assert!(text.contains("no free way"), "{text}");
    let text = reason(&|p| {
        p.fan_system = front().fan_system;
        p.air.volume_flow_m3_s = None;
        let points = &mut p.fan_system.as_mut().unwrap().points;
        points.truncate(3);
    });
    assert!(text.contains("outside its curve"), "{text}");
    let text = reason(&|p| {
        p.setup.airside_model = AirsideModel::Prescribed;
        p.geometry.arrangement = Arrangement::Inline;
    });
    assert!(text.contains("known coil pressure drop"), "{text}");
}

#[test]
fn illustrative_progress_reports_the_airflow_and_cancelling_stops_it() {
    let project = entered_airflow();
    let providers = providers_for(&project, None).unwrap();
    let cancelled = AtomicBool::new(false);
    let seen = AtomicBool::new(false);
    let progress = |p: Progress| {
        if p.trial == Progress::AIRFLOW {
            seen.store(true, Ordering::Relaxed);
            cancelled.store(true, Ordering::Relaxed);
        }
    };
    let result = rate(
        &project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        Some(Control {
            cancelled: &cancelled,
            progress: &progress,
        }),
    );
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(seen.load(Ordering::Relaxed));
}

#[test]
fn illustrative_g_coil_blows_out_on_four_sides() {
    let mut project = entered_airflow();
    project.geometry.finned_length_m = LengthM(1.9);
    let (length, depth) = project.face_extent().unwrap();
    project.coil_shape = Some(CoilShape::preset(
        ShapePreset::G,
        length,
        depth,
        0.06,
        AirInletSide::Inside,
    ));
    project.air.volume_flow_m3_s = Some(1.6);
    let coil = project.coil_size().unwrap();
    let mut cabinet = Cabinet::around(coil, FanPosition::Top);
    cabinet.grid = AirflowGrid::Coarse;
    project.cabinet = Some(cabinet);
    let rating = solve(&project).unwrap();
    let flow = airflow(&rating);
    assert!((flow.inlet_volume_flow_m3_s - 1.6).abs() < 1e-9);
    let tiles = &flow.tile_velocities_m_s;
    let mean = tiles.iter().sum::<f64>() / tiles.len() as f64;
    assert!((mean / flow.mean_face_velocity_m_s - 1.0).abs() < 0.01);
}

/// A louvered flat-tube condenser bent around three and a half sides.
fn flat_tube_g() -> Project {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/r410a-full-microchannel-condenser.thermocoil.json"
    ))
    .unwrap();
    let coil = project.microchannel.as_mut().unwrap();
    coil.generate_passes(32, 2).unwrap();
    project.fluid.mass_flow_kg_s.0 = 0.0286;
    project.setup.segments_per_leg = 24;
    project.setup.airside_model = AirsideModel::KimBullardLouverDry;
    let (length, depth) = project.face_extent().unwrap();
    project.coil_shape = Some(CoilShape::preset(
        ShapePreset::G,
        length,
        depth,
        0.06,
        AirInletSide::Outside,
    ));
    project.fan_system = top().fan_system;
    let cabinet = Cabinet::around(project.coil_size().unwrap(), FanPosition::Top);
    project.cabinet = Some(Cabinet {
        grid: AirflowGrid::Coarse,
        ..cabinet
    });
    project
}

#[test]
fn illustrative_flat_tube_g_coil_with_the_fan_on_top() {
    let mut project = flat_tube_g();
    // A fan about the size of this small coil.
    for point in &mut project.fan_system.as_mut().unwrap().points {
        point.volume_flow_m3_s *= 0.4;
    }
    let rating = solve(&project).unwrap();
    assert_balanced(&project, &rating);
    let flow = airflow(&rating);
    assert_eq!(flow.coil_loss_source, CoilLossSource::Correlation);
    let up = profile(flow, true);
    // The coil is only 0.32 m high.
    assert!(up[up.len() - 1] > 1.05 * up[0], "{up:?}");
    // Uneven air gives every tube its own flow. The balance holds on any mesh.
    project.setup.segments_per_leg = 48;
    let finer = solve(&project).unwrap();
    let change = finer.heat_to_air_w / rating.heat_to_air_w - 1.0;
    assert!(change.abs() < 1e-4, "{change}");
}

#[test]
fn illustrative_flat_tube_cabinet_lists_louver_flow_outside_its_data() {
    // The film is entered, so only the coil loss comes from Kim and Bullard.
    // At 0.37 m/s, the slowest part of the face, the louver Reynolds number is 93.
    let mut project = flat_tube_g();
    project.setup.airside_model = AirsideModel::Prescribed;
    project.fluid.mass_flow_kg_s.0 *= 0.85;
    for point in &mut project.fan_system.as_mut().unwrap().points {
        point.volume_flow_m3_s *= 0.12;
    }
    let rating = solve(&project).unwrap();
    let outside = rating
        .extrapolations
        .iter()
        .find(|e| e.quantity == "louver Reynolds number")
        .unwrap_or_else(|| panic!("{:?}", rating.warnings));
    eprintln!("{outside}");
    assert!(outside.minimum < 100.0);
    assert_eq!(
        (outside.published_low, outside.published_high),
        (Some(100.0), Some(600.0))
    );
    let warned = |text| rating.warnings.iter().any(|w| w.contains(text));
    assert!(warned("extrapolation list") && warned("louver Reynolds range"));
    // Published applicability refuses the same coil.
    project.setup.applicability = Applicability::Published;
    let error = solve(&project).unwrap_err().to_string();
    assert!(error.contains("Kim–Bullard louver"), "{error}");
}

/// The V pair example under three fans on top, 0.2 m of box above the V. Its
/// fins have no friction correlation; the coil drop is illustrative.
fn v_pair() -> Project {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
    ))
    .unwrap();
    let coil = project.coil_size().unwrap();
    let mut cabinet = Cabinet::around(coil, FanPosition::Top);
    cabinet.height_m.0 += 0.2;
    cabinet.known_coil_drop = Some(KnownCoilDrop {
        pressure_drop_pa: 40.0,
        face_velocity_m_s: 2.2,
    });
    let across = 0.5 * cabinet.depth_m.0;
    cabinet.fans = [1.0, 3.0, 5.0]
        .map(|sixths| CabinetFan {
            from_left_m: LengthM(sixths / 6.0 * cabinet.width_m.0),
            across_m: LengthM(across),
        })
        .to_vec();
    project.cabinet = Some(cabinet);
    project
}

/// Inlet volume flow through the back and the front slab of a V.
fn slab_flows(flow: &CabinetAirflow) -> [f64; 2] {
    let along = profile(flow, false);
    let half = along.len() / 2;
    [&along[..half], &along[half..]].map(|v| v.iter().sum::<f64>())
}

#[test]
fn illustrative_v_coil_splits_its_air_by_the_fan_position() {
    let project = v_pair();
    let rating = solve(&project).unwrap();
    assert_balanced(&project, &rating);
    assert!(rating.warnings.iter().any(|w| w.contains("staircases")));
    let flow = airflow(&rating);
    // A fan above the middle of a symmetric V feeds both slabs alike.
    let [back, front] = slab_flows(flow);
    assert!((back / front - 1.0).abs() < 0.02, "{back} {front}");
    // The air rises along the slabs to the fan: their upper parts get more.
    let up = profile(flow, true);
    assert!(up[up.len() - 1] > up[0], "{up:?}");
    // Even air divided by face area gives nearly the same heat.
    let mut even = project.clone();
    even.cabinet = None;
    let even = solve(&even).unwrap();
    let share = rating.heat_to_air_w / even.heat_to_air_w;
    println!(
        "V: slabs {back:.4} {front:.4}, rows {:.3}..{:.3} m/s, heat {:.1} W against {:.1} W, {} cells, {} iterations",
        up[0],
        up[up.len() - 1],
        rating.heat_to_air_w,
        even.heat_to_air_w,
        flow.grid_cells,
        flow.iterations
    );
    assert!((0.97..1.01).contains(&share), "{share}");
    // Fans nearer the back draw more through the back slab.
    let mut aside = project.clone();
    let cabinet = aside.cabinet.as_mut().unwrap();
    cabinet.shroud.opening_diameter_m.0 *= 0.6;
    let across = 0.35 * cabinet.depth_m.0;
    cabinet
        .fans
        .iter_mut()
        .for_each(|fan| fan.across_m.0 = across);
    let rating = solve(&aside).unwrap();
    assert_balanced(&aside, &rating);
    let [back, front] = slab_flows(airflow(&rating));
    println!("V with the fans toward the back: slabs {back:.4} {front:.4}");
    assert!(back > front, "{back} {front}");
    // The V needs the fans on top.
    let mut front_fan = project;
    front_fan.cabinet.as_mut().unwrap().fan_position = FanPosition::Front;
    assert!(solve(&front_fan).is_err());
}

#[test]
fn illustrative_space_around_the_coil_takes_a_larger_fan() {
    let mut project = top();
    let coil_height = project.coil_size().unwrap().height_m;
    // Without air above it, the coil bounds the same air wherever the walls are.
    let mut heat = Vec::new();
    for margin in [0.0, 0.025] {
        let mut closed = project.clone();
        let coil = project.coil_size().unwrap();
        let cabinet = closed.cabinet.as_mut().unwrap();
        cabinet.grid = AirflowGrid::Coarse;
        cabinet.height_m.0 = cabinet.coil_from_floor_m.0 + coil_height;
        cabinet.shroud.depth_inside_m.0 = 0.0;
        cabinet.set_margin(LengthM(margin), coil);
        let rating = solve(&closed).unwrap();
        assert_balanced(&closed, &rating);
        heat.push(rating.heat_to_air_w);
    }
    assert!((heat[1] / heat[0] - 1.0).abs() < 2e-3, "{heat:?}");

    // An opening wider than the 0.66 m between the coil and the front.
    let reference = project.clone();
    let coil = reference.coil_size().unwrap();
    let cabinet = project.cabinet.as_mut().unwrap();
    cabinet.grid = AirflowGrid::Coarse;
    cabinet.shroud.opening_diameter_m = LengthM(0.68);
    cabinet.set_margin(LengthM(0.025), coil);
    cabinet.fans[0].across_m.0 = 0.5 * cabinet.depth_m.0;
    let rating = solve(&project).unwrap();
    assert_balanced(&project, &rating);
    let covered = |r: &Rating| {
        r.warnings
            .iter()
            .any(|w| w.contains("reaches over the coil"))
    };
    assert!(!covered(&rating));
    // A shroud that ends below the top of the coil is cut off by it.
    project.cabinet.as_mut().unwrap().shroud.depth_inside_m.0 = 0.25;
    let rating = solve(&project).unwrap();
    assert_balanced(&project, &rating);
    assert!(covered(&rating));
}

#[test]
fn illustrative_wet_coil_uses_its_dry_fin_loss() {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/wet-predicted-airside.thermocoil.json"
    ))
    .unwrap();
    let cabinet = Cabinet::around(project.coil_size().unwrap(), FanPosition::Front);
    project.cabinet = Some(Cabinet {
        grid: AirflowGrid::Coarse,
        ..cabinet
    });
    project.setup.airside_model = AirsideModel::Prescribed;
    let rating = solve(&project).unwrap();
    let flow = airflow(&rating);
    assert!(flow.converged);
    assert!(
        rating
            .airside_condensation
            .as_ref()
            .is_some_and(|c| c.transfer.condensate_kg_s > 0.0),
        "the coil should be wet"
    );
    assert_eq!(flow.coil_loss_source, CoilLossSource::DryFins);
    assert!(rating.warnings.iter().any(|w| w.contains("dry fins")));
}

#[test]
fn illustrative_study_compares_cabinets() {
    let mut project = top();
    project.setup.segments_per_leg = 8;
    project.cabinet.as_mut().unwrap().grid = AirflowGrid::Coarse;
    let axis = |variable, values: &[f64]| Axis {
        variable,
        domain: Domain::Levels {
            values: values.iter().copied().map(Level::Number).collect(),
        },
    };
    let mut spec = StudySpec::illustrative();
    // The larger fan is wider than the cabinet.
    spec.axes = vec![
        axis(Variable::CabinetDepthM, &[0.66, 0.9]),
        axis(Variable::FanDiameterM, &[0.6, 0.8]),
        axis(Variable::ShroudDepthM, &[0.0]),
    ];
    spec.objectives.clear();
    spec.constraints.clear();
    spec.manufacturing = Default::default();
    spec.cost = None;
    spec.verification = None;
    let providers = providers_for(&project, None).unwrap();
    let study = Study::prepare(
        &project,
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
        budget_mib: 128,
        rated: None,
    };
    study.run(&mut report, &control, |_| Ok(())).unwrap();
    let variation: Vec<_> = report
        .cases
        .iter()
        .map(|case| case.metric(Metric::FaceVelocityVariation))
        .collect();
    let [Some(narrow), None, Some(wide), None] = variation[..] else {
        panic!("{:?}", report.cases)
    };
    // The air rises more slowly through a deeper cabinet, so the fan draws more
    // evenly from the bottom and the top of the coil.
    assert!(wide < 0.9 * narrow, "{wide} {narrow}");
    let flow = |n: usize| report.cases[n].metric(Metric::AirVolumeFlowM3S).unwrap();
    assert!(flow(2) > flow(0), "{} {}", flow(2), flow(0));

    // A fan on top keeps its place relative to the depth, and an entered centre
    // counts from the back of the changed cabinet.
    let mut deeper = spec.clone();
    deeper.axes = vec![
        axis(Variable::FanCentreM, &[0.4]),
        axis(Variable::CabinetDepthM, &[0.8]),
    ];
    let at = |spec: &StudySpec| {
        let study = Study::prepare(
            &project,
            spec,
            providers.fluid.as_ref(),
            providers.air.as_ref(),
        )
        .unwrap();
        let mut report = study.empty_report();
        study.run(&mut report, &control, |_| Ok(())).unwrap();
        let cabinet = report.candidate_project(1).unwrap().cabinet.unwrap();
        (cabinet.depth_m.0, cabinet.fans[0].across_m.0)
    };
    assert_eq!(at(&deeper), (0.8, 0.4));
    deeper.axes.remove(0);
    let (depth, centre) = at(&deeper);
    assert!(depth == 0.8 && (centre - 0.4).abs() < 1e-12);
}

#[test]
#[ignore = "prints a study for the documentation"]
fn illustrative_layouts() {
    for project in [front(), top(), v_pair()] {
        for grid in AirflowGrid::ALL {
            let mut project = project.clone();
            project.cabinet.as_mut().unwrap().grid = grid;
            let start = std::time::Instant::now();
            let rating = solve(&project).unwrap();
            let time = start.elapsed().as_secs_f64();
            let mut even = project.clone();
            even.cabinet = None;
            even.fan_system = None;
            even.air.volume_flow_m3_s = None;
            even.air.dry_air_mass_flow_kg_s.0 = rating.dry_air_mass_flow_kg_s();
            let uniform = solve(&even).unwrap();
            let a = airflow(&rating);
            println!(
                "{} {grid:?}: {time:.1} s, {} cells, {} iterations, {} passes, converged {}",
                project.name, a.grid_cells, a.iterations, a.passes, a.converged
            );
            println!(
                "  {:.4} m3/s, {:.3} m/s ({:.3}..{:.3}), variation {:.3}, coil {:.2} Pa, cabinet {:.2} Pa, fans {:?}",
                a.inlet_volume_flow_m3_s,
                a.mean_face_velocity_m_s,
                a.least_face_velocity_m_s,
                a.greatest_face_velocity_m_s,
                a.velocity_variation,
                a.coil_pressure_loss_pa,
                a.cabinet_pressure_loss_pa,
                a.fans
            );
            println!(
                "  heat {:.1} W, even air {:.1} W, outlet {:.2}/{:.2} C",
                rating.heat_to_air_w,
                uniform.heat_to_air_w,
                rating.air_out.temperature_k.0 - 273.15,
                uniform.air_out.temperature_k.0 - 273.15
            );
            let thin = |p: Vec<f64>| {
                p.iter()
                    .step_by(4)
                    .map(|v| (v * 100.0).round() / 100.0)
                    .collect::<Vec<_>>()
            };
            println!("  up {:?}", thin(profile(a, true)));
            println!("  along {:?}", thin(profile(a, false)));
            println!("  fan {:?}", rating.fan_operating_point);
            println!(
                "  {} warnings, fluid {:?} out, subcooling {:?}, {:.0} Pa",
                rating.warnings.len(),
                rating.fluid_out.phase,
                rating.fluid_out_subcooling_k,
                rating.total_fluid_pressure_loss_pa
            );
            for w in &rating.extrapolations {
                println!("  {w:?}");
            }
        }
    }
}

/// A cabinet with two fans in front that draw unequal flows: an 8.5 mm bore,
/// published applicability, a coarse grid in a 0.12 m deep cabinet, and two
/// 0.33 m fans with 0.09 m hubs at (0.19, 0.18) and (0.55, 0.37) m.
/// Illustrative inputs, no measured unit.
fn two_unequal_fans(external_pa_s2_m6: f64) -> Project {
    let mut project = front();
    project.geometry.inside_diameter_m = LengthM(0.0085);
    project.setup.applicability = Applicability::Published;
    let cabinet = project.cabinet.as_mut().unwrap();
    cabinet.grid = AirflowGrid::Coarse;
    cabinet.depth_m = LengthM(0.12);
    cabinet.shroud.opening_diameter_m = LengthM(0.33);
    cabinet.shroud.hub_diameter_m = LengthM(0.09);
    cabinet.fans = [(0.19, 0.18), (0.55, 0.37)]
        .map(|(x, z)| CabinetFan {
            from_left_m: LengthM(x),
            across_m: LengthM(z),
        })
        .to_vec();
    project
        .fan_system
        .as_mut()
        .unwrap()
        .external_resistance_pa_s2_m6 = external_pa_s2_m6;
    project
}

/// Static rise of one fan of the example curve at the cabinet density.
fn example_rise(project: &Project, flow: f64, density: f64) -> f64 {
    let system = project.fan_system.as_ref().unwrap();
    let p = &system.points;
    let i = p
        .partition_point(|q| q.volume_flow_m3_s < flow)
        .clamp(1, p.len() - 1);
    let (a, b) = (p[i - 1], p[i]);
    let s = (flow - a.volume_flow_m3_s) / (b.volume_flow_m3_s - a.volume_flow_m3_s);
    density / system.reference_air_density_kg_m3
        * (a.pressure_rise_pa + s * (b.pressure_rise_pa - a.pressure_rise_pa))
}

#[test]
fn illustrative_unequal_fans_common_duct() {
    let k = 30.0;
    let project = two_unequal_fans(k);
    let rating = solve(&project).unwrap();
    let flow = airflow(&rating);
    let [q1, q2] = [flow.fans[0].volume_flow_m3_s, flow.fans[1].volume_flow_m3_s];
    let total = q1 + q2;
    let density = flow.cabinet_air_density_kg_m3;
    let scale = density / 1.2;
    // The common duct carries both flows: K (Q₁ + Q₂)², the same for each fan.
    let common = scale * k * total * total;
    let implied: Vec<f64> = flow
        .fans
        .iter()
        .map(|f| example_rise(&project, f.volume_flow_m3_s, density) - f.static_pressure_pa)
        .collect();
    let per_fan = [q1, q2].map(|q| scale * k * (2.0 * q).powi(2));
    eprintln!(
        "flows {q1:.5} {q2:.5}; implied external {implied:?}; common {common:.3}; per fan {per_fan:?}; residual {:?}",
        rating.fan_operating_point.map(|p| p.pressure_residual_pa)
    );
    assert!((q1 / q2 - 1.0).abs() > 0.05, "{q1} {q2}");
    let point = rating.fan_operating_point.unwrap();
    for (n, external) in implied.iter().enumerate() {
        let rise = example_rise(&project, flow.fans[n].volume_flow_m3_s, density);
        assert!(
            (external - common).abs() < 1e-2,
            "fan {n}: {external} against {common} at {rise} Pa"
        );
        assert!(point.pressure_residual_pa.abs() >= (external - common).abs() - 1e-9);
    }
    // A loss K (N Qᵢ)² of each fan alone would differ by more than the residual.
    let apart = (per_fan[0] - per_fan[1]).abs();
    assert!(apart > 10.0 * point.pressure_residual_pa.abs(), "{apart}");
    // The operating point's external loss holds that common duct.
    assert!(point.external_total_pressure_loss_pa > common);
    assert!(
        point.pressure_residual_pa.abs() < 0.02 * point.fan_pressure_rise_pa,
        "{point:?}"
    );
}

#[test]
fn illustrative_cabinet_prescribed_film_wang_bounds() {
    // One front fan, 8.5 mm bore, coarse grid, a prescribed 50 W/(m²·K) film
    // and 600 Pa·s²/m⁶ outside the cabinet. The coil loss still comes from
    // Wang's dry plain-fin friction. Its range covers this airflow, so more
    // resistance slows the air.
    let mut project = front();
    project.geometry.inside_diameter_m = LengthM(0.0085);
    project.setup.airside_model = AirsideModel::Prescribed;
    project.setup.air_film_w_m2k = 50.0;
    project.setup.applicability = Applicability::Published;
    project.cabinet.as_mut().unwrap().grid = AirflowGrid::Coarse;
    project
        .fan_system
        .as_mut()
        .unwrap()
        .external_resistance_pa_s2_m6 = 600.0;
    let covered = solve(&project).unwrap();
    assert!(covered.extrapolations.is_empty());
    assert!(covered.cabinet_airflow.unwrap().mean_face_velocity_m_s < 0.55);
    let fan = project.fan_system.as_mut().unwrap();
    fan.external_resistance_pa_s2_m6 = 2500.0;
    fan.points[0].volume_flow_m3_s = 0.05;
    let error = solve(&project).unwrap_err().to_string();
    eprintln!("{error}");
    assert!(
        error.contains("cabinet airflow") && error.contains("collar Reynolds number"),
        "{error}"
    );
    // Extended applicability rates it and lists the excursion.
    project.setup.applicability = Applicability::Extended;
    let rating = solve(&project).unwrap();
    let excursion = rating
        .extrapolations
        .iter()
        .find(|e| e.quantity == "collar Reynolds number")
        .unwrap_or_else(|| panic!("{:?}", rating.extrapolations));
    eprintln!("{excursion:?}");
    assert!(excursion.minimum < 300.0 && excursion.published_low == Some(300.0));
    assert!(
        rating
            .warnings
            .iter()
            .any(|w| w.contains("extrapolation list"))
    );
    // A design study keeps the list its warning refers to.
    let metrics = thermocoil_solver::study::RatedMetrics::from(rating);
    assert!(
        metrics
            .warnings
            .iter()
            .any(|w| w.contains("extrapolation list"))
    );
    assert!(
        metrics
            .extrapolations
            .iter()
            .any(|e| e.quantity == "collar Reynolds number")
    );
}
