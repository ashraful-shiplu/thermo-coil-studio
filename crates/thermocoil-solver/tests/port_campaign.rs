use std::sync::atomic::{AtomicUsize, Ordering};
use thermocoil_core::{
    Error, Result,
    correlation::condensing_port::{CondensingPortGeometry, JigeFriction},
    model::{
        CondenserFluid, CondenserSaturation, FluidBackend, FluidInput, FluidProperties, FluidState,
        SaturatedPhase, SaturationEndpoints, Transport,
    },
    units::{EnthalpyJKg, PressurePa, TemperatureK},
};
use thermocoil_properties::ExtendedCondenserTable;
use thermocoil_solver::validation::{
    Evidence,
    port::{
        Metric, OutletQualityBasis, PortComparisonOptions, PortDataset, compare_port_sections,
        compare_port_sections_with_options,
    },
};

fn fixture() -> PortDataset {
    serde_json::from_str(include_str!(
        "../../../examples/validation/port-condensation/analytical-multiport-campaign.json"
    ))
    .unwrap()
}

fn provider(fluid: CondenserFluid) -> &'static dyn FluidProperties {
    match fluid {
        CondenserFluid::R32 => &ExtendedCondenserTable::R32,
        CondenserFluid::R410a => &ExtendedCondenserTable::R410A,
        CondenserFluid::R134a => panic!("invalid fluid in the analytical port campaign"),
    }
}

#[test]
fn analytical_two_zone_campaign_matches_independent_rk4_and_wall_film() {
    let data = fixture();
    assert_eq!(data.campaign.evidence, Evidence::Analytical);
    let report = compare_port_sections(&data, provider).unwrap();
    assert_eq!(report.cases.len(), 2);
    for (case, result) in data.cases.iter().zip(&report.cases) {
        let predicted = result.prediction.as_ref().unwrap();
        let observations = &case.observed;
        assert_eq!(predicted.zone_outlets.len(), 2);
        assert!(
            (predicted.outlet.pressure_pa_absolute.0
                - observations.outlet_pressure_pa_absolute.value)
                .abs()
                < 0.01
        );
        assert!(
            (predicted.outlet.vapor_mass_quality - observations.outlet_vapor_mass_quality.value)
                .abs()
                < 3e-7
        );
        assert!(
            (predicted.jige_koyama_effective_film_w_m2k.unwrap()
                - observations.effective_film_w_m2k.unwrap().value)
                .abs()
                < 0.02
        );
        assert!((predicted.heat_removed_w - 64.974).abs() < 1e-12);
        assert!(predicted.energy_residual_w.abs() < 1e-10);
        assert!(predicted.momentum_residual_pa.abs() < 3e-6);
        assert!((predicted.mass_flux_kg_m2s - 300.0).abs() < 1e-12);
        assert!(predicted.acceleration_loss_pa < 0.0);
        assert!(
            predicted.zone_outlets[0].pressure_pa_absolute.0
                > predicted.outlet.pressure_pa_absolute.0
        );
    }
}

#[test]
fn illustrative_observed_endpoints_are_never_used_as_model_boundaries() {
    let mut data = fixture();
    let baseline = compare_port_sections(&data, provider).unwrap();
    let reference = baseline.cases[0].prediction.as_ref().unwrap();
    let (pressure, quality) = (
        reference.outlet.pressure_pa_absolute,
        reference.outlet.vapor_mass_quality,
    );
    let expected_loss = reference.pressure_loss_pa;
    let observed = &mut data.cases[0].observed;
    observed.outlet_quality_basis = OutletQualityBasis::DerivedFromPrescribedHeat;
    observed.outlet_vapor_mass_quality.value = 0.95;
    observed.outlet_pressure_pa_absolute.value = pressure.0 - 13.0;
    observed.outlet_pressure_pa_absolute.standard_uncertainty = Some(10.0);
    let after = compare_port_sections(&data, provider).unwrap();
    let result = &after.cases[0];
    let new = result.prediction.as_ref().unwrap();
    assert!(result.observed_outlet_outside_model_range);
    assert_eq!(new.outlet.pressure_pa_absolute, pressure);
    assert_eq!(new.outlet.vapor_mass_quality, quality);
    assert_eq!(new.pressure_loss_pa, expected_loss);
    assert_eq!(result.comparisons[0].error, Some(-13.0));
    assert_eq!(
        result.comparisons[0].within_standard_uncertainty,
        Some(false)
    );
    assert_eq!(
        result.comparisons[1].metric,
        Metric::OutletVaporMassQualityDerivedFromPrescribedHeat
    );
    assert!(after.summary.iter().any(|s| {
        s.fluid == CondenserFluid::R32
            && s.metric == Metric::OutletVaporMassQualityDerivedFromPrescribedHeat
            && s.observed_outside_model_range == 1
            && s.available == 0
    }));
}

#[test]
fn illustrative_port_campaign_retains_failed_and_partial_comparisons() {
    let mut data = fixture();
    data.cases[0].hydraulic_diameter_m = 0.00116;
    data.cases[0].total_mass_flow_kg_s *= (1.16_f64 / 0.85).powi(2);
    data.cases[1].roughness_m = 0.01;
    let report = compare_port_sections(&data, provider).unwrap();
    let valid_hydraulics = &report.cases[0];
    let prediction = valid_hydraulics.prediction.as_ref().unwrap();
    assert!(prediction.jige_koyama_unavailable.is_some());
    assert!(valid_hydraulics.comparisons[0].predicted.is_some());
    assert!(valid_hydraulics.comparisons[3].predicted.is_none());
    let rejected = &report.cases[1];
    assert!(
        rejected
            .failure
            .as_ref()
            .unwrap()
            .contains("smooth condensing")
    );
    assert!(
        rejected
            .comparisons
            .iter()
            .all(|row| row.predicted.is_none())
    );
    assert!(
        report
            .summary
            .iter()
            .any(|s| s.fluid == CondenserFluid::R410a
                && s.metric == Metric::PressureLossPa
                && s.total == 1
                && s.available == 0)
    );

    data.cases[0].zones[0].cells = usize::MAX;
    assert!(
        compare_port_sections(&data, |_| panic!("invalid mesh reached provider selection"))
            .is_err()
    );
}

#[test]
fn illustrative_out_of_range_film_does_not_repeat_hydraulic_march() {
    struct CountedTable(AtomicUsize);

    impl FluidProperties for CountedTable {
        fn provider_id(&self) -> FluidBackend {
            ExtendedCondenserTable::R32.provider_id()
        }

        fn version(&self) -> &str {
            ExtendedCondenserTable::R32.version()
        }

        fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
            ExtendedCondenserTable::R32.flash(fluid, input)
        }

        fn condenser_saturation(
            &self,
            fluid: CondenserFluid,
            pressure: PressurePa,
        ) -> Result<CondenserSaturation> {
            self.0.fetch_add(1, Ordering::Relaxed);
            ExtendedCondenserTable::R32.condenser_saturation(fluid, pressure)
        }
    }

    let counted = CountedTable(AtomicUsize::new(0));
    let mut data = fixture();
    data.cases.truncate(1);
    for zone in &mut data.cases[0].zones {
        zone.internal_heat_flux_w_m2 = 100.0;
    }
    let report = compare_port_sections(&data, |_| &counted).unwrap();
    let with_film = report.cases[0].prediction.as_ref().unwrap();
    let lookups_with_film = counted.0.swap(0, Ordering::Relaxed);
    assert!(with_film.jige_koyama_unavailable.is_some());
    assert!(with_film.jige_koyama_effective_film_w_m2k.is_none());
    assert_eq!(with_film.zone_outlets.len(), 2);
    let outlet = with_film.outlet;

    data.cases[0].evaluate_jige_koyama = false;
    let report = compare_port_sections(&data, |_| &counted).unwrap();
    let without_film = report.cases[0].prediction.as_ref().unwrap();
    assert!(lookups_with_film > 0);
    assert_eq!(counted.0.load(Ordering::Relaxed), lookups_with_film);
    assert_eq!(
        outlet.pressure_pa_absolute,
        without_film.outlet.pressure_pa_absolute
    );
    assert_eq!(
        outlet.vapor_mass_quality,
        without_film.outlet.vapor_mass_quality
    );
}

#[test]
fn analytical_axial_jige_comparison_solves_independently_of_film_and_observations() {
    let mut data = fixture();
    let options = PortComparisonOptions {
        compare_jige_friction: true,
    };
    let report = compare_port_sections_with_options(&data, provider, options).unwrap();
    for case in &report.cases {
        let baseline = case.prediction.as_ref().unwrap();
        let candidate = case
            .jige_friction
            .as_ref()
            .unwrap()
            .prediction
            .as_ref()
            .unwrap();
        assert_eq!(candidate.zone_outlets.len(), 2);
        assert_eq!(baseline.heat_removed_w, candidate.heat_removed_w);
        assert!((baseline.pressure_loss_pa - candidate.pressure_loss_pa).abs() > 100.0);
        assert!(candidate.energy_residual_w.abs() < 1e-10);
        assert!(candidate.momentum_residual_pa.abs() < 3e-6);
    }
    let candidate = report.cases[0]
        .jige_friction
        .as_ref()
        .unwrap()
        .prediction
        .as_ref()
        .unwrap();
    let outlet = candidate.outlet;
    // Direct HEOS and 512 RK4 steps per zone with independent scalar friction.
    assert!((outlet.pressure_pa_absolute.0 - 2_446_849.807_206_326).abs() < 0.01);
    assert!((outlet.vapor_mass_quality - 0.517_476_588_603).abs() < 3e-7);
    data.cases[0].evaluate_jige_koyama = false;
    data.cases[0].observed.outlet_pressure_pa_absolute.value = 2_400_000.0;
    data.cases[0].observed.outlet_vapor_mass_quality.value = 0.5;
    let report = compare_port_sections_with_options(&data, provider, options).unwrap();
    let candidate = report.cases[0]
        .jige_friction
        .as_ref()
        .unwrap()
        .prediction
        .as_ref()
        .unwrap();
    assert_eq!(
        candidate.outlet.pressure_pa_absolute,
        outlet.pressure_pa_absolute
    );
    assert_eq!(
        candidate.outlet.vapor_mass_quality,
        outlet.vapor_mass_quality
    );
}

#[test]
fn illustrative_paired_summary_uses_only_common_in_range_observations() {
    let mut data = fixture();
    data.cases.truncate(1);
    let mut out_of_geometry = fixture().cases.remove(0);
    out_of_geometry.id = "out-of-geometry".into();
    out_of_geometry.source_record = out_of_geometry.id.clone();
    out_of_geometry.hydraulic_diameter_m = 0.001;
    out_of_geometry.total_mass_flow_kg_s *= (1.0_f64 / 0.85).powi(2);
    data.cases.push(out_of_geometry);
    let mut outside_observation = fixture().cases.remove(0);
    outside_observation.id = "out-of-envelope-observation".into();
    outside_observation.source_record = outside_observation.id.clone();
    outside_observation.observed.outlet_vapor_mass_quality.value = 0.95;
    data.cases.push(outside_observation);

    let options = PortComparisonOptions {
        compare_jige_friction: true,
    };
    let report = compare_port_sections_with_options(&data, provider, options).unwrap();
    let first = &report.cases[0];
    let second = &report.cases[1];
    let third = &report.cases[2];
    assert!(second.prediction.is_some());
    let missing = second.jige_friction.as_ref().unwrap();
    assert!(missing.prediction.is_none());
    assert!(
        missing
            .failure
            .as_ref()
            .unwrap()
            .contains("Jige friction comparison requires")
    );
    assert!(third.observed_outlet_outside_model_range);
    assert!(third.jige_friction.as_ref().unwrap().prediction.is_some());
    for (i, row) in report
        .friction_comparison
        .as_ref()
        .unwrap()
        .paired
        .iter()
        .enumerate()
    {
        assert_eq!(row.total, 3);
        assert_eq!(row.available_pairs, 1);
        assert_eq!(row.observed_outside_model_range, 1);
        assert_eq!(row.kim_mudawar.bias, first.comparisons[i].error);
        assert_eq!(
            row.jige_inoue_koyama.bias,
            first.jige_friction.as_ref().unwrap().comparisons[i].error
        );
    }
}

#[test]
fn analytical_fanning_jump_cannot_be_reported_as_a_closed_cell() {
    const FLUX: f64 = 300.0;
    const DIAMETER: f64 = 0.00085;
    const ASPECT: f64 = 0.75;
    const INLET: f64 = 2_450_000.0;
    const TRANSITION: f64 = INLET - 60.0;
    const H_DROP: f64 = 4000.0;
    struct AnalyticalProperties;

    impl FluidProperties for AnalyticalProperties {
        fn provider_id(&self) -> FluidBackend {
            FluidBackend::R32CondenserTable
        }

        fn version(&self) -> &str {
            "analytical-reynolds-transition"
        }

        fn flash(&self, _: &str, _: FluidInput) -> Result<FluidState> {
            Err(Error::Unsupported(
                "analytical fixture supplies saturation only".into(),
            ))
        }

        fn condenser_saturation(
            &self,
            _: CondenserFluid,
            pressure: PressurePa,
        ) -> Result<CondenserSaturation> {
            let phase = |density, mu, h, s| SaturatedPhase {
                enthalpy_j_kg: EnthalpyJKg(h),
                entropy_j_kgk: s,
                density_kg_m3: density,
                transport: Transport {
                    viscosity_pa_s: mu,
                    conductivity_w_mk: 0.09,
                    cp_j_kgk: 1800.0,
                },
            };
            let mu_l = FLUX * DIAMETER / 1500.0 * (1.0 - 2e-7 * (pressure.0 - TRANSITION));
            Ok(SaturationEndpoints {
                pressure_pa: pressure,
                temperature_k: TemperatureK(312.0),
                critical_pressure_pa: PressurePa(5_000_000.0),
                liquid: phase(1000.0, mu_l, 220_000.0, 1200.0),
                vapor: phase(70.0, 0.000013, 420_000.0, 1750.0),
            }
            .into())
        }
    }
    let properties = AnalyticalProperties;
    let geometry = CondensingPortGeometry::new(DIAMETER, ASPECT, FLUX).unwrap();
    let gradients = [TRANSITION - 0.01, TRANSITION + 0.01].map(|p| {
        let sat = properties
            .condenser_saturation(CondenserFluid::R32, PressurePa(p))
            .unwrap();
        JigeFriction::evaluate(sat.endpoints, geometry, 0.61)
            .unwrap()
            .friction_gradient_pa_m
    });
    assert!(gradients[0] < gradients[1]);
    let momentum = |x: f64| {
        let alpha = 1.0 / (1.0 + (1.0 - x) / x * (70.0_f64 / 1000.0).powf(2.0 / 3.0));
        FLUX.powi(2) * (x.powi(2) / (70.0 * alpha) + (1.0 - x).powi(2) / (1000.0 * (1.0 - alpha)))
    };
    let length = (2.0 * (INLET - TRANSITION) - (momentum(0.60) - momentum(0.62)))
        / gradients[0].midpoint(gradients[1]);
    let mut data = fixture();
    data.cases.truncate(1);
    data.cases[0].zones.truncate(1);
    data.cases[0].evaluate_jige_koyama = false;
    data.cases[0].zones[0].cells = 1;
    data.cases[0].zones[0].length_m = length;
    data.cases[0].zones[0].internal_heat_flux_w_m2 = H_DROP * FLUX * DIAMETER / (4.0 * length);
    let options = PortComparisonOptions {
        compare_jige_friction: true,
    };
    let report = compare_port_sections_with_options(&data, |_| &properties, options).unwrap();
    assert!(report.cases[0].prediction.is_some());
    let candidate = report.cases[0].jige_friction.as_ref().unwrap();
    assert!(candidate.prediction.is_none());
    assert!(
        candidate
            .failure
            .as_ref()
            .unwrap()
            .contains("refine the axial mesh")
    );
}
