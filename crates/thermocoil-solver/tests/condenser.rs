use thermocoil_core::{
    model::{Applicability, CondenserFluid, FluidInput, FluidProperties, Phase, Project},
    units::{PressurePa, TemperatureK},
};
use thermocoil_properties::{IdealMoistAir, R134aCondenserTable, WaterTable, providers_for};
use thermocoil_solver::{
    CondenserBoundary, CondenserFrictionInput, CondenserZone, condenser_friction, rate,
    validation::Quantity,
};

#[test]
fn illustrative_condenser_rejects_a_dew_point_at_or_below_the_inlet_air() {
    // Illustrative only. A condenser must reject heat to warmer-than-dew air.
    let project = Project::illustrative_condenser();
    let p = providers_for(&project, None).unwrap();
    let FluidInput::Pt { pressure_pa, .. } = project.fluid.state else {
        panic!("the example uses a pressure–temperature inlet");
    };
    let dew = p
        .fluid
        .condenser_saturation(CondenserFluid::R134a, pressure_pa)
        .unwrap()
        .dew_temperature_k;
    assert!(rate(&project, p.fluid.as_ref(), p.air.as_ref(), None).is_ok());
    for offset in [0.0, 5.0] {
        let mut hot_air = project.clone();
        hot_air.air.dry_bulb_k = TemperatureK(dew.0 + offset);
        let error = rate(&hot_air, p.fluid.as_ref(), p.air.as_ref(), None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no refrigerant can condense"), "{error}");
        assert!(error.contains("absolute condensing pressure"), "{error}");
    }
}

#[test]
fn illustrative_low_froude_r32_and_r410a_cross_dew_regime_and_bubble() {
    for input in [
        include_str!("../../../examples/dry-r32-low-flow-condenser.thermocoil.json"),
        include_str!("../../../examples/dry-r410a-low-flow-condenser.thermocoil.json"),
    ] {
        let mut project: Project = serde_json::from_str(input).unwrap();
        let p = providers_for(&project, None).unwrap();
        let solve = |project: &Project| rate(project, p.fluid.as_ref(), p.air.as_ref(), None);
        let rating = solve(&project).unwrap();
        assert_eq!(rating.fluid_in.phase, Phase::Gas);
        assert_eq!(rating.fluid_out.phase, Phase::Liquid);
        assert!(rating.fluid_out_subcooling_k.unwrap() > 1.0);
        assert_eq!(rating.condenser_boundaries.len(), 3);
        assert_eq!(
            rating.condenser_boundaries[0].boundary,
            CondenserBoundary::DewPoint
        );
        let transition = rating.condenser_boundaries[1];
        assert_eq!(transition.boundary, CondenserBoundary::ShahRegimeTransition);
        assert!((transition.vapor_quality - 0.99).abs() < 1e-10);
        assert_eq!(
            rating.condenser_boundaries[2].boundary,
            CondenserBoundary::BubblePoint
        );
        assert!(rating.energy_residual_w.abs() < 1e-7);
        assert!(rating.momentum_residual_pa.abs() < 1e-3);
        assert!(rating.extrapolations.is_empty());
        project.fluid.mass_flow_kg_s.0 *= 1.5;
        let extended = solve(&project).unwrap();
        assert!(extended.extrapolations.iter().any(|e| {
            e.correlation == thermocoil_core::correlation::SHAH_LOW_FLOW
                && e.quantity == "mass flux"
        }));
        assert!(extended.energy_residual_w.abs() < 1e-6);
        project.setup.applicability = Applicability::Published;
        assert!(
            matches!(solve(&project), Err(thermocoil_core::Error::Unsupported(reason)) if reason.contains("low-flow"))
        );
    }
}

#[test]
fn analytical_straight_friction_probe_and_single_phase_limits() {
    let input = CondenserFrictionInput {
        fluid: CondenserFluid::R134a,
        pressure_pa_absolute: PressurePa(1_052_000.0),
        vapor_mass_quality: 0.50,
        mass_flux_kg_m2s: 1.0,
        inside_diameter_m: 0.00838,
        roughness_m: 0.0,
        length_m: 1.71,
    };
    let endpoints = R134aCondenserTable
        .condenser_saturation(input.fluid, input.pressure_pa_absolute)
        .unwrap()
        .endpoints;
    // At this illustrative mass flux both all-phase Reynolds numbers are laminar.
    let pressure_gradient = |viscosity: f64, density: f64| {
        32.0 * viscosity * input.mass_flux_kg_m2s / (density * input.inside_diameter_m.powi(2))
    };
    let liquid = pressure_gradient(
        endpoints.liquid.transport.viscosity_pa_s,
        endpoints.liquid.density_kg_m3,
    );
    let vapor = pressure_gradient(
        endpoints.vapor.transport.viscosity_pa_s,
        endpoints.vapor.density_kg_m3,
    );
    for (quality, expected) in [
        (0.0, liquid),
        (0.5, vapor * (0.5_f64.cbrt() + 0.125)),
        (1.0, vapor),
    ] {
        let result = condenser_friction(
            CondenserFrictionInput {
                vapor_mass_quality: quality,
                ..input
            },
            &R134aCondenserTable,
        )
        .unwrap();
        assert!((result.friction_gradient_pa_m - expected).abs() < 1e-12);
        assert!((result.constant_state_friction_loss_pa - expected * input.length_m).abs() < 1e-12);
    }
    assert!(condenser_friction(input, &WaterTable).is_err());
    for invalid in [
        CondenserFrictionInput {
            vapor_mass_quality: f64::NAN,
            ..input
        },
        CondenserFrictionInput {
            pressure_pa_absolute: PressurePa(1_052.0),
            ..input
        },
        CondenserFrictionInput {
            roughness_m: -1e-6,
            ..input
        },
        CondenserFrictionInput {
            length_m: 0.0,
            ..input
        },
    ] {
        assert!(condenser_friction(invalid, &R134aCondenserTable).is_err());
    }
}

#[test]
fn illustrative_stratified_section_switches_film_and_conserves_momentum() {
    let mut project = Project::illustrative_stratified_condenser();
    let run = |p: &Project| rate(p, &R134aCondenserTable, &IdealMoistAir, None);
    let result = run(&project).unwrap();
    assert_eq!(result.model_version, "dry-r134a-stratified-condenser/2");
    assert_eq!(result.condenser_boundaries.len(), 1);
    let transition = result.condenser_boundaries[0];
    assert_eq!(
        transition.boundary,
        CondenserBoundary::ShahStratifiedTransition
    );
    assert!((0.24..0.25).contains(&transition.vapor_quality));
    assert_eq!(
        result.segments[0].condenser_zone,
        Some(CondenserZone::CondensingRegimeII)
    );
    assert_eq!(
        result.segments.last().unwrap().condenser_zone,
        Some(CondenserZone::CondensingRegimeIII)
    );
    assert!((0.10..transition.vapor_quality).contains(&result.fluid_out.molar_quality.unwrap()));
    assert!(result.heat_to_air_w > 0.0);
    assert!(result.energy_residual_w.abs() < 1e-8);
    assert!(result.momentum_residual_pa.abs() < 0.02);
    assert!(result.pressure.friction_pa > 0.0 && result.pressure.acceleration_pa < 0.0);
    assert_eq!(
        Quantity::TubeStraightFrictionLossPa.prediction(&result),
        Some(result.pressure.friction_pa)
    );
    assert_eq!(
        Quantity::TubeAccelerationPressureChangePa.prediction(&result),
        Some(result.pressure.acceleration_pa)
    );
    let mut refined_project = project.clone();
    refined_project.setup.segments_per_leg = 64;
    let refined = run(&refined_project).unwrap();
    assert!((refined.heat_to_air_w - result.heat_to_air_w).abs() < 1.0);
    assert!(
        (refined.condenser_boundaries[0].path_distance_m - transition.path_distance_m).abs() < 0.02
    );

    project.geometry.finned_length_m.0 *= 2.0;
    assert!(
        run(&project)
            .unwrap_err()
            .to_string()
            .contains("lower vapor quality")
    );
    project.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(1_016_600.0),
        molar_quality: 0.91,
    };
    assert!(run(&project).unwrap_err().to_string().contains("0.10–0.90"));
}

#[test]
fn illustrative_low_flow_condenser_resolves_dew_regime_and_bubble() {
    let mut project = Project::illustrative_low_flow_condenser();
    let run = |p: &Project| rate(p, &R134aCondenserTable, &IdealMoistAir, None);
    let result = run(&project).unwrap();
    assert_eq!(result.model_version, "dry-r134a-low-flow-condenser/2");
    assert_eq!(result.fluid_in.phase, Phase::Gas);
    assert_eq!(result.fluid_out.phase, Phase::Liquid);
    assert_eq!(
        result.refrigerant_condensed_kg_s,
        Some(project.fluid.mass_flow_kg_s.0)
    );
    assert!(result.fluid_out_subcooling_k.unwrap() > 0.0);
    assert!(result.energy_residual_w.abs() < 1e-8);
    assert!(result.momentum_residual_pa.abs() < 0.02);
    assert!(result.pressure.acceleration_pa < 0.0);
    assert_eq!(result.condenser_boundaries.len(), 3);
    for (boundary, kind, quality) in [
        (0, CondenserBoundary::DewPoint, 1.0),
        (1, CondenserBoundary::ShahRegimeTransition, 0.99),
        (2, CondenserBoundary::BubblePoint, 0.0),
    ] {
        let event = result.condenser_boundaries[boundary];
        assert_eq!(event.boundary, kind);
        assert!((event.vapor_quality - quality).abs() < 1e-12);
    }
    project.setup.segments_per_leg = 64;
    let refined = run(&project).unwrap();
    assert_eq!(refined.condenser_boundaries.len(), 3);
    assert!((refined.heat_to_air_w - result.heat_to_air_w).abs() < 0.3);

    project.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(1_016_600.0),
        molar_quality: 0.99,
    };
    let at_regime_boundary = run(&project).unwrap();
    assert_eq!(at_regime_boundary.condenser_boundaries.len(), 1);
    assert_eq!(
        at_regime_boundary.segments[0].condenser_zone,
        Some(CondenserZone::CondensingRegimeII)
    );

    project.fluid.mass_flow_kg_s.0 *= 48.0 / 42.0;
    let extended = run(&project).unwrap();
    assert!(
        extended
            .extrapolations
            .iter()
            .any(|e| e.quantity == "liquid-only Froude number")
    );
    project.setup.applicability = Applicability::Published;
    assert!(run(&project).unwrap_err().to_string().contains("Fr_LT"));
}

#[test]
fn illustrative_r32_and_r410a_resolve_complete_condensation() {
    use thermocoil_core::model::CondenserFluid;
    use thermocoil_properties::{Providers, providers_for};

    for kind in [CondenserFluid::R32, CondenserFluid::R410a] {
        let project = Project::illustrative_refrigerant_condenser(kind);
        let Providers { fluid, air } = providers_for(&project, None).unwrap();
        let result = rate(&project, fluid.as_ref(), air.as_ref(), None).unwrap();
        assert_eq!(result.condenser_boundaries.len(), 3, "{}", kind.name());
        assert!(result.fluid_out_subcooling_k.unwrap() > 0.0);
        assert!(result.energy_residual_w.abs() < 1e-7);
        assert!(result.momentum_residual_pa.abs() < 0.02);
        assert_eq!(
            result.refrigerant_condensed_kg_s,
            Some(project.fluid.mass_flow_kg_s.0)
        );
        for event in &result.condenser_boundaries {
            let saturation = fluid
                .condenser_saturation(kind, event.pressure_pa_absolute)
                .unwrap();
            let state = saturation.at_quality(event.vapor_quality).unwrap();
            assert!((state.enthalpy_j_kg.0 - event.specific_enthalpy_j_kg.0).abs() < 1e-7);
        }
        let mut mismatched = project.clone();
        mismatched.fluid.name = "R407C".into();
        assert!(mismatched.validate_rating().is_err());
    }
}

#[test]
fn illustrative_path_crosses_both_saturation_boundaries_and_conserves_energy() {
    let project = Project::illustrative_condenser();
    let rating = rate(&project, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.fluid_in.phase, Phase::Gas);
    assert_eq!(rating.fluid_out.phase, Phase::Liquid);
    assert_eq!(rating.condenser_boundaries.len(), 3);
    assert_eq!(rating.segments.len(), 387);
    assert!((rating.refrigerant_condensed_kg_s.unwrap() - 0.02).abs() < 1e-12);
    assert!((5.1..5.4).contains(&rating.fluid_out_subcooling_k.unwrap()));
    assert!(rating.energy_residual_w.abs() < 1e-6);
    assert!(rating.momentum_residual_pa.abs() < 0.02);
    assert!(
        rating
            .condenser_boundaries
            .windows(2)
            .all(|pair| pair[0].path_distance_m < pair[1].path_distance_m)
    );
    assert_eq!(
        rating.air_in.humidity_ratio_kg_kgda,
        rating.air_out.humidity_ratio_kg_kgda
    );

    for (i, (expected, zone)) in [
        (CondenserBoundary::DewPoint, CondenserZone::Desuperheating),
        (
            CondenserBoundary::ShahRegimeTransition,
            CondenserZone::CondensingRegimeI,
        ),
        (
            CondenserBoundary::BubblePoint,
            CondenserZone::CondensingRegimeII,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let event = &rating.condenser_boundaries[i];
        assert_eq!(event.boundary, expected);
        let saturation = R134aCondenserTable
            .r134a_saturation(event.pressure_pa_absolute)
            .unwrap();
        let enthalpy = match expected {
            CondenserBoundary::DewPoint => saturation.vapor.enthalpy_j_kg,
            CondenserBoundary::BubblePoint => saturation.liquid.enthalpy_j_kg,
            CondenserBoundary::ShahRegimeTransition
            | CondenserBoundary::ShahStratifiedTransition => {
                saturation
                    .at_quality(event.vapor_quality)
                    .unwrap()
                    .enthalpy_j_kg
            }
        };
        assert!((event.specific_enthalpy_j_kg.0 - enthalpy.0).abs() < 1e-7);
        let segment = rating
            .segments
            .iter()
            .find(|s| (s.path_distance_m + s.length_m * 0.5 - event.path_distance_m).abs() < 1e-9)
            .unwrap();
        assert_eq!(segment.condenser_zone, Some(zone));
        assert!(segment.thermal_residual_w.abs() < 5.1e-6);
    }
    let total_length: f64 = rating.segments.iter().map(|segment| segment.length_m).sum();
    assert!((total_length - 24.0 * 1.10).abs() < 1e-10);
    let sum_heat: f64 = rating
        .segments
        .iter()
        .map(|segment| segment.heat_to_air_w)
        .sum();
    assert!((sum_heat - rating.heat_to_air_w).abs() < 1e-6);

    let mut project = project;
    project.setup.segments_per_leg = 128;
    let refined = rate(&project, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    assert!((refined.heat_to_air_w - rating.heat_to_air_w).abs() / refined.heat_to_air_w < 0.0005);
    for (baseline, fine) in rating
        .condenser_boundaries
        .iter()
        .zip(refined.condenser_boundaries)
    {
        assert!((baseline.path_distance_m - fine.path_distance_m).abs() < 0.05);
    }
}

#[test]
fn illustrative_saturated_vapor_inlet_and_reverse_approach() {
    let mut project = Project::illustrative_condenser();
    project.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(1_020_000.0),
        molar_quality: 1.0,
    };
    let rating = rate(&project, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    assert_eq!(
        rating.condenser_boundaries[0].boundary,
        CondenserBoundary::ShahRegimeTransition
    );
    assert_eq!(rating.fluid_out.phase, Phase::Liquid);

    // Air warmer than the dew point is refused before the march starts.
    project.air.dry_bulb_k = TemperatureK::from_celsius(55.0);
    assert!(
        rate(&project, &R134aCondenserTable, &IdealMoistAir, None)
            .unwrap_err()
            .to_string()
            .contains("no refrigerant can condense")
    );
}

#[test]
fn illustrative_preheated_air_returns_heat_to_the_refrigerant() {
    // Illustrative only: no measured data. Hot vapor heats the air above the
    // saturation temperature in the first rows the circuit meets. Downstream,
    // that air locally heats the condensing refrigerant. The march must carry
    // the reversed duty and still close the whole-coil energy balance.
    let kind = CondenserFluid::R410a;
    let mut project = Project::illustrative_refrigerant_condenser(kind);
    project.air.dry_bulb_k = TemperatureK::from_celsius(37.0);
    project.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(2_450_000.0),
        temperature_k: TemperatureK::from_celsius(85.0),
    };
    let p = providers_for(&project, None).unwrap();
    let rating = rate(&project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap();
    let reverse: Vec<_> = rating
        .segments
        .iter()
        .filter(|segment| segment.heat_to_air_w < 0.0)
        .collect();
    assert!(!reverse.is_empty(), "no local reverse heat flow");
    for segment in &reverse {
        // Air cools toward the refrigerant but not below it.
        assert!(
            segment.air_out.temperature_k.0 >= segment.fluid_out.temperature_k.0 - 0.05,
            "{segment:?}"
        );
    }
    assert!(rating.heat_to_air_w > 0.0);
    assert!(rating.energy_residual_w.abs() < 1e-6);
    let sum_heat: f64 = rating.segments.iter().map(|s| s.heat_to_air_w).sum();
    assert!((sum_heat - rating.heat_to_air_w).abs() < 1e-6);
}

#[test]
fn analytical_saturated_dew_inlet_uses_enthalpy_when_provider_labels_it_gas() {
    use thermocoil_core::{
        Result,
        model::{FluidBackend, FluidState, R134aSaturation},
    };

    struct GasAtDew;
    impl FluidProperties for GasAtDew {
        fn provider_id(&self) -> FluidBackend {
            R134aCondenserTable.provider_id()
        }

        fn version(&self) -> &str {
            R134aCondenserTable.version()
        }

        fn r134a_saturation(&self, pressure: PressurePa) -> Result<R134aSaturation> {
            R134aCondenserTable.r134a_saturation(pressure)
        }

        fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
            let mut state = R134aCondenserTable.flash(fluid, input)?;
            if state.molar_quality == Some(1.0) {
                state.phase = Phase::Gas;
                state.molar_quality = None;
            }
            Ok(state)
        }
    }

    let mut p = Project::illustrative_condenser();
    p.fluid.state = FluidInput::Pq {
        pressure_pa: PressurePa(1_020_000.0),
        molar_quality: 1.0,
    };
    let baseline = rate(&p, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    let result = rate(&p, &GasAtDew, &IdealMoistAir, None).unwrap();
    assert_eq!(result.fluid_in.phase, Phase::Gas);
    assert_eq!(result.heat_to_air_w, baseline.heat_to_air_w);
    assert_eq!(
        result.total_fluid_pressure_loss_pa,
        baseline.total_fluid_pressure_loss_pa
    );
}

#[test]
fn illustrative_liquid_at_the_air_temperature_may_cool_slightly_with_pressure() {
    // Illustrative only. The oversized coil brings the liquid to the inlet air
    // temperature. Its remaining pressure drop then cools it below the air.
    let mut project = Project::illustrative_refrigerant_condenser(CondenserFluid::R410a);
    project.geometry.rows = 1;
    project.geometry.finned_length_m.0 = 18.0;
    let p = providers_for(&project, None).unwrap();
    let rating = rate(&project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap();
    let below_air = rating.air_in.temperature_k.0 - rating.fluid_out.temperature_k.0;
    assert!((0.0..1e-3).contains(&below_air), "{below_air}");
    assert!(rating.energy_residual_w.abs() < 1e-6);
}

#[test]
fn illustrative_vapor_that_condenses_at_the_inlet_by_pressure_drop_is_rated() {
    // Illustrative only. The first cell's pressure drop alone passes the dew
    // point, so its full-length trial brackets a boundary very near the inlet.
    for fluid in [CondenserFluid::R32, CondenserFluid::R410a] {
        let heat = |superheat: f64| {
            let mut project = Project::illustrative_refrigerant_condenser(fluid);
            project.geometry.finned_length_m.0 = 1.5;
            let p = providers_for(&project, None).unwrap();
            let FluidInput::Pt {
                pressure_pa,
                temperature_k,
            } = &mut project.fluid.state
            else {
                panic!("the example uses a pressure–temperature inlet");
            };
            pressure_pa.0 = 2.95e6;
            let saturation = p.fluid.condenser_saturation(fluid, *pressure_pa).unwrap();
            temperature_k.0 = saturation.dew_temperature_k.0 + superheat;
            let rating = rate(&project, p.fluid.as_ref(), p.air.as_ref(), None).unwrap();
            let dew = rating.condenser_boundaries[0];
            assert_eq!(dew.boundary, CondenserBoundary::DewPoint);
            rating.heat_to_air_w
        };
        // The duty is continuous as the inlet superheat vanishes.
        let (near, next) = (heat(3e-4), heat(1e-3));
        assert!(next > near && next - near < 0.05, "{near} {next}");
    }
}
