use std::{hint::black_box, time::Duration};

use criterion::{Criterion, criterion_group, criterion_main};
use thermocoil_core::model::{CondenserFluid, Project};
use thermocoil_properties::{IdealMoistAir, WaterTable, providers_for};
use thermocoil_solver::{rate, validation::Dataset};

fn operating_points(criterion: &mut Criterion) {
    let project: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-fan-system.thermocoil.json"
    ))
    .unwrap();
    let rated = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let mut fixed = project.clone();
    fixed.fan_system = None;
    fixed.air.dry_air_mass_flow_kg_s.0 = rated.dry_air_mass_flow_kg_s();
    let taylor: Dataset = serde_json::from_str(include_str!(
        "../../../examples/validation/taylor-2004/dry.json"
    ))
    .unwrap();
    for (label, input) in [
        ("fan_system_operating_point", &project),
        ("same_coil_at_resolved_fixed_flow", &fixed),
        ("taylor_cross_counterflow_rating", &taylor.cases[0].project),
    ] {
        criterion.bench_function(label, |bench| {
            bench.iter(|| rate(black_box(input), &WaterTable, &IdealMoistAir, None).unwrap());
        });
    }
    for (label, fluid, herringbone) in [
        ("r32_plain_fin_condenser_fan", CondenserFluid::R32, false),
        (
            "r410a_herringbone_condenser_fan",
            CondenserFluid::R410a,
            true,
        ),
    ] {
        let input = Project::illustrative_condenser_fan(fluid, herringbone);
        let props = providers_for(&input, None).unwrap();
        criterion.bench_function(label, |bench| {
            bench.iter(|| {
                rate(
                    black_box(&input),
                    props.fluid.as_ref(),
                    props.air.as_ref(),
                    None,
                )
                .unwrap()
            });
        });
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(20).warm_up_time(Duration::from_secs(1)).measurement_time(Duration::from_secs(5));
    targets = operating_points
}
criterion_main!(benches);
