use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    sync::atomic::AtomicBool,
};

use thermocoil_core::{
    application::Application,
    cabinet::AirflowGrid,
    circuit::{AirFaceMap, FaceTile},
    geometry::{Arrangement, FinCut},
    model::{Applicability, Project},
    shape::{AirInletSide, CoilShape, ShapePreset},
    units::LengthM,
};
use thermocoil_io::{
    check_output_paths, load_workbook_project, write_rating_html, write_rating_workbook,
    write_study_csv,
};
use thermocoil_properties::{IdealMoistAir, R134aCondenserTable, WaterTable, providers_for};
use thermocoil_solver::{
    SLOW_VAPOR_NOTE,
    postprocess::tube_totals,
    rate,
    selection::{AirFilmMode, configure},
    study::{Axis, Domain, Level, Sampling, Study, StudyControl, StudySpec, Variable},
};
use zip::ZipArchive;

/// The markup of one named worksheet.
fn worksheet(workbook: &Path, name: &str) -> String {
    let mut zip = ZipArchive::new(File::open(workbook).unwrap()).unwrap();
    let mut read = |part: &str| {
        let mut content = String::new();
        zip.by_name(part)
            .unwrap()
            .read_to_string(&mut content)
            .unwrap();
        content
    };
    let sheets = read("xl/workbook.xml");
    let before = sheets.find(&format!("name=\"{name}\"")).unwrap();
    let index = sheets[..before].matches("<sheet ").count();
    read(&format!("xl/worksheets/sheet{index}.xml"))
}

#[test]
fn illustrative_r134a_condensation_reports_name_the_active_correlation() {
    for (project, title) in [
        (
            Project::illustrative_low_flow_condenser(),
            "Shah small-tube condensation at low Froude number",
        ),
        (
            Project::illustrative_stratified_condenser(),
            "Shah horizontal R134a condensation through stratification",
        ),
    ] {
        let rating = rate(&project, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
        let html = std::env::temp_dir().join(format!(
            "thermocoil-{}-{}.html",
            rating.model_version.replace('/', "-"),
            std::process::id()
        ));
        write_rating_html(&html, &rating).unwrap();
        let text = fs::read_to_string(&html).unwrap();
        fs::remove_file(&html).unwrap();
        assert!(text.contains(title));
        assert!(text.contains("Schmidt dry plate-fin efficiency"));
        assert!(!text.contains("Shah horizontal condensation, Regime"));
    }
}

#[test]
fn illustrative_slow_vapor_reports_cite_its_regimes() {
    // 160 kg/(m²·s), and 80 below the least flux of Regime I at the dew point.
    let mut project = Project::illustrative_condenser();
    for (flow, cited) in [(0.008, false), (0.004, true)] {
        project.fluid.mass_flow_kg_s.0 = flow;
        let rating = rate(&project, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
        let file = format!("thermocoil-slow-vapor-{cited}-{}", std::process::id());
        let base = std::env::temp_dir().join(file);
        let (html, workbook) = (base.with_extension("html"), base.with_extension("xlsx"));
        write_rating_html(&html, &rating).unwrap();
        write_rating_workbook(&workbook, &rating).unwrap();
        for text in [
            fs::read_to_string(&html).unwrap(),
            worksheet(&workbook, "Correlations"),
        ] {
            assert!(text.contains("Shah horizontal condensation, Regime II"));
            let title = "Shah horizontal condensation with slow vapor";
            assert_eq!(text.contains(title), cited, "{flow}");
        }
        assert_eq!(rating.warnings.contains(&SLOW_VAPOR_NOTE), cited);
        fs::remove_file(html).unwrap();
        fs::remove_file(workbook).unwrap();
    }
}

#[test]
fn illustrative_flat_coil_report_round_trips_and_writes_typed_sheet_cells() {
    let mut project = Project::illustrative_microchannel();
    project.name = "=<script>\" & legitimate Ω".into();
    let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let base = std::env::temp_dir().join(format!("thermocoil-report-test-{}", std::process::id()));
    let workbook = base.with_extension("xlsx");
    let html = base.with_extension("html");
    write_rating_workbook(&workbook, &rating).unwrap();
    write_rating_html(&html, &rating).unwrap();
    assert_eq!(load_workbook_project(&workbook).unwrap(), project);
    assert!(check_output_paths(Some(&workbook), &[&workbook]).is_err());
    let contents = fs::read_to_string(&html).unwrap();
    assert!(contents.contains("=&lt;script&gt;&quot; &amp; legitimate Ω"));
    assert!(!contents.contains("<script>"));
    assert!(contents.contains("<strong>333.5 W</strong>") && !contents.contains("333.4862"));
    assert!(contents.contains("Solver status: <strong>converged</strong>"));
    assert!(contents.contains("recorded no correlation outside its published range"));
    assert!(!contents.contains("Schmidt dry plate-fin efficiency"));
    let mut zip = ZipArchive::new(File::open(&workbook).unwrap()).unwrap();
    let read = |zip: &mut ZipArchive<File>, name| {
        let mut content = String::new();
        zip.by_name(name)
            .unwrap()
            .read_to_string(&mut content)
            .unwrap();
        content
    };
    let sheets = read(&mut zip, "xl/workbook.xml");
    assert!(sheets.contains("name=\"Segments\"") && !sheets.contains("name=\"Extrapolations\""));
    let summary = read(&mut zip, "xl/worksheets/sheet1.xml");
    assert!(summary.contains("=&lt;script&gt;&quot; &amp; legitimate Ω"));
    assert!(summary.contains("<v>333.486256"));
    assert!(!summary.contains("<f>"));
    let segments = read(&mut zip, "xl/worksheets/sheet9.xml");
    assert_eq!(segments.matches("<row ").count(), 193);
    assert!(segments.contains("rectangular_port_hydraulic_diameter"));
    assert!(segments.contains("microchannel_pass"));
    assert!(!segments.contains("NaN"));
    let total = tube_totals(&rating);
    assert_eq!(total.len(), 12);
    assert!(
        (total.values().map(|t| t.heat_to_air_w).sum::<f64>() - rating.heat_to_air_w).abs() < 1e-8
    );
    drop(zip);
    fs::remove_file(workbook).unwrap();
    fs::remove_file(html).unwrap();
}

#[test]
fn analytical_bent_coil_report_draws_the_plan_to_scale() {
    let report = |project: &Project, name: &str| {
        let rating = rate(project, &WaterTable, &IdealMoistAir, None).unwrap();
        let file = format!("thermocoil-plan-{name}-{}.html", std::process::id());
        let html = std::env::temp_dir().join(file);
        write_rating_html(&html, &rating).unwrap();
        let text = fs::read_to_string(&html).unwrap();
        fs::remove_file(&html).unwrap();
        text
    };
    let mut project = Project::illustrative();
    let flat = report(&project, "flat");
    assert!(!flat.contains("Plan view"));
    assert!(flat.contains("Tube bank Y–Z. Axial length 600.000 mm"));

    let (length, depth) = project.face_extent().unwrap();
    let inner = 0.03;
    for (side, name) in [
        (AirInletSide::Outside, "outside"),
        (AirInletSide::Inside, "inside"),
    ] {
        let shape = CoilShape::preset(ShapePreset::U, length, depth, inner, side);
        let [low, high] = shape.plan_bounds(length, depth);
        project.coil_shape = Some(shape);
        let text = report(&project, name);
        let start = text.find("aria-label=\"Plan view").unwrap();
        let plan = &text[start..start + text[start..].find("</figure>").unwrap()];
        assert!(plan.contains(&format!("Air enters from {name} the bends")));
        assert!(plan.contains(&format!(
            "Overall {:.1} × {:.1} mm",
            1000.0 * (high[0] - low[0]),
            1000.0 * (high[1] - low[1])
        )));
        let mid = inner + 0.5 * depth;
        let straight = (length - std::f64::consts::PI * mid) / 3.0;
        let face = format!(">{:.1} mm</text>", 1000.0 * straight);
        assert_eq!(plan.matches(&face).count(), 3);
        assert_eq!(plan.matches(">R30.0 · 90.0°</text>").count(), 2);
        // Mid-depth, three tube rows, and both faces, each with two arcs.
        let radii: Vec<f64> = plan
            .split('A')
            .skip(1)
            .filter_map(|arc| arc.split(',').next()?.parse().ok())
            .collect();
        assert_eq!(radii.len(), 12);
        let scale = radii[0] / mid;
        let fits = (360.0 / (high[0] - low[0])).min(300.0 / (high[1] - low[1]));
        assert!((scale / fits - 1.0).abs() < 1e-4);
        let pitch = project.geometry.longitudinal_pitch_m.0;
        let (first, inlet) = match side {
            AirInletSide::Outside => (mid + pitch, inner + depth),
            AirInletSide::Inside => (mid - pitch, inner),
        };
        for (index, expected) in [(2, first), (4, mid), (8, 2.0 * mid - inlet), (10, inlet)] {
            assert!((radii[index] / scale - expected).abs() < 1e-5, "{index}");
            assert_eq!(radii[index], radii[index + 1]);
        }
    }
}

/// The numbers of one column of a worksheet, from below its heading.
fn column(sheet: &str, heading: &str) -> Vec<f64> {
    // A row leaves out its empty cells, so the letter of the heading's cell
    // names the column.
    let before = sheet.split_once(&format!(">{heading}<")).unwrap().0;
    let cell = before.rsplit_once("<c r=\"").unwrap().1;
    let letter = cell.split('1').next().unwrap();
    let value = |cell: &str| {
        let after = cell.split_once("<v>").unwrap().1;
        after.split_once("</v>").unwrap().0.parse().unwrap()
    };
    let cells = format!("<c r=\"{letter}");
    sheet.split(&cells).skip(2).map(value).collect()
}

/// A flat water coil of three rows on 480 mm, with the last row cut to 288 mm.
fn coil_with_a_short_last_row() -> Project {
    let mut project = Project::illustrative_predicted_airside(false);
    project.geometry.rows = 3;
    project.geometry.row_lengths_m = Some([0.48, 0.48, 0.288].map(LengthM).to_vec());
    project.resolve_row_lengths().unwrap();
    project
}

#[test]
fn illustrative_reports_list_tube_rows_of_different_length() {
    let project = coil_with_a_short_last_row();
    let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.row_zones.len(), 2);
    let base = std::env::temp_dir().join(format!("thermocoil-rows-{}", std::process::id()));
    let (html, workbook) = (base.with_extension("html"), base.with_extension("xlsx"));
    write_rating_html(&html, &rating).unwrap();
    write_rating_workbook(&workbook, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    let saved = load_workbook_project(&workbook).unwrap();
    let rows = worksheet(&workbook, "Tube Rows");
    let stretches = worksheet(&workbook, "Row Stretches");
    assert_eq!(saved, project);

    assert_eq!(column(&rows, "row"), [1.0, 2.0, 3.0]);
    let lengths = [0.48, 0.48, 0.288];
    assert_eq!(column(&rows, "finned_length_m"), lengths);
    assert_eq!(column(&rows, "end_on_mid_depth_line_m"), lengths);
    let tubes = f64::from(project.geometry.tubes_per_row);
    for (tube, length) in column(&rows, "straight_tube_m").iter().zip(lengths) {
        assert!((tube - tubes * length).abs() < 1e-12);
    }
    assert_eq!(column(&stretches, "from_m"), [0.0, 0.288]);
    assert_eq!(column(&stretches, "to_m"), [0.288, 0.48]);
    let heat = column(&stretches, "heat_to_air_w");
    assert!((heat.iter().sum::<f64>() / rating.heat_to_air_w - 1.0).abs() < 1e-9);
    let velocity = column(&stretches, "face_velocity_m_s");
    assert!(velocity[1] > velocity[0], "{velocity:?}");

    let start = text.find("<h2>Tube rows</h2>").unwrap();
    let section = &text[start..start + text[start..].find("</section>").unwrap()];
    for row in [
        "<th scope=\"row\">3</th><td>288.0</td><td>288.0</td>",
        "<th scope=\"row\">0.0–288.0</th><td>1, 2, 3</td>",
        "<th scope=\"row\">288.0–480.0</th><td>1, 2</td>",
    ] {
        assert!(section.contains(row), "{row} in {section}");
    }
    assert!(text.contains("Plan view to scale") && text.contains("end at different places"));

    // Rows of one length need no list, and rows that end together no stretches.
    let mut project = project;
    for (lengths, listed) in [(None, false), (Some(vec![LengthM(0.48); 3]), true)] {
        project.geometry.row_lengths_m = lengths;
        project.resolve_row_lengths().unwrap();
        let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
        write_rating_html(&html, &rating).unwrap();
        write_rating_workbook(&workbook, &rating).unwrap();
        let text = fs::read_to_string(&html).unwrap();
        assert_eq!(text.contains("<h2>Tube rows</h2>"), listed);
        assert_eq!(text.contains("All rows end at the same place."), listed);
        assert!(!text.contains("Plan view to scale"));
        let mut zip = ZipArchive::new(File::open(&workbook).unwrap()).unwrap();
        let mut sheets = String::new();
        let mut part = zip.by_name("xl/workbook.xml").unwrap();
        part.read_to_string(&mut sheets).unwrap();
        assert_eq!(sheets.contains("name=\"Tube Rows\""), listed);
        assert!(!sheets.contains("name=\"Row Stretches\""));
    }
    fs::remove_file(html).unwrap();
    fs::remove_file(workbook).unwrap();
}

#[test]
fn analytical_report_plan_steps_where_the_rows_end() {
    let project = coil_with_a_short_last_row();
    let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let file = format!("thermocoil-steps-{}.html", std::process::id());
    let html = std::env::temp_dir().join(file);
    write_rating_html(&html, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    fs::remove_file(&html).unwrap();
    let start = text.find("aria-label=\"Plan view").unwrap();
    let plan = &text[start..start + text[start..].find("</figure>").unwrap()];
    // 480 mm fill the 360 units of the drawing, from 100 to 460, and the third
    // row ends at 316. Three rows of 22 mm lie behind the green inlet face.
    let numbers = |path: &str| -> Vec<f64> {
        path.split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter_map(|n| n.parse().ok())
            .collect()
    };
    let path = |stroke: &str| {
        let end = plan.find(stroke).unwrap();
        let from = plan[..end].rfind("d=\"").unwrap();
        numbers(&plan[from + 3..end])
    };
    let inlet = path("\" stroke=\"#087f76\" stroke-width=\"2.5\"");
    let face = inlet[1];
    let row = 0.75 * 22.0;
    let close = |found: &[f64], by_hand: &[f64]| {
        assert_eq!(found.len(), by_hand.len(), "{found:?}");
        for (a, b) in found.iter().zip(by_hand) {
            assert!((a - b).abs() < 2e-3, "{found:?}, by hand {by_hand:?}");
        }
    };
    close(&inlet, &[100.0, face, 460.0, face]);
    let (back, step) = (face - 3.0 * row, face - 2.0 * row);
    close(
        &path("\" stroke=\"#527187\""),
        &[
            // Along the back of row 3, the x = 0 end, the end of rows 1 and 2,
            // the step behind them and the end of row 3.
            100.0, back, 316.0, back, 100.0, face, 100.0, back, 460.0, face, 460.0, step, 316.0,
            step, 460.0, step, 316.0, step, 316.0, back,
        ],
    );
    // The tubes of each row reach to its end.
    let ends: Vec<f64> = plan
        .split("<path d=\"")
        .filter(|path| path.contains("stroke=\"#b5703f\""))
        .map(|path| numbers(path.split('"').next().unwrap())[2])
        .collect();
    close(&ends, &[460.0, 460.0, 316.0]);
}

#[test]
fn illustrative_two_segment_report_lists_both_segments() {
    let project: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
    ))
    .unwrap();
    let rating = rate(&project, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    assert_eq!(rating.coil_segments.len(), 2);
    let base = std::env::temp_dir().join(format!("thermocoil-pair-{}", std::process::id()));
    let (html, workbook, csv) = (
        base.with_extension("html"),
        base.with_extension("xlsx"),
        base.with_extension("csv"),
    );
    write_rating_html(&html, &rating).unwrap();
    write_rating_workbook(&workbook, &rating).unwrap();
    thermocoil_io::write_segments_csv(&csv, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    let table = fs::read_to_string(&csv).unwrap();
    let saved = load_workbook_project(&workbook).unwrap();
    for file in [&html, &workbook, &csv] {
        fs::remove_file(file).unwrap();
    }
    assert_eq!(saved, project);
    assert!(text.contains("Coil segments"));
    assert!(text.contains("in a V of 60.0° with 50.0 mm between the lower edges"));
    // Segment 1 and segment 2 rows, each with its own coil segment number.
    let header: Vec<&str> = table.lines().next().unwrap().split(',').collect();
    let column = header.iter().position(|h| *h == "coil_segment").unwrap();
    let numbers: Vec<&str> = table
        .lines()
        .skip(1)
        .map(|line| line.split(',').nth(column).unwrap())
        .collect();
    assert_eq!(numbers.len(), rating.segments.len());
    assert_eq!(
        numbers.iter().filter(|n| **n == "1").count(),
        numbers.len() / 2
    );
    assert_eq!(
        numbers.iter().filter(|n| **n == "2").count(),
        numbers.len() / 2
    );
}

#[test]
fn illustrative_header_report_lists_each_circuit_at_its_headers() {
    let project: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-r134a-condenser-headers.thermocoil.json"
    ))
    .unwrap();
    let rating = rate(&project, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    let headers = rating.circuits.as_ref().unwrap().headers.as_ref().unwrap();
    assert_eq!(headers.branches.len(), 2);
    let base = std::env::temp_dir().join(format!("thermocoil-headers-{}", std::process::id()));
    let (html, workbook) = (base.with_extension("html"), base.with_extension("xlsx"));
    write_rating_html(&html, &rating).unwrap();
    write_rating_workbook(&workbook, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    let saved = load_workbook_project(&workbook).unwrap();
    fs::remove_file(&html).unwrap();
    fs::remove_file(&workbook).unwrap();
    assert_eq!(saved, project);
    assert!(text.contains("sized inlet header (12.0 mm bore"));
    assert!(text.contains("connected at the top"));
    assert!(text.contains("Outlet header (Pa absolute)"));
    // A pressure-balanced pair names its common header.
    let mut pair: Project = serde_json::from_str(include_str!(
        "../../../examples/dry-r134a-condenser-v-pair.thermocoil.json"
    ))
    .unwrap();
    pair.second_segment.as_mut().unwrap().split =
        thermocoil_core::segments::SegmentSplit::PressureBalanced;
    let rating = rate(&pair, &R134aCondenserTable, &IdealMoistAir, None).unwrap();
    write_rating_html(&html, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    fs::remove_file(&html).unwrap();
    assert!(text.contains("both end at one outlet pressure"));
}

#[test]
fn illustrative_cabinet_report_draws_the_face_velocity() {
    let mut project: Project = serde_json::from_str(include_str!(
        "../../../examples/r410a-front-fan-cabinet.thermocoil.json"
    ))
    .unwrap();
    project.setup.segments_per_leg = 8;
    project.cabinet.as_mut().unwrap().grid = AirflowGrid::Coarse;
    let providers = providers_for(&project, None).unwrap();
    let mut rating = rate(
        &project,
        providers.fluid.as_ref(),
        providers.air.as_ref(),
        None,
    )
    .unwrap();
    let base = std::env::temp_dir().join(format!("thermocoil-cabinet-{}", std::process::id()));
    let (html, workbook) = (base.with_extension("html"), base.with_extension("xlsx"));
    write_rating_html(&html, &rating).unwrap();
    write_rating_workbook(&workbook, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    let saved = load_workbook_project(&workbook).unwrap();
    fs::remove_file(&html).unwrap();
    fs::remove_file(&workbook).unwrap();
    assert_eq!(saved, project);
    assert!(text.contains("Air velocity over the coil face"));
    let flow = rating.cabinet_airflow.as_ref().unwrap();
    assert_eq!(
        text.matches(" m/s</title>").count(),
        flow.tile_velocities_m_s.len()
    );
    assert!(text.contains("velocity variation") || text.contains("velocity_variation"));
    assert!(!text.contains("tile_velocities") && !text.contains("tile velocities"));
    // The status follows the rating. No project is known whose airflow ends
    // unsettled, so the flags are set by hand.
    assert!(text.contains("Solver status: <strong>converged</strong>"));
    let flow = rating.cabinet_airflow.as_mut().unwrap();
    flow.converged = false;
    flow.outlet_settled = false;
    write_rating_html(&html, &rating).unwrap();
    write_rating_workbook(&workbook, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    let validation = worksheet(&workbook, "Validation");
    fs::remove_file(&html).unwrap();
    fs::remove_file(&workbook).unwrap();
    let status = "not fully converged: the cabinet airflow did not settle; the coil outlet air";
    assert_eq!(text.matches(status).count(), 2);
    assert!(text.contains("class=\"caution\"") && validation.contains(status));
}

/// Coils whose fins have a film correlation but no pressure loss to report.
#[test]
fn illustrative_reports_name_a_film_without_a_pressure_loss() {
    let clean = Project::illustrative_predicted_airside(false);
    let mut fouled = clean.clone();
    fouled.setup.air_fouling_m2k_w = 1e-4;
    let mut inline = clean.clone();
    inline.setup.applicability = Applicability::Extended;
    inline.geometry.arrangement = Arrangement::Inline;
    let mut one_row = clean.clone();
    one_row.setup.applicability = Applicability::Extended;
    one_row.geometry.rows = 1;
    one_row.geometry.fin.as_mut().unwrap().louver = Some(FinCut {
        height_m: LengthM(0.0011),
        pitch_m: LengthM(0.0024),
    });
    let mut steep = Project::illustrative_louvered_microchannel();
    let core = steep.microchannel.as_mut().unwrap();
    core.louver_fin.as_mut().unwrap().angle_deg = 30.0;
    for (name, mut project, correlation, friction, mean_film) in [
        ("clean", clean, "wang-chi-chang-dry/1", true, false),
        ("fouled", fouled, "wang-chi-chang-dry/1", false, false),
        ("inline", inline, "stephan-plate-channel/1", false, false),
        (
            "one-row",
            one_row,
            "wang-lee-chang-lin-louver-dry/1",
            false,
            true,
        ),
        ("steep", steep, "chang-wang-louver-dry/1", false, true),
    ] {
        let tile = |mass_flux_weight| FaceTile {
            mass_flux_weight,
            dry_bulb_k: None,
            humidity: None,
        };
        project.air_face_map = Some(AirFaceMap {
            x_tiles: 1,
            y_tiles: 2,
            tiles: vec![tile(0.8), tile(1.2)],
        });
        let application = Application::of_model(project.setup.model);
        let mode = AirFilmMode::Automatic;
        let selection = configure(&mut project, application, mode, &IdealMoistAir);
        assert!(selection.is_ready(), "{name}: {:?}", selection.issues);
        let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
        assert_eq!(rating.air_pressure_loss_pa.is_some(), friction, "{name}");
        let file = format!("thermocoil-film-{name}-{}.xlsx", std::process::id());
        let workbook = std::env::temp_dir().join(file);
        write_rating_workbook(&workbook, &rating).unwrap();
        let summary = worksheet(&workbook, "Summary");
        let correlations = worksheet(&workbook, "Correlations");
        fs::remove_file(&workbook).unwrap();
        assert!(correlations.contains(correlation), "{name}");
        assert_eq!(summary.contains("friction_loss_pa"), friction, "{name}");
        assert_eq!(summary.contains("mean_air_film_w_m2k"), mean_film, "{name}");
        // The summary gives the film of each coil once.
        let parts: Vec<_> = summary.split("film_w_m2k<").collect();
        assert_eq!(parts.len(), 2, "{name}");
        let after = parts[1].split_once("<v>").unwrap().1;
        let film: f64 = after.split_once("</v>").unwrap().0.parse().unwrap();
        let mean = rating.mean_lane_film_w_m2k().unwrap();
        assert!((film / mean - 1.0).abs() < 1e-12, "{name}: {film}, {mean}");
    }
}

/// Plain fins on inline tubes have the plain-fin channel film. A report gives
/// the film that the rating used and its source, which says how far to trust it.
#[test]
fn illustrative_reports_give_the_plain_fin_channel_film_and_its_source() {
    let mut project = Project::illustrative_predicted_airside(false);
    project.setup.applicability = Applicability::Extended;
    project.geometry.arrangement = Arrangement::Inline;
    let application = Application::of_model(project.setup.model);
    let mode = AirFilmMode::Automatic;
    assert!(configure(&mut project, application, mode, &IdealMoistAir).is_ready());
    let rating = rate(&project, &WaterTable, &IdealMoistAir, None).unwrap();
    let file = format!("thermocoil-channel-film-{}", std::process::id());
    let base = std::env::temp_dir().join(file);
    let (html, workbook) = (base.with_extension("html"), base.with_extension("xlsx"));
    write_rating_html(&html, &rating).unwrap();
    write_rating_workbook(&workbook, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    let summary = worksheet(&workbook, "Summary");
    let correlations = worksheet(&workbook, "Correlations");
    fs::remove_file(html).unwrap();
    fs::remove_file(workbook).unwrap();
    for listed in [&text, &correlations] {
        assert!(listed.contains("applied to the plain-fin channel"));
        let doubt = "can be too high, mostly below 2 m/s face velocity, or too low, mostly in faster air and with fins 4 mm or more apart.";
        assert!(listed.contains(doubt));
    }
    assert!(text.contains("channel airside performance.film w m2k"));
    let field = "channel_airside_performance.film_w_m2k<";
    let after = summary.split_once(field).unwrap().1;
    let after = after.split_once("<v>").unwrap().1;
    let film: f64 = after.split_once("</v>").unwrap().0.parse().unwrap();
    assert_eq!(film, rating.channel_airside_performance.unwrap().film_w_m2k);
}

/// Only a study that calculates the air film has one for each design. The
/// second design is refused before it gets a film.
#[test]
fn illustrative_the_study_table_lists_the_air_film_of_each_design() {
    let mut project = Project::illustrative_predicted_airside(false);
    project.setup.air_fouling_m2k_w = 1e-4;
    project.setup.segments_per_leg = 4;
    let application = Application::of_model(project.setup.model);
    let automatic = AirFilmMode::Automatic;
    configure(&mut project, application, automatic, &IdealMoistAir);
    let values = [0.0018, 0.00005].map(Level::Number).to_vec();
    let mut spec = StudySpec::illustrative();
    spec.axes = vec![Axis {
        variable: Variable::FinPitchM,
        domain: Domain::Levels { values },
    }];
    (spec.objectives, spec.constraints) = (vec![], vec![]);
    (spec.manufacturing, spec.verification) = (Default::default(), None);
    let file = format!("thermocoil-study-films-{}.csv", std::process::id());
    let file = std::env::temp_dir().join(file);
    for keep in [false, true] {
        spec.keep_air_film = keep;
        let study = Study::prepare(&project, &spec, &WaterTable, &IdealMoistAir).unwrap();
        let mut report = study.empty_report();
        let control = StudyControl {
            cancelled: &AtomicBool::new(false),
            workers: 2,
            budget_mib: 64,
            rated: None,
        };
        study.run(&mut report, &control, |_| Ok(())).unwrap();
        write_study_csv(&file, &report).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        fs::remove_file(&file).unwrap();
        let mut table = csv::Reader::from_reader(text.trim_start_matches('\u{feff}').as_bytes());
        let headers = table.headers().unwrap().clone();
        let at = |name: &str| headers.iter().position(|header| header == name);
        let film = at("Air film (W/(m²·K))");
        assert_eq!(film.is_none(), keep);
        let Some(film) = film else { continue };
        // The column follows the parameters of the study.
        assert_eq!(at(Variable::FinPitchM.label()), Some(film - 1));
        let rows: Vec<_> = table.records().map(Result::unwrap).collect();
        let films: Vec<Option<f64>> = rows.iter().map(|row| row[film].parse().ok()).collect();
        let own = report.cases[0].air_film_w_m2k;
        assert_eq!(films, [Some(project.setup.air_film_w_m2k), own, None]);
        assert!(own.is_some() && own != films[0]);
        let warnings = &rows[1][headers.len() - 2];
        let origin = "Air film calculated for this design by Wang et al. (2000) · dry plain fin";
        assert!(warnings.contains(origin), "{warnings}");
    }
}

/// The exports are compared with the list in the rating itself.
#[test]
fn analytical_exports_list_every_extrapolation() {
    let project: Project = serde_json::from_str(include_str!(
        "../../../examples/grooved-r410a-condenser.thermocoil.json"
    ))
    .unwrap();
    let providers = providers_for(&project, None).unwrap();
    let (fluid, air) = (providers.fluid.as_ref(), providers.air.as_ref());
    let rating = rate(&project, fluid, air, None).unwrap();
    let outside = &rating.extrapolations;
    assert_eq!(outside.len(), 3);
    let base = std::env::temp_dir().join(format!("thermocoil-outside-{}", std::process::id()));
    let (html, workbook, csv) = (
        base.with_extension("html"),
        base.with_extension("xlsx"),
        base.with_extension("csv"),
    );
    write_rating_html(&html, &rating).unwrap();
    write_rating_workbook(&workbook, &rating).unwrap();
    let text = fs::read_to_string(&html).unwrap();
    let sheet = worksheet(&workbook, "Extrapolations");
    assert_eq!(load_workbook_project(&workbook).unwrap(), project);
    assert_eq!(sheet.matches("<row ").count(), 1 + outside.len());
    for item in outside {
        let row = format!(
            "<th scope=\"row\">{}</th><td>{}</td><td>{}</td><td>{}</td>",
            item.correlation,
            item.quantity,
            item.published(),
            item.used()
        );
        assert!(text.contains(&row), "{row}");
        let [low, high] = [item.published_low, item.published_high].map(Option::unwrap);
        for number in [low, high, item.minimum, item.maximum] {
            assert!(sheet.contains(&format!("<v>{number}</v>")), "{number}");
        }
    }

    // One design that rates and one whose fins leave no room for air.
    let spec = StudySpec {
        sampling: Sampling::Factorial,
        axes: vec![Axis {
            variable: Variable::FinPitchM,
            domain: Domain::Levels {
                values: vec![Level::Number(0.0021), Level::Number(0.00005)],
            },
        }],
        objectives: vec![],
        constraints: vec![],
        manufacturing: Default::default(),
        cost: None,
        verification: None,
        keep_air_film: false,
        notes: String::new(),
    };
    let study = Study::prepare(&project, &spec, fluid, air).unwrap();
    let mut report = study.empty_report();
    let cancelled = AtomicBool::new(false);
    let control = StudyControl {
        cancelled: &cancelled,
        workers: 2,
        budget_mib: 64,
        rated: None,
    };
    study.run(&mut report, &control, |_| Ok(())).unwrap();
    // A study that was stopped while the first design was still being rated.
    let mut stopped = report.clone();
    stopped.complete = false;
    stopped.ahead = stopped.cases.split_off(1);
    stopped.cases.clear();
    write_study_csv(&csv, &stopped).unwrap();
    let short = fs::read_to_string(&csv).unwrap();
    write_study_csv(&csv, &report).unwrap();
    let table = fs::read_to_string(&csv).unwrap();
    let mut expected: Vec<_> = table.lines().collect();
    expected.remove(2);
    assert_eq!(short.lines().collect::<Vec<_>>(), expected);
    for file in [&html, &workbook, &csv] {
        fs::remove_file(file).unwrap();
    }
    let mut table = csv::Reader::from_reader(table.trim_start_matches('\u{feff}').as_bytes());
    let headers = table.headers().unwrap().clone();
    let last = headers.len() - 1;
    assert_eq!(
        (&headers[last - 1], &headers[last]),
        ("warnings", "extrapolations")
    );
    let rows: Vec<_> = table.records().map(Result::unwrap).collect();
    let cases: Vec<_> = report.baseline.iter().chain(&report.cases).collect();
    assert_eq!((rows.len(), cases.len()), (3, 3));
    let mut rated = 0;
    for (row, case) in rows.iter().zip(cases) {
        let (warnings, listed) = (&row[last - 1], &row[last]);
        let Some(metrics) = &case.rating else {
            assert_eq!((warnings, listed), ("", ""));
            continue;
        };
        rated += 1;
        assert_eq!(warnings, metrics.warnings.join(" | "));
        assert_eq!(listed.split(" | ").count(), 3);
        for item in &metrics.extrapolations {
            assert!(listed.contains(&item.to_string()), "{listed}");
        }
    }
    assert_eq!(rated, 2);
}
