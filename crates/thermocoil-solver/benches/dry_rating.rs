use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use thermocoil_core::{
    correlation::condensing_port::PortWallBoundary,
    model::{CondenserFluid, FluidProperties, Project},
    units::PressurePa,
};
use thermocoil_properties::{
    ExtendedCondenserTable, IdealMoistAir, R134aCondenserTable, R134aEvaporatorTable,
    R134aSaturationTable, WaterTable, providers_for,
};
use thermocoil_solver::{
    CondenserFrictionInput, PortCondensationInput, PortCondensationOptions, PortSectionInput,
    condenser_friction, port_condensation, port_condensation_with_options,
    port_condensation_with_wall, port_section, rate,
    validation::port::{PortComparisonOptions, PortDataset, compare_port_sections_with_options},
};

fn benchmarks(criterion: &mut Criterion) {
    let campaign: PortDataset = serde_json::from_str(include_str!(
        "../../../examples/validation/port-condensation/analytical-multiport-campaign.json"
    ))
    .unwrap();
    for (name, compare_jige_friction) in [
        ("matched_port_campaign_two_tests_256_cells", false),
        ("matched_port_campaign_paired_friction_512_cells", true),
    ] {
        criterion.bench_function(name, |b| {
            b.iter(|| {
                compare_port_sections_with_options(
                    black_box(&campaign),
                    |fluid| match fluid {
                        CondenserFluid::R32 => &ExtendedCondenserTable::R32,
                        CondenserFluid::R410a => &ExtendedCondenserTable::R410A,
                        CondenserFluid::R134a => {
                            unreachable!("the analytical campaign covers R32 and R410A")
                        }
                    },
                    black_box(PortComparisonOptions {
                        compare_jige_friction,
                    }),
                )
                .unwrap()
            });
        });
    }
    for (fluid, provider) in [
        (CondenserFluid::R32, ExtendedCondenserTable::R32),
        (CondenserFluid::R410a, ExtendedCondenserTable::R410A),
    ] {
        let point = PortCondensationInput {
            fluid,
            pressure_pa_absolute: PressurePa(2_450_000.0),
            vapor_mass_quality: 0.62,
            mass_flux_kg_m2s: 300.0,
            hydraulic_diameter_m: 0.00085,
            aspect_ratio: 0.75,
            roughness_m: 0.0,
        };
        criterion.bench_function(&format!("port_condensation_{}", fluid.name()), |b| {
            b.iter(|| port_condensation(black_box(point), &provider).unwrap());
        });
        criterion.bench_function(&format!("port_jige_friction_{}", fluid.name()), |b| {
            b.iter(|| {
                port_condensation_with_options(
                    black_box(point),
                    &provider,
                    black_box(PortCondensationOptions {
                        compare_jige_friction: true,
                        ..PortCondensationOptions::default()
                    }),
                )
                .unwrap()
            });
        });
        for (condition, boundary) in [
            ("wall_delta", PortWallBoundary::WallSubcoolingK(3.0)),
            ("heat_flux", PortWallBoundary::InternalHeatFluxWM2(12_000.0)),
        ] {
            criterion.bench_function(&format!("port_film_{condition}_{}", fluid.name()), |b| {
                b.iter(|| {
                    port_condensation_with_wall(black_box(point), &provider, black_box(boundary))
                        .unwrap()
                });
            });
        }
        for cells in [32, 128] {
            let section = PortSectionInput {
                inlet: point,
                length_m: 0.2,
                cells,
                internal_heat_flux_w_m2: 8000.0,
                include_jige_koyama_film: true,
            };
            criterion.bench_function(&format!("port_section_{}_{cells}", fluid.name()), |b| {
                b.iter(|| port_section(black_box(section), &provider).unwrap());
            });
        }
    }
    for (fluid, input) in [
        (
            "r32",
            include_str!("../../../examples/r32-full-microchannel-condenser.thermocoil.json"),
        ),
        (
            "r410a",
            include_str!("../../../examples/r410a-full-microchannel-condenser.thermocoil.json"),
        ),
    ] {
        let project: Project = serde_json::from_str(input).unwrap();
        let providers = providers_for(&project, None).unwrap();
        criterion.bench_function(&format!("microchannel_condenser_{fluid}_4x48"), |b| {
            b.iter(|| {
                rate(
                    black_box(&project),
                    providers.fluid.as_ref(),
                    providers.air.as_ref(),
                    None,
                )
                .unwrap()
            });
        });
    }
    let project = Project::illustrative();
    let microchannel = Project::illustrative_microchannel();
    criterion.bench_function("microchannel_two_pass_12x16", |b| {
        b.iter(|| rate(black_box(&microchannel), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    let louvered = Project::illustrative_louvered_microchannel();
    criterion.bench_function("microchannel_louvered_two_pass_12x16", |b| {
        b.iter(|| rate(black_box(&louvered), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    let distributed = Project::illustrative_distributed_headers();
    criterion.bench_function("microchannel_distributed_one_pass_12x16", |b| {
        b.iter(|| rate(black_box(&distributed), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    let same_end = Project::illustrative_same_end_headers();
    criterion.bench_function("microchannel_distributed_same_end_12x16", |b| {
        b.iter(|| rate(black_box(&same_end), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    let network = Project::illustrative_balanced_circuits();
    criterion.bench_function("balanced_circuits_face_map_24x16", |b| {
        b.iter(|| rate(black_box(&network), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    criterion.bench_function("water_table_pt", |b| {
        b.iter(|| {
            WaterTable
                .flash(black_box("Water"), black_box(project.fluid.state))
                .unwrap()
        });
    });
    criterion.bench_function("dry_round_24x16", |b| {
        b.iter(|| rate(black_box(&project), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    let herringbone_water = Project::illustrative_herringbone_airside(None);
    criterion.bench_function("herringbone_water_24x16", |b| {
        b.iter(|| {
            rate(
                black_box(&herringbone_water),
                &WaterTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    let condensing = Project::illustrative_condensation();
    criterion.bench_function("r134a_condensing_24x16", |b| {
        b.iter(|| {
            rate(
                black_box(&condensing),
                &R134aSaturationTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    let condenser = Project::illustrative_condenser();
    criterion.bench_function("r134a_condenser_24x16", |b| {
        b.iter(|| {
            rate(
                black_box(&condenser),
                &R134aCondenserTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    for (name, fluid, predicted_airside) in [
        ("r32_condenser_24x16", CondenserFluid::R32, false),
        ("r410a_condenser_24x16", CondenserFluid::R410a, false),
        ("r32_wang_dry_condenser_24x16", CondenserFluid::R32, true),
        (
            "r410a_wang_dry_condenser_24x16",
            CondenserFluid::R410a,
            true,
        ),
    ] {
        let project = if predicted_airside {
            Project::illustrative_predicted_condenser(fluid)
        } else {
            Project::illustrative_refrigerant_condenser(fluid)
        };
        let providers = providers_for(&project, None).unwrap();
        criterion.bench_function(name, |b| {
            b.iter(|| {
                rate(
                    black_box(&project),
                    providers.fluid.as_ref(),
                    providers.air.as_ref(),
                    None,
                )
                .unwrap()
            });
        });
    }
    let low_flow_condenser = Project::illustrative_low_flow_condenser();
    for (name, fluid) in [
        ("herringbone_r32_24x16", CondenserFluid::R32),
        ("herringbone_r410a_24x16", CondenserFluid::R410a),
    ] {
        let project = Project::illustrative_herringbone_airside(Some(fluid));
        let providers = providers_for(&project, None).unwrap();
        criterion.bench_function(name, |b| {
            b.iter(|| {
                rate(
                    black_box(&project),
                    providers.fluid.as_ref(),
                    providers.air.as_ref(),
                    None,
                )
                .unwrap()
            });
        });
    }
    let friction_input = CondenserFrictionInput {
        fluid: CondenserFluid::R134a,
        pressure_pa_absolute: PressurePa(1_052_000.0),
        vapor_mass_quality: 0.50,
        mass_flux_kg_m2s: 75.0,
        inside_diameter_m: 0.00838,
        roughness_m: 0.0,
        length_m: 1.71,
    };
    criterion.bench_function("r134a_condenser_friction_probe", |b| {
        b.iter(|| condenser_friction(black_box(friction_input), &R134aCondenserTable).unwrap());
    });
    criterion.bench_function("r134a_low_flow_condenser_4x16", |b| {
        b.iter(|| {
            rate(
                black_box(&low_flow_condenser),
                &R134aCondenserTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    let stratified_condenser = Project::illustrative_stratified_condenser();
    criterion.bench_function("r134a_stratified_condenser_4x16", |b| {
        b.iter(|| {
            rate(
                black_box(&stratified_condenser),
                &R134aCondenserTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    let evaporator = Project::illustrative_evaporation();
    criterion.bench_function("r134a_evaporation_24x16", |b| {
        b.iter(|| {
            rate(
                black_box(&evaporator),
                &R134aSaturationTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    let complete_evaporator = Project::illustrative_evaporator();
    criterion.bench_function("r134a_evaporator_24x16", |b| {
        b.iter(|| {
            rate(
                black_box(&complete_evaporator),
                &R134aEvaporatorTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    let wet = Project::illustrative_wet_chilled_water();
    criterion.bench_function("wet_chilled_water_24x16", |b| {
        b.iter(|| rate(black_box(&wet), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    let finned = Project::illustrative_wet_plate_fin();
    criterion.bench_function("wet_plate_fin_24x16", |b| {
        b.iter(|| rate(black_box(&finned), &WaterTable, &IdealMoistAir, None).unwrap());
    });
    let predicted_partly_wet = Project::illustrative_partly_wet_airside();
    criterion.bench_function("predicted_partly_wet_plate_fin_24x16", |b| {
        b.iter(|| {
            rate(
                black_box(&predicted_partly_wet),
                &WaterTable,
                &IdealMoistAir,
                None,
            )
            .unwrap()
        });
    });
    for (name, wet) in [
        ("predicted_airside_dry_24x16", false),
        ("predicted_airside_wet_24x16", true),
    ] {
        let project = Project::illustrative_predicted_airside(wet);
        criterion.bench_function(name, |b| {
            b.iter(|| rate(black_box(&project), &WaterTable, &IdealMoistAir, None).unwrap());
        });
    }
}

criterion_group!(benches, benchmarks);
criterion_main!(benches);
