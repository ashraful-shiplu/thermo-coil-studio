use thermocoil_core::{
    Error,
    model::{FluidInput, FluidProperties, Phase, Project},
    units::{LengthM, PressurePa, TemperatureK},
};
use thermocoil_properties::{IdealMoistAir, R134aSaturationTable};
use thermocoil_solver::{mesh_study, rate};

#[test]
fn analytical_constant_temperature_cell_matches_exponential_solution() {
    let mut project = Project::illustrative_condensation();
    project.geometry.rows = 1;
    project.geometry.tubes_per_row = 1;
    project.geometry.finned_length_m = LengthM(0.1);
    project.setup.segments_per_leg = 1;
    let rating = rate(&project, &R134aSaturationTable, &IdealMoistAir, None).unwrap();
    let segment = &rating.segments[0];
    let p_mid = PressurePa((rating.fluid_in.pressure_pa.0 + rating.fluid_out.pressure_pa.0) / 2.0);
    let t_sat = R134aSaturationTable
        .r134a_saturation(p_mid)
        .unwrap()
        .temperature_k
        .0;
    let capacity = project.air.dry_air_mass_flow_kg_s.0 * rating.air_in.cp_j_kgda_k;
    let leaving_temperature =
        t_sat + (rating.air_in.temperature_k.0 - t_sat) * (-segment.ua_w_k / capacity).exp();
    assert!((leaving_temperature - rating.air_out.temperature_k.0).abs() < 1e-7);
    assert!(segment.tube_surface_k > rating.air_in.temperature_k.0);
    assert!(segment.tube_surface_k < t_sat);
}

#[test]
fn illustrative_condensing_section_conserves_heat_mass_and_momentum() {
    let project = Project::illustrative_condensation();
    let rating = rate(&project, &R134aSaturationTable, &IdealMoistAir, None).unwrap();
    let x_in = rating.fluid_in.molar_quality.unwrap();
    let x_out = rating.fluid_out.molar_quality.unwrap();
    assert_eq!(x_in, 0.90);
    assert!((0.34..0.37).contains(&x_out));
    assert!((1785.0..1860.0).contains(&rating.heat_to_air_w));
    assert!((50_000.0..54_000.0).contains(&rating.total_fluid_pressure_loss_pa));
    assert!(rating.pressure.acceleration_pa < 0.0);
    assert!(rating.energy_residual_w.abs() < 1e-7);
    assert!(rating.momentum_residual_pa.abs() < 0.02);
    assert_eq!(rating.latent_heat_to_air_w, 0.0);
    assert_eq!(
        rating.air_in.humidity_ratio_kg_kgda,
        rating.air_out.humidity_ratio_kg_kgda
    );
    assert!(
        (rating.refrigerant_condensed_kg_s.unwrap()
            - project.fluid.mass_flow_kg_s.0 * (x_in - x_out))
            .abs()
            < 1e-12
    );

    let mut quality = x_in;
    for segment in &rating.segments {
        let outlet = segment.fluid_out.molar_quality.unwrap();
        assert!(quality > outlet && outlet > 0.0);
        assert_eq!(segment.fluid_out.phase, Phase::TwoPhase);
        assert!(segment.darcy_friction.is_none());
        assert!(segment.pressure.friction_pa > 0.0);
        quality = outlet;
    }
    let mesh = mesh_study(
        &project,
        &R134aSaturationTable,
        &IdealMoistAir,
        &[8, 16, 32, 64, 128],
    )
    .unwrap();
    assert!(mesh[4].relative_change.unwrap() < 5e-6);
}

#[test]
fn illustrative_refuses_regime_two_reverse_heat_and_phase_crossing() {
    let mut project = Project::illustrative_condensation();
    project.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(1_020_000.0),
        molar_quality: 0.015,
    };
    project.geometry.rows = 1;
    project.geometry.tubes_per_row = 1;
    project.geometry.finned_length_m = LengthM(0.1);
    project.setup.segments_per_leg = 1;
    let rated = |p: &Project| rate(p, &R134aSaturationTable, &IdealMoistAir, None);
    assert!(matches!(rated(&project), Err(Error::Unsupported(s)) if s.contains("Regime I")));

    project.geometry.finned_length_m = LengthM(1.0);
    project.setup.air_film_w_m2k = 700.0;
    assert!(
        matches!(rated(&project), Err(Error::Unsupported(s)) if s.contains("saturation boundary"))
    );

    project.air.dry_bulb_k = TemperatureK::from_celsius(50.0);
    assert!(matches!(rated(&project), Err(Error::Unsupported(s)) if s.contains("must exceed")));
}
