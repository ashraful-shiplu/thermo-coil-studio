//! Smooth-tube condensers with so little refrigerant that Shah's Regime III
//! would begin, which the program does not rate. The refusal names the short
//! path and a flow of the whole coil at which it rates.
//!
//! Every case here is illustrative or analytical. None compares with measured
//! coil data: the checks are the published regime boundary, evaluated here
//! apart from the solver, and ratings at and just below the named flow.

use std::{
    f64::consts::FRAC_PI_4,
    sync::atomic::{AtomicBool, Ordering},
};

use thermocoil_core::{
    Error, FlowNeed,
    cabinet::AirflowGrid,
    circuit::{
        AirFaceMap, CircuitHeaders, CircuitLayout, CoilEnd, FaceTile, Subcooling, SubcoolingRow,
        YJoin,
    },
    model::{Applicability, CondenserFluid, Project},
    segments::{SecondSegment, SegmentPlacement, SegmentSplit},
    units::{LengthM, MassFlowKgS, PressurePa},
};
use thermocoil_properties::providers_for;
use thermocoil_solver::{
    CondenserBoundary, Control, Progress, Rating, SLOW_VAPOR_NOTE, rate,
    study::{Axis, Domain, Level, Study, StudyControl, StudySpec, Variable},
};

fn solve_with(project: &Project, control: Option<Control<'_>>) -> Result<Rating, Error> {
    let providers = providers_for(project, None).unwrap();
    rate(
        project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        control,
    )
}

fn solve(project: &Project) -> Result<Rating, Error> {
    solve_with(project, None)
}

/// The 8 mm R410A example, three rows of eight tubes, in `circuits` circuits.
/// Each path needs about 0.0032 kg/s.
fn coil(circuits: usize) -> Project {
    let mut project = Project::illustrative_predicted_condenser(CondenserFluid::R410a);
    if circuits > 1 {
        project.circuit_layout =
            Some(CircuitLayout::parallel(&project.geometry, circuits).unwrap());
    }
    project
}

fn at_flow(project: &Project, kg_s: f64) -> Project {
    let mut project = project.clone();
    project.fluid.mass_flow_kg_s = MassFlowKgS(kg_s);
    project
}

fn bore_area(project: &Project) -> f64 {
    FRAC_PI_4 * project.geometry.inside_diameter_m.0.powi(2)
}

/// The lowest mass flux with Shah's Regime III at no vapor quality of 0.01–0.99:
/// Eq. (20) of the paper of 2022.
fn lowest_flux(project: &Project, pressure: PressurePa) -> f64 {
    let fluid = project.setup.model.condenser_fluid().unwrap();
    let saturation = providers_for(project, None)
        .unwrap()
        .fluid
        .condenser_saturation(fluid, pressure)
        .unwrap()
        .endpoints;
    let (l, v) = (
        saturation.liquid.density_kg_m3,
        saturation.vapor.density_kg_m3,
    );
    let diameter = project.geometry.inside_diameter_m.0;
    let reduced_pressure = pressure.0 / saturation.critical_pressure_pa.0;
    let least = |x: f64| {
        let z = ((1.0 - x) / x).powf(0.8) * reduced_pressure.powf(0.4);
        0.95 / (x * (1.254 + 2.27 * z.powf(1.249)))
    };
    let highest = (1..100)
        .map(|x| least(f64::from(x) / 100.0))
        .fold(0.0, f64::max);
    highest * (9.80665 * diameter * v * (l - v)).sqrt()
}

/// The highest pressure at which condensation starts in a rated coil.
fn dew_pressure(rating: &Rating) -> PressurePa {
    let starts = rating.condenser_boundaries.iter();
    let highest = starts
        .filter(|b| b.boundary == CondenserBoundary::DewPoint)
        .map(|b| b.pressure_pa_absolute.0)
        .fold(0.0, f64::max);
    assert!(highest > 0.0, "nothing condenses");
    PressurePa(highest)
}

fn refusal(project: &Project) -> FlowNeed {
    match solve(project) {
        Err(Error::FlowTooLow(need)) => need,
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("rated at {} kg/s", project.fluid.mass_flow_kg_s.0),
    }
}

/// Rates a refused coil at the flow that its refusal names. A flow 3% lower
/// does not rate.
fn rated_at_the_named_flow(project: &Project) -> (FlowNeed, Rating) {
    let need = refusal(project);
    assert!(need.is_short());
    let [now, named] = need.coil.expect("a flow of the whole coil");
    assert_eq!(now, project.fluid.mass_flow_kg_s.0);
    let text = need.to_string();
    assert!(
        text.contains(&format!(" to about {named} kg/s")),
        "{named}: {text}"
    );
    refusal(&at_flow(project, 0.97 * named));
    let rating = solve(&at_flow(project, named)).unwrap();
    assert!(rating.warnings.contains(&SLOW_VAPOR_NOTE));
    (need, rating)
}

#[test]
fn analytical_refusal_names_the_flux_where_shah_regime_iii_begins() {
    for fluid in [
        CondenserFluid::R134a,
        CondenserFluid::R32,
        CondenserFluid::R410a,
    ] {
        let project = Project::illustrative_predicted_condenser(fluid);
        let area = bore_area(&project);
        for flux in [5.0, 20.0, 45.0] {
            let (need, rating) = rated_at_the_named_flow(&at_flow(&project, flux * area));
            assert_eq!((need.path, need.segment), (None, None));
            assert_eq!(need.bore_m, project.geometry.inside_diameter_m.0);
            assert!((need.mass_flux / flux - 1.0).abs() < 1e-12);
            // The limit hardly changes with the pressure loss of the coil.
            let lowest = lowest_flux(&project, dew_pressure(&rating));
            let named = need.coil.unwrap()[1] / area;
            assert!(
                (need.ratio * flux / lowest - 1.0).abs() < 2e-3,
                "{fluid:?} at {flux}: {} against {lowest}",
                need.ratio * flux
            );
            assert!(
                (1.0..1.02).contains(&(named / lowest)),
                "{fluid:?} at {flux}: named {named}, lowest {lowest}"
            );
        }
    }
}

#[test]
fn illustrative_refused_coils_rate_at_the_flow_they_name() {
    let with = |circuits, change: &dyn Fn(&mut Project)| {
        let mut project = coil(circuits);
        change(&mut project);
        project
    };
    let segments = |split| {
        with(2, &|project| {
            project.second_segment = Some(SecondSegment {
                placement: SegmentPlacement::SideBySide {
                    gap_m: LengthM(0.0),
                },
                own: None,
                split,
            });
            project.air.dry_air_mass_flow_kg_s.0 *= 2.0;
        })
    };
    // The published data end at 100 kg/(m²·s), above that limit.
    let strict = with(1, &|project| {
        project.setup.applicability = Applicability::Published;
    });
    let (need, _) = rated_at_the_named_flow(&at_flow(&strict, 90.0 * bore_area(&strict)));
    assert!((90.0 * need.ratio / 100.0 - 1.0).abs() < 1e-9, "{need}");
    let joined = with(4, &|project| {
        let layout = project.circuit_layout.as_mut().unwrap();
        layout.join_pairs(&project.geometry, YJoin::Outlet).unwrap();
        assert_eq!(layout.branches.len(), 2);
    });
    let headers = with(3, &|project| {
        project.geometry.headers = Some(CircuitHeaders::illustrative(0.016, 0.013));
    });
    let uneven = with(2, &|project| {
        let tile = |mass_flux_weight| FaceTile {
            mass_flux_weight,
            ..Default::default()
        };
        project.air_face_map = Some(AirFaceMap {
            x_tiles: 1,
            y_tiles: 2,
            tiles: vec![tile(0.5), tile(1.5)],
        });
    });
    // Each coil with its number of refrigerant paths. The split between them
    // changes with the flow in all but the first two.
    for (name, paths, project) in [
        ("published ranges", 1, strict),
        ("equal circuits", 3, coil(3)),
        ("Y-joints", 4, joined),
        ("sized headers", 3, headers),
        ("uneven face air", 2, uneven),
        ("equal segments", 4, segments(SegmentSplit::Equal)),
        (
            "balanced segments",
            4,
            segments(SegmentSplit::PressureBalanced),
        ),
    ] {
        for flux in [15.0, 50.0] {
            let flow = flux * bore_area(&project) * f64::from(paths);
            let (need, rating) = rated_at_the_named_flow(&at_flow(&project, flow));
            assert_eq!(need.path.is_some(), paths > 1, "{name}: {need}");
            assert_eq!(
                need.segment.is_some(),
                project.second_segment.is_some(),
                "{name}: {need}"
            );
            // Every path carries at least the lowest flux at the named flow.
            let lowest = lowest_flux(&project, dew_pressure(&rating)) * bore_area(&project);
            for circuit in rating.circuits.iter().flat_map(|c| &c.branches) {
                let least = circuit.tee.map_or(circuit.mass_flow_kg_s, |tee| {
                    tee.first_inlet_mass_flow_kg_s
                        .min(tee.second_inlet_mass_flow_kg_s)
                });
                assert!(least > 0.999 * lowest, "{name}: {least} against {lowest}");
            }
        }
    }
}

#[test]
fn illustrative_fan_coils_rate_at_the_flow_they_name() {
    let fan = Project::illustrative_condenser_fan(CondenserFluid::R410a, true);
    let mut cabinet: Project = serde_json::from_str(include_str!(
        "../../../examples/r410a-front-fan-cabinet.thermocoil.json"
    ))
    .unwrap();
    cabinet.setup.segments_per_leg = 4;
    cabinet.cabinet.as_mut().unwrap().grid = AirflowGrid::Coarse;
    for project in [fan, cabinet] {
        let paths = project
            .circuit_layout
            .as_ref()
            .map_or(1, |layout| layout.branches.len());
        let lowest = lowest_flux(&project, PressurePa(3e6)) * bore_area(&project) * paths as f64;
        let (_, rating) = rated_at_the_named_flow(&at_flow(&project, 0.6 * lowest));
        assert!(rating.heat_to_air_w > 0.0);
    }
}

#[test]
fn illustrative_settled_split_decides_instead_of_its_first_guess() {
    // Circuits of 18 and 6 tubes. The balance starts from a split that gives
    // the longer one too little and ends on one that gives both enough.
    let mut project = at_flow(&coil(1), 0.008);
    project.circuit_layout = Some(CircuitLayout::tapered(&project.geometry, 2, 1.8).unwrap());
    let rating = solve(&project).unwrap();
    let lowest = lowest_flux(&project, dew_pressure(&rating)) * bore_area(&project);
    let circuits = &rating.circuits.as_ref().unwrap().branches;
    assert_eq!(
        circuits.iter().map(|c| c.tube_count).collect::<Vec<_>>(),
        [18, 6]
    );
    assert!(circuits.iter().all(|c| c.mass_flow_kg_s > lowest));
    // At a lower flow, the longer circuit is the short one.
    let (need, _) = rated_at_the_named_flow(&at_flow(&project, 0.0065));
    assert_eq!(need.path, Some((0, false)));
}

#[test]
fn illustrative_coil_that_would_not_condense_names_no_flow() {
    // Two tubes condense a little refrigerant. The flow that the correlation
    // needs leaves them as vapor, so more flow would not rate condensation.
    let mut project = coil(1);
    (project.geometry.rows, project.geometry.tubes_per_row) = (1, 2);
    project.geometry.finned_length_m = LengthM(0.4);
    project.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.03);
    let need = refusal(&at_flow(&project, 0.002));
    assert_eq!(need.coil, None);
    assert!(need.is_short());
    assert!(!need.to_string().contains("kg/s,"), "{need}");
    let enough = solve(&at_flow(&project, 0.01)).unwrap();
    assert!(
        enough
            .condenser_boundaries
            .iter()
            .all(|b| b.boundary != CondenserBoundary::DewPoint)
    );
}

#[test]
fn illustrative_refusal_keeps_the_circuit_numbers_of_the_coil() {
    let mut project = at_flow(&coil(3), 0.004);
    let mut layout = project.circuit_layout.take().unwrap();
    let subcooling = Subcooling {
        circuits: 1,
        row: SubcoolingRow::AirOutlet,
        end: CoilEnd::Bottom,
    };
    layout
        .reserve_subcooling(&project.geometry, subcooling)
        .unwrap();
    assert!(layout.branches.last().unwrap().subcooling);
    project.circuit_layout = Some(layout.clone());
    let (last, _) = rated_at_the_named_flow(&project).0.path.unwrap();
    // The subcooling circuit listed first moves the others down by one.
    layout.branches.rotate_right(1);
    project.circuit_layout = Some(layout);
    let (first, _) = rated_at_the_named_flow(&project).0.path.unwrap();
    assert_eq!(first, last + 1);
}

#[test]
fn illustrative_cancelling_stops_the_search_for_a_flow() {
    let project = at_flow(&coil(1), 0.002);
    let cancelled = AtomicBool::new(false);
    // Cancelled when the first rating has marched through the whole coil.
    let progress = |p: Progress| {
        if p.complete == p.total {
            cancelled.store(true, Ordering::Relaxed);
        }
    };
    let control = Control {
        cancelled: &cancelled,
        progress: &progress,
    };
    let result = solve_with(&project, Some(control));
    assert!(cancelled.load(Ordering::Relaxed));
    assert!(matches!(result, Err(Error::Cancelled)));
}

#[test]
fn illustrative_study_names_the_short_circuit_of_a_design() {
    let project = at_flow(&coil(3), 0.014);
    let mut spec = StudySpec::illustrative();
    spec.axes = vec![Axis {
        variable: Variable::FluidMassFlowKgS,
        domain: Domain::Levels {
            values: vec![Level::Number(0.004), Level::Number(0.012)],
        },
    }];
    spec.objectives.clear();
    spec.constraints.clear();
    spec.manufacturing = Default::default();
    spec.cost = None;
    spec.verification = None;
    let providers = providers_for(&project, None).unwrap();
    let (fluid, air) = (providers.fluid.as_ref(), providers.air.as_ref());
    let study = Study::prepare(&project, &spec, fluid, air).unwrap();
    let mut report = study.empty_report();
    let control = StudyControl {
        cancelled: &AtomicBool::new(false),
        workers: 2,
        budget_mib: 64,
        rated: None,
    };
    study.run(&mut report, &control, |_| Ok(())).unwrap();
    let [low, enough] = &report.cases[..] else {
        panic!("two designs");
    };
    // A study rates each design once, so its reason names no other flow.
    let reason = low.reasons.join(" ");
    assert!(low.rating.is_none());
    assert!(reason.contains("too low to rate condensation"), "{reason}");
    assert!(reason.contains("circuit "), "{reason}");
    assert!(!reason.contains(" to about "), "{reason}");
    assert!(enough.rating.is_some(), "{:?}", enough.reasons);
}
