use thermocoil_core::{
    Error,
    correlation::condensing_port::PortWallBoundary,
    model::{
        CondenserFluid, CondenserSaturation, FluidBackend, FluidInput, FluidProperties, FluidState,
        SaturatedPhase, SaturationEndpoints, Transport,
    },
    units::{EnthalpyJKg, PressurePa, TemperatureK},
};
use thermocoil_properties::{ExtendedCondenserTable, WaterTable};
use thermocoil_solver::{
    PortCondensationInput, PortSectionInput, port_condensation, port_condensation_with_wall,
    port_section,
};

#[test]
fn illustrative_port_diagnostic_checks_providers_and_rectangular_geometry() {
    let mut input = PortCondensationInput {
        fluid: CondenserFluid::R410a,
        pressure_pa_absolute: PressurePa(2_450_000.0),
        vapor_mass_quality: 0.62,
        mass_flux_kg_m2s: 300.0,
        hydraulic_diameter_m: 0.00085,
        aspect_ratio: 0.75,
        roughness_m: 0.0,
    };
    let provider = &ExtendedCondenserTable::R410A;
    let blend = port_condensation(input, provider).unwrap();
    let pure = port_condensation(
        PortCondensationInput {
            fluid: CondenserFluid::R32,
            ..input
        },
        &ExtendedCondenserTable::R32,
    )
    .unwrap();
    assert!(blend.dew_temperature_k > blend.bubble_temperature_k);
    assert_eq!(pure.bubble_temperature_k, pure.dew_temperature_k);
    for case in [pure, blend] {
        assert!(case.transport.friction_gradient_pa_m > 0.0);
        assert!(case.transport.film_w_m2k > 0.0);
        assert!((0.002..0.006).contains(&case.surface_tension_n_m));
    }
    assert!(matches!(
        port_condensation(input, &WaterTable),
        Err(Error::Input(_))
    ));
    assert!(matches!(
        port_condensation(input, &ExtendedCondenserTable::R32),
        Err(Error::Input(_))
    ));
    input.hydraulic_diameter_m = 0.008;
    assert!(matches!(
        port_condensation(input, provider),
        Err(Error::Unsupported(_))
    ));
    input.hydraulic_diameter_m = 0.00085;
    input.roughness_m = 1e-5;
    assert!(matches!(
        port_condensation(input, provider),
        Err(Error::Unsupported(_))
    ));
    input.roughness_m = 0.0;
    input.pressure_pa_absolute = PressurePa(2450.0);
    assert!(matches!(
        port_condensation(input, provider),
        Err(Error::Unsupported(_))
    ));
}

fn section_input(fluid: CondenserFluid) -> PortSectionInput {
    PortSectionInput {
        inlet: PortCondensationInput {
            fluid,
            pressure_pa_absolute: PressurePa(2_450_000.0),
            vapor_mass_quality: 0.62,
            mass_flux_kg_m2s: 300.0,
            hydraulic_diameter_m: 0.00085,
            aspect_ratio: 0.75,
            roughness_m: 0.0,
        },
        length_m: 0.2,
        cells: 32,
        internal_heat_flux_w_m2: 8000.0,
        include_jige_koyama_film: true,
    }
}

#[test]
fn analytical_saturation_rejects_overflowing_endpoint_differences() {
    let p = PressurePa(2_450_000.0);
    let saturation = ExtendedCondenserTable::R32
        .condenser_saturation(CondenserFluid::R32, p)
        .unwrap();
    let mut endpoints = saturation.endpoints;
    endpoints.liquid.enthalpy_j_kg.0 = -f64::MAX;
    endpoints.vapor.enthalpy_j_kg.0 = f64::MAX;
    assert!(matches!(endpoints.validate(p), Err(Error::Property(_))));
    endpoints = saturation.endpoints;
    endpoints.liquid.entropy_j_kgk = -f64::MAX;
    endpoints.vapor.entropy_j_kgk = f64::MAX;
    assert!(matches!(endpoints.validate(p), Err(Error::Property(_))));
}

#[test]
fn analytical_port_section_matches_a_closed_constant_property_cell() {
    struct ConstantEndpoints;
    impl FluidProperties for ConstantEndpoints {
        fn provider_id(&self) -> FluidBackend {
            FluidBackend::R32CondenserTable
        }
        fn version(&self) -> &str {
            "analytical constant endpoints"
        }
        fn flash(&self, _: &str, _: FluidInput) -> thermocoil_core::Result<FluidState> {
            panic!("a saturated section needs no single-phase flash")
        }
        fn condenser_saturation(
            &self,
            _: CondenserFluid,
            pressure: PressurePa,
        ) -> thermocoil_core::Result<CondenserSaturation> {
            let phase = |density, mu, enthalpy, entropy| SaturatedPhase {
                enthalpy_j_kg: EnthalpyJKg(enthalpy),
                entropy_j_kgk: entropy,
                density_kg_m3: density,
                transport: Transport {
                    viscosity_pa_s: mu,
                    conductivity_w_mk: 0.1,
                    cp_j_kgk: 1800.0,
                },
            };
            Ok(CondenserSaturation {
                endpoints: SaturationEndpoints {
                    pressure_pa: pressure,
                    temperature_k: TemperatureK(313.0),
                    critical_pressure_pa: PressurePa(5e6),
                    liquid: phase(1000.0, 0.0001, 200_000.0, 1150.0),
                    vapor: phase(70.0, 0.000013, 400_000.0, 1800.0),
                },
                dew_temperature_k: TemperatureK(313.0),
            })
        }
    }
    let mut input = section_input(CondenserFluid::R32);
    input.cells = 1;
    let section = port_section(input, &ConstantEndpoints).unwrap();
    // Independently computed from the section energy balance, original
    // friction equations at the midpoint, and separated momentum fluxes.
    assert!((section.outlet.vapor_mass_quality - 0.4945098039215686).abs() < 1e-14);
    assert!((section.friction_loss_pa - 3926.349135736351).abs() < 1e-8);
    assert!((section.acceleration_loss_pa + 159.06687753744768).abs() < 1e-10);
    assert!((section.pressure_loss_pa - 3767.282258198903).abs() < 2e-8);
    assert!((section.outlet.zivi_void_fraction - 0.8520635542926948).abs() < 1e-14);
    assert!(section.energy_residual_w.abs() < 1e-12);
    assert!(section.momentum_residual_pa.abs() < 2e-8);

    // The momentum solve must also be able to recover static pressure.
    input.inlet.vapor_mass_quality = 0.27;
    input.length_m = 0.005;
    input.internal_heat_flux_w_m2 = 240_000.0;
    input.include_jige_koyama_film = false;
    let recovery = port_section(input, &ConstantEndpoints).unwrap();
    assert!(recovery.pressure_loss_pa < 0.0);
    assert!(recovery.friction_loss_pa > 0.0);
    assert!(recovery.momentum_residual_pa.abs() < 2e-8);
}

#[test]
fn illustrative_port_section_refines_and_keeps_thermohydraulic_and_film_results_separate() {
    for (fluid, provider) in [
        (CondenserFluid::R32, ExtendedCondenserTable::R32),
        (CondenserFluid::R410a, ExtendedCondenserTable::R410A),
    ] {
        let input = section_input(fluid);
        let coarse = port_section(input, &provider).unwrap();
        let fine = port_section(PortSectionInput { cells: 64, ..input }, &provider).unwrap();
        assert!((coarse.pressure_loss_pa - fine.pressure_loss_pa).abs() < 1.0);
        assert!((coarse.outlet.vapor_mass_quality - fine.outlet.vapor_mass_quality).abs() < 1e-6);
        assert!(fine.energy_residual_w.abs() < 1e-10);
        assert!(fine.momentum_residual_pa.abs() < 64.0 * 2e-8);
        assert!(fine.acceleration_loss_pa < 0.0);
        let bare = port_section(
            PortSectionInput {
                cells: 64,
                include_jige_koyama_film: false,
                ..input
            },
            &provider,
        )
        .unwrap();
        assert_eq!(fine.pressure_loss_pa, bare.pressure_loss_pa);
        assert!(bare.jige_koyama_effective_film_w_m2k.is_none());
        let avg_delta = fine
            .segments
            .iter()
            .map(|cell| cell.jige_koyama_wall_subcooling_k.unwrap())
            .sum::<f64>()
            / 64.0;
        assert!(
            (fine.jige_koyama_effective_film_w_m2k.unwrap() * avg_delta
                - input.internal_heat_flux_w_m2)
                .abs()
                < 1e-10
        );
    }
}

#[test]
fn illustrative_port_section_rejects_invalid_storage_pressure_and_phase_limits() {
    let input = section_input(CondenserFluid::R32);
    let provider = ExtendedCondenserTable::R32;
    let below_resolution = PortSectionInput {
        internal_heat_flux_w_m2: 1e-15,
        include_jige_koyama_film: false,
        ..input
    };
    assert!(matches!(
        port_section(below_resolution, &provider),
        Err(Error::Numerical(_))
    ));
    for cells in [0, 4097] {
        assert!(matches!(
            port_section(PortSectionInput { cells, ..input }, &provider),
            Err(Error::Input(_))
        ));
    }
    assert!(matches!(
        port_section(
            PortSectionInput {
                length_m: 2.0,
                ..input
            },
            &provider
        ),
        Err(Error::Unsupported(_))
    ));
    let undershoot = PortSectionInput {
        inlet: PortCondensationInput {
            pressure_pa_absolute: PressurePa(2_000_000.0),
            ..input.inlet
        },
        ..input
    };
    assert!(matches!(
        port_section(undershoot, &provider),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn analytical_invalid_port_and_wall_inputs_fail_before_property_lookup() {
    struct NoLookup;
    impl FluidProperties for NoLookup {
        fn provider_id(&self) -> FluidBackend {
            FluidBackend::R32CondenserTable
        }
        fn version(&self) -> &str {
            "analytical no-lookup provider"
        }
        fn flash(&self, _: &str, _: FluidInput) -> thermocoil_core::Result<FluidState> {
            panic!("invalid input reached a fluid flash")
        }
        fn condenser_saturation(
            &self,
            _: CondenserFluid,
            _: PressurePa,
        ) -> thermocoil_core::Result<CondenserSaturation> {
            panic!("invalid input reached the saturation provider")
        }
    }
    let input = PortCondensationInput {
        fluid: CondenserFluid::R32,
        pressure_pa_absolute: PressurePa(2_450_000.0),
        vapor_mass_quality: 0.55,
        mass_flux_kg_m2s: 300.0,
        hydraulic_diameter_m: 0.00085,
        aspect_ratio: 0.695,
        roughness_m: 0.0,
    };
    for invalid in [
        PortCondensationInput {
            aspect_ratio: 2.0,
            ..input
        },
        PortCondensationInput {
            vapor_mass_quality: -0.1,
            ..input
        },
    ] {
        assert!(matches!(
            port_condensation(invalid, &NoLookup),
            Err(Error::Unsupported(_))
        ));
    }
    assert!(
        port_condensation_with_wall(input, &NoLookup, PortWallBoundary::WallSubcoolingK(0.0))
            .is_err()
    );
    let unsupported = PortCondensationInput {
        mass_flux_kg_m2s: 500.0,
        ..input
    };
    assert!(
        port_condensation_with_wall(
            unsupported,
            &NoLookup,
            PortWallBoundary::WallSubcoolingK(3.0)
        )
        .is_err()
    );
    let point = port_condensation_with_wall(
        input,
        &ExtendedCondenserTable::R32,
        PortWallBoundary::WallSubcoolingK(3.0),
    )
    .unwrap();
    let alternate = point.jige_koyama_film.unwrap();
    assert!((alternate.internal_heat_flux_w_m2 / alternate.film_w_m2k - 3.0).abs() < 1e-13);
    assert_ne!(alternate.film_w_m2k, point.transport.film_w_m2k);
    assert!(
        port_condensation(input, &ExtendedCondenserTable::R32)
            .unwrap()
            .jige_koyama_film
            .is_none()
    );
}
