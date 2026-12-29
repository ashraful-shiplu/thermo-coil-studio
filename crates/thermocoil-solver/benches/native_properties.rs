use std::{hint::black_box, path::Path, time::Instant};

use thermocoil_core::model::{AirBackend, AirProperties, FluidBackend, Project};
use thermocoil_properties::{CoolProp, WaterTable};
use thermocoil_solver::rate;

fn measure<T>(label: &str, samples: usize, run: impl Fn() -> T) {
    black_box(run());
    let mut elapsed: Vec<_> = (0..samples)
        .map(|_| {
            let start = Instant::now();
            black_box(run());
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
}

fn main() {
    let Some(path) = std::env::var_os("THERMOCOIL_COOLPROP") else {
        eprintln!("Native benchmark skipped. Set THERMOCOIL_COOLPROP to the standalone library.");
        return;
    };
    let native = CoolProp::open(Path::new(&path)).unwrap();
    let mut hot_water = Project::illustrative();
    hot_water.fluid.backend = FluidBackend::CoolProp;
    hot_water.air.backend = AirBackend::CoolProp;
    hot_water.setup.segments_per_leg = 4;
    let inlet = native
        .at_temperature(
            hot_water.air.pressure_pa,
            hot_water.air.dry_bulb_k,
            hot_water.air.humidity,
        )
        .unwrap();
    measure("128 CoolProp dry-air-basis P–H–W flashes", 15, || {
        for i in 0..128 {
            black_box(
                native
                    .at_enthalpy(
                        inlet.pressure_pa,
                        black_box(inlet.enthalpy_j_kgda + f64::from(i) * 40.0),
                        inlet.humidity_ratio_kg_kgda,
                    )
                    .unwrap(),
            );
        }
    });
    measure(
        "Illustrative hot-water rating with CoolProp on both sides",
        7,
        || rate(black_box(&hot_water), &native, &native, None).unwrap(),
    );

    let mut fan: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-fan-system.thermocoil.json"
    ))
    .unwrap();
    fan.air.backend = AirBackend::CoolProp;
    fan.setup.segments_per_leg = 4;
    measure("Illustrative dry fan rating with CoolProp air", 7, || {
        rate(black_box(&fan), &WaterTable, &native, None).unwrap()
    });
}
