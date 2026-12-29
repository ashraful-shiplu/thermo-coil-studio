use std::sync::atomic::AtomicBool;

use thermocoil_core::{
    Error,
    circuit::CircuitLayout,
    geometry::{Arrangement, EnhancedFinProfile, EnhancedPlateFin, FinCut, FinSlits},
    model::{AirsideModel, Applicability, CondenserFluid, HumidityInput, Project, RatedGeometry},
    units::{LengthM, MassFlowKgS, PressurePa},
};
use thermocoil_properties::{IdealMoistAir, WaterTable, providers_for};
use thermocoil_solver::{Control, Rating, rate};

fn run(project: &Project) -> thermocoil_core::Result<Rating> {
    rate(project, &WaterTable, &IdealMoistAir, None)
}

#[test]
fn analytical_characterized_round_fins_use_supplied_area_mass_and_efficiency() {
    for profile in [EnhancedFinProfile::Louvered, EnhancedFinProfile::Bridge] {
        let mut project = Project::illustrative();
        let fin = project.geometry.fin.as_mut().unwrap();
        let area = 0.025;
        let mass = 0.004;
        let efficiency = 0.70;
        fin.enhanced = Some(EnhancedPlateFin {
            profile,
            area_m2_per_fin: area,
            mass_kg_per_fin: mass,
            efficiency,
            wet_mass_film_kg_m2s: None,
            source: "Illustrative analytical input".into(),
        });
        let r = run(&project).unwrap();
        let RatedGeometry::Round(geometry) = r.geometry else {
            panic!("expected round-tube geometry");
        };
        assert!((geometry.secondary_area_m2 - geometry.fin_count as f64 * area).abs() < 1e-12);
        assert!(
            r.segments
                .iter()
                .all(|segment| segment.fin_efficiency == efficiency)
        );
        assert!(r.air_pressure_loss_pa.is_none());
        assert!(r.energy_residual_w.abs() < 1e-6);
    }
}

#[test]
fn illustrative_louvered_and_slit_fins_rate_from_their_dimensions() {
    let cut = FinCut {
        height_m: LengthM(0.0011),
        pitch_m: LengthM(0.0024),
    };
    // A louvered bank predicts its film, fin efficiency and pressure drop.
    let plain = Project::illustrative_predicted_airside(false);
    let mut louver = plain.clone();
    louver.geometry.fin.as_mut().unwrap().louver = Some(cut);
    louver.setup.airside_model = AirsideModel::WangLouverDry;
    let [flat, cut_rating] = [&plain, &louver].map(|p| run(p).unwrap());
    assert_eq!(cut_rating.model_version, "dry-round-louver/2");
    assert!(cut_rating.energy_residual_w.abs() < 1e-4);
    assert!(cut_rating.air_pressure_loss_pa > flat.air_pressure_loss_pa);
    assert!(cut_rating.heat_to_air_w.abs() > flat.heat_to_air_w.abs());
    // The higher film lowers the calculated efficiency of the same sheet.
    let efficiency = cut_rating.segments[0].fin_efficiency;
    assert!(efficiency > 0.5 && efficiency < flat.segments[0].fin_efficiency);

    // Slit fins predict their film and pressure drop, or use an entered film.
    let says = |r: &Rating, text: &str| r.warnings.iter().any(|w| w.contains(text));
    let mut slit = plain.clone();
    slit.geometry.fin.as_mut().unwrap().slit = Some(FinSlits {
        height_m: LengthM(0.0009),
        count_per_row: 6,
        width_m: None,
        both_sides: false,
    });
    assert!(run(&slit).is_err(), "plain correlations must not apply");
    slit.setup.airside_model = AirsideModel::NasutaSlitDry;
    slit.setup.applicability = Applicability::Published;
    assert!(run(&slit).is_err(), "10 mm tubes are outside the slit data");
    slit.setup.applicability = Applicability::Extended;
    let r = run(&slit).unwrap();
    assert_eq!(r.model_version, "dry-round-slit/2");
    assert!(r.energy_residual_w.abs() < 1e-4);
    assert!(r.air_pressure_loss_pa > flat.air_pressure_loss_pa);
    assert!(r.heat_to_air_w.abs() > flat.heat_to_air_w.abs());
    assert!(says(&r, "Enter the slit width"));
    // The 2001 correlation covers this tube, and needs the slit width.
    slit.setup.airside_model = AirsideModel::WangSlitDry;
    assert!(matches!(run(&slit), Err(Error::Input(s)) if s.contains("slit width")));
    let slits = slit.geometry.fin.as_mut().unwrap().slit.as_mut().unwrap();
    (slits.height_m, slits.width_m) = (LengthM(0.001), Some(LengthM(0.0015)));
    slit.setup.applicability = Applicability::Published;
    let r = run(&slit).unwrap();
    assert_eq!(r.model_version, "dry-round-wang-slit/1");
    assert!(r.extrapolations.is_empty(), "{:?}", r.extrapolations);
    assert!(says(&r, "56 measured coils") && says(&r, "Reynolds number of 700"));
    assert!(r.energy_residual_w.abs() < 1e-4);
    assert!(r.air_pressure_loss_pa > flat.air_pressure_loss_pa);
    assert!(r.heat_to_air_w.abs() > flat.heat_to_air_w.abs());
    // On 7 mm tubes only strips on both sides were tested, and one-sided ones
    // come out below plain fins. Parallel circuits carry the same notes.
    let mut small = slit.clone();
    small.setup.applicability = Applicability::Extended;
    small.fluid.mass_flow_kg_s.0 *= 0.3;
    let mm = |value: f64| LengthM(value / 1000.0);
    let g = &mut small.geometry;
    (g.outside_diameter_m, g.inside_diameter_m) = (mm(7.37), mm(6.67));
    (g.transverse_pitch_m, g.longitudinal_pitch_m) = (mm(21.0), mm(12.7));
    for both_sides in [false, true] {
        small.geometry.fin.as_mut().unwrap().slit = Some(FinSlits {
            height_m: mm(1.0),
            count_per_row: 6,
            width_m: Some(mm(1.0)),
            both_sides,
        });
        for circuits in [None, Some(2)] {
            small.circuit_layout =
                circuits.map(|n| CircuitLayout::parallel(&small.geometry, n).unwrap());
            let r = run(&small).unwrap();
            assert!(says(&r, "56 measured coils"));
            assert_eq!(says(&r, "had strips on both sides"), !both_sides);
            assert_eq!(says(&r, "less air pressure drop than plain"), !both_sides);
        }
    }
    slit.setup.airside_model = AirsideModel::Prescribed;
    slit.setup.air_film_w_m2k = 90.0;
    let r = run(&slit).unwrap();
    assert!(r.air_pressure_loss_pa.is_none());
    assert!(r.segments.iter().all(|s| s.fin_efficiency < 1.0));
    // Plain fins cannot use the louver model.
    let mut mismatched = plain;
    mismatched.setup.airside_model = AirsideModel::WangLouverDry;
    assert!(run(&mismatched).is_err());
}

#[test]
fn illustrative_dry_and_fully_wet_ratings_conserve_energy_and_close_face_momentum() {
    for wet in [false, true] {
        let project = Project::illustrative_predicted_airside(wet);
        let rated = run(&project).unwrap();
        let air = rated.airside_performance.unwrap();
        let loss = rated.air_pressure_loss_pa.unwrap();
        assert_eq!(rated.segments.len(), 384);
        assert!(loss > 0.0);
        assert!(rated.energy_residual_w.abs() < 1e-4);
        assert!((rated.air_in.pressure_pa.0 - rated.air_out.pressure_pa.0 - loss).abs() < 1e-8);
        assert!((air.friction_loss_pa + air.acceleration_pa - loss).abs() < 1e-12);

        // Independently invert the face pressure equation with zero added face losses.
        let density = |state: thermocoil_core::model::AirState| {
            (1.0 + state.humidity_ratio_kg_kgda) / state.volume_m3_kgda
        };
        let rho_in = density(rated.air_in);
        let rho_out = density(rated.air_out);
        let area = air.minimum_free_flow_area_m2;
        let rho_mean = 2.0 * rho_in * rho_out / (rho_in + rho_out);
        let mass_in =
            project.air.dry_air_mass_flow_kg_s.0 * (1.0 + rated.air_in.humidity_ratio_kg_kgda);
        let mass_out =
            project.air.dry_air_mass_flow_kg_s.0 * (1.0 + rated.air_out.humidity_ratio_kg_kgda);
        let g = (mass_in + mass_out) / (2.0 * area);
        let thermocoil_core::model::RatedGeometry::Round(geometry) = rated.geometry else {
            panic!("round-tube example must report round geometry");
        };
        let sig = area / geometry.frontal_area_m2;
        let ao = geometry.primary_area_m2 + geometry.secondary_area_m2;
        let expected = g * g / (2.0 * rho_in)
            * (air.surface_friction_factor * (ao / area) * rho_in / rho_mean
                + (1.0 + sig * sig) * (rho_in / rho_out - 1.0));
        assert!((expected - loss).abs() < 1e-7);
        assert!(rated.segments.iter().all(|cell| {
            cell.air_film_w_m2k == air.film_w_m2k
                && cell.air_out.pressure_pa == rated.air_in.pressure_pa
        }));
        if wet {
            let condensate = rated.airside_condensation.unwrap();
            assert!(condensate.transfer.wet_contact_fraction > 1.0 - 1e-8);
            assert!(condensate.transfer.condensate_kg_s > 0.0);
            assert!(condensate.moisture_residual_kg_s.abs() < 1e-12);
            assert!(air.acceleration_pa < 0.0);
        } else {
            assert_eq!(
                rated.air_in.humidity_ratio_kg_kgda,
                rated.air_out.humidity_ratio_kg_kgda
            );
            assert!(air.acceleration_pa > 0.0);
        }
    }
}

#[test]
fn illustrative_applicability_errors_prevent_extrapolation_and_partial_wet_friction() {
    let mut dry = Project::illustrative_predicted_airside(false);
    dry.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.01);
    // Extended ratings record the excursion; published ratings refuse it.
    let extended = run(&dry).unwrap();
    assert!(
        extended
            .extrapolations
            .iter()
            .any(|e| e.quantity.contains("collar Reynolds"))
    );
    dry.setup.applicability = Applicability::Published;
    assert!(matches!(run(&dry), Err(Error::Unsupported(s)) if s.contains("collar Reynolds")));
    let mut dry = Project::illustrative_predicted_airside(false);
    dry.geometry.arrangement = Arrangement::Inline;
    assert!(matches!(run(&dry), Err(Error::Unsupported(s)) if s.contains("staggered")));
    dry.setup.airside_model = AirsideModel::Prescribed;
    assert!(run(&dry).unwrap().air_pressure_loss_pa.is_none());
    let mut wet = Project::illustrative_predicted_airside(true);
    wet.setup.applicability = Applicability::Published;
    wet.air.pressure_pa = PressurePa(90_000.0);
    assert!(matches!(run(&wet), Err(Error::Unsupported(s)) if s.contains("100–103 kPa absolute")));
    wet.air.pressure_pa = PressurePa(101_325.0);
    wet.air.humidity = HumidityInput::RelativeHumidity(0.50);
    assert!(
        matches!(run(&wet), Err(Error::Unsupported(s)) if s.contains("requires fully wet contact"))
    );
}

#[test]
fn illustrative_partly_wet_prediction_closes_area_heat_and_moisture_balances() {
    let mut project = Project::illustrative_partly_wet_airside();
    project.setup.segments_per_leg = 4;
    let result = run(&project).unwrap();
    let performance = result.partly_wet_airside_performance.unwrap();
    let balance = result.airside_condensation.unwrap();
    let RatedGeometry::Round(geometry) = result.geometry else {
        panic!("expected the illustrative round bank");
    };
    assert!(result.airside_performance.is_none() && result.air_pressure_loss_pa.is_none());
    assert_eq!(result.air_in.pressure_pa, result.air_out.pressure_pa);
    assert!(balance.transfer.condensate_kg_s > 0.0);
    assert!(balance.moisture_residual_kg_s.abs() < 1e-12);
    assert!(result.energy_residual_w.abs() < 1e-4);
    assert!(result.momentum_residual_pa.abs() < 0.01);

    let wet = result
        .segments
        .iter()
        .map(|cell| cell.airside_condensation.unwrap().wet_contact_fraction)
        .sum::<f64>()
        / result.segments.len() as f64;
    assert!((0.44..1.0).contains(&wet));
    assert!((performance.wet_area_fraction - wet).abs() < 1e-14);
    assert!(performance.wet_area_residual.abs() <= 1e-6);

    // Collapse the published one-row and multirow regressions for exactly four
    // rows. The films used in the march correspond to wet minus the residual.
    let area_ratio =
        (geometry.primary_area_m2 + geometry.secondary_area_m2) / geometry.primary_area_m2;
    let dc = geometry.airside_tube_diameter_m;
    let s = geometry.clear_fin_spacing_m.unwrap() / dc;
    let l = project.geometry.longitudinal_pitch_m.0 / dc;
    let t = project.geometry.transverse_pitch_m.0 / dc;
    let area = wet - performance.wet_area_residual;
    let re = performance.reynolds_collar;
    let j = 0.5284
        * 4_f64.powf(0.15143)
        * s.powf(0.10814)
        * area_ratio.powf(0.10905)
        * area.powf(-0.18192)
        * re.powf(-0.47682 + 0.03663 * s - 0.023792 * l - 0.014285 * t);
    let ratio = 2.2822
        * 4_f64.powf(-0.171)
        * s.powf(0.43744)
        * area_ratio.powf(0.20314)
        * area.powf(-0.2062)
        * re.powf(0.03627 - 0.09476 * s + 0.003148 * l - 0.046857 * t);
    let cp = result.air_in.cp_j_kgda_k / (1.0 + result.air_in.humidity_ratio_kg_kgda);
    assert!((performance.heat_colburn_j - j).abs() < 1e-14);
    assert!((performance.heat_to_mass_ratio - ratio).abs() < 1e-13);
    assert!(
        (performance.mass_film_kg_m2s - performance.sensible_film_w_m2k / (cp * ratio)).abs()
            < 1e-13
    );
    assert!(
        result
            .segments
            .iter()
            .all(|cell| cell.air_film_w_m2k == performance.sensible_film_w_m2k)
    );
}

#[test]
fn illustrative_partly_wet_prediction_rejects_unqualified_inputs_and_honors_cancellation() {
    let project = Project::illustrative_partly_wet_airside();
    let stop = AtomicBool::new(true);
    let control = Control {
        cancelled: &stop,
        progress: &|_| panic!("cancelled rating made progress"),
    };
    assert!(matches!(
        rate(&project, &WaterTable, &IdealMoistAir, Some(control)),
        Err(Error::Cancelled)
    ));

    let mut unsupported = project.clone();
    unsupported.geometry.rows = 3;
    assert!(matches!(run(&unsupported), Err(Error::Unsupported(s)) if s.contains("four-row")));
    let mut unsupported = project.clone();
    unsupported.air.humidity = HumidityInput::RelativeHumidity(0.40);
    assert!(matches!(run(&unsupported), Err(Error::Unsupported(s)) if s.contains("50–90% RH")));
    let mut unsupported = project;
    unsupported.fluid.mass_flow_kg_s = MassFlowKgS(0.04);
    assert!(matches!(run(&unsupported), Err(Error::Unsupported(s)) if s.contains("water speed")));
}

#[test]
fn illustrative_herringbone_ratings_conserve_energy_and_close_face_momentum() {
    for fluid in [
        None,
        Some(CondenserFluid::R134a),
        Some(CondenserFluid::R32),
        Some(CondenserFluid::R410a),
    ] {
        let p = Project::illustrative_herringbone_airside(fluid);
        let providers = providers_for(&p, None).unwrap();
        let rated = rate(&p, providers.fluid.as_ref(), providers.air.as_ref(), None).unwrap();
        let air = rated.airside_performance.unwrap();
        let RatedGeometry::Round(d) = rated.geometry else {
            panic!("herringbone example must report round geometry");
        };
        let a = air.minimum_free_flow_area_m2;
        let g = air.inlet_moist_air_mass_flux_kg_m2s;
        let humid_mass_ratio = 1.0 + rated.air_in.humidity_ratio_kg_kgda;
        let v_in = rated.air_in.volume_m3_kgda / humid_mass_ratio;
        let v_out = rated.air_out.volume_m3_kgda / humid_mass_ratio;
        let expected = 0.5
            * g
            * g
            * (air.surface_friction_factor * (d.primary_area_m2 + d.secondary_area_m2) / a
                * (v_out + v_in)
                / 2.0
                + (1.0 + (a / d.frontal_area_m2).powi(2)) * (v_out - v_in));
        assert_eq!(air.correlation_version, "wang-jang-chiou-herringbone-dry/1");
        assert!((rated.air_pressure_loss_pa.unwrap() - expected).abs() < 1e-8);
        assert!((rated.air_in.pressure_pa.0 - rated.air_out.pressure_pa.0 - expected).abs() < 1e-8);
        assert_eq!(
            rated.air_in.humidity_ratio_kg_kgda,
            rated.air_out.humidity_ratio_kg_kgda
        );
        assert!(rated.energy_residual_w.abs() < 1e-7);
        assert!(rated.momentum_residual_pa.abs() < 0.01);
        if fluid.is_some() {
            assert_eq!(rated.condenser_boundaries.len(), 3);
            assert!(rated.fluid_out_subcooling_k.unwrap() > 0.0);
        }
    }
}

#[test]
fn illustrative_herringbone_rejects_mismatched_geometry_and_correlation() {
    let p = Project::illustrative_herringbone_airside(None);
    let mut invalid = p.clone();
    invalid.setup.airside_model = AirsideModel::WangDry;
    assert!(
        matches!(run(&invalid), Err(Error::Unsupported(s)) if s.contains("herringbone geometry"))
    );
    let mut invalid = p.clone();
    invalid.geometry.fin.as_mut().unwrap().herringbone = None;
    assert!(
        matches!(run(&invalid), Err(Error::Unsupported(s)) if s.contains("herringbone geometry"))
    );
    let mut invalid = p.clone();
    invalid.geometry.longitudinal_pitch_m = LengthM(0.022);
    assert!(!run(&invalid).unwrap().extrapolations.is_empty());
    invalid.setup.applicability = Applicability::Published;
    assert!(matches!(run(&invalid), Err(Error::Unsupported(s)) if s.contains("25.4 × 19.05")));
    let mut invalid = p;
    invalid.setup.applicability = Applicability::Published;
    invalid
        .geometry
        .fin
        .as_mut()
        .unwrap()
        .herringbone
        .as_mut()
        .unwrap()
        .peak_to_valley_m = LengthM(0.00118);
    assert!(matches!(run(&invalid), Err(Error::Unsupported(s)) if s.contains("wave angle")));
}

#[test]
fn illustrative_staggered_condenser_airside_preserves_phase_and_face_balances() {
    for fluid in [CondenserFluid::R32, CondenserFluid::R410a] {
        let mut project = Project::illustrative_predicted_condenser(fluid);
        let providers = providers_for(&project, None).unwrap();
        let rate =
            |p: &Project| rate(p, providers.fluid.as_ref(), providers.air.as_ref(), None).unwrap();
        let predicted = rate(&project);
        assert_eq!(predicted.condenser_boundaries.len(), 3);
        assert!(predicted.fluid_out_subcooling_k.unwrap() > 0.0);
        assert!(predicted.energy_residual_w.abs() < 1e-7);
        assert!(predicted.momentum_residual_pa.abs() < 0.01);
        assert_eq!(
            predicted.air_in.humidity_ratio_kg_kgda,
            predicted.air_out.humidity_ratio_kg_kgda
        );
        let performance = predicted.airside_performance.unwrap();
        let loss = predicted.air_pressure_loss_pa.unwrap();
        assert!(
            loss > 0.0
                && (loss - performance.friction_loss_pa - performance.acceleration_pa).abs() < 1e-9
        );
        assert!(
            (predicted.air_in.pressure_pa.0 - predicted.air_out.pressure_pa.0 - loss).abs() < 1e-8
        );

        project.setup.airside_model = AirsideModel::Prescribed;
        project.setup.air_film_w_m2k = performance.film_w_m2k;
        let prescribed = rate(&project);
        assert_eq!(prescribed.heat_to_air_w, predicted.heat_to_air_w);
        assert_eq!(
            prescribed.total_fluid_pressure_loss_pa,
            predicted.total_fluid_pressure_loss_pa
        );
        assert!(prescribed.air_pressure_loss_pa.is_none());
    }
}
