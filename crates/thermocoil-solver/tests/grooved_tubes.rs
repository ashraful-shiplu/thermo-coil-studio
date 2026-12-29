//! Complete coils with inner-grooved tubes.
//!
//! Every coil here is illustrative. The checks cover conservation, phase
//! order, mesh convergence and the gain over a plain tube. The correlations
//! are compared with published measurements in `thermocoil-core`.

use std::path::Path;

use thermocoil_core::{
    application::{Application, CoilFamily, Duty},
    circuit::CircuitLayout,
    model::{
        Applicability, CondenserFluid, FluidBackend, FluidInput, HumidityInput, Phase, Project,
        RatedGeometry, RatingModel,
    },
    units::PressurePa,
};
use thermocoil_properties::{CoolProp, IdealMoistAir, providers_for};
use thermocoil_solver::{
    CondenserZone, EvaporatorZone, Rating, rate,
    selection::{AirFilmMode, configure},
};

fn example(name: &str) -> Project {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(format!("{name}.thermocoil.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn solve(project: &Project) -> thermocoil_core::Result<Rating> {
    let p = providers_for(project, None).unwrap();
    rate(project, p.fluid.as_ref(), p.air.as_ref(), None)
}

fn plain(project: &Project) -> Project {
    let mut plain = project.clone();
    plain.geometry.grooves = None;
    plain
}

fn duty(duty: Duty) -> Application {
    Application {
        family: CoilFamily::FinTube,
        duty,
    }
}

fn assert_conserved(r: &Rating) {
    let heat = r.heat_to_air_w.abs();
    assert!(
        r.energy_residual_w.abs() < 1e-6 * heat,
        "{}",
        r.energy_residual_w
    );
    assert!(
        r.momentum_residual_pa.abs() < 1e-3 * r.total_fluid_pressure_loss_pa,
        "{}",
        r.momentum_residual_pa
    );
}

/// Inside conductance per metre of tube, the fair comparison between bores.
fn mean_inside_conductance(r: &Rating, condensing: bool) -> f64 {
    let RatedGeometry::Round(geometry) = r.geometry else {
        panic!("round-tube coil");
    };
    let area = geometry.internal_area_m2;
    let length: f64 = r.segments.iter().map(|s| s.length_m).sum();
    let picked: Vec<_> = r
        .segments
        .iter()
        .filter(|s| !condensing || s.condenser_zone.is_some_and(CondenserZone::is_condensing))
        .collect();
    let span: f64 = picked.iter().map(|s| s.length_m).sum();
    let film: f64 = picked.iter().map(|s| s.fluid_film_w_m2k * s.length_m).sum();
    film / span * area / length
}

#[test]
fn illustrative_grooved_condenser_marches_every_phase_and_gains_on_a_plain_tube() {
    let project = example("grooved-r410a-condenser");
    let r = solve(&project).unwrap();
    assert_eq!(r.model_version, "grooved-r410a-condenser/2");
    assert_conserved(&r);
    assert_eq!(r.fluid_in.phase, Phase::Gas);
    assert_eq!(r.fluid_out.phase, Phase::Liquid);
    let mut zones: Vec<_> = r.segments.iter().filter_map(|s| s.condenser_zone).collect();
    zones.dedup();
    assert_eq!(
        zones,
        [
            CondenserZone::Desuperheating,
            CondenserZone::CondensingGrooved,
            CondenserZone::Subcooling
        ]
    );
    // The gain of micro-fin tubes in the literature is 1.5–2.5 on a plain-area
    // basis, for more friction.
    let smooth = solve(&plain(&project)).unwrap();
    let gain = mean_inside_conductance(&r, true) / mean_inside_conductance(&smooth, true);
    assert!((1.3..2.5).contains(&gain), "condensing gain {gain}");
    assert!(r.heat_to_air_w > smooth.heat_to_air_w);
    assert!(r.total_fluid_pressure_loss_pa > smooth.total_fluid_pressure_loss_pa);

    let mut fine = project.clone();
    fine.setup.segments_per_leg *= 2;
    let fine = solve(&fine).unwrap();
    assert!((r.heat_to_air_w / fine.heat_to_air_w - 1.0).abs() < 0.002);
    let loss = r.total_fluid_pressure_loss_pa / fine.total_fluid_pressure_loss_pa;
    assert!((loss - 1.0).abs() < 0.01, "pressure loss ratio {loss}");
}

#[test]
fn illustrative_grooved_parallel_condenser_circuits_share_the_outlet_pressure() {
    for fluid in [
        CondenserFluid::R134a,
        CondenserFluid::R32,
        CondenserFluid::R410a,
    ] {
        let mut project = Project::illustrative_refrigerant_condenser(fluid);
        project.geometry.grooves = example("grooved-r410a-condenser").geometry.grooves;
        project.circuit_layout = Some(CircuitLayout::parallel(&project.geometry, 2).unwrap());
        project.fluid.mass_flow_kg_s.0 *= 2.0;
        let r = solve(&project).unwrap_or_else(|e| panic!("{fluid:?}: {e}"));
        let circuits = r.circuits.as_ref().unwrap();
        assert!(circuits.outlet_pressure_spread_pa < 0.1);
        let split: f64 = circuits.branches.iter().map(|b| b.mass_flow_kg_s).sum();
        assert!((split - project.fluid.mass_flow_kg_s.0).abs() < 1e-12);
        assert!(
            r.segments
                .iter()
                .any(|s| s.condenser_zone == Some(CondenserZone::CondensingGrooved))
        );
    }
}

#[test]
fn illustrative_grooved_water_coils_gain_film_and_friction() {
    let wet = example("grooved-chilled-water");
    let mut dry = Project::illustrative();
    dry.geometry.grooves = wet.geometry.grooves;
    for (project, version) in [
        (wet, "grooved-wet-chilled-water/1"),
        (dry, "grooved-dry-single-phase/2"),
    ] {
        let r = solve(&project).unwrap();
        assert_eq!(r.model_version, version);
        assert_conserved(&r);
        let smooth = solve(&plain(&project)).unwrap();
        let gain = mean_inside_conductance(&r, false) / mean_inside_conductance(&smooth, false);
        assert!((1.0..2.2).contains(&gain), "{version} gain {gain}");
        assert!(r.heat_to_air_w.abs() > smooth.heat_to_air_w.abs());
        let friction = r.total_fluid_pressure_loss_pa / smooth.total_fluid_pressure_loss_pa;
        assert!(
            (1.0..2.5).contains(&friction),
            "{version} friction {friction}"
        );
    }
}

#[test]
fn illustrative_grooved_tubes_reject_plain_tube_models_and_record_their_data_range() {
    let mut project = example("grooved-r410a-condenser");
    project.setup.model = RatingModel::DryR410aLowFlowCondenser;
    let error = solve(&project).unwrap_err().to_string();
    assert!(error.contains("plain-tube model"), "{error}");

    let selection = configure(
        &mut project,
        duty(Duty::Condenser),
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    assert!(selection.is_ready(), "{:?}", selection.issues);
    assert_eq!(selection.model, RatingModel::DryR410aCondenser);
    let names: Vec<_> = solve(&project)
        .unwrap()
        .extrapolations
        .iter()
        .map(|e| e.correlation)
        .collect();
    // Refrigerant vapor and liquid lie outside the water data. The condensing
    // film and its friction stay inside theirs.
    assert!(names.iter().any(|n| n.contains("Wang, Chiou and Lu")));
    assert!(!names.iter().any(|n| n.contains("Goncalves")), "{names:?}");
    assert!(!names.iter().any(|n| n.contains("Choi")), "{names:?}");

    project.setup.applicability = Applicability::Published;
    let error = solve(&project).unwrap_err().to_string();
    assert!(error.contains("grooved-tube"), "{error}");
}

#[test]
fn illustrative_plain_seven_millimetre_evaporators_keep_the_whole_path_model() {
    let mut project = plain(&example("grooved-r410a-wet-evaporator"));
    let selection = configure(
        &mut project,
        duty(Duty::Evaporator),
        AirFilmMode::Automatic,
        &IdealMoistAir,
    );
    assert_eq!(selection.model, RatingModel::R410aEvaporator);
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_grooved_evaporators_boil_to_superheat_dry_and_wet() {
    let native = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let provider = CoolProp::open(Path::new(&native)).unwrap();
    let base = example("grooved-r410a-wet-evaporator");
    for (fluid, pressure, flow, superheats) in [
        (CondenserFluid::R410a, 1_100_000.0, 0.0085, true),
        (CondenserFluid::R32, 1_100_000.0, 0.006, true),
        (CondenserFluid::R134a, 420_000.0, 0.006, false),
    ] {
        let mut project = base.clone();
        project.fluid.name = fluid.name().into();
        project.fluid.backend = FluidBackend::CoolProp;
        project.fluid.mass_flow_kg_s.0 = flow;
        project.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(pressure),
            molar_quality: 0.2,
        };
        for wet in [true, false] {
            let selection = configure(
                &mut project,
                duty(Duty::Evaporator),
                AirFilmMode::Automatic,
                &IdealMoistAir,
            );
            assert!(selection.is_ready(), "{fluid:?} {:?}", selection.issues);
            assert!(project.setup.dehumidifying, "{fluid:?}");
            if !wet {
                project.setup.dehumidifying = false;
                project.air.humidity = HumidityInput::RelativeHumidity(0.05);
            }
            let r = rate(&project, &provider, &IdealMoistAir, None)
                .unwrap_or_else(|e| panic!("{fluid:?} wet {wet}: {e}"));
            assert!(
                r.model_version
                    .starts_with(if wet { "grooved-wet" } else { "grooved-dry" })
            );
            assert_conserved(&r);
            assert!(r.heat_to_air_w < 0.0);
            let boiling: Vec<_> = r
                .segments
                .iter()
                .filter(|s| s.evaporator_zone == Some(EvaporatorZone::BoilingGrooved))
                .collect();
            assert!(!boiling.is_empty());
            assert!(
                boiling
                    .iter()
                    .all(|s| (300.0..20_000.0).contains(&s.fluid_film_w_m2k))
            );
            if superheats {
                assert_eq!(r.fluid_out.phase, Phase::Gas, "{fluid:?} wet {wet}");
            }
            let mut fine = project.clone();
            fine.setup.segments_per_leg *= 2;
            let fine = rate(&fine, &provider, &IdealMoistAir, None).unwrap();
            let change = r.heat_to_air_w / fine.heat_to_air_w - 1.0;
            assert!(change.abs() < 0.005, "{fluid:?} wet {wet} mesh {change}");
        }
    }
}
