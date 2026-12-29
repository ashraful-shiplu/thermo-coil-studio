use std::{hint::black_box, sync::atomic::AtomicBool, time::Instant};

use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::validation::{Dataset, validate};

fn measure(label: &str, source: &str, case_count: usize, samples: usize) {
    let dataset: Dataset = serde_json::from_str(source).unwrap();
    let stop = AtomicBool::new(false);
    let run = || {
        let report = validate(
            &dataset,
            &[],
            |_| Ok((Box::new(WaterTable), Box::new(IdealMoistAir))),
            &stop,
        )
        .unwrap();
        assert_eq!(report.summary[0].available, case_count);
        black_box(report);
    };
    run();
    let mut elapsed: Vec<_> = (0..samples)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    elapsed.sort_unstable_by(f64::total_cmp);
    println!(
        "{label}: {:.3} ms median ({:.3}–{:.3} ms; {samples} samples)",
        elapsed[samples / 2],
        elapsed[0],
        elapsed[samples - 1],
    );
}

fn main() {
    measure(
        "Saglia dry airside component",
        include_str!("../../../examples/validation/saglia-2018/dry.json"),
        7,
        15,
    );
    measure(
        "Saglia wet coil reconstruction",
        include_str!("../../../examples/validation/saglia-2018/wet.json"),
        4,
        7,
    );
    measure(
        "Taylor dry cross-counterflow reconstruction",
        include_str!("../../../examples/validation/taylor-2004/dry.json"),
        1,
        15,
    );
}
