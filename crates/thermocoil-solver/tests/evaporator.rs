use std::path::Path;

use thermocoil_core::{
    Error,
    model::{
        Applicability, CondenserFluid, FluidInput, FluidProperties, HumidityInput, Phase, Project,
    },
    units::{PressurePa, TemperatureK},
};
use thermocoil_properties::{CoolProp, IdealMoistAir, R134aEvaporatorTable};
use thermocoil_solver::{EvaporatorZone, Rating, mesh_study, rate};

fn rate_example(p: &Project) -> thermocoil_core::Result<Rating> {
    rate(p, &R134aEvaporatorTable, &IdealMoistAir, None)
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_full_paths_cross_bubble_and_dew_and_conserve_wet_split_cells() {
    let native = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
    let provider = CoolProp::open(Path::new(&native)).unwrap();
    for fluid in [CondenserFluid::R32, CondenserFluid::R410a] {
        let mut project = Project::illustrative_full_evaporator(fluid);
        for wet in [false, true] {
            project.setup.dehumidifying = wet;
            if wet {
                project.air.humidity = HumidityInput::RelativeHumidity(0.28);
            }
            let r = rate(&project, &provider, &IdealMoistAir, None).unwrap();
            assert_eq!(r.fluid_in.phase, Phase::Liquid);
            assert_eq!(r.fluid_out.phase, Phase::Gas);
            assert!(r.fluid_out_superheat_k.unwrap() > 15.0);
            assert!(r.energy_residual_w.abs() < 5e-5);
            assert!(r.momentum_residual_pa.abs() < 0.01);
            assert!(
                (r.refrigerant_evaporated_kg_s.unwrap() - project.fluid.mass_flow_kg_s.0).abs()
                    < 1e-12
            );
            for zone in [
                EvaporatorZone::Subcooled,
                EvaporatorZone::PreDryout,
                EvaporatorZone::PartialDryout,
                EvaporatorZone::Superheated,
            ] {
                assert!(
                    r.segments.iter().any(|s| s.evaporator_zone == Some(zone)),
                    "{fluid:?} {zone:?}"
                );
            }
            let liquid = r
                .segments
                .iter()
                .find(|s| s.fluid_out.molar_quality == Some(0.0))
                .unwrap();
            let sat = provider
                .condenser_saturation(fluid, liquid.fluid_out.pressure_pa)
                .unwrap();
            assert_eq!(
                liquid.fluid_out.enthalpy_j_kg,
                sat.endpoints.liquid.enthalpy_j_kg
            );
            let vapor = r.saturated_vapor_boundary.unwrap();
            let sat = provider
                .condenser_saturation(fluid, vapor.pressure_pa_absolute)
                .unwrap();
            assert_eq!(
                vapor.specific_enthalpy_j_kg,
                sat.endpoints.vapor.enthalpy_j_kg
            );
            if wet {
                let airside = r.airside_condensation.unwrap();
                assert!(
                    airside.transfer.condensate_kg_s > 0.0
                        && airside.moisture_residual_kg_s.abs() < 1e-12
                );
                assert!((0.01..0.99).contains(&airside.transfer.wet_contact_fraction));
            } else {
                assert!(r.airside_condensation.is_none());
            }
        }
    }
}

#[test]
fn illustrative_high_quality_path_resolves_dryout_mist_and_superheat() {
    let project = Project::illustrative_evaporator();
    let r = rate_example(&project).unwrap();
    assert_eq!(r.segments.len(), 385);
    assert_eq!(r.fluid_out.phase, Phase::Gas);
    assert!((11.0..12.0).contains(&r.fluid_out_superheat_k.unwrap()));
    assert!((-4335.0..-4275.0).contains(&r.heat_to_air_w));
    assert!((86_000.0..88_000.0).contains(&r.total_fluid_pressure_loss_pa));
    assert_eq!(r.refrigerant_condensed_kg_s, None);
    assert!((r.refrigerant_evaporated_kg_s.unwrap() - 0.021).abs() < 1e-12);
    assert!(r.energy_residual_w.abs() < 1e-7);
    assert!(r.momentum_residual_pa.abs() < 0.02);
    assert_eq!(
        r.air_in.humidity_ratio_kg_kgda,
        r.air_out.humidity_ratio_kg_kgda
    );
    let boundary = r.saturated_vapor_boundary.unwrap();
    let sat = R134aEvaporatorTable
        .r134a_saturation(boundary.pressure_pa_absolute)
        .unwrap();
    assert_eq!(boundary.specific_enthalpy_j_kg, sat.vapor.enthalpy_j_kg);
    assert!((7.85..7.95).contains(&boundary.path_distance_m));
    for zone in [
        EvaporatorZone::Annular,
        EvaporatorZone::PartialDryout,
        EvaporatorZone::Mist,
        EvaporatorZone::Superheated,
    ] {
        assert!(r.segments.iter().any(|s| s.evaporator_zone == Some(zone)));
    }
    let wet_last = r
        .segments
        .iter()
        .position(|s| s.fluid_out.molar_quality == Some(1.0))
        .unwrap();
    let pair = &r.segments[wet_last..wet_last + 2];
    let total = project.geometry.finned_length_m.0 / f64::from(project.setup.segments_per_leg);
    assert!((pair[0].length_m + pair[1].length_m - total).abs() < 1e-13);
    assert_eq!(pair[0].axial_index, pair[1].axial_index);
    assert_eq!(pair[1].evaporator_zone, Some(EvaporatorZone::Superheated));

    let mesh = mesh_study(
        &project,
        &R134aEvaporatorTable,
        &IdealMoistAir,
        &[4, 8, 16, 32, 64, 128],
    )
    .unwrap();
    assert!(mesh[5].relative_change.unwrap() < 0.0001);
    let b0 = mesh[0].saturated_vapor_boundary.unwrap();
    let b5 = mesh[5].saturated_vapor_boundary.unwrap();
    assert!((b5.path_distance_m - b0.path_distance_m).abs() < 0.002);
}

#[test]
fn illustrative_saturated_vapor_starts_single_phase_and_invalid_domains_fail() {
    let mut p = Project::illustrative_evaporator();
    p.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(590_000.0),
        molar_quality: 1.0,
    };
    let r = rate_example(&p).unwrap();
    assert!(r.saturated_vapor_boundary.is_none());
    assert_eq!(r.refrigerant_evaporated_kg_s, Some(0.0));
    assert!(
        r.segments
            .iter()
            .all(|s| s.evaporator_zone == Some(EvaporatorZone::Superheated))
    );
    p.air.dry_bulb_k = TemperatureK::from_celsius(0.0);
    assert!(matches!(rate_example(&p), Err(Error::Unsupported(s)) if s.contains("warmer")));

    p = Project::illustrative_evaporator();
    p.air.humidity = HumidityInput::RelativeHumidity(0.90);
    assert!(matches!(rate_example(&p), Err(Error::Unsupported(s)) if s.contains("dew point")));
    p = Project::illustrative_evaporator();
    p.setup.air_film_w_m2k = 5.0;
    let extended = rate_example(&p).unwrap();
    assert!(extended.extrapolations.iter().any(|e| {
        e.correlation == thermocoil_core::correlation::dryout::WOJTAN_DRYOUT
            && e.quantity == "two-phase wall heat flux"
    }));
    p.setup.applicability = Applicability::Published;
    assert!(matches!(rate_example(&p), Err(Error::Unsupported(s)) if s.contains("heat flux")));
    p.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(550_000.0),
        molar_quality: 0.45,
    };
    assert!(matches!(rate_example(&p), Err(Error::Unsupported(s)) if s.contains("quality")));
}
