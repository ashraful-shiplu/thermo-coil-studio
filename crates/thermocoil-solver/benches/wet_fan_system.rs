use std::{hint::black_box, time::Instant};

use thermocoil_core::model::Project;
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::rate;

fn measure(label: &str, input: &Project, samples: usize) -> f64 {
    let warm = rate(input, &WaterTable, &IdealMoistAir, None).unwrap();
    let flow = warm.dry_air_mass_flow_kg_s();
    drop(warm);
    let mut elapsed: Vec<_> = (0..samples)
        .map(|_| {
            let start = Instant::now();
            black_box(rate(black_box(input), &WaterTable, &IdealMoistAir, None).unwrap());
            start.elapsed().as_secs_f64() * 1_000.0
        })
        .collect();
    elapsed.sort_unstable_by(f64::total_cmp);
    println!(
        "{label}: {:.3} ms median ({:.3}–{:.3} ms, {samples} samples)",
        elapsed[samples / 2],
        elapsed[0],
        elapsed[samples - 1]
    );
    flow
}

fn main() {
    let mut input: Project = serde_json::from_str(include_str!(
        "../../../examples/wet-fan-system.thermocoil.json"
    ))
    .unwrap();
    let flow = measure("Illustrative fully wet operating point", &input, 7);
    input.fan_system = None;
    input.air.dry_air_mass_flow_kg_s.0 = flow;
    measure(
        "Same illustrative wet coil at the resolved fixed flow",
        &input,
        15,
    );
}
