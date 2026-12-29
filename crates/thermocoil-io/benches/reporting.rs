use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use thermocoil_core::{model::Project, scene::CoilScene};
use thermocoil_io::{write_rating_html, write_rating_workbook};
use thermocoil_properties::{IdealMoistAir, WaterTable};
use thermocoil_solver::rate;

fn reporting(c: &mut Criterion) {
    let mut large = Project::illustrative();
    large.geometry.rows = 227;
    large.geometry.tubes_per_row = 311;
    c.bench_function("scene_70597_tubes_8192_limit", |b| {
        b.iter(|| CoilScene::build(black_box(&large), 8192, 96).unwrap())
    });

    let mut project = Project::illustrative();
    project.setup.segments_per_leg = 512;
    let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let base = std::env::temp_dir().join(format!("thermocoil-report-bench-{}", std::process::id()));
    let xlsx = base.with_extension("xlsx");
    let html = base.with_extension("html");
    c.bench_function("workbook_12288_segments", |b| {
        b.iter(|| write_rating_workbook(black_box(&xlsx), black_box(&rating)).unwrap())
    });
    c.bench_function("engineering_html_12288_segments", |b| {
        b.iter(|| write_rating_html(black_box(&html), black_box(&rating)).unwrap())
    });
    let _ = std::fs::remove_file(xlsx);
    let _ = std::fs::remove_file(html);
}

criterion_group!(benches, reporting);
criterion_main!(benches);
