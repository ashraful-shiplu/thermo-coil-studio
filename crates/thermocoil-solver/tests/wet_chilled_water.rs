use thermocoil_core::{
    Error,
    geometry::{EnhancedFinProfile, EnhancedPlateFin},
    model::{AirBackend, HumidityInput, Project, RatingModel},
};
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::{mesh_study, rate};

#[test]
fn illustrative_enhanced_round_fin_uses_supplied_wet_transfer_and_balances() {
    for profile in [EnhancedFinProfile::Louvered, EnhancedFinProfile::Bridge] {
        let mut project = Project::illustrative_wet_plate_fin();
        let fin = project.geometry.fin.as_mut().unwrap();
        fin.enhanced = Some(EnhancedPlateFin {
            profile,
            area_m2_per_fin: 0.027,
            mass_kg_per_fin: 0.006,
            efficiency: 0.74,
            wet_mass_film_kg_m2s: None,
            source: "Illustrative prescribed boundary for conservation verification".into(),
        });
        assert!(project.validate_run().is_err());
        let fin = project.geometry.fin.as_mut().unwrap();
        fin.enhanced.as_mut().unwrap().wet_mass_film_kg_m2s = Some(0.038);
        let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
        let wet = rating.airside_condensation.unwrap();
        assert!(wet.transfer.condensate_kg_s > 0.0);
        assert!(wet.transfer.fin.is_none());
        assert!(rating.energy_residual_w.abs() < 1e-4);
        assert!(wet.moisture_residual_kg_s.abs() < 1e-12);
    }
}

#[test]
fn illustrative_partly_wet_rating_closes_warm_coolant_and_drain_balances() {
    let p = Project::illustrative_wet_chilled_water();
    let r = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let b = r.airside_condensation.unwrap();
    assert!((0.5..0.7).contains(&b.transfer.wet_contact_fraction));
    assert!(b.coolant_heat_gain_w > 600.0);
    assert!(r.latent_heat_to_air_w < -10.0);
    assert!(r.air_out.humidity_ratio_kg_kgda < r.air_in.humidity_ratio_kg_kgda);
    assert!(r.air_out.relative_humidity <= 1.0);
    assert!(
        (r.heat_to_air_w + b.coolant_heat_gain_w + b.transfer.condensate_enthalpy_w).abs() < 1e-4
    );
    assert!(r.momentum_residual_pa.abs() < 0.01);
    assert!(b.moisture_residual_kg_s.abs() < 1e-12);
    let reported_moisture = r
        .segments
        .iter()
        .map(|s| s.airside_condensation.unwrap().condensate_kg_s)
        .sum::<f64>();
    let stream_moisture = (r.air_in.humidity_ratio_kg_kgda - r.air_out.humidity_ratio_kg_kgda)
        * p.air.dry_air_mass_flow_kg_s.0;
    assert!((reported_moisture - stream_moisture).abs() < 1e-12);
    assert!(
        r.segments
            .iter()
            .any(|s| s.airside_condensation.unwrap().wet_contact_fraction == 0.0)
    );
    assert!(r.segments.iter().any(|s| {
        (0.0..1.0).contains(&s.airside_condensation.unwrap().wet_contact_fraction)
            && s.airside_condensation.unwrap().condensate_kg_s > 0.0
    }));
    assert!(
        r.segments
            .iter()
            .any(|s| s.airside_condensation.unwrap().wet_contact_fraction == 1.0)
    );
    let mesh = mesh_study(&p, &WaterTable, &IdealMoistAir, &[8, 16, 32, 64]).unwrap();
    assert!(mesh[3].relative_change.unwrap() < 0.002);
    let previous = mesh[2]
        .airside_condensation
        .unwrap()
        .transfer
        .condensate_kg_s;
    let fine = mesh[3]
        .airside_condensation
        .unwrap()
        .transfer
        .condensate_kg_s;
    assert!((fine - previous).abs() / fine < 0.005);
}

#[test]
fn illustrative_dry_and_fully_wet_limits_and_applicability() {
    let mut p = Project::illustrative_wet_chilled_water();
    p.air.humidity = HumidityInput::RelativeHumidity(0.15);
    let r = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let transfer = r.airside_condensation.unwrap().transfer;
    assert_eq!(transfer.condensate_kg_s, 0.0);
    assert_eq!(transfer.wet_contact_fraction, 0.0);
    assert!(r.latent_heat_to_air_w.abs() < 1e-9);
    assert!((r.air_out.humidity_ratio_kg_kgda - r.air_in.humidity_ratio_kg_kgda).abs() < 1e-16);
    let mut dry_input = p.clone();
    dry_input.setup.model = RatingModel::DrySinglePhase;
    let d = rate(&dry_input, &WaterTable, &IdealMoistAir, None).unwrap();
    assert!((d.heat_to_air_w - r.heat_to_air_w).abs() / d.heat_to_air_w.abs() < 0.005);

    p.air.humidity = HumidityInput::RelativeHumidity(0.50);
    let r = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let transfer = r.airside_condensation.unwrap().transfer;
    assert_eq!(transfer.wet_contact_fraction, 1.0);
    assert!(transfer.condensate_kg_s > 0.0);
    p.geometry.fin = Project::illustrative().geometry.fin;
    p.setup.air_fouling_m2k_w = 0.01;
    assert!(
        matches!(rate(&p, &WaterTable, &IdealMoistAir, None), Err(Error::Unsupported(reason)) if reason.contains("clean"))
    );
    p.geometry.fin = None;
    p.air.backend = AirBackend::CoolProp;
    assert!(
        matches!(p.validate_rating(), Err(Error::Unsupported(reason)) if reason.contains("ideal humid-air"))
    );
}

#[test]
fn illustrative_plate_fin_rating_conserves_condensate_and_resolves_wet_fin_area() {
    let mut p = Project::illustrative_wet_plate_fin();
    p.setup.segments_per_leg = 4;
    let rating = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let balance = rating.airside_condensation.unwrap();
    let fins = balance.transfer.fin.unwrap();
    assert_eq!(rating.model_version, "wet-chilled-water-plate-fin/1");
    assert!(fins.wet_area_fraction > 0.6 && fins.wet_area_fraction < 0.98);
    assert!((0.55..0.9).contains(&fins.efficiency));
    assert!(balance.transfer.condensate_kg_s > 0.0001);
    assert!(rating.energy_residual_w.abs() < 0.0001);
    assert!(balance.moisture_residual_kg_s.abs() < 1e-12);
    assert!(rating.segments.iter().any(|s| {
        let f = s.airside_condensation.unwrap().fin.unwrap();
        f.wet_area_fraction > 0.05 && f.wet_area_fraction < 0.95
    }));
    assert!(rating.segments.iter().any(|s| {
        s.airside_condensation
            .unwrap()
            .fin
            .unwrap()
            .wet_area_fraction
            > 0.999
    }));
    assert!(
        rating
            .segments
            .iter()
            .all(|s| s.fin_efficiency == s.airside_condensation.unwrap().fin.unwrap().efficiency)
    );

    p.air.humidity = HumidityInput::RelativeHumidity(0.15);
    let dry = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let dry_fin = dry.airside_condensation.unwrap().transfer.fin.unwrap();
    assert_eq!(dry_fin.wet_area_fraction, 0.0);
    assert!((0.8..1.0).contains(&dry_fin.efficiency));
    assert!(dry.latent_heat_to_air_w.abs() < 1e-8);
}
