//! Design studies of coils with two segments or with sized headers.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are that a study counts both segments when it builds
//! and prices a coil, that core variables reach a second segment with its own
//! core, that header diameters vary, and that the segment results reach the
//! study metrics.

use std::sync::atomic::AtomicBool;

use thermocoil_core::{
    circuit::{CircuitHeaders, CircuitLayout, CoilEnd, Subcooling, SubcoolingRow, YJoin},
    fabrication::{BuiltCore, ChargeBasis, CostModel, Fabrication, MaterialPrice, ProcessCharge},
    model::{CondenserFluid, Project},
    segments::{SecondSegment, SegmentPlacement, SegmentSplit},
    units::LengthM,
};
use thermocoil_properties::{IdealMoistAir, WaterTable, providers_for};
use thermocoil_solver::{
    rate,
    study::{
        Axis, Domain, Level, Metric, RatedMetrics, Sampling, Status, Study, StudyControl,
        StudyReport, StudySpec, Variable,
    },
};

fn control(cancelled: &AtomicBool) -> StudyControl<'_> {
    StudyControl {
        cancelled,
        workers: 2,
        budget_mib: 64,
        rated: None,
    }
}

fn levels(variable: Variable, values: &[f64]) -> Axis {
    Axis {
        variable,
        domain: Domain::Levels {
            values: values.iter().copied().map(Level::Number).collect(),
        },
    }
}

fn factorial(axes: Vec<Axis>) -> StudySpec {
    StudySpec {
        sampling: Sampling::Factorial,
        axes,
        objectives: vec![],
        constraints: vec![],
        manufacturing: Default::default(),
        cost: None,
        verification: None,
        keep_air_film: false,
        notes: String::new(),
    }
}

/// Runs a study with the providers of the project.
fn run(project: &Project, spec: &StudySpec) -> StudyReport {
    let providers = providers_for(project, None).unwrap();
    let study = Study::prepare(
        project,
        spec,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
    )
    .unwrap();
    let mut report = study.empty_report();
    study
        .run(&mut report, &control(&AtomicBool::new(false)), |_| Ok(()))
        .unwrap();
    report
}

/// Illustrative prices for every material of the project.
fn prices(project: &Project) -> CostModel {
    let source = "Illustrative input for software verification. No supplier quotation.";
    let g = &project.geometry;
    let mut ids = vec![g.tube_material.id.clone()];
    ids.extend(g.fin.as_ref().map(|f| f.material.id.clone()));
    CostModel {
        currency: "USD".into(),
        scrap_fraction: 0.05,
        materials: ids
            .into_iter()
            .map(|id| MaterialPrice {
                material_id: id,
                price_per_kg: 9.0,
                source: source.into(),
            })
            .collect(),
        charges: [
            ("Assembly", ChargeBasis::Coil, 6.0),
            ("Return bend work", ChargeBasis::RoundReturn, 0.33),
            ("Tube cutting", ChargeBasis::StraightTubeMeter, 0.2),
        ]
        .into_iter()
        .map(|(name, basis, rate)| ProcessCharge {
            name: name.into(),
            basis,
            rate,
            source: source.into(),
        })
        .collect(),
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-12 * a.abs().max(b.abs())
}

#[test]
fn analytical_two_copied_segments_build_and_cost_twice_one_coil() {
    let single = Project::illustrative_condenser();
    let mut pair = single.clone();
    pair.second_segment = Some(SecondSegment::copy_for(&single));
    let length = single.geometry.finned_length_m.0;
    let mut spec = factorial(vec![levels(Variable::LengthM, &[length])]);
    spec.cost = Some(prices(&single));
    // A length limit below the coil keeps the study from rating it.
    spec.manufacturing.max_length_m = Some(0.5 * length);
    let report = run(&pair, &spec);
    let case = &report.cases[0];
    assert_eq!(case.status, Status::Infeasible);
    assert!(case.rating.is_none());
    // Each segment violates the limit, and says so.
    for segment in ["segment 1: core length", "segment 2: core length"] {
        assert!(
            case.reasons.iter().any(|r| r.starts_with(segment)),
            "{:?}",
            case.reasons
        );
    }
    let cores = BuiltCore::of(&single).unwrap();
    let one = Fabrication::total(&cores);
    let whole = case.fabrication.unwrap();
    assert_eq!(case.segment_fabrication, vec![one, one]);
    assert!(close(whole.metal_mass_kg(), 2.0 * one.metal_mass_kg()));
    assert_eq!(whole.tube_count, 2 * one.tube_count);
    assert_eq!(whole.round_return_count, 2 * one.round_return_count);
    assert_eq!(whole.length_m, one.length_m);
    assert!(close(
        case.metric(Metric::CoreVolumeM3).unwrap(),
        2.0 * one.core_volume_m3()
    ));
    let alone = prices(&single).estimate_coil(&cores).unwrap();
    let both = case.cost.as_ref().unwrap();
    assert!(close(both.total, 2.0 * alone.total));
    assert_eq!(both.lines.len(), alone.lines.len());
    let assembly = both.lines.iter().find(|l| l.name == "Assembly").unwrap();
    assert_eq!(assembly.quantity, 2.0);
}

#[test]
fn illustrative_an_own_second_core_follows_the_core_variables() {
    let mut project = Project::illustrative_condenser();
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 2).unwrap());
    let length = project.geometry.finned_length_m.0;
    let mut own = SecondSegment::own_from(&project);
    own.geometry.finned_length_m = LengthM(0.7 * length);
    own.circuit_layout = Some(CircuitLayout::parallel(&own.geometry, 2).unwrap());
    project.second_segment = Some(SecondSegment {
        placement: SegmentPlacement::Stacked {
            gap_m: LengthM(0.0),
        },
        own: Some(own),
        split: SegmentSplit::Equal,
    });
    project.validate_rating().unwrap();
    let mut spec = factorial(vec![
        levels(Variable::LengthM, &[0.9 * length]),
        levels(Variable::ParallelCircuits, &[3.0]),
        levels(Variable::FinPitchM, &[0.0021]),
    ]);
    spec.manufacturing.max_length_m = Some(0.1 * length);
    let report = run(&project, &spec);
    let design = report.candidate_project(1).unwrap();
    let own = design
        .second_segment
        .as_ref()
        .unwrap()
        .own
        .as_ref()
        .unwrap();
    // The length keeps its ratio, every other value is shared.
    assert!(close(own.geometry.finned_length_m.0, 0.7 * 0.9 * length));
    assert!(close(design.geometry.finned_length_m.0, 0.9 * length));
    assert_eq!(own.geometry.fin.as_ref().unwrap().pitch_m.0, 0.0021);
    let layout = own.circuit_layout.as_ref().unwrap();
    assert_eq!(layout.branches.len(), 3);
    layout.validate(&own.geometry).unwrap();
    assert_eq!(design.circuit_layout.as_ref().unwrap().branches.len(), 3);
    // Both cores are built.
    let parts = &report.cases[0].segment_fabrication;
    assert!(close(parts[1].length_m, 0.7 * parts[0].length_m));
    // A core variable that the second core lacks is refused.
    let mut bare = project.clone();
    let second = bare.second_segment.as_mut().unwrap();
    second.own.as_mut().unwrap().geometry.fin = None;
    let error = factorial(vec![levels(Variable::FinPitchM, &[0.0021])])
        .case_count(&bare)
        .unwrap_err();
    assert!(error.to_string().contains("second segment"), "{error}");
}

#[test]
fn analytical_header_diameters_vary_and_a_single_circuit_has_no_headers() {
    let mut project = Project::illustrative();
    project.setup.segments_per_leg = 8;
    project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 4).unwrap());
    // A header without headers to size is refused.
    let spec = factorial(vec![
        levels(Variable::InletHeaderDiameterM, &[0.012, 0.4]),
        levels(Variable::ParallelCircuits, &[1.0, 4.0]),
    ]);
    assert!(spec.case_count(&project).is_err());
    project.geometry.headers = Some(CircuitHeaders::illustrative(0.012, 0.4));
    let study = Study::prepare(&project, &spec, &WaterTable, &IdealMoistAir).unwrap();
    let mut report = study.empty_report();
    study
        .run(&mut report, &control(&AtomicBool::new(false)), |_| Ok(()))
        .unwrap();
    for case in &report.cases {
        assert_eq!(case.status, Status::Feasible, "{:?}", case.reasons);
    }
    // Factorial order: inlet diameter, then circuits.
    for id in [1, 3] {
        let design = report.candidate_project(id).unwrap();
        assert!(design.circuit_layout.is_none() && design.geometry.headers.is_none());
    }
    let narrow = report.candidate_project(2).unwrap();
    assert_eq!(
        narrow.geometry.headers.unwrap().inlet.inside_diameter_m.0,
        0.012
    );
    let heat = |id: usize| report.cases[id - 1].metric(Metric::HeatToAirW).unwrap();
    let loss = |id: usize| {
        report.cases[id - 1]
            .metric(Metric::FluidPressureLossPa)
            .unwrap()
    };
    // One circuit: the header diameter changes nothing.
    assert_eq!(heat(1), heat(3));
    assert_eq!(loss(1), loss(3));
    assert_ne!(loss(2), loss(4));
    // The wide header rates as the ideal junctions of the circuits.
    let mut ideal = project.clone();
    ideal.geometry.headers = None;
    let ideal = rate(&ideal, &WaterTable, &IdealMoistAir, None).unwrap();
    assert!((heat(4) / ideal.heat_to_air_w - 1.0).abs() < 1e-5);
}

#[test]
fn illustrative_segment_outlets_and_passes_reach_the_study_metrics() {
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
    let providers = providers_for(&project, None).unwrap();
    let rating = rate(
        &project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap();
    let parts: Vec<Option<f64>> = rating
        .coil_segments
        .iter()
        .map(|s| s.fluid_out_subcooling_k)
        .collect();
    let metrics = RatedMetrics::from(rating);
    match parts[..] {
        [Some(a), Some(b)] => {
            assert_ne!(a, b);
            assert_eq!(metrics.lowest_segment_subcooling_k, Some(a.min(b)));
        }
        _ => panic!("both segment outlets should be subcooled: {parts:?}"),
    }
    assert_eq!(metrics.lowest_segment_superheat_k, None);
    // A single coil reports its own outlet.
    let single = Project::illustrative_condenser();
    let rating = rate(
        &single,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap();
    let outlet = rating.fluid_out_subcooling_k;
    assert_eq!(
        RatedMetrics::from(rating).lowest_segment_subcooling_k,
        outlet
    );
    // The pass flow variation covers the passes of both segments.
    let mut slab = Project::illustrative_condensing_microchannel(CondenserFluid::R32);
    slab.second_segment = Some(SecondSegment::copy_for(&slab));
    let providers = providers_for(&slab, None).unwrap();
    let rating = rate(
        &slab,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap();
    let largest = rating
        .microchannel
        .iter()
        .chain(
            rating
                .coil_segments
                .iter()
                .filter_map(|s| s.microchannel.as_ref()),
        )
        .flat_map(|m| &m.passes)
        .map(|p| p.flow_coefficient_of_variation)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(rating.coil_segments[1].microchannel.is_some());
    assert_eq!(RatedMetrics::from(rating).max_pass_flow_cv, Some(largest));
}

#[test]
fn analytical_generated_circuits_keep_y_joined_pairs() {
    // A baseline of two Y-joined pairs: varying the circuits counts inlet
    // paths and joins them in pairs after the same row.
    let mut project = Project::illustrative_condenser();
    project.fluid.mass_flow_kg_s.0 *= 4.0;
    let mut layout = CircuitLayout::parallel(&project.geometry, 4).unwrap();
    layout.reverse_flow();
    layout
        .join_pairs(&project.geometry, YJoin::AfterRow(1))
        .unwrap();
    project.circuit_layout = Some(layout);
    let spec = factorial(vec![levels(Variable::ParallelCircuits, &[2.0, 3.0, 4.0])]);
    let providers = providers_for(&project, None).unwrap();
    let report = run(&project, &spec);
    for (id, paths) in [(1, 2), (2, 3), (3, 4)] {
        let design = report.candidate_project(id).unwrap();
        let layout = design.circuit_layout.unwrap();
        let joined = layout
            .branches
            .iter()
            .filter(|c| c.second_inlet.is_some())
            .count();
        assert_eq!(joined, paths / 2, "{paths} paths");
        assert_eq!(layout.branches.len(), paths.div_ceil(2));
        for c in layout.branches.iter().filter(|c| c.second_inlet.is_some()) {
            let at = c.tee().unwrap();
            assert_eq!(c.passes[at - 1].row, 1);
            assert!(c.flows_against_air());
        }
        layout.validate(&design.geometry).unwrap();
    }
    // Y-joints that are not neighbouring pairs at one place are refused.
    let mut uneven = project.clone();
    let layout = uneven.circuit_layout.as_mut().unwrap();
    layout.separate(1).unwrap();
    layout
        .join_y(&uneven.geometry, 1, 2, YJoin::Outlet)
        .unwrap();
    let error = Study::prepare(
        &uneven,
        &spec,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
    )
    .err()
    .unwrap()
    .to_string();
    assert!(
        error.contains("Y-joints only between neighbouring circuits"),
        "{error}"
    );
}

#[test]
fn analytical_generated_circuits_keep_subcooling_circuits() {
    // Two one-hairpin subcooling circuits at the bottom of the air outlet
    // row, after four circuits: every candidate reserves them again, also the
    // one with a single other circuit.
    let mut project = Project::illustrative_condenser();
    project.fluid.mass_flow_kg_s.0 *= 4.0;
    let spec_sub = Subcooling {
        circuits: 2,
        row: SubcoolingRow::AirOutlet,
        end: CoilEnd::Bottom,
    };
    let mut layout = CircuitLayout::parallel(&project.geometry, 4).unwrap();
    layout
        .reserve_subcooling(&project.geometry, spec_sub)
        .unwrap();
    layout.reverse_flow();
    project.circuit_layout = Some(layout);
    let spec = factorial(vec![levels(Variable::ParallelCircuits, &[1.0, 2.0, 3.0])]);
    let report = run(&project, &spec);
    for id in [1, 2, 3] {
        let design = report.candidate_project(id).unwrap();
        let layout = design.circuit_layout.unwrap();
        assert_eq!(layout.subcooling(&design.geometry), Some(spec_sub));
        let main: Vec<_> = layout.branches.iter().filter(|c| !c.subcooling).collect();
        assert_eq!(main.len(), id);
        assert!(main.iter().all(|c| c.flows_against_air()));
        layout.validate(&design.geometry).unwrap();
    }
}

#[test]
fn analytical_generated_circuits_keep_the_direction_beside_subcooling_circuits() {
    // On two rows the subcooling circuits take both hairpins that circuits 1
    // and 2 have in row 1, so those two stay in row 2. Circuits 3 and 4 cross
    // both rows and set the direction. The study repeats the baseline exactly.
    let mut project = Project::illustrative_condenser();
    project.geometry.rows = 2;
    project.fluid.mass_flow_kg_s.0 *= 4.0;
    let spec_sub = Subcooling {
        circuits: 2,
        row: SubcoolingRow::AirInlet,
        end: CoilEnd::Bottom,
    };
    let spec = factorial(vec![levels(Variable::ParallelCircuits, &[2.0, 3.0, 4.0])]);
    for against in [false, true] {
        for pairs in [false, true] {
            let mut layout = CircuitLayout::parallel(&project.geometry, 4).unwrap();
            layout
                .reserve_subcooling(&project.geometry, spec_sub)
                .unwrap();
            if against {
                layout.reverse_flow();
            }
            if pairs {
                layout
                    .join_pairs_or_at_outlet(&project.geometry, YJoin::Outlet)
                    .unwrap();
            }
            project.circuit_layout = Some(layout.clone());
            let report = run(&project, &spec);
            for id in [1, 2, 3] {
                let design = report.candidate_project(id).unwrap();
                let generated = design.circuit_layout.unwrap();
                assert_eq!(generated.flows_against_air(), against, "{id}, {pairs}");
                if id == 3 {
                    assert_eq!(generated, layout, "{against}, {pairs}");
                }
            }
        }
    }
}
