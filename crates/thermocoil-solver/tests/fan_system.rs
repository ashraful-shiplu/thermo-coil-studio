use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use thermocoil_core::{
    Error,
    fan::{FanFlowWindow, FanPressure, FanSpeed},
    model::{
        AirBackend, AirProperties, AirsideModel, CondenserFluid, Project, RatedGeometry,
        RatingModel,
    },
};
use thermocoil_properties::{CoolProp, IdealMoistAir, WaterTable, providers_for};
use thermocoil_solver::{Control, Rating, rate};

fn example() -> Project {
    serde_json::from_str(include_str!(
        "../../../examples/dry-fan-system.thermocoil.json"
    ))
    .unwrap()
}

fn wet_example() -> Project {
    let mut p: Project = serde_json::from_str(include_str!(
        "../../../examples/wet-fan-system.thermocoil.json"
    ))
    .unwrap();
    p.setup.segments_per_leg = 4;
    p
}

fn face_total_loss(rating: &Rating) -> f64 {
    let RatedGeometry::Round(geometry) = rating.geometry else {
        panic!("round fan example");
    };
    let dry_flux = rating.dry_air_mass_flow_kg_s() / geometry.frontal_area_m2;
    let velocity_pressure = |air: thermocoil_core::model::AirState| {
        let velocity = dry_flux * air.volume_m3_kgda;
        let moist_density = (1.0 + air.humidity_ratio_kg_kgda) / air.volume_m3_kgda;
        0.5 * moist_density * velocity.powi(2)
    };
    rating.air_pressure_loss_pa.unwrap() + velocity_pressure(rating.air_in)
        - velocity_pressure(rating.air_out)
}

#[test]
fn illustrative_condenser_fan_balances_faces_and_reproduces_resolved_fixed_flow() {
    for fluid in [
        CondenserFluid::R134a,
        CondenserFluid::R32,
        CondenserFluid::R410a,
    ] {
        for herringbone in [false, true] {
            let project = Project::illustrative_condenser_fan(fluid, herringbone);
            let props = providers_for(&project, None).unwrap();
            let solve =
                |p: &Project| rate(p, props.fluid.as_ref(), props.air.as_ref(), None).unwrap();
            let rating = solve(&project);
            let point = rating.fan_operating_point.unwrap();
            let system = project.fan_system.as_ref().unwrap();
            let window = system.flow_window.unwrap();
            let volume = point.volume_flow_m3_s;
            assert!((window.minimum_m3_s..window.maximum_m3_s).contains(&volume));
            let density =
                (1.0 + rating.air_in.humidity_ratio_kg_kgda) / rating.air_in.volume_m3_kgda;
            let scale = density / system.reference_air_density_kg_m3;
            let [low, high] = system.points.as_slice() else {
                panic!("illustrative verification curve requires two points");
            };
            let fraction =
                (volume - low.volume_flow_m3_s) / (high.volume_flow_m3_s - low.volume_flow_m3_s);
            let fan = scale
                * (low.pressure_rise_pa * (1.0 - fraction) + high.pressure_rise_pa * fraction);
            let external = scale * system.external_resistance_pa_s2_m6 * volume * volume;
            let coil = face_total_loss(&rating);
            assert_eq!(rating.inputs, project);
            assert!((point.fan_pressure_rise_pa - fan).abs() < 1e-10);
            assert!((point.external_total_pressure_loss_pa - external).abs() < 1e-10);
            assert!((point.coil_total_pressure_loss_pa - coil).abs() < 1e-8);
            assert!((fan - coil - external).abs() <= 1e-4);
            assert_eq!(
                rating.air_in.humidity_ratio_kg_kgda,
                rating.air_out.humidity_ratio_kg_kgda
            );
            assert_eq!(rating.condenser_boundaries.len(), 3);
            assert!(rating.fluid_out_subcooling_k.unwrap() > 0.0);
            assert!(rating.energy_residual_w.abs() < 1e-7);
            assert!(rating.momentum_residual_pa.abs() < 0.01);
            let mut fixed = project;
            fixed.fan_system = None;
            fixed.air.dry_air_mass_flow_kg_s.0 = point.dry_air_mass_flow_kg_s;
            let fixed = solve(&fixed);
            assert_eq!(rating.heat_to_air_w, fixed.heat_to_air_w);
            assert_eq!(rating.air_pressure_loss_pa, fixed.air_pressure_loss_pa);
        }
    }
}

#[test]
fn illustrative_condenser_fan_requires_matching_airside_and_keeps_phase_guards() {
    let project = Project::illustrative_condenser_fan(CondenserFluid::R410a, true);
    let props = providers_for(&project, None).unwrap();
    let solve = |p: &Project| rate(p, props.fluid.as_ref(), props.air.as_ref(), None);
    let mut invalid = project.clone();
    invalid.setup.airside_model = AirsideModel::Prescribed;
    assert!(
        matches!(solve(&invalid), Err(Error::Unsupported(reason)) if reason.contains("matching predicted air film"))
    );
    invalid.setup.model = RatingModel::DryR134aStratifiedCondenser;
    assert!(
        matches!(solve(&invalid), Err(Error::Unsupported(reason)) if reason.contains("complete dry condenser"))
    );
    let mut invalid = project;
    invalid.geometry.finned_length_m.0 = 1.1;
    // Trials of the shorter coil have cells with reverse heat flow. The search
    // still covers the fan window, and finds no crossing there.
    assert!(matches!(solve(&invalid), Err(Error::Unsupported(reason))
        if reason.contains("no descending fan/system crossing")));
    let mut hot_air = invalid;
    hot_air.air.dry_bulb_k = thermocoil_core::units::TemperatureK::from_celsius(58.0);
    assert!(matches!(solve(&hot_air), Err(Error::Unsupported(reason))
        if reason.contains("no refrigerant can condense")));
}

#[test]
fn illustrative_herringbone_water_fan_uses_herringbone_core_loss() {
    let mut project = Project::illustrative_herringbone_airside(None);
    project.fan_system = example().fan_system;
    let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let point = rating.fan_operating_point.unwrap();
    let airside = rating.airside_performance.unwrap();
    assert_eq!(
        airside.correlation_version,
        "wang-jang-chiou-herringbone-dry/1"
    );
    assert!((point.coil_total_pressure_loss_pa - face_total_loss(&rating)).abs() < 1e-8);
    assert!(point.pressure_residual_pa.abs() <= 1e-4);
}

#[test]
fn illustrative_fan_operating_point_reproduces_fixed_flow_thermal_and_pressure_results() {
    let p = example();
    let rating = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.inputs, p);
    let point = rating.fan_operating_point.unwrap();
    assert_eq!(rating.inlet_air_volume_flow_m3_s(), point.volume_flow_m3_s);
    assert!((0.12..0.24).contains(&point.volume_flow_m3_s));
    assert!(point.pressure_residual_pa.abs() <= 1e-4);
    assert!((3..=64).contains(&point.evaluations));
    let factor = point.inlet_moist_air_density_kg_m3 / 1.2;
    let expected_fan = (89.0 - 49.0 * (point.volume_flow_m3_s - 0.12) / 0.12) * factor;
    assert!((expected_fan - point.fan_pressure_rise_pa).abs() < 1e-10);
    let expected_ext = factor * 600.0 * point.volume_flow_m3_s.powi(2);
    assert!((point.external_total_pressure_loss_pa - expected_ext).abs() < 1e-10);
    assert!((point.coil_total_pressure_loss_pa - face_total_loss(&rating)).abs() < 1e-8);

    let mut fixed = p.clone();
    fixed.fan_system = None;
    fixed.air.dry_air_mass_flow_kg_s.0 = point.dry_air_mass_flow_kg_s;
    let fixed = rate(&fixed, &WaterTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.heat_to_air_w, fixed.heat_to_air_w);
    assert_eq!(rating.air_pressure_loss_pa, fixed.air_pressure_loss_pa);
    assert_eq!(
        rating.dry_air_mass_flow_kg_s(),
        fixed.dry_air_mass_flow_kg_s()
    );
}

#[test]
#[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
fn illustrative_native_air_fan_closes_pressure_at_the_real_gas_face_states() {
    let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let air = CoolProp::open(Path::new(&path)).unwrap();
    let mut project = example();
    project.air.backend = AirBackend::CoolProp;
    project.setup.segments_per_leg = 4;
    let rating = rate(&project, &WaterTable, &air, None).unwrap();
    let point = rating.fan_operating_point.unwrap();
    let RatedGeometry::Round(geometry) = rating.geometry else {
        panic!("round fan example");
    };
    let predicted = rating.airside_performance.unwrap();
    let inlet = rating.air_in;
    let outlet = rating.air_out;
    let sigma = predicted.minimum_free_flow_area_m2 / geometry.frontal_area_m2;
    let g = point.dry_air_mass_flow_kg_s * (1.0 + inlet.humidity_ratio_kg_kgda)
        / predicted.minimum_free_flow_area_m2;
    let gas_volume = |state: thermocoil_core::model::AirState| {
        state.volume_m3_kgda / (1.0 + state.humidity_ratio_kg_kgda)
    };
    let v_in = gas_volume(inlet);
    let v_out = gas_volume(outlet);
    let area = geometry.primary_area_m2 + geometry.secondary_area_m2;
    let expected_drop = g.powi(2) / 2.0
        * (predicted.surface_friction_factor * area / predicted.minimum_free_flow_area_m2
            * (v_in + v_out)
            / 2.0
            + (1.0 + sigma.powi(2)) * (v_out - v_in));
    assert!((rating.air_pressure_loss_pa.unwrap() - expected_drop).abs() < 1e-8);
    assert!((point.coil_total_pressure_loss_pa - face_total_loss(&rating)).abs() < 1e-8);
    assert!(point.pressure_residual_pa.abs() <= 1e-4);
    assert!(rating.energy_residual_w.abs() < 1e-6);
    let viscosity = air.transport(inlet).unwrap().viscosity_pa_s;
    let re = g * geometry.airside_tube_diameter_m / viscosity;
    assert!((predicted.reynolds_collar - re).abs() < 1e-10);

    let mut wet = wet_example();
    wet.air.backend = AirBackend::CoolProp;
    assert!(
        matches!(wet.validate_rating(), Err(Error::Unsupported(message))
        if message.contains("ideal humid-air provider"))
    );
}

#[test]
fn illustrative_wet_fan_uses_both_face_states_and_conserves_condensate() {
    let mut p = wet_example();
    let rating = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.inputs, p);
    let point = rating.fan_operating_point.unwrap();
    assert!((0.17..0.24).contains(&point.volume_flow_m3_s));
    let scale = point.inlet_moist_air_density_kg_m3 / 1.2;
    let expected_fan = scale * (180.0 - 100.0 * (point.volume_flow_m3_s - 0.13) / 0.11);
    let expected_ext = scale * 500.0 * point.volume_flow_m3_s.powi(2);
    let expected_coil = face_total_loss(&rating);
    assert!((point.coil_total_pressure_loss_pa - expected_coil).abs() < 1e-9);
    assert!((expected_fan - expected_ext - expected_coil).abs() <= 1e-4);
    let transfer = &rating.airside_condensation.as_ref().unwrap().transfer;
    let moisture_loss = point.dry_air_mass_flow_kg_s
        * (rating.air_in.humidity_ratio_kg_kgda - rating.air_out.humidity_ratio_kg_kgda);
    assert!(moisture_loss > 0.0);
    assert!((moisture_loss - transfer.condensate_kg_s).abs() < 1e-11);
    assert!(rating.energy_residual_w.abs() < 1e-4);
    assert!(transfer.wet_contact_fraction > 1.0 - 1e-8);

    p.fan_system = None;
    p.air.dry_air_mass_flow_kg_s.0 = point.dry_air_mass_flow_kg_s;
    let fixed = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.heat_to_air_w, fixed.heat_to_air_w);
    assert_eq!(rating.air_pressure_loss_pa, fixed.air_pressure_loss_pa);
}

#[test]
fn illustrative_wet_fan_rejects_an_invalid_search_window_and_out_of_regime_trials() {
    let mut p = wet_example();
    p.fan_system
        .as_mut()
        .unwrap()
        .flow_window
        .as_mut()
        .unwrap()
        .maximum_m3_s = 0.1;
    assert!(
        matches!(rate(&p, &WaterTable, &IdealMoistAir, None), Err(Error::Input(reason))
        if reason.contains("increasing bounds"))
    );
    // The low end of the whole curve lies outside the fully wet regime, but the
    // search starts between the ends and finds the same point as the window.
    let flow = |p: &Project| {
        rate(p, &WaterTable, &IdealMoistAir, None)
            .map(|r| r.fan_operating_point.unwrap().volume_flow_m3_s)
    };
    p.fan_system.as_mut().unwrap().flow_window = None;
    assert!((flow(&p).unwrap() - flow(&wet_example()).unwrap()).abs() < 1e-6);
    p.fan_system.as_mut().unwrap().flow_window = Some(FanFlowWindow {
        minimum_m3_s: 0.10,
        maximum_m3_s: 0.12,
    });
    assert!(matches!(flow(&p), Err(Error::Unsupported(reason))
        if reason.contains("wet fan trial") && reason.contains("single-vapor")));
}

#[test]
fn illustrative_fan_inputs_reject_invalid_curves_and_never_extrapolate() {
    let solve = |p: &Project| rate(p, &WaterTable, &IdealMoistAir, None);
    let mut p = example();
    p.fan_system.as_mut().unwrap().points[1].pressure_rise_pa = 141.0;
    assert!(matches!(solve(&p), Err(Error::Input(reason)) if reason.contains("nonincreasing")));
    let mut p = example();
    for point in &mut p.fan_system.as_mut().unwrap().points {
        point.volume_flow_m3_s += 1.0;
    }
    assert!(
        matches!(solve(&p), Err(Error::Unsupported(reason)) if reason.contains("does not span"))
    );
    let mut p = example();
    p.fan_system.as_mut().unwrap().external_resistance_pa_s2_m6 = 1e6;
    assert!(
        matches!(solve(&p), Err(Error::Unsupported(reason)) if reason.contains("no descending"))
    );
    let mut p = example();
    p.setup.airside_model = AirsideModel::Prescribed;
    assert!(
        matches!(solve(&p), Err(Error::Unsupported(reason)) if reason.contains("matching predicted air film"))
    );
}

/// A weak fan moves about 0.4 m/s through this coil, near the slow end of the
/// plain-fin correlation.
#[test]
fn illustrative_weak_fan_finds_its_operating_point_in_slow_air() {
    let mut p = example();
    p.setup.applicability = thermocoil_core::model::Applicability::Published;
    for point in &mut p.fan_system.as_mut().unwrap().points {
        point.volume_flow_m3_s *= 0.25;
        point.pressure_rise_pa *= 0.05;
    }
    let rating = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let point = rating.fan_operating_point.unwrap();
    let RatedGeometry::Round(geometry) = rating.geometry else {
        panic!("round fan example");
    };
    let face_velocity = point.volume_flow_m3_s / geometry.frontal_area_m2;
    assert!((0.35..0.45).contains(&face_velocity), "{face_velocity}");
    assert!(rating.airside_performance.unwrap().reynolds_collar < 600.0);
    assert!(point.pressure_residual_pa.abs() <= 1e-4);
    assert!(rating.extrapolations.is_empty());
    // The same airflow without the fan gives the same coil.
    p.fan_system = None;
    p.air.dry_air_mass_flow_kg_s.0 = point.dry_air_mass_flow_kg_s;
    let fixed = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.heat_to_air_w, fixed.heat_to_air_w);
    assert_eq!(rating.air_pressure_loss_pa, fixed.air_pressure_loss_pa);
}

/// An R32 condenser fan with shaft powers of 27 W and 6 W at its two points.
/// Both points hold on their own, but at the operating point of 0.5097 m³/s
/// they give an air-to-shaft efficiency of 1.066. Illustrative inputs.
#[test]
fn illustrative_r32_fan_with_impossible_interior_efficiency_is_rejected() {
    let mut p: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-r32-condenser-fan.thermocoil.json"
    ))
    .unwrap();
    p.setup.applicability = thermocoil_core::model::Applicability::Published;
    let providers = providers_for(&p, None).unwrap();
    let solve = |p: &Project| rate(p, providers.fluid.as_ref(), providers.air.as_ref(), None);
    let accepted = solve(&p).unwrap().fan_operating_point.unwrap();
    assert!(
        (accepted.volume_flow_m3_s - 0.509_677).abs() < 1e-4,
        "{accepted:?}"
    );
    let points = &mut p.fan_system.as_mut().unwrap().points;
    points[0].shaft_power_w = Some(27.0);
    points[1].shaft_power_w = Some(6.0);
    for point in points.iter() {
        assert!(point.volume_flow_m3_s * point.pressure_rise_pa < point.shaft_power_w.unwrap());
    }
    let error = solve(&p).unwrap_err().to_string();
    assert!(error.contains("between the entered points"), "{error}");
    // Power that keeps the whole interval possible rates, below 100%.
    let points = &mut p.fan_system.as_mut().unwrap().points;
    points[0].shaft_power_w = Some(40.0);
    points[1].shaft_power_w = Some(20.0);
    let point = solve(&p).unwrap().fan_operating_point.unwrap();
    let efficiency = point.fan_efficiency.unwrap();
    assert!(efficiency > 0.5 && efficiency < 1.0, "{point:?}");
}

#[test]
fn illustrative_fan_rating_observes_cancellation_between_trials() {
    let cancelled = AtomicBool::new(false);
    let progress = |progress: thermocoil_solver::Progress| {
        if progress.complete == 1 {
            cancelled.store(true, Ordering::Relaxed);
        }
    };
    let control = Control {
        cancelled: &cancelled,
        progress: &progress,
    };
    assert!(matches!(
        rate(&example(), &WaterTable, &IdealMoistAir, Some(control)),
        Err(Error::Cancelled)
    ));
}

#[test]
fn illustrative_static_curve_reports_its_basis_power_and_selected_speed() {
    let total = example();
    let reference = rate(&total, &WaterTable, &IdealMoistAir, None)
        .unwrap()
        .fan_operating_point
        .unwrap();
    assert_eq!(reference.pressure_basis, FanPressure::Total);
    assert!(reference.shaft_power_w.is_none() && reference.fan_efficiency.is_none());

    // A static curve balances the same losses: the outlet velocity pressure is
    // neither in the curve nor in the losses.
    let mut p = total.clone();
    let fan = p.fan_system.as_mut().unwrap();
    fan.pressure_basis = FanPressure::Static;
    fan.speed_rpm = Some(900.0);
    for point in &mut fan.points {
        point.shaft_power_w = Some(60.0 + 100.0 * point.volume_flow_m3_s);
    }
    let mut faster = fan.points.clone();
    for point in &mut faster {
        // Fan laws at 10% more speed.
        point.volume_flow_m3_s *= 1.1;
        point.pressure_rise_pa *= 1.21;
        point.shaft_power_w = point.shaft_power_w.map(|w| w * 1.331);
    }
    fan.other_speeds.push(FanSpeed {
        speed_rpm: 990.0,
        points: faster,
    });
    let solve = |p: &Project| {
        rate(p, &WaterTable, &IdealMoistAir, None)
            .unwrap()
            .fan_operating_point
            .unwrap()
    };
    let slow = solve(&p);
    assert_eq!(slow.volume_flow_m3_s, reference.volume_flow_m3_s);
    assert_eq!(slow.speed_rpm, Some(900.0));
    let scale = slow.inlet_moist_air_density_kg_m3 / 1.2;
    let power = slow.shaft_power_w.unwrap();
    assert!((power - scale * (60.0 + 100.0 * slow.volume_flow_m3_s)).abs() < 1e-9);
    let efficiency = slow.volume_flow_m3_s * slow.fan_pressure_rise_pa / power;
    assert!((slow.fan_efficiency.unwrap() - efficiency).abs() < 1e-12);

    p.fan_system.as_mut().unwrap().select_speed(990.0);
    let fast = solve(&p);
    assert_eq!(fast.speed_rpm, Some(990.0));
    assert!(fast.volume_flow_m3_s > slow.volume_flow_m3_s);
    assert!(fast.volume_flow_m3_s < 1.1 * slow.volume_flow_m3_s * 1.05);
    assert!(fast.shaft_power_w.unwrap() > power);
}
