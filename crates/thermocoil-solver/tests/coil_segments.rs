//! Coils with two segments that share the refrigerant mass flow equally:
//! round-tube condensers and evaporators, a microchannel condensing slab, and
//! facing bent coils and stacked slabs in a cabinet.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are the equal refrigerant split, the air split by
//! face area, conservation through the mixing header, and consistency with a
//! single coil that carries half of the flows.

use std::sync::atomic::AtomicBool;

use thermocoil_core::{
    cabinet::{AirflowGrid, Cabinet, FanPosition},
    model::{CondenserFluid, Phase, Project},
    segments::{SecondSegment, SegmentPlacement, SegmentSplit},
    shape::{CoilShape, ShapePreset},
    units::{LengthM, MassFlowKgS},
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{
    Rating, mesh_study, rate,
    study::{Axis, Domain, Level, Metric, Study, StudyControl, StudySpec, Variable},
};

fn solve(project: &Project) -> Rating {
    let providers = providers_for(project, None).unwrap();
    rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap()
}

fn with_copy(mut project: Project, placement: SegmentPlacement) -> Project {
    project.second_segment = Some(SecondSegment {
        placement,
        own: None,
        split: SegmentSplit::Equal,
    });
    project
}

/// One segment rated alone: half of the refrigerant and half of the air.
fn half(project: &Project) -> Project {
    let mut half = project.clone();
    half.second_segment = None;
    half.fluid.mass_flow_kg_s.0 *= 0.5;
    half.air.dry_air_mass_flow_kg_s.0 *= 0.5;
    half
}

fn close(a: f64, b: f64, relative: f64) -> bool {
    (a - b).abs() <= relative * a.abs().max(b.abs()).max(1e-12)
}

/// Two copies of a coil double the rating of one coil with half the flows.
fn assert_doubles(single: &Project, placement: SegmentPlacement) -> Rating {
    let pair = with_copy(single.clone(), placement);
    let rating = solve(&pair);
    let one = solve(&half(&pair));
    assert!(close(rating.heat_to_air_w, 2.0 * one.heat_to_air_w, 1e-12));
    assert!(close(rating.ua_w_k, 2.0 * one.ua_w_k, 1e-12));
    assert_eq!(rating.fluid_out.enthalpy_j_kg, one.fluid_out.enthalpy_j_kg);
    assert_eq!(rating.fluid_out.pressure_pa, one.fluid_out.pressure_pa);
    assert!(close(
        rating.total_fluid_pressure_loss_pa,
        one.total_fluid_pressure_loss_pa,
        1e-12
    ));
    assert!(close(
        rating.air_out.enthalpy_j_kgda,
        one.air_out.enthalpy_j_kgda,
        1e-12
    ));
    assert_eq!(rating.coil_segments.len(), 2);
    for record in &rating.coil_segments {
        assert!(close(
            record.refrigerant_mass_flow_kg_s,
            0.5 * pair.fluid.mass_flow_kg_s.0,
            1e-15
        ));
        assert!(close(record.heat_to_air_w, one.heat_to_air_w, 1e-12));
    }
    assert_eq!(rating.segments.len(), 2 * one.segments.len());
    assert!(
        rating.segments[one.segments.len()..]
            .iter()
            .all(|s| s.coil_segment == 1)
    );
    assert!(close(
        rating.inlet_air_volume_flow_m3_s(),
        2.0 * one.inlet_air_volume_flow_m3_s(),
        1e-12
    ));
    assert_eq!(rating.inputs, pair);
    rating
}

#[test]
fn analytical_identical_round_condenser_segments_double_one_half_coil() {
    let project = Project::illustrative_condenser();
    let rating = assert_doubles(
        &project,
        SegmentPlacement::SideBySide {
            gap_m: LengthM(0.02),
        },
    );
    assert!(rating.condensing.is_some());
    let json = serde_json::to_value(&rating).unwrap();
    assert_eq!(json["coil_segments"].as_array().unwrap().len(), 2);
    assert!(json["segments"][0].get("coil_segment").is_none());
    // The V angle sets only the drawing: the air divides by face area.
    let v = solve(&with_copy(project.clone(), SegmentPlacement::usual_v()));
    assert_eq!(v.heat_to_air_w, rating.heat_to_air_w);
    let stacked = solve(&with_copy(
        project,
        SegmentPlacement::Stacked {
            gap_m: LengthM(0.0),
        },
    ));
    assert_eq!(stacked.heat_to_air_w, rating.heat_to_air_w);
}

#[test]
fn analytical_identical_evaporator_and_microchannel_segments_double_one_half_coil() {
    let evaporator = Project::illustrative_evaporator();
    let rating = assert_doubles(
        &evaporator,
        SegmentPlacement::Stacked {
            gap_m: LengthM(0.0),
        },
    );
    assert!(rating.heat_to_air_w < 0.0);
    let slab = Project::illustrative_condensing_microchannel(CondenserFluid::R32);
    let rating = assert_doubles(
        &slab,
        SegmentPlacement::V {
            included_angle_rad: 50_f64.to_radians(),
            apex_gap_m: LengthM(0.01),
        },
    );
    assert!(rating.coil_segments[1].microchannel.is_some());
    assert!(rating.microchannel.is_some());
}

#[test]
fn analytical_unequal_segments_split_air_by_area_and_mix_at_the_lower_pressure() {
    let mut project = Project::illustrative_condenser();
    let mut own = SecondSegment::own_from(&project);
    own.geometry.finned_length_m = LengthM(0.7 * project.geometry.finned_length_m.0);
    project.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::SideBySide {
            gap_m: LengthM(0.0),
        },
        own: Some(own),
        split: SegmentSplit::Equal,
    });
    let rating = solve(&project);
    let [a, b] = &rating.coil_segments[..] else {
        panic!("two segments");
    };
    // Equal face velocity: the air divides as the frontal areas.
    assert!(close(a.face_velocity_m_s, b.face_velocity_m_s, 1e-12));
    assert!(close(
        b.dry_air_mass_flow_kg_s / a.dry_air_mass_flow_kg_s,
        b.frontal_area_m2 / a.frontal_area_m2,
        1e-12
    ));
    assert!(close(
        a.dry_air_mass_flow_kg_s + b.dry_air_mass_flow_kg_s,
        project.air.dry_air_mass_flow_kg_s.0,
        1e-12
    ));
    assert!(close(
        rating.heat_to_air_w,
        a.heat_to_air_w + b.heat_to_air_w,
        1e-12
    ));
    // The outlets meet at the lower of their pressures.
    let lower = a.fluid_out.pressure_pa.0.min(b.fluid_out.pressure_pa.0);
    assert_eq!(rating.fluid_out.pressure_pa.0, lower);
    assert!(close(
        rating.total_fluid_pressure_loss_pa,
        a.total_fluid_pressure_loss_pa
            .max(b.total_fluid_pressure_loss_pa),
        1e-12
    ));
    assert!(a.fluid_out.enthalpy_j_kg != b.fluid_out.enthalpy_j_kg);
    let mixed = 0.5 * (a.fluid_out.enthalpy_j_kg.0 + b.fluid_out.enthalpy_j_kg.0);
    assert!(close(rating.fluid_out.enthalpy_j_kg.0, mixed, 1e-9));
    // The refrigerant gives up what the air takes, through the header.
    let flow = project.fluid.mass_flow_kg_s.0;
    let fluid_heat = flow * (rating.fluid_in.enthalpy_j_kg.0 - rating.fluid_out.enthalpy_j_kg.0);
    assert!(close(rating.heat_to_air_w, fluid_heat, 1e-6));
    let air_heat = project.air.dry_air_mass_flow_kg_s.0
        * (rating.air_out.enthalpy_j_kgda - rating.air_in.enthalpy_j_kgda);
    assert!(close(rating.heat_to_air_w, air_heat, 1e-9));
    if rating.fluid_out.phase == Phase::Liquid {
        assert!(rating.fluid_out_subcooling_k.unwrap() > 0.0);
    }
}

#[test]
fn analytical_pressure_balance_keeps_identical_segments_equal() {
    let project = with_copy(
        Project::illustrative_condenser(),
        SegmentPlacement::SideBySide {
            gap_m: LengthM(0.0),
        },
    );
    let equal = solve(&project);
    let mut balanced = project.clone();
    balanced.second_segment.as_mut().unwrap().split = SegmentSplit::PressureBalanced;
    let rating = solve(&balanced);
    assert_eq!(rating.heat_to_air_w, equal.heat_to_air_w);
    assert_eq!(rating.fluid_out.pressure_pa, equal.fluid_out.pressure_pa);
    for record in &rating.coil_segments {
        assert_eq!(
            record.refrigerant_mass_flow_kg_s,
            0.5 * project.fluid.mass_flow_kg_s.0
        );
    }
    assert!(
        rating
            .warnings
            .iter()
            .any(|w| w.contains("one outlet pressure"))
    );
}

#[test]
fn illustrative_pressure_balance_favors_the_segment_with_the_lower_loss() {
    let mut project = Project::illustrative_condenser();
    let mut own = SecondSegment::own_from(&project);
    own.geometry.finned_length_m = LengthM(0.7 * project.geometry.finned_length_m.0);
    project.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::SideBySide {
            gap_m: LengthM(0.0),
        },
        own: Some(own),
        split: SegmentSplit::PressureBalanced,
    });
    let rating = solve(&project);
    let [a, b] = &rating.coil_segments[..] else {
        panic!("two segments");
    };
    let mut equal = project.clone();
    equal.second_segment.as_mut().unwrap().split = SegmentSplit::Equal;
    let equal = solve(&equal);
    let [ea, eb] = &equal.coil_segments[..] else {
        panic!("two segments");
    };
    // At half the flow each, the shorter segment condenses less of its length
    // and loses more pressure. Balanced, it takes less refrigerant, until
    // both outlets reach one pressure.
    assert!(eb.total_fluid_pressure_loss_pa > ea.total_fluid_pressure_loss_pa);
    assert!(b.refrigerant_mass_flow_kg_s < a.refrigerant_mass_flow_kg_s);
    assert!((a.fluid_out.pressure_pa.0 - b.fluid_out.pressure_pa.0).abs() <= 1.0);
    // The rating reports the spread reached and the criterion it met.
    let balance = rating.segment_balance.unwrap();
    let spread = (a.fluid_out.pressure_pa.0 - b.fluid_out.pressure_pa.0).abs();
    assert!(
        (balance.outlet_pressure_spread_pa - spread).abs() < 1e-6,
        "{balance:?}"
    );
    assert!(
        balance.outlet_pressure_spread_pa <= balance.criterion_pa,
        "{balance:?}"
    );
    let to_b = rating.fluid_in.pressure_pa.0 - b.fluid_out.pressure_pa.0;
    let criterion = if balance.stalled {
        1e-4 * to_b
    } else {
        1.0 + 1e-8 * to_b
    };
    assert!(
        (balance.criterion_pa - criterion).abs() < 1e-6,
        "{balance:?}"
    );
    assert!(equal.segment_balance.is_none());
    let flow = project.fluid.mass_flow_kg_s.0;
    assert!(close(
        a.refrigerant_mass_flow_kg_s + b.refrigerant_mass_flow_kg_s,
        flow,
        1e-12
    ));
    // The mixed outlet weights each segment by its flow.
    let mixed = (a.refrigerant_mass_flow_kg_s * a.fluid_out.enthalpy_j_kg.0
        + b.refrigerant_mass_flow_kg_s * b.fluid_out.enthalpy_j_kg.0)
        / flow;
    assert!(close(rating.fluid_out.enthalpy_j_kg.0, mixed, 1e-9));
    let fluid_heat = flow * (rating.fluid_in.enthalpy_j_kg.0 - rating.fluid_out.enthalpy_j_kg.0);
    assert!(close(rating.heat_to_air_w, fluid_heat, 1e-6));
    // The balanced drop lies between the two equal-split segment losses.
    let drop = rating.total_fluid_pressure_loss_pa;
    assert!(drop < eb.total_fluid_pressure_loss_pa && drop > ea.total_fluid_pressure_loss_pa);
}

#[test]
fn analytical_two_segments_refuse_a_face_map_and_a_fan_without_a_cabinet() {
    let mut project = with_copy(
        Project::illustrative_condenser_fan(CondenserFluid::R134a, false),
        SegmentPlacement::SideBySide {
            gap_m: LengthM(0.0),
        },
    );
    assert!(project.validate_run().is_err());
    project.fan_system = None;
    project.validate_run().unwrap();
    project.air_face_map = Project::illustrative_balanced_circuits().air_face_map;
    assert!(project.validate_run().is_err());
}

/// The top-fan example with twice its refrigerant, so that each segment
/// carries the example's flow.
fn top() -> Project {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/r410a-top-fan-cabinet.thermocoil.json"
    ))
    .unwrap();
    project.fluid.mass_flow_kg_s.0 *= 2.0;
    project
}

/// A top-fan cabinet around two facing bent coils of one preset.
fn facing(preset: ShapePreset) -> Project {
    let mut project = top();
    project.setup.segments_per_leg = 8;
    let (length, depth) = project.face_extent().unwrap();
    let radius = project.coil_shape.as_ref().unwrap().bends[0]
        .inner_radius_m
        .0;
    let inlet = project.coil_shape.as_ref().unwrap().air_inlet;
    project.coil_shape = Some(CoilShape::preset(preset, length, depth, radius, inlet));
    project.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::Facing {
            gap_m: LengthM(0.05),
        },
        own: None,
        split: SegmentSplit::Equal,
    });
    let old = project.cabinet.take().unwrap();
    let mut cabinet = Cabinet::around(project.coil_size().unwrap(), FanPosition::Top);
    cabinet.shroud = old.shroud;
    cabinet.grid = AirflowGrid::Coarse;
    cabinet.air_direction = old.air_direction;
    let [width, depth] = cabinet.panel();
    cabinet.fans[0].from_left_m = LengthM(0.5 * width);
    cabinet.fans[0].across_m = LengthM(0.5 * depth);
    project.cabinet = Some(cabinet);
    project
}

#[test]
fn illustrative_facing_u_coils_share_a_symmetric_top_fan_cabinet() {
    let project = facing(ShapePreset::U);
    project.validate_run().unwrap();
    let rating = solve(&project);
    let flow = rating.cabinet_airflow.as_ref().unwrap();
    assert_eq!(flow.tiles[0], 2 * flow.tiles[1]);
    assert_eq!(
        flow.tile_velocities_m_s.len(),
        (flow.tiles[0] * flow.tiles[1]) as usize
    );
    let [a, b] = &rating.coil_segments[..] else {
        panic!("two segments");
    };
    // The cabinet, the coils and the fan are symmetric between the segments.
    assert!(close(
        a.dry_air_mass_flow_kg_s,
        b.dry_air_mass_flow_kg_s,
        1e-6
    ));
    assert!(close(a.heat_to_air_w, b.heat_to_air_w, 1e-6));
    assert!(close(
        a.dry_air_mass_flow_kg_s + b.dry_air_mass_flow_kg_s,
        rating.dry_air_mass_flow_kg_s(),
        1e-9
    ));
    assert!(rating.relative_energy_residual.unwrap().abs() < 1e-6);
    assert_eq!(rating.inputs, project);
}

#[test]
fn illustrative_fan_cabinet_pair_needs_no_stored_airflow() {
    // The fan curve sets the airflow, so a stored airflow of zero changes
    // neither the rating, the mesh check nor a design study of two segments.
    let mut reference = facing(ShapePreset::U);
    reference.setup.segments_per_leg = 2;
    let mut project = reference.clone();
    project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.0);
    project.air.volume_flow_m3_s = Some(0.0);
    let heat = solve(&reference).heat_to_air_w;
    assert_eq!(solve(&project).heat_to_air_w, heat);

    let providers = providers_for(&project, None).unwrap();
    let (fluid, air) = (providers.fluid.as_ref(), providers.air.as_ref());
    let mesh = mesh_study(&project, fluid, air, &[2]).unwrap();
    assert_eq!(mesh[0].heat_to_air_w, heat);

    let mut spec = StudySpec::illustrative();
    spec.axes = vec![Axis {
        variable: Variable::LengthM,
        domain: Domain::Levels {
            values: vec![Level::Number(project.geometry.finned_length_m.0)],
        },
    }];
    spec.objectives.clear();
    spec.constraints.clear();
    spec.manufacturing = Default::default();
    spec.cost = None;
    spec.verification = None;
    let study = Study::prepare(&project, &spec, fluid, air).unwrap();
    let mut report = study.empty_report();
    let cancelled = AtomicBool::new(false);
    let control = StudyControl {
        cancelled: &cancelled,
        workers: 2,
        budget_mib: 256,
        rated: None,
    };
    study.run(&mut report, &control, |_| Ok(())).unwrap();
    let case = &report.cases[0];
    assert!(case.reasons.is_empty(), "{:?}", case.reasons);
    assert_eq!(case.metric(Metric::HeatToAirW), Some(heat));
}

#[test]
fn illustrative_facing_l_coils_and_stacked_slabs_rate_in_a_cabinet() {
    let project = facing(ShapePreset::L);
    let rating = solve(&project);
    assert_eq!(rating.coil_segments.len(), 2);
    assert!(rating.heat_to_air_w > 0.0);
    // Two flat slabs, one above the other, under a top fan.
    let mut stacked = top();
    stacked.setup.segments_per_leg = 8;
    stacked.coil_shape = None;
    stacked.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::Stacked {
            gap_m: LengthM(0.02),
        },
        own: None,
        split: SegmentSplit::Equal,
    });
    let old = stacked.cabinet.take().unwrap();
    let mut cabinet = Cabinet::around(stacked.coil_size().unwrap(), FanPosition::Top);
    cabinet.shroud = old.shroud;
    cabinet.grid = AirflowGrid::Coarse;
    cabinet.air_direction = old.air_direction;
    let [width, depth] = cabinet.panel();
    cabinet.fans[0].from_left_m = LengthM(0.5 * width);
    cabinet.fans[0].across_m = LengthM(0.5 * depth);
    stacked.cabinet = Some(cabinet);
    stacked.air.dry_air_mass_flow_kg_s = MassFlowKgS(rating.dry_air_mass_flow_kg_s());
    let rating = solve(&stacked);
    let [low, high] = &rating.coil_segments[..] else {
        panic!("two segments");
    };
    // The upper slab is nearer the fan and takes more air.
    assert!(high.dry_air_mass_flow_kg_s > low.dry_air_mass_flow_kg_s);
    // With a common header the better-cooled upper slab condenses more,
    // loses less pressure for a given flow, and so draws more refrigerant.
    let mut balanced = stacked.clone();
    balanced.second_segment.as_mut().unwrap().split = SegmentSplit::PressureBalanced;
    let shared = solve(&balanced);
    let [low, high] = &shared.coil_segments[..] else {
        panic!("two segments");
    };
    assert!((low.fluid_out.pressure_pa.0 - high.fluid_out.pressure_pa.0).abs() <= 1.0);
    assert!(close(
        low.refrigerant_mass_flow_kg_s + high.refrigerant_mass_flow_kg_s,
        balanced.fluid.mass_flow_kg_s.0,
        1e-12
    ));
    assert!(
        low.refrigerant_mass_flow_kg_s != high.refrigerant_mass_flow_kg_s,
        "{} {}",
        low.refrigerant_mass_flow_kg_s,
        high.refrigerant_mass_flow_kg_s
    );
    assert!(shared.relative_energy_residual.unwrap().abs() < 1e-6);
    // A V does not fit the cabinet of the stacked slabs.
    stacked.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::usual_v(),
        own: None,
        split: SegmentSplit::Equal,
    });
    assert!(stacked.validate_run().is_err());
}

/// The illustrative R32 wet bare-tube evaporator beside a second bare segment
/// 32 m long, 0.05 m apart, with twice the refrigerant and three times the dry
/// air. Each segment's wet contact fraction is a share of its own air-side
/// surface, so the coil's is their mean weighted by surface.
#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_unequal_bare_segments_wet_area() {
    let native = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let fluid = thermocoil_properties::CoolProp::open(std::path::Path::new(&native)).unwrap();
    let solve = |project: &Project| {
        rate(project, &fluid, &thermocoil_properties::IdealMoistAir, None).unwrap()
    };
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/r32-wet-full-evaporator.thermocoil.json"
    ))
    .unwrap();
    let mut own = SecondSegment::own_from(&project);
    own.geometry.finned_length_m = LengthM(32.0);
    project.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::SideBySide {
            gap_m: LengthM(0.05),
        },
        own: Some(own),
        split: SegmentSplit::Equal,
    });
    project.fluid.mass_flow_kg_s.0 *= 2.0;
    project.air.dry_air_mass_flow_kg_s.0 *= 3.0;
    let rating = solve(&project);
    // Each segment alone, with half of the refrigerant and its face share of air.
    let faces = project.segment_face_areas().unwrap();
    let mut parts = Vec::new();
    for (index, face) in faces.iter().enumerate() {
        let mut part = project.segment_project(index).unwrap();
        part.air.dry_air_mass_flow_kg_s.0 =
            project.air.dry_air_mass_flow_kg_s.0 * face / (faces[0] + faces[1]);
        let rated = solve(&part);
        let wet = rated.airside_condensation.unwrap().transfer;
        // Bare tube: the whole air-side surface is π D_o L.
        let g = &part.geometry;
        let surface = std::f64::consts::PI * g.outside_diameter_m.0 * g.finned_length_m.0;
        parts.push((
            wet.wet_contact_fraction,
            wet.sensible_heat_to_air_w,
            surface,
        ));
    }
    let [(w1, s1, a1), (w2, s2, a2)] = parts[..] else {
        panic!("two segments")
    };
    let by_area = (w1 * a1 + w2 * a2) / (a1 + a2);
    let by_heat = (w1 * s1 + w2 * s2) / (s1 + s2);
    let coil = rating.airside_condensation.unwrap().transfer;
    eprintln!(
        "segments {w1:.4} {w2:.4}; areas {a1:.4} {a2:.4}; by area {by_area:.4}, by sensible heat {by_heat:.4}, coil {:.4}",
        coil.wet_contact_fraction
    );
    assert!((a2 / a1 - 2.0).abs() < 1e-12);
    assert!(close(coil.wet_contact_fraction, by_area, 1e-12));
    assert!(
        (by_heat - by_area).abs() > 0.01,
        "the case separates the two weightings"
    );
    assert!(coil.fin.is_none());
}
