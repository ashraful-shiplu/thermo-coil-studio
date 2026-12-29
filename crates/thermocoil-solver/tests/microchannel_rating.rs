use std::{cell::Cell, f64::consts::PI, path::Path, sync::atomic::AtomicBool};

use thermocoil_core::{
    Error, Result,
    correlation::RectangularLaminar,
    microchannel::{
        DistributedHeaders, HeaderLayout, WebFin, WebFinProfile, WetMicrochannelAirside,
    },
    model::{
        AirProperties, AirsideModel, CondenserFluid, FluidBackend, FluidInput, FluidProperties,
        FluidState, HumidityInput, Phase, Project, RatedGeometry, Transport,
    },
    units::{EnthalpyJKg, LengthM, MassFlowKgS, PressurePa, TemperatureK},
};
use thermocoil_properties::{
    CoolProp, IdealMoistAir, R134aCondenserTable, WaterTable, providers_for,
};
use thermocoil_solver::{CondenserZone, Control, EvaporatorZone, rate};

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_subcooled_microchannel_paths_cross_bubble_and_reject_dryout() {
    let library = std::env::var_os("THERMOCOIL_COOLPROP").unwrap();
    let provider = CoolProp::open(Path::new(&library)).unwrap();
    for source in [
        include_str!("../../../examples/r32-subcooled-microchannel-evaporator.thermocoil.json"),
        include_str!("../../../examples/r410a-subcooled-microchannel-evaporator.thermocoil.json"),
    ] {
        let mut project: Project = serde_json::from_str(source).unwrap();
        let rating = rate(&project, &provider, &IdealMoistAir, None).unwrap();
        assert_eq!(rating.fluid_in.phase, Phase::Liquid);
        assert!(rating.refrigerant_evaporated_kg_s.unwrap() > 0.0);
        assert!(rating.fluid_out.molar_quality.unwrap() > 0.2);
        let fluid = project.setup.model.microchannel_evaporator_fluid().unwrap();
        let bubble: Vec<_> = rating
            .segments
            .iter()
            .filter(|s| {
                s.evaporator_zone == Some(EvaporatorZone::Subcooled)
                    && s.fluid_out.molar_quality == Some(0.0)
            })
            .collect();
        assert_eq!(bubble.len(), 2);
        for s in bubble {
            let sat = provider
                .condenser_saturation(fluid, s.fluid_out.pressure_pa)
                .unwrap();
            assert_eq!(
                s.fluid_out.enthalpy_j_kg,
                sat.endpoints.liquid.enthalpy_j_kg
            );
        }
        assert!(rating.energy_residual_w.abs() < 1e-7);
        assert!(rating.momentum_residual_pa.abs() < 1e-3);
        project.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(1_075_000.0),
            molar_quality: 0.90,
        };
        assert!(matches!(rate(&project, &provider, &IdealMoistAir, None),
            Err(Error::Unsupported(s)) if s.contains("pre-dryout envelope")));
    }
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_wet_louvers_reconstruct_coefficients_and_air_pressure() {
    let library = std::env::var_os("THERMOCOIL_COOLPROP").unwrap();
    let provider = CoolProp::open(Path::new(&library)).unwrap();
    for source in [
        include_str!("../../../examples/r32-predicted-wet-louver.thermocoil.json"),
        include_str!("../../../examples/r410a-predicted-wet-louver.thermocoil.json"),
    ] {
        let mut project: Project = serde_json::from_str(source).unwrap();
        let r = rate(&project, &provider, &IdealMoistAir, None).unwrap();
        let a = r.louver_airside_performance.unwrap();
        assert!((80.0..=300.0).contains(&a.reynolds_louver));
        let [angle, fp, gap, fd, ll, tp, thick] = [
            23.0_f64 / 90.0,
            1.2 / 1.7,
            8.15 / 1.7,
            20.0 / 1.7,
            6.4 / 1.7,
            10.15 / 1.7,
            0.1 / 1.7,
        ]
        .map(f64::ln);
        let log_re = a.reynolds_louver.ln();
        let j = (-0.512 * log_re + 0.25 * angle - 0.171 * fp - 0.29 * gap - 0.248 * fd + 0.68 * ll
            - 0.275 * tp
            - 0.05 * thick)
            .exp();
        let f =
            (-0.798 * log_re + 0.395 * angle - 2.635 * fp - 1.22 * gap + 0.823 * fd + 1.97 * ll)
                .exp();
        assert!((j - a.colburn_j).abs() < 1e-13);
        assert!((f - a.surface_friction_factor).abs() < 1e-13);
        let RatedGeometry::Microchannel(geometry) = r.geometry else {
            panic!("expected flat geometry")
        };
        let sigma = geometry.free_area_m2 / geometry.frontal_area_m2;
        let basis = project.air.dry_air_mass_flow_kg_s.0 / geometry.free_area_m2;
        let momentum = |air: thermocoil_core::model::AirState| {
            basis.powi(2) * (1.0 + air.humidity_ratio_kg_kgda) * air.volume_m3_kgda
        };
        let (entry, exit) = (momentum(r.air_in), momentum(r.air_out));
        let pressure = f * (entry + exit) * 0.25 * geometry.active_external_area_m2
            / geometry.free_area_m2
            + 0.5 * (1.0 + sigma * sigma) * (exit - entry);
        assert!((pressure - r.air_pressure_loss_pa.unwrap()).abs() < 1e-8);
        let wet = r.airside_condensation.unwrap();
        assert!(wet.transfer.condensate_kg_s > 0.0);
        assert!((wet.transfer.wet_contact_fraction - 1.0).abs() < 1e-12);
        assert!(wet.moisture_residual_kg_s.abs() < 1e-12);
        assert!(r.energy_residual_w.abs() < 1e-5);
        project.air.humidity = HumidityInput::RelativeHumidity(0.1);
        assert!(matches!(rate(&project, &provider, &IdealMoistAir, None),
            Err(Error::Unsupported(s)) if s.contains("wet bulb")));
    }
}

#[test]
fn illustrative_full_microchannel_ratings_resolve_both_interfaces_and_close_balances() {
    for input in [
        include_str!("../../../examples/r32-full-microchannel-condenser.thermocoil.json"),
        include_str!("../../../examples/r410a-full-microchannel-condenser.thermocoil.json"),
    ] {
        let project: Project = serde_json::from_str(input).unwrap();
        let providers = providers_for(&project, None).unwrap();
        let fluid = project.setup.model.microchannel_condenser_fluid().unwrap();
        let core = project.active_microchannel().unwrap();
        let nx = project.setup.segments_per_leg;
        let progress = Cell::new(0);
        let r = rate(
            &project,
            providers.fluid.as_ref(),
            providers.air.as_ref(),
            Some(Control {
                cancelled: &AtomicBool::new(false),
                progress: &|sample| {
                    assert_eq!(sample.total, (core.tube_count * nx) as usize);
                    assert!(sample.complete >= progress.get() && sample.complete <= sample.total);
                    progress.set(sample.complete);
                },
            }),
        )
        .unwrap();
        assert_eq!(progress.get(), (core.tube_count * nx) as usize);
        assert_eq!(r.fluid_in.phase, Phase::Gas);
        assert_eq!(r.fluid_out.phase, Phase::Liquid);
        assert!(r.fluid_out_subcooling_k.unwrap() > 0.0);
        assert_eq!(
            r.refrigerant_condensed_kg_s,
            Some(project.fluid.mass_flow_kg_s.0)
        );
        assert!(r.energy_residual_w.abs() < 1e-7);
        assert!(r.momentum_residual_pa.abs() < 1e-3);
        assert!(r.pressure.acceleration_pa < 0.0);
        let passes = &r.microchannel.as_ref().unwrap().passes;
        assert_eq!(passes.len(), 2);
        assert!(passes[1].reverse_axial);
        let mut interfaces = [0, 0];
        let mut q_air = 0.0;
        for pass in passes {
            let weighted = pass
                .tubes
                .iter()
                .map(|t| t.mass_flow_kg_s * t.fluid_out.enthalpy_j_kg.0)
                .sum::<f64>();
            assert!(
                (weighted - project.fluid.mass_flow_kg_s.0 * pass.mixed_out.enthalpy_j_kg.0).abs()
                    < 1e-7
            );
            assert!(pass.outlet_pressure_spread_pa < 1e-3);
            for tube in &pass.tubes {
                let segments: Vec<_> = r
                    .segments
                    .iter()
                    .filter(|s| s.position == tube.position)
                    .collect();
                let length = segments.iter().map(|s| s.length_m).sum::<f64>();
                assert!((length - core.tube.length_m.0).abs() < 1e-12);
                assert_eq!(
                    segments.first().unwrap().axial_index,
                    if pass.reverse_axial { nx - 1 } else { 0 }
                );
                let mut previous = pass.fluid_in;
                for s in segments {
                    assert!(
                        s.heat_to_air_w > 0.0
                            && s.fluid_out.enthalpy_j_kg.0 < previous.enthalpy_j_kg.0
                    );
                    assert!(s.thermal_residual_w.abs() < 1e-6);
                    let edge = match (s.condenser_zone, s.fluid_out.molar_quality) {
                        (Some(CondenserZone::Desuperheating), Some(1.0)) => Some(1),
                        (Some(CondenserZone::CondensingPort), Some(0.0)) => Some(0),
                        _ => None,
                    };
                    if let Some(edge) = edge {
                        interfaces[edge] += 1;
                        let local = providers
                            .fluid
                            .condenser_saturation(fluid, s.fluid_out.pressure_pa)
                            .unwrap();
                        let endpoint = if edge == 0 {
                            local.endpoints.liquid
                        } else {
                            local.endpoints.vapor
                        };
                        assert_eq!(s.fluid_out.enthalpy_j_kg, endpoint.enthalpy_j_kg);
                    }
                    let share = if tube.position == 0 || tube.position == core.tube_count - 1 {
                        0.5
                    } else {
                        1.0
                    };
                    let air_mass = project.air.dry_air_mass_flow_kg_s.0 * share * s.length_m
                        / (f64::from(core.tube_count - 1) * core.tube.length_m.0);
                    q_air += air_mass * (s.air_out.enthalpy_j_kgda - r.air_in.enthalpy_j_kgda);
                    previous = s.fluid_out;
                }
            }
        }
        assert_eq!(interfaces, [2, 2]);
        assert!((r.heat_to_air_w - q_air).abs() < 1e-7);
    }
}

#[test]
fn illustrative_saturated_microchannel_condenser_mixes_across_two_ideal_passes() {
    let mut project = Project::illustrative_condensing_microchannel(CondenserFluid::R32);
    let core = project.microchannel.as_mut().unwrap();
    core.generate_passes(4, 2).unwrap();
    for tube in core.passes.iter_mut().flat_map(|pass| &mut pass.tubes) {
        tube.entry_loss_k = 0.0;
    }
    let providers = providers_for(&project, None).unwrap();
    let r = rate(
        &project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap();
    let passes = &r.microchannel.as_ref().unwrap().passes;
    assert_eq!(
        passes[0].mixed_out.enthalpy_j_kg,
        passes[1].fluid_in.enthalpy_j_kg
    );
    assert_eq!(
        passes[0].mixed_out.pressure_pa,
        passes[1].fluid_in.pressure_pa
    );
    assert!(r.fluid_out.molar_quality.unwrap() < passes[1].fluid_in.molar_quality.unwrap());
    assert!(r.energy_residual_w.abs() < 1e-7);
    assert!(r.momentum_residual_pa.abs() < 1e-3);
}

#[test]
fn illustrative_two_phase_microchannel_condensers_balance_parallel_tubes() {
    for fluid in [CondenserFluid::R32, CondenserFluid::R410a] {
        let mut p = Project::illustrative_condensing_microchannel(fluid);
        let core = p.microchannel.as_mut().unwrap();
        core.generate_passes(3, 1).unwrap();
        for tube in &mut core.passes[0].tubes {
            tube.entry_loss_k = 0.0;
        }
        p.fluid.mass_flow_kg_s.0 *= 1.5;
        let providers = providers_for(&p, None).unwrap();
        let r = rate(&p, providers.fluid.as_ref(), providers.air.as_ref(), None).unwrap();
        assert!(r.heat_to_air_w > 40.0 && r.refrigerant_condensed_kg_s.unwrap() > 0.0);
        assert!(r.energy_residual_w.abs() < 1e-6);
        let pass = &r.microchannel.as_ref().unwrap().passes[0];
        assert!(pass.mass_residual_kg_s.abs() < 1e-12);
        assert!(pass.outlet_pressure_spread_pa < 1e-3);
        assert!(pass.flow_coefficient_of_variation > 0.0);
        assert!(r.pressure.acceleration_pa < 0.0);
        p.fluid.state = FluidInput::Pq {
            pressure_pa: PressurePa(2_500_000.0),
            molar_quality: 0.061,
        };
        assert!(matches!(
            rate(&p, providers.fluid.as_ref(), providers.air.as_ref(), None),
            Err(Error::Unsupported(s)) if s.contains("vapor mass quality")
        ));
    }
}

#[test]
#[ignore = "requires native CoolProp set in THERMOCOIL_COOLPROP"]
fn illustrative_dry_and_wet_saturated_microchannel_boiling_closes_balances() {
    let library = std::env::var_os("THERMOCOIL_COOLPROP").unwrap();
    let provider = CoolProp::open(Path::new(&library)).unwrap();
    for fluid in [CondenserFluid::R32, CondenserFluid::R410a] {
        let mut p = Project::illustrative_boiling_microchannel(fluid);
        let dry = rate(&p, &provider, &IdealMoistAir, None).unwrap();
        assert!(dry.refrigerant_evaporated_kg_s.unwrap() > 0.0);
        assert!(dry.pressure.acceleration_pa > 0.0);
        p.setup.dehumidifying = true;
        p.air.humidity = HumidityInput::RelativeHumidity(0.34);
        assert!(p.validate_run().is_err());
        p.microchannel.as_mut().unwrap().wet_airside = Some(WetMicrochannelAirside {
            mass_film_kg_m2s: 0.042,
            source: "Illustrative prescribed boundary for conservation verification".into(),
        });
        let wet = rate(&p, &provider, &IdealMoistAir, None).unwrap();
        let water = wet.airside_condensation.unwrap();
        assert!(water.transfer.condensate_kg_s > 0.0);
        assert!(wet.heat_to_air_w < dry.heat_to_air_w);
        assert!(wet.energy_residual_w.abs() < 1e-5);
        assert!(wet.momentum_residual_pa.abs() < 1e-3);
        assert!(water.moisture_residual_kg_s.abs() < 1e-12);
        assert!(wet.air_pressure_loss_pa.is_none());
    }
}

#[test]
fn analytical_square_and_parallel_plate_limits_use_darcy_and_uniform_wall_temperature() {
    let square = RectangularLaminar::uniform_wall_temperature(1.0).unwrap();
    // Compare the published polynomial fits with the square-duct reference values.
    assert!((square.nusselt - 2.976).abs() < 0.0031);
    assert!((square.darcy_poiseuille - 56.91).abs() < 0.02);
    let plates = RectangularLaminar::uniform_wall_temperature(1e-9).unwrap();
    assert!((plates.nusselt - 7.541).abs() < 1e-6);
    assert!((plates.darcy_poiseuille - 96.0).abs() < 1e-6);
    assert!(RectangularLaminar::uniform_wall_temperature(f64::NAN).is_err());
}

// Constant properties are used only for this analytical limiting case.
struct ConstantWater;
impl FluidProperties for ConstantWater {
    fn provider_id(&self) -> FluidBackend {
        FluidBackend::WaterTable
    }
    fn version(&self) -> &str {
        "analytical water"
    }
    fn flash(&self, _: &str, input: FluidInput) -> Result<FluidState> {
        let (p, t, h) = match input {
            FluidInput::Pt {
                pressure_pa,
                temperature_k,
            } => (pressure_pa, temperature_k, 4180.0 * temperature_k.celsius()),
            FluidInput::Ph {
                pressure_pa,
                enthalpy_j_kg,
            } => (
                pressure_pa,
                TemperatureK::from_celsius(enthalpy_j_kg.0 / 4180.0),
                enthalpy_j_kg.0,
            ),
            _ => panic!("analytical P–T/P–H states only"),
        };
        Ok(FluidState {
            pressure_pa: p,
            temperature_k: t,
            enthalpy_j_kg: EnthalpyJKg(h),
            entropy_j_kgk: 0.0,
            density_kg_m3: 1000.0,
            phase: Phase::Liquid,
            molar_quality: None,
            transport: Some(Transport {
                viscosity_pa_s: 0.001,
                conductivity_w_mk: 0.6,
                cp_j_kgk: 4180.0,
            }),
        })
    }
}

#[test]
fn analytical_isothermal_passes_match_rectangular_stokes_series_with_entry_losses() {
    let mut project = Project::illustrative_microchannel();
    project.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(300_000.0),
        temperature_k: project.air.dry_bulb_k,
    };
    let result = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
    assert!(result.heat_to_air_w.abs() < 1e-9);
    let core = project.microchannel.as_ref().unwrap();
    let tube = &core.tube;
    let (w, h) = (tube.port_width_m.0, tube.port_height_m.0);
    let correction = 1.0
        - 192.0 * h / (PI.powi(5) * w)
            * (1..=2001)
                .step_by(2)
                .map(|n| {
                    let n = f64::from(n);
                    (n * PI * w / (2.0 * h)).tanh() / n.powi(5)
                })
                .sum::<f64>();
    let area = w * h * f64::from(tube.ports);
    let linear = 12.0 * 0.001 * tube.length_m.0 / (1000.0 * area * h.powi(2) * correction);
    let total = project.fluid.mass_flow_kg_s.0;
    let mut total_drop = 0.0;
    for (inputs, pass) in core.passes.iter().zip(&result.microchannel.unwrap().passes) {
        let flow = |drop: f64, k: f64| {
            let b = k / (2000.0 * area.powi(2));
            if b == 0.0 {
                drop / linear
            } else {
                ((linear * linear + 4.0 * b * drop).sqrt() - linear) / (2.0 * b)
            }
        };
        let (mut lo, mut hi) = (0.0, 100_000.0);
        for _ in 0..70 {
            let mid = 0.5 * (lo + hi);
            if inputs
                .tubes
                .iter()
                .map(|t| flow(mid, t.entry_loss_k))
                .sum::<f64>()
                > total
            {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let drop = (lo + hi) * 0.5;
        total_drop += drop;
        for (tube, branch) in inputs.tubes.iter().zip(&pass.tubes) {
            assert!((branch.mass_flow_kg_s / flow(drop, tube.entry_loss_k) - 1.0).abs() < 0.001);
        }
    }
    // The published polynomial approximates the exact rectangular series.
    assert!((result.total_fluid_pressure_loss_pa / total_drop - 1.0).abs() < 0.001);
}

#[test]
fn illustrative_multipass_water_balances_each_pass_and_reverses_the_second_pass() {
    let project = Project::illustrative_microchannel();
    let r = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let RatedGeometry::Microchannel(d) = r.geometry else {
        panic!("flat geometry expected");
    };
    assert_eq!(r.segments.len(), 192);
    assert_eq!(d.tube_count, 12);
    let passes = &r.microchannel.as_ref().unwrap().passes;
    assert_eq!((passes[0].tubes.len(), passes[1].tubes.len()), (7, 5));
    assert!(!passes[0].reverse_axial && passes[1].reverse_axial);
    assert_eq!(
        passes[1].fluid_in.pressure_pa,
        passes[0].mixed_out.pressure_pa
    );
    assert_eq!(
        passes[1].fluid_in.enthalpy_j_kg,
        passes[0].mixed_out.enthalpy_j_kg
    );
    for pass in passes {
        assert!(pass.outlet_pressure_spread_pa < 2e-4);
        assert!(pass.mass_residual_kg_s.abs() < 1e-13);
        assert!(pass.flow_coefficient_of_variation > 0.05);
        assert!(pass.tubes[1].mass_flow_kg_s < pass.tubes[0].mass_flow_kg_s);
        assert_eq!(pass.tubes[2].mass_flow_kg_s, pass.tubes[0].mass_flow_kg_s);
    }
    assert_eq!(
        r.segments
            .iter()
            .find(|s| s.position == 7)
            .unwrap()
            .axial_index,
        15
    );
    assert!(r.energy_residual_w.abs() < 1e-8);
    assert!(r.momentum_residual_pa.abs() < 2e-4);
    assert_eq!(
        r.air_in.humidity_ratio_kg_kgda,
        r.air_out.humidity_ratio_kg_kgda
    );
    assert!(r.air_pressure_loss_pa.is_none());
}

#[test]
fn analytical_distributed_headers_match_two_tube_laminar_pressure_balance() {
    let mut project = Project::illustrative_microchannel();
    let inlet_pa = 300_000.0;
    let mass = 0.004;
    project.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(inlet_pa),
        temperature_k: project.air.dry_bulb_k,
    };
    project.fluid.mass_flow_kg_s = MassFlowKgS(mass);
    let core = project.microchannel.as_mut().unwrap();
    core.generate_passes(2, 1).unwrap();
    let mut headers = DistributedHeaders::illustrative();
    headers.supply.run_loss_k = 0.13;
    headers.collector.run_loss_k = 0.20;
    core.distributed_headers = Some(headers);
    core.passes[0].tubes[0].entry_loss_k = 0.0;
    core.passes[0].tubes[1].entry_loss_k = 5.0;
    // Placement, rather than file order, sets the upstream and downstream stations.
    core.passes[0].tubes.reverse();
    let pitch = core.transverse_pitch_m.0;
    let tube = &core.tube;
    let (w, h) = (tube.port_width_m.0, tube.port_height_m.0);
    let section = w * h * f64::from(tube.ports);
    let series = (1..=2001)
        .step_by(2)
        .map(|n| {
            let n = f64::from(n);
            (n * PI * w / (2.0 * h)).tanh() / n.powi(5)
        })
        .sum::<f64>();
    let resistance = 12e-6 * tube.length_m.0
        / (section * h.powi(2) * (1.0 - 192.0 * h * series / (PI.powi(5) * w)));

    // Independent circular Hagen–Poiseuille and Bernoulli expressions.
    let ds = headers.supply.inside_diameter_m.0;
    let dc = headers.collector.inside_diameter_m.0;
    let dynamic =
        |flow: f64, diameter: f64| 8.0 * flow.powi(2) / (1000.0 * PI.powi(2) * diameter.powi(4));
    let straight = |flow, diameter: f64| 128e-6 * pitch * flow / (PI * diameter.powi(4));
    let supply = |m2| straight(m2, ds) + dynamic(m2, ds) - 0.87 * dynamic(mass, ds);
    let collector = |m1| straight(m1, dc) + 1.20 * dynamic(mass, dc) - dynamic(m1, dc);
    for layout in [HeaderLayout::OppositeEnd, HeaderLayout::SameEnd] {
        project.microchannel.as_mut().unwrap().distributed_headers =
            Some(DistributedHeaders { layout, ..headers });
        let collector_loss = |m1| match layout {
            HeaderLayout::OppositeEnd => [collector(m1), 0.0],
            HeaderLayout::SameEnd => [0.0, collector(mass - m1)],
        };
        let drop_1 = |m1| resistance * m1 + collector_loss(m1)[0];
        let drop_2 = |m1| {
            let m2 = mass - m1;
            supply(m2)
                + resistance * m2
                + 5.0 / 2000.0 * (m2 / section).powi(2)
                + collector_loss(m1)[1]
        };
        let (mut lo, mut hi) = (0.0, mass);
        for _ in 0..56 {
            let m1 = (lo + hi) / 2.0;
            if drop_1(m1) < drop_2(m1) {
                lo = m1;
            } else {
                hi = m1;
            }
        }
        let reference_m1 = (lo + hi) / 2.0;
        let rating = rate(&project, &ConstantWater, &IdealMoistAir, None).unwrap();
        let pass = &rating.microchannel.as_ref().unwrap().passes[0];
        let rail = pass.distributed_headers.as_ref().unwrap();
        assert_eq!(rail.layout, layout);
        let [first, second] = rail.stations.as_slice() else {
            panic!("two stations expected")
        };
        let [m1, m2] = [pass.tubes[0].mass_flow_kg_s, pass.tubes[1].mass_flow_kg_s];
        let [c1, c2] = collector_loss(m1);
        assert_eq!((first.position, second.position), (0, 1));
        assert!(pass.outlet_pressure_spread_pa < 2e-4);
        assert!((m1 + m2 - mass).abs() < 1e-14);
        assert!(
            (m1 - reference_m1).abs() < 1e-7,
            "{layout:?} tube 1 flow {m1:.12} kg/s, exact-duct reference {reference_m1:.12} kg/s"
        );
        // The rectangular-port polynomial approximates the exact duct series.
        assert!((rating.total_fluid_pressure_loss_pa / drop_1(reference_m1) - 1.0).abs() < 0.001);
        assert_eq!(first.supply_absolute_pa, inlet_pa);
        assert!((first.supply_to_next.unwrap().total() - supply(m2)).abs() < 1e-12);
        assert!((second.supply_absolute_pa - (inlet_pa - supply(m2))).abs() < 1e-9);
        let discharge = pass.mixed_out.pressure_pa.0;
        assert!((first.collector_absolute_pa - (discharge + c1)).abs() < 1e-9);
        assert!((second.collector_absolute_pa - (discharge + c2)).abs() < 1e-9);
        assert!(first.collector_to_previous.is_none() && second.collector_to_next.is_none());
        match layout {
            HeaderLayout::OppositeEnd => {
                assert!(second.collector_to_previous.is_none());
                assert!((first.collector_to_next.unwrap().total() - c1).abs() < 1e-12);
                assert_eq!(first.collector_outgoing_kg_s, m1);
                assert!((second.collector_outgoing_kg_s - mass).abs() < 1e-14);
            }
            HeaderLayout::SameEnd => {
                assert!(first.collector_to_next.is_none());
                assert!((second.collector_to_previous.unwrap().total() - c2).abs() < 1e-12);
                assert_eq!(second.collector_outgoing_kg_s, m2);
                assert!((first.collector_outgoing_kg_s - mass).abs() < 1e-14);
            }
        }
        let header_loss = (m1 * c1 + m2 * (supply(m2) + c2)) / mass;
        assert!((rail.equivalent_header_pressure.total() - header_loss).abs() < 1e-10);
        assert!(rating.heat_to_air_w.abs() < 1e-9);
        assert!(rating.momentum_residual_pa.abs() < 1e-4);
    }
}

#[test]
fn illustrative_pass_regeneration_keeps_retained_tube_entry_losses() {
    let mut project = Project::illustrative_same_end_headers();
    let core = project.microchannel.as_mut().unwrap();
    core.passes[0].tubes.reverse();
    for branch in &mut core.passes[0].tubes {
        branch.entry_loss_k = f64::from(branch.position) + 0.5;
    }
    assert!(core.generate_passes(13, 2).is_err());
    assert_eq!(core.passes[0].tubes[0].entry_loss_k, 11.5);
    core.generate_passes(13, 1).unwrap();
    let tubes = &core.passes[0].tubes;
    for branch in &tubes[..12] {
        assert_eq!(branch.entry_loss_k, f64::from(branch.position) + 0.5);
    }
    assert_eq!(tubes[12].entry_loss_k, 0.0);
    assert_eq!(
        core.distributed_headers.unwrap().layout,
        HeaderLayout::SameEnd
    );
}

#[test]
fn illustrative_distributed_headers_close_mass_and_momentum_and_reject_invalid_inputs() {
    let mut project = Project::illustrative_distributed_headers();
    let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let pass = &rating.microchannel.as_ref().unwrap().passes[0];
    let stations = &pass.distributed_headers.as_ref().unwrap().stations;
    assert!(rating.heat_to_air_w > 0.0 && rating.air_pressure_loss_pa.unwrap() > 0.0);
    assert!(rating.energy_residual_w.abs() < 1e-7 && rating.momentum_residual_pa.abs() < 1e-4);
    assert!(pass.flow_coefficient_of_variation > 0.01);
    assert!(pass.outlet_pressure_spread_pa < 2e-4);
    assert_eq!(stations.len(), pass.tubes.len());
    for ((station, tube), next) in stations
        .iter()
        .zip(&pass.tubes)
        .zip(stations.iter().skip(1))
    {
        assert!(
            (station.supply_incoming_kg_s - tube.mass_flow_kg_s - next.supply_incoming_kg_s).abs()
                < 1e-14
        );
        assert!(
            (next.collector_outgoing_kg_s
                - station.collector_outgoing_kg_s
                - pass.tubes[next.position as usize].mass_flow_kg_s)
                .abs()
                < 1e-14
        );
        assert!(
            (station.collector_absolute_pa - tube.fluid_out.pressure_pa.0).abs()
                < pass.outlet_pressure_spread_pa + 1e-9
        );
    }
    let core = project.microchannel.as_mut().unwrap();
    assert!(core.generate_passes(12, 2).is_err());
    assert_eq!(core.passes.len(), 1);
    assert!(core.generate_passes(1, 1).is_err());
    core.distributed_headers
        .as_mut()
        .unwrap()
        .supply
        .inside_diameter_m = LengthM(f64::NAN);
    assert!(core.derive().is_err());
    core.distributed_headers
        .as_mut()
        .unwrap()
        .supply
        .inside_diameter_m = LengthM(0.001);
    assert!(matches!(rate(&project, &WaterTable, &IdealMoistAir, None),
        Err(Error::Unsupported(message)) if message.contains("header speed")));
}

#[test]
fn illustrative_pure_r134a_stays_subcooled_through_both_passes() {
    let mut p = Project::illustrative_microchannel();
    p.fluid.name = "R134a".into();
    p.fluid.backend = FluidBackend::R134aCondenserTable;
    p.fluid.mass_flow_kg_s = MassFlowKgS(0.0045);
    p.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(1_050_000.0),
        temperature_k: TemperatureK(306.15),
    };
    let r = rate(&p, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    assert!(r.heat_to_air_w > 50.0);
    assert!(
        r.segments
            .iter()
            .all(|s| s.fluid_out.phase == Phase::Liquid)
    );
    assert!(r.energy_residual_w.abs() < 1e-8);
    p.fluid.state = FluidInput::Pt {
        pressure_pa: PressurePa(1_050_000.0),
        temperature_k: TemperatureK(330.15),
    };
    assert!(
        matches!(rate(&p, &R134aCondenserTable, &IdealMoistAir, None), Err(Error::Unsupported(message)) if message.contains("subcooled"))
    );
}

#[test]
fn illustrative_subcooled_r32_and_r410a_in_microchannel_ports() {
    for fluid in [CondenserFluid::R32, CondenserFluid::R410a] {
        let mut p = Project::illustrative_microchannel();
        p.fluid.name = fluid.name().into();
        p.fluid.backend = fluid.table_backend();
        p.fluid.mass_flow_kg_s = MassFlowKgS(0.004);
        p.fluid.state = FluidInput::Pt {
            pressure_pa: PressurePa(2_800_000.0),
            temperature_k: TemperatureK(308.15),
        };
        let providers = providers_for(&p, None).unwrap();
        let rating = rate(&p, providers.fluid.as_ref(), providers.air.as_ref(), None).unwrap();
        assert!(rating.heat_to_air_w > 0.0);
        assert!(rating.energy_residual_w.abs() < 1e-8);
        assert!(
            rating
                .segments
                .iter()
                .all(|s| s.fluid_out.phase == Phase::Liquid)
        );
    }
}

#[test]
fn analytical_plain_and_corrugated_intertube_fins_match_area_and_rate_with_prescribed_film() {
    for profile in [WebFinProfile::Plain, WebFinProfile::Corrugated] {
        let mut p = Project::illustrative_microchannel();
        let fin_material = Project::illustrative_louvered_microchannel()
            .microchannel
            .unwrap()
            .louver_fin
            .unwrap()
            .material;
        let core = p.microchannel.as_mut().unwrap();
        let pitch = 0.002;
        let thickness = 0.0001;
        core.web_fin = Some(WebFin {
            profile,
            pitch_m: LengthM(pitch),
            thickness_m: LengthM(thickness),
            material: fin_material.clone(),
        });
        let gap = core.transverse_pitch_m.0 - core.tube.height_m.0;
        let web = if profile == WebFinProfile::Plain {
            gap
        } else {
            (gap * gap + pitch * pitch).sqrt()
        };
        let count = f64::from(core.tube_count - 1) * core.tube.length_m.0 / pitch;
        let fin_area = 2.0 * count * web * core.tube.width_m.0;
        let open_area =
            f64::from(core.tube_count - 1) * core.tube.length_m.0 * gap - count * web * thickness;
        let m_l = web / 2.0
            * (2.0 * p.setup.air_film_w_m2k / (fin_material.conductivity_w_mk * thickness)).sqrt();
        let r = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
        let RatedGeometry::Microchannel(geometry) = r.geometry else {
            panic!("expected microchannel geometry");
        };
        assert!((geometry.web_fin.unwrap().wetted_fin_area_m2 - fin_area).abs() < 1e-12);
        assert!((geometry.free_area_m2 - open_area).abs() < 1e-12);
        assert!((r.segments[0].fin_efficiency - m_l.tanh() / m_l).abs() < 1e-12);
        assert!(r.heat_to_air_w > 0.0 && r.energy_residual_w.abs() < 1e-7);
        assert!(r.air_pressure_loss_pa.is_none());
    }
}

#[test]
fn illustrative_louvered_microchannel_matches_geometry_factors_and_face_balances() {
    let mut p = Project::illustrative_louvered_microchannel();
    let fin = p
        .microchannel
        .as_mut()
        .unwrap()
        .louver_fin
        .as_mut()
        .unwrap();
    fin.contraction_loss_k = 0.3;
    fin.expansion_loss_k = 0.2;
    let r = rate(&p, &WaterTable, &IdealMoistAir, None).unwrap();
    let RatedGeometry::Microchannel(d) = r.geometry else {
        panic!("expected a flat core");
    };
    let a = r.louver_airside_performance.unwrap();
    let n_gaps = 11.0;
    let expected_face = n_gaps * 0.00815 + 12.0 * 0.002;
    let projected_block = 0.0001 * (0.00815_f64.hypot(0.0012) - 0.0064)
        + 0.0064 * 0.0017 * 23.0_f64.to_radians().sin();
    let free = n_gaps * (0.00815 - projected_block / 0.0012);
    assert!((d.frontal_area_m2 - expected_face).abs() < 1e-14);
    assert!((d.free_area_m2 - free).abs() < 1e-14);

    let w = r.air_in.humidity_ratio_kg_kgda;
    let transport = IdealMoistAir.transport(r.air_in).unwrap();
    let g = p.air.dry_air_mass_flow_kg_s.0 * (1.0 + w) / free;
    let re = g * 0.0017 / transport.viscosity_pa_s;
    let [angle, fp, h, fd, ll, tp, t] = [
        23.0_f64 / 90.0,
        1.2 / 1.7,
        8.15 / 1.7,
        20.0 / 1.7,
        6.4 / 1.7,
        10.15 / 1.7,
        0.1 / 1.7,
    ]
    .map(f64::ln);
    let j = (-0.487 * re.ln() + 0.257 * angle - 0.13 * fp - 0.29 * h - 0.235 * fd + 0.68 * ll
        - 0.279 * tp
        - 0.05 * t)
        .exp();
    let f =
        (-0.781 * re.ln() + 0.444 * angle - 1.682 * fp - 1.22 * h + 0.818 * fd + 1.97 * ll).exp();
    assert!((re - a.reynolds_louver).abs() < 1e-10);
    assert!((j - a.colburn_j).abs() < 1e-13);
    assert!((f - a.surface_friction_factor).abs() < 1e-13);
    let v_in = r.air_in.volume_m3_kgda / (1.0 + w);
    let v_out = r.air_out.volume_m3_kgda / (1.0 + w);
    let loss = g.powi(2) / 2.0
        * (f * d.active_external_area_m2 / free * (v_in + v_out) / 2.0
            + (1.0 + (free / expected_face).powi(2)) * (v_out - v_in)
            + 0.3 * v_in
            + 0.2 * v_out);
    assert!((loss - r.air_pressure_loss_pa.unwrap()).abs() < 1e-8);
    assert!((loss - r.air_in.pressure_pa.0 + r.air_out.pressure_pa.0).abs() < 1e-8);
    assert_eq!(r.air_out.humidity_ratio_kg_kgda, w);
    for s in &r.segments {
        let share = if s.position == 0 || s.position == 11 {
            0.5
        } else {
            1.0
        };
        let air_mass = p.air.dry_air_mass_flow_kg_s.0 * share / (n_gaps * 16.0);
        let heat = air_mass * (s.air_out.enthalpy_j_kgda - r.air_in.enthalpy_j_kgda);
        assert!((heat - s.heat_to_air_w).abs() < 1e-7);
        assert_eq!(s.fin_efficiency, a.fin_efficiency);
    }
    assert!(r.energy_residual_w.abs() < 1e-8);
    assert!(r.momentum_residual_pa.abs() < 1e-4);
}

#[test]
fn illustrative_louver_model_rejects_wrong_geometry_or_flow() {
    let p = Project::illustrative_louvered_microchannel();
    let solve = |p: &Project| rate(p, &WaterTable, &IdealMoistAir, None);
    let mut prescribed = p.clone();
    prescribed.setup.airside_model = AirsideModel::Prescribed;
    let with_supplied_film = solve(&prescribed).unwrap();
    assert!(with_supplied_film.air_pressure_loss_pa.is_none());
    assert!(with_supplied_film.energy_residual_w.abs() < 1e-7);
    let mut invalid = p.clone();
    invalid.microchannel.as_mut().unwrap().louver_fin = None;
    assert!(
        matches!(solve(&invalid), Err(Error::Unsupported(s)) if s.contains("matching louver model"))
    );
    let mut invalid = p.clone();
    invalid.air.dry_air_mass_flow_kg_s = MassFlowKgS(0.001);
    assert!(matches!(solve(&invalid), Err(Error::Unsupported(s)) if s.contains("Reynolds number")));
    let mut invalid = p;
    invalid
        .microchannel
        .as_mut()
        .unwrap()
        .louver_fin
        .as_mut()
        .unwrap()
        .angle_deg = 28.0;
    assert!(matches!(solve(&invalid), Err(Error::Unsupported(s)) if s.contains("20 mm family")));
}

#[test]
fn illustrative_rejects_unassigned_and_duplicate_tubes_and_out_of_envelope_transport() {
    let mut p = Project::illustrative_microchannel();
    let original = p.microchannel.clone().unwrap();
    p.microchannel.as_mut().unwrap().passes[0].tubes.pop();
    assert!(matches!(p.validate_run(), Err(Error::Input(s)) if s.contains("exactly once")));
    p.microchannel = Some(original.clone());
    p.microchannel.as_mut().unwrap().passes[1].tubes[0].position = 0;
    assert!(matches!(p.validate_run(), Err(Error::Input(s)) if s.contains("duplicate")));
    p.microchannel = Some(original);
    p.fluid.mass_flow_kg_s = MassFlowKgS(0.06);
    assert!(
        matches!(rate(&p, &WaterTable, &IdealMoistAir, None), Err(Error::Unsupported(s)) if s.contains("rectangular-port envelope"))
    );
    p.setup.segments_per_leg = u32::MAX;
    assert!(
        matches!(rate(&p, &WaterTable, &IdealMoistAir, None), Err(Error::Input(s)) if s.contains("result budget"))
    );
}
