use std::sync::atomic::AtomicBool;

use thermocoil_core::{
    Error,
    model::{FluidInput, HumidityInput, Project},
    units::{PressurePa, TemperatureK},
};
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::{Control, crossflow_effectiveness, mesh_study, rate};

#[test]
fn analytical_crossflow_effectiveness_limits() {
    let epsilon = crossflow_effectiveness(2.0, 0.0);
    assert!((epsilon - (1.0 - (-2.0_f64).exp())).abs() < 1e-13);
    assert_eq!(crossflow_effectiveness(0.0, 1.0), 0.0);
    assert!((crossflow_effectiveness(1.0, 0.5) - 0.5447637120146887).abs() < 1e-13);
}

#[test]
fn illustrative_closes_balances_and_converges_under_refinement() {
    let project = Project::illustrative();
    let r = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    assert_eq!(r.segments.len(), 384);
    assert_eq!(
        (r.segments[16].position, r.segments[16].axial_index),
        (1, 15)
    );
    assert_eq!((r.segments[128].row, r.segments[128].position), (1, 7));
    assert!(r.heat_to_air_w > 4000.0);
    assert!(r.fluid_out.temperature_k.0 < r.fluid_in.temperature_k.0);
    assert!(r.air_out.temperature_k.0 > r.air_in.temperature_k.0);
    assert!(r.total_fluid_pressure_loss_pa > 0.0);
    assert!(r.energy_residual_w.abs() < 1e-5);
    assert!(r.relative_energy_residual.unwrap().abs() < 1e-8);
    assert!(r.momentum_residual_pa.abs() < 0.1);
    assert_eq!(
        r.air_out.humidity_ratio_kg_kgda,
        r.air_in.humidity_ratio_kg_kgda
    );
    let refinement = mesh_study(&project, &WaterTable, &IdealMoistAir, &[16, 32, 64, 128]).unwrap();
    assert!(refinement[3].relative_change.unwrap() < 0.005);
}

#[test]
fn illustrative_supports_sensible_cooling_with_dry_surfaces() {
    let mut project = Project::illustrative();
    project.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(300_000.0),
        temperature_k: TemperatureK(289.15),
    };
    project.air.humidity = HumidityInput::RelativeHumidity(0.3);
    let r = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    assert!(r.heat_to_air_w < 0.0);
    assert_eq!(r.latent_heat_to_air_w, 0.0);
    assert!(r.energy_residual_w.abs() < 1e-5);
}

#[test]
fn illustrative_refuses_wet_operation_cancellation_and_excessive_allocations() {
    let mut project = Project::illustrative();
    project.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(300_000.0),
        temperature_k: TemperatureK(279.15),
    };
    project.air.humidity = HumidityInput::RelativeHumidity(0.9);
    assert!(matches!(
        rate(&project, &WaterTable, &IdealMoistAir, None),
        Err(Error::Unsupported(_))
    ));
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        rate(
            &project,
            &WaterTable,
            &IdealMoistAir,
            Some(Control {
                cancelled: &cancelled,
                progress: &|_| {}
            })
        ),
        Err(Error::Cancelled)
    ));
    project.setup.segments_per_leg = u32::MAX;
    assert!(matches!(
        rate(&project, &WaterTable, &IdealMoistAir, None),
        Err(Error::Input(_))
    ));
}

#[test]
fn illustrative_errors_at_configured_iteration_limit() {
    let mut project = Project::illustrative();
    project.setup.iteration_limit = 1;
    assert!(matches!(
        rate(&project, &WaterTable, &IdealMoistAir, None),
        Err(Error::Numerical(_))
    ));
}

#[test]
fn illustrative_rejects_a_single_phase_ph_flash_that_changes_the_requested_pressure() {
    use thermocoil_core::{
        Result,
        model::{FluidBackend, FluidProperties, FluidState},
    };

    struct InconsistentPressure;
    impl FluidProperties for InconsistentPressure {
        fn provider_id(&self) -> FluidBackend {
            FluidBackend::WaterTable
        }
        fn version(&self) -> &str {
            "inconsistent pressure regression fixture"
        }
        fn flash(&self, fluid: &str, input: FluidInput) -> Result<FluidState> {
            let mut state = WaterTable.flash(fluid, input)?;
            if matches!(input, FluidInput::Ph { .. }) {
                state.pressure_pa.0 += 25.0;
            }
            Ok(state)
        }
    }

    assert!(matches!(
        rate(&Project::illustrative(), &InconsistentPressure, &IdealMoistAir, None),
        Err(Error::Property(reason)) if reason.contains("did not preserve")
    ));
}
