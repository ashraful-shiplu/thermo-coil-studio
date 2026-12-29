use std::path::Path;

use thermocoil_core::{
    Error,
    geometry::Arrangement,
    model::{
        Applicability, CondenserFluid, FluidInput, FluidProperties, HumidityInput, Phase, Project,
    },
    units::{EnthalpyJKg, LengthM, PressurePa, TemperatureK},
};
use thermocoil_properties::{CoolProp, IdealMoistAir, R134aSaturationTable};
use thermocoil_solver::{Rating, mesh_study, rate};

fn rated(project: &Project) -> thermocoil_core::Result<Rating> {
    rate(project, &R134aSaturationTable, &IdealMoistAir, None)
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_r32_and_r410a_saturated_boiling_closes_dry_and_partly_wet_balances() {
    let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let fluid = CoolProp::open(Path::new(&path)).unwrap();
    for refrigerant in [CondenserFluid::R32, CondenserFluid::R410a] {
        for wet in [false, true] {
            let mut project = Project::illustrative_boiling(refrigerant, wet);
            if wet && refrigerant == CondenserFluid::R410a {
                project.geometry.arrangement = Arrangement::Staggered;
            }
            let r = rate(&project, &fluid, &IdealMoistAir, None).unwrap();
            assert!(r.heat_to_air_w < -60.0);
            assert!(r.energy_residual_w.abs() < 2e-5);
            assert!(r.momentum_residual_pa.abs() < 0.01);
            assert!(r.fluid_out.pressure_pa.0 < r.fluid_in.pressure_pa.0);
            assert!(r.fluid_out.molar_quality.unwrap() > 0.20);
            assert!(r.refrigerant_evaporated_kg_s.unwrap() > 0.0);
            if wet {
                let balance = r.airside_condensation.unwrap();
                assert!((0.01..0.99).contains(&balance.transfer.wet_contact_fraction));
                assert!(balance.transfer.condensate_kg_s > 0.0);
                assert!(balance.transfer.fin.unwrap().wet_area_fraction > 0.0);
                let air = project.air.dry_air_mass_flow_kg_s.0;
                let water_removed =
                    air * (r.air_in.humidity_ratio_kg_kgda - r.air_out.humidity_ratio_kg_kgda);
                assert!((water_removed - balance.transfer.condensate_kg_s).abs() < 1e-12);
                let refrigerant_heat = project.fluid.mass_flow_kg_s.0
                    * (r.fluid_out.enthalpy_j_kg.0 - r.fluid_in.enthalpy_j_kg.0);
                assert!(
                    (refrigerant_heat + r.heat_to_air_w + balance.transfer.condensate_enthalpy_w)
                        .abs()
                        < 2e-5
                );
                let mut dry_model = project;
                dry_model.setup.dehumidifying = false;
                let error = rate(&dry_model, &fluid, &IdealMoistAir, None).unwrap_err();
                assert!(matches!(error, Error::Unsupported(_)));
            } else {
                assert!(r.airside_condensation.is_none());
                assert_eq!(
                    r.air_in.humidity_ratio_kg_kgda,
                    r.air_out.humidity_ratio_kg_kgda
                );
            }
        }
    }
}

#[test]
fn analytical_evaporating_cell_matches_exponential_air_solution() {
    let mut project = Project::illustrative_evaporation();
    project.geometry.rows = 1;
    project.geometry.tubes_per_row = 1;
    project.geometry.finned_length_m = LengthM(0.1);
    project.setup.segments_per_leg = 1;
    let rating = rated(&project).unwrap();
    let s = &rating.segments[0];
    let p_mid = PressurePa((rating.fluid_in.pressure_pa.0 + rating.fluid_out.pressure_pa.0) / 2.0);
    let sat = R134aSaturationTable.r134a_saturation(p_mid).unwrap();
    let air_capacity = project.air.dry_air_mass_flow_kg_s.0 * rating.air_in.cp_j_kgda_k;
    let t_sat = sat.temperature_k.0;
    let t_air = rating.air_in.temperature_k.0;
    let calculated_out = t_sat + (t_air - t_sat) * (-s.ua_w_k / air_capacity).exp();
    assert!((calculated_out - rating.air_out.temperature_k.0).abs() < 1e-7);
    assert!((t_sat..t_air).contains(&s.tube_surface_k));
    assert!((s.thermal_residual_w).abs() < 1e-5);

    let area = std::f64::consts::PI * project.geometry.inside_diameter_m.0.powi(2) / 4.0;
    let mass_flux = project.fluid.mass_flow_kg_s.0 / area;
    let g2 = mass_flux.powi(2);
    let expected_accel =
        g2 * (rating.fluid_out.density_kg_m3.recip() - rating.fluid_in.density_kg_m3.recip());
    assert!((expected_accel - s.pressure.acceleration_pa).abs() < 1e-9);
    assert!((rating.total_fluid_pressure_loss_pa - s.pressure.total()).abs() < 0.011);
}

#[test]
fn illustrative_evaporating_section_closes_balances_and_refines() {
    let project = Project::illustrative_evaporation();
    let result = rated(&project).unwrap();
    assert_eq!(result.segments.len(), 384);
    assert_eq!(result.refrigerant_condensed_kg_s, None);
    assert!(result.condenser_boundaries.is_empty());
    assert!((-1280.0..-1260.0).contains(&result.heat_to_air_w));
    assert!((50_000.0..51_500.0).contains(&result.total_fluid_pressure_loss_pa));
    assert!(result.energy_residual_w.abs() < 1e-7);
    assert!(result.momentum_residual_pa.abs() < 0.01);
    assert_eq!(result.latent_heat_to_air_w, 0.0);
    assert_eq!(
        result.air_in.humidity_ratio_kg_kgda,
        result.air_out.humidity_ratio_kg_kgda
    );
    let x_in = result.fluid_in.molar_quality.unwrap();
    let x_out = result.fluid_out.molar_quality.unwrap();
    assert!((0.50..0.53).contains(&x_out));
    assert!((result.refrigerant_evaporated_kg_s.unwrap() - 0.02 * (x_out - x_in)).abs() < 1e-12);

    let mut previous = result.fluid_in;
    for s in &result.segments {
        assert_eq!(s.fluid_out.phase, Phase::TwoPhase);
        assert!(s.fluid_out.molar_quality > previous.molar_quality);
        assert!(s.fluid_out.pressure_pa.0 < previous.pressure_pa.0);
        assert!(s.heat_to_air_w < 0.0);
        assert!(s.pressure.friction_pa > 0.0 && s.pressure.acceleration_pa > 0.0);
        assert!(s.darcy_friction.is_none());
        assert!(s.tube_surface_k > result.air_in.dew_point_k.unwrap().0 + 0.05);
        previous = s.fluid_out;
    }
    let mesh = mesh_study(
        &project,
        &R134aSaturationTable,
        &IdealMoistAir,
        &[8, 16, 32, 64, 128],
    )
    .unwrap();
    assert!(mesh[4].relative_change.unwrap() < 1e-5);

    let mut ph = project;
    ph.fluid.state = FluidInput::Ph {
        pressure_pa: result.fluid_in.pressure_pa,
        enthalpy_j_kg: result.fluid_in.enthalpy_j_kg,
    };
    assert!((rated(&ph).unwrap().heat_to_air_w - result.heat_to_air_w).abs() < 1e-8);
}

#[test]
fn illustrative_rejects_reverse_heat_wet_air_and_out_of_envelope_states() {
    let baseline = Project::illustrative_evaporation();
    let mut p = baseline.clone();
    p.air.dry_bulb_k = TemperatureK::from_celsius(5.0);
    assert!(matches!(rated(&p), Err(Error::Unsupported(s)) if s.contains("warmer")));

    p = baseline.clone();
    p.air.humidity = HumidityInput::RelativeHumidity(0.85);
    assert!(matches!(rated(&p), Err(Error::Unsupported(s)) if s.contains("dew point")));

    p = baseline.clone();
    p.setup.air_film_w_m2k = 1.0;
    let extended = rated(&p).unwrap();
    assert!(
        extended
            .extrapolations
            .iter()
            .any(|e| e.quantity == "internal heat flux")
    );
    assert!(extended.warnings.iter().any(|w| w.contains("unvalidated")));
    let baseline = {
        let mut published = baseline;
        published.setup.applicability = Applicability::Published;
        published
    };
    p.setup.applicability = Applicability::Published;
    assert!(matches!(rated(&p), Err(Error::Unsupported(s)) if s.contains("heat flux")));

    p = baseline.clone();
    p.geometry.finned_length_m = LengthM(0.32);
    assert!(
        matches!(rated(&p), Err(Error::Unsupported(s)) if s.contains("transition to superheat"))
    );

    p = baseline.clone();
    p.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(350_000.0),
        molar_quality: 0.16,
    };
    assert!(matches!(rated(&p), Err(Error::Unsupported(s)) if s.contains("350 kPa absolute")));
    p.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(351_000.0),
        molar_quality: 0.16,
    };
    assert!(matches!(rated(&p), Err(Error::Unsupported(s)) if s.contains("bend loss")));

    p = baseline;
    p.fluid.state = FluidInput::Ph {
        pressure_pa: PressurePa(455_000.0),
        enthalpy_j_kg: EnthalpyJKg(440_000.0),
    };
    assert!(matches!(rated(&p), Err(Error::Unsupported(s)) if s.contains("superheat")));
}
