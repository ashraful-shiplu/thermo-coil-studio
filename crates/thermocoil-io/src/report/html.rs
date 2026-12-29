use std::{io::Write, path::Path};

use serde_json::Value;
use thermocoil_core::{
    microchannel::HeaderLayout,
    model::RatedGeometry,
    scene::{CoilScene, TubeShape},
    shape::{AirInletSide, CoilShape},
};
use thermocoil_solver::{Rating, SolverStatus, postprocess::tube_totals};

use crate::{Result, atomic_write};

use super::{Report, markup, row_numbers, tube_rows};

/// Significant digits of the key results, of table values, and of the small
/// differences left by an iteration. Inputs keep what a reader would enter.
const KEY: i32 = 4;
const TABLE: i32 = 6;
const LEFTOVER: i32 = 3;
const INPUT: i32 = 10;

/// A number for reading, with `digits` significant digits but never fewer than
/// its whole units. The workbook and JSON exports keep every digit.
fn figure(value: f64, digits: i32) -> String {
    let trimmed = |text: &str| {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text.to_owned()
        }
    };
    if value == 0.0 {
        return "0".into();
    }
    if value.abs() < 1e-4 {
        let text = format!("{value:.*e}", digits as usize - 1);
        return match text.split_once('e') {
            Some((mantissa, exponent)) => format!("{}e{exponent}", trimmed(mantissa)),
            None => text,
        };
    }
    let whole = value.abs().log10().floor() as i32 + 1;
    trimmed(&format!("{value:.*}", (digits - whole).max(0) as usize))
}

pub fn write_rating_html(path: &Path, rating: &Rating) -> Result<()> {
    atomic_write(path, |out| {
        let report = Report::new(rating)?;
        write!(
            out,
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>"
        )?;
        markup(out, &rating.inputs.name)?;
        write!(
            out,
            " · ThermoCoil Studio</title><style>{}</style></head><body><header><p>ThermoCoil Studio · Engineering rating</p><h1>",
            include_str!("report.css")
        )?;
        markup(out, &rating.inputs.name)?;
        write!(
            out,
            "</h1><p>{} · {} cell records</p></header><main>",
            rating.model_version,
            rating.segments.len()
        )?;
        write!(
            out,
            "<section class=\"metrics\" aria-label=\"Key rating results\"><div><span>Heat to air</span><strong>{} W</strong></div><div><span>{}</span><strong>{} Pa</strong></div><div><span>Air outlet</span><strong>{} K</strong></div></section>",
            figure(rating.heat_to_air_w, KEY),
            if rating.microchannel.as_ref().is_some_and(|group| group
                .passes
                .iter()
                .any(|pass| pass.distributed_headers.is_some()))
            {
                "Fluid pressure change"
            } else {
                "Tube pressure loss"
            },
            figure(rating.total_fluid_pressure_loss_pa, KEY),
            figure(rating.air_out.temperature_k.0, KEY)
        )?;
        write!(
            out,
            "<p>Heat is positive from the tube fluid to air. Pressures in stream states are absolute. Optional results appear when the selected model supplies them.</p>"
        )?;
        draw_reliability(out, rating)?;
        draw_geometry(out, rating)?;
        draw_segments(out, rating)?;
        draw_rows(out, rating)?;
        draw_groups(out, rating)?;
        draw_duties(out, rating)?;
        draw_airflow(out, rating)?;
        for (title, fields) in report.sections() {
            write!(
                out,
                "<section id=\"{}\"><h2>{title}</h2><table><thead><tr><th scope=\"col\">Field (SI)</th><th scope=\"col\">Value</th></tr></thead><tbody>",
                title.to_lowercase().replace(' ', "-")
            )?;
            for (field, value) in fields {
                write!(out, "<tr><th scope=\"row\">")?;
                markup(out, &field.replace('_', " "))?;
                write!(out, "</th><td>")?;
                let entered = title == "Materials"
                    || field.starts_with("specified.")
                    || field.starts_with("second_segment.");
                match value {
                    Value::String(text) => markup(out, text)?,
                    Value::Number(number) if number.is_f64() => {
                        let digits = if entered { INPUT } else { TABLE };
                        let number = number.as_f64().unwrap_or(f64::NAN);
                        write!(out, "{}", figure(number, digits))?;
                    }
                    other => write!(out, "{other}")?,
                }
                write!(out, "</td></tr>")?;
            }
            write!(out, "</tbody></table></section>")?;
        }
        write!(out, "<section><h2>Transport correlations</h2>")?;
        for correlation in report.correlations {
            write!(out, "<article><h3>")?;
            markup(out, correlation.name)?;
            write!(out, "</h3><p>")?;
            markup(out, correlation.applicability)?;
            write!(out, "</p><p>")?;
            markup(out, correlation.equation)?;
            write!(out, "</p><p><a href=\"")?;
            markup(out, correlation.source)?;
            write!(out, "\">")?;
            markup(out, correlation.authors)?;
            write!(out, " ({})</a></p></article>", correlation.year)?;
        }
        write!(out, "</section></main></body></html>")?;
        Ok(())
    })
}

/// What a reader has to know before using the numbers: whether the iterations
/// closed, how accurate the models are, and which correlations left their data.
fn draw_reliability(out: &mut impl Write, rating: &Rating) -> Result<()> {
    let status = rating.solver_status();
    let outside = &rating.extrapolations;
    write!(
        out,
        "<section{}><h2>Reliability</h2><p>Solver status: <strong>",
        if status == SolverStatus::Converged && outside.is_empty() {
            ""
        } else {
            " class=\"caution\""
        }
    )?;
    markup(out, &status.to_string())?;
    write!(
        out,
        "</strong>.</p><p>Correlations carry errors of their own, often 10–20 %, so the last digits below help to compare designs and are no measure of accuracy. Compare a new coil type with measured data before you release a design. Results are rounded here. The workbook and the JSON export keep every digit. The model warnings are under <a href=\"#validation\">Validation</a>.</p>"
    )?;
    if outside.is_empty() {
        write!(
            out,
            "<p>This rating recorded no correlation outside its published range.</p></section>"
        )?;
        return Ok(());
    }
    write!(
        out,
        "<h3>Outside published correlation ranges</h3><p>This rating used the correlations below outside the data they were fitted to. Treat the results as unvalidated estimates.</p><table><thead><tr><th scope=\"col\">Correlation</th><th scope=\"col\">Quantity</th><th scope=\"col\">Published range</th><th scope=\"col\">Used outside it at</th></tr></thead><tbody>"
    )?;
    for excursion in outside {
        write!(out, "<tr><th scope=\"row\">")?;
        markup(out, excursion.correlation)?;
        write!(out, "</th>")?;
        for text in [
            excursion.quantity,
            &excursion.published(),
            &excursion.used(),
        ] {
            write!(out, "<td>")?;
            markup(out, text)?;
            write!(out, "</td>")?;
        }
        write!(out, "</tr>")?;
    }
    write!(out, "</tbody></table></section>")?;
    Ok(())
}

/// Both segments of a two-segment coil.
fn draw_segments(out: &mut impl Write, rating: &Rating) -> Result<()> {
    let Some(second) = &rating.inputs.second_segment else {
        return Ok(());
    };
    write!(
        out,
        "<section><h2>Coil segments</h2><p>Two segments, {}, {}. {} The circuitry, tube and airside sections below describe segment 1.</p><table><thead><tr><th>Segment</th><th>Refrigerant (kg/s)</th><th>Dry air (kg/s)</th><th>Face velocity (m/s)</th><th>Heat to air (W)</th><th>Pressure loss (Pa)</th><th>Outlet (K)</th><th>Outlet (Pa absolute)</th></tr></thead><tbody>",
        placement_phrase(second.placement),
        if second.own.is_some() {
            "the second with its own core"
        } else {
            "the second a copy of the first"
        },
        match second.split {
            thermocoil_core::segments::SegmentSplit::Equal => {
                "Each carries half of the refrigerant from the common inlet; the outlets mix at the lower outlet pressure."
            }
            thermocoil_core::segments::SegmentSplit::PressureBalanced => {
                "They share a common inlet and outlet: the refrigerant divides until both end at one outlet pressure."
            }
        }
    )?;
    for (index, segment) in rating.coil_segments.iter().enumerate() {
        write!(
            out,
            "<tr><th scope=\"row\">{}</th><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{:.1}</td></tr>",
            index + 1,
            figure(segment.refrigerant_mass_flow_kg_s, TABLE),
            figure(segment.dry_air_mass_flow_kg_s, TABLE),
            figure(segment.face_velocity_m_s, TABLE),
            figure(segment.heat_to_air_w, TABLE),
            figure(segment.total_fluid_pressure_loss_pa, TABLE),
            figure(segment.fluid_out.temperature_k.0, TABLE),
            segment.fluid_out.pressure_pa.0
        )?;
    }
    write!(out, "</tbody></table></section>")?;
    Ok(())
}

/// The tube rows that have their own finned length, and what the air does along
/// each stretch between two row ends.
fn draw_rows(out: &mut impl Write, rating: &Rating) -> Result<()> {
    let rows = tube_rows(rating)?;
    if rows.is_empty() {
        return Ok(());
    }
    let stretches = rating.row_stretches();
    // A coil of two segments names them.
    let two = rows.iter().any(|row| row.segment.is_some());
    let segment_head = if two { "<th>Segment</th>" } else { "" };
    let named = |segment: Option<u32>, name: String| match segment {
        Some(segment) => format!("<th scope=\"row\">{segment}</th><td>{name}</td>"),
        None => format!("<th scope=\"row\">{name}</th>"),
    };
    write!(
        out,
        "<section><h2>Tube rows</h2><p>Each tube row has the finned length entered for it, measured along the row itself. All rows start at x = 0. x is measured on the mid-depth line of the coil.</p><table><thead><tr>{segment_head}<th>Row</th><th>Finned length (mm)</th><th>Ends at x (mm)</th><th>Fins</th><th>Straight tube (m)</th></tr></thead><tbody>"
    )?;
    for row in &rows {
        write!(
            out,
            "<tr>{}<td>{:.1}</td><td>{:.1}</td><td>{}</td><td>{}</td></tr>",
            named(row.segment, row.row.to_string()),
            1000.0 * row.length_m,
            1000.0 * row.end_m,
            row.fins,
            figure(row.straight_tube_m, TABLE)
        )?;
    }
    write!(out, "</tbody></table>")?;
    if stretches.is_empty() {
        write!(out, "<p>All rows end at the same place.</p></section>")?;
        return Ok(());
    }
    write!(
        out,
        "<p>The rows end at different places, so the air crosses fewer rows along part of the coil. Each stretch between two row ends is rated as a coil of the rows it has.</p><table><thead><tr>{segment_head}<th>From x to x (mm)</th><th>Tube rows</th><th>Face velocity (m/s)</th><th>Dry air (kg/s)</th><th>Air film (W/(m²·K))</th><th>Heat to air (W)</th><th>Air outlet (K)</th><th>Air pressure loss (Pa)</th></tr></thead><tbody>"
    )?;
    for (segment, zone) in stretches {
        let place = format!("{:.1}–{:.1}", 1000.0 * zone.from_m, 1000.0 * zone.to_m);
        write!(
            out,
            "<tr>{}<td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            named(segment, place),
            row_numbers(zone),
            figure(zone.face_velocity_m_s, TABLE),
            figure(zone.dry_air_mass_flow_kg_s, TABLE),
            figure(zone.air_film_w_m2k, TABLE),
            figure(zone.heat_to_air_w, TABLE),
            figure(zone.air_out.temperature_k.0, TABLE),
            zone.air_pressure_loss_pa
                .map_or_else(|| "—".into(), |drop| figure(drop, TABLE))
        )?;
    }
    write!(out, "</tbody></table></section>")?;
    Ok(())
}

fn placement_phrase(placement: thermocoil_core::segments::SegmentPlacement) -> String {
    use thermocoil_core::segments::SegmentPlacement as P;
    match placement {
        P::SideBySide { gap_m } => format!("side by side {:.1} mm apart", gap_m.mm()),
        P::Stacked { gap_m } => format!("one above the other {:.1} mm apart", gap_m.mm()),
        P::V {
            included_angle_rad,
            apex_gap_m,
        } => format!(
            "in a V of {:.1}° with {:.1} mm between the lower edges",
            included_angle_rad.to_degrees(),
            apex_gap_m.mm()
        ),
        P::Facing { gap_m } => format!("facing each other {:.1} mm apart", gap_m.mm()),
    }
}

fn draw_groups(out: &mut impl Write, rating: &Rating) -> Result<()> {
    write!(out, "<section><h2>Tube-side circuitry</h2>")?;
    let serial_path = |out: &mut dyn Write| {
        write!(
            out,
            "<p>One serial path advances in air row order, with alternating axial direction and {} straight tube legs.</p>",
            u64::from(rating.inputs.geometry.rows)
                * u64::from(rating.inputs.geometry.tubes_per_row)
        )
    };
    // Rows that end at different places are rated as one circuit.
    let one_path = rating.inputs.circuit_layout.is_none() && !rating.row_zones.is_empty();
    if let Some(circuits) = &rating.circuits {
        match &circuits.headers {
            None if one_path => serial_path(out)?,
            None => write!(
                out,
                "<p>Parallel circuits share ideal inlet and outlet junctions. The largest outlet pressure difference is {} Pa.</p>",
                figure(circuits.outlet_pressure_spread_pa, LEFTOVER)
            )?,
            Some(headers) => {
                let pipe = |p: &thermocoil_core::circuit::CircuitHeader| {
                    format!(
                        "{:.1} mm bore, {:.1} µm roughness, run K {:.2}, connected at the {}",
                        p.inside_diameter_m.mm(),
                        p.roughness_m.0 * 1e6,
                        p.run_loss_k,
                        match p.connection {
                            thermocoil_core::circuit::HeaderEnd::Bottom => "bottom",
                            thermocoil_core::circuit::HeaderEnd::Top => "top",
                        }
                    )
                };
                write!(
                    out,
                    "<p>Parallel circuits branch from a sized inlet header ({}) and join a sized outlet header ({}). The flow-weighted header losses are {} Pa in and {} Pa out. The largest difference between the circuits' predictions of the outlet connection pressure is {} Pa.</p><table><thead><tr><th>Circuit</th><th>Inlet header (Pa absolute)</th><th>Y-joint path 2 inlet (Pa absolute)</th><th>Outlet header (Pa absolute)</th></tr></thead><tbody>",
                    pipe(&headers.headers.inlet),
                    pipe(&headers.headers.outlet),
                    figure(headers.inlet_header_pressure.total(), KEY),
                    figure(headers.outlet_header_pressure.total(), KEY),
                    figure(circuits.outlet_pressure_spread_pa, LEFTOVER)
                )?;
                for ends in &headers.branches {
                    write!(
                        out,
                        "<tr><th scope=\"row\">{}</th><td>{:.1}</td><td>{}</td><td>{:.1}</td></tr>",
                        ends.circuit_index + 1,
                        ends.inlet_header_pa,
                        ends.second_inlet_header_pa
                            .map_or_else(|| "—".to_string(), |p| format!("{p:.1}")),
                        ends.outlet_header_pa
                    )?;
                }
                write!(out, "</tbody></table>")?;
            }
        }
        if let Some(coupling) = &circuits.air_coupling {
            write!(
                out,
                "<p>Air row interfaces closed within {:.3e} J/kg dry air in {} sweeps.</p>",
                coupling.maximum_interface_residual_j_kgda, coupling.sweeps,
            )?;
        }
        write!(
            out,
            "<table><thead><tr><th>Circuit</th><th>Legs</th><th>Flow (kg/s)</th><th>Heat to air (W)</th><th>Pressure loss (Pa)</th></tr></thead><tbody>"
        )?;
        for c in &circuits.branches {
            write!(
                out,
                "<tr><th scope=\"row\">{}{}</th><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                c.circuit_index + 1,
                if c.subcooling { " (subcooling)" } else { "" },
                c.tube_count,
                figure(c.mass_flow_kg_s, TABLE),
                figure(c.heat_to_air_w, TABLE),
                figure(c.pressure.total(), TABLE)
            )?;
        }
        write!(out, "</tbody></table>")?;
        if let Some(liquid) = &circuits.liquid_header {
            write!(
                out,
                "<p>Every circuit but the subcooling circuits leaves to an ideal liquid header, which feeds the subcooling circuits at {:.1} Pa absolute and {:.2} °C{}.</p>",
                liquid.fluid.pressure_pa.0,
                liquid.fluid.temperature_k.celsius(),
                liquid
                    .subcooling_k
                    .map_or_else(String::new, |k| format!(", {k:.2} K subcooled"))
            )?;
        }
        if circuits.branches.iter().any(|c| c.tee.is_some()) {
            write!(
                out,
                "<p>Pairs of circuits join at Y-joints, where both paths reach one pressure and mix.</p><table><thead><tr><th>Circuit</th><th>Path 1 flow (kg/s)</th><th>Path 2 flow (kg/s)</th><th>Path 1 at Y-joint (Pa absolute)</th><th>Path 2 at Y-joint (Pa absolute)</th></tr></thead><tbody>"
            )?;
            for (c, tee) in circuits
                .branches
                .iter()
                .filter_map(|c| c.tee.as_ref().map(|tee| (c, tee)))
            {
                write!(
                    out,
                    "<tr><th scope=\"row\">{}</th><td>{}</td><td>{}</td><td>{:.1}</td><td>{:.1}</td></tr>",
                    c.circuit_index + 1,
                    figure(tee.first_inlet_mass_flow_kg_s, TABLE),
                    figure(tee.second_inlet_mass_flow_kg_s, TABLE),
                    tee.first_inlet_fluid.pressure_pa.0,
                    tee.second_inlet_fluid.pressure_pa.0
                )?;
            }
            write!(out, "</tbody></table>")?;
        }
    } else if let Some(m) = &rating.microchannel {
        write!(
            out,
            "<p>{}</p><table><thead><tr><th>Pass</th><th>Direction</th><th>Tubes</th><th>Outlet (Pa absolute)</th><th>Flow CV (%)</th></tr></thead><tbody>",
            match m.passes.iter().find_map(|pass| pass
                .distributed_headers
                .as_ref()
                .map(|header| header.layout))
            {
                Some(HeaderLayout::OppositeEnd) =>
                    "One pass between horizontal circular headers with feed and collection at opposite ends.",
                Some(HeaderLayout::SameEnd) =>
                    "One pass between horizontal circular headers with supply and collector discharge at tube 1.",
                None =>
                    "Successive passes alternate axial direction and mix at ideal isobaric headers.",
            }
        )?;
        for pass in &m.passes {
            write!(
                out,
                "<tr><th scope=\"row\">{}</th><td>{}</td><td>{}</td><td>{:.1}</td><td>{}</td></tr>",
                pass.pass_index + 1,
                if pass.reverse_axial { "−X" } else { "+X" },
                pass.tubes.len(),
                pass.mixed_out.pressure_pa.0,
                figure(100.0 * pass.flow_coefficient_of_variation, LEFTOVER)
            )?;
        }
        write!(out, "</tbody></table>")?;
        for headers in m
            .passes
            .iter()
            .filter_map(|pass| pass.distributed_headers.as_ref())
        {
            write!(
                out,
                "<h3>Distributed header stations</h3><table><thead><tr><th>Tube</th><th>Supply (Pa absolute)</th><th>Collector (Pa absolute)</th><th>Supply before junction (kg/s)</th><th>Collector after junction (kg/s)</th></tr></thead><tbody>"
            )?;
            for station in &headers.stations {
                write!(
                    out,
                    "<tr><th scope=\"row\">{}</th><td>{:.1}</td><td>{:.1}</td><td>{}</td><td>{}</td></tr>",
                    station.position + 1,
                    station.supply_absolute_pa,
                    station.collector_absolute_pa,
                    figure(station.supply_incoming_kg_s, TABLE),
                    figure(station.collector_outgoing_kg_s, TABLE),
                )?;
            }
            write!(out, "</tbody></table>")?;
        }
    } else {
        serial_path(out)?;
    }
    write!(out, "</section>")?;
    Ok(())
}

fn draw_geometry(out: &mut impl Write, rating: &Rating) -> Result<()> {
    let scene = CoilScene::build(&rating.inputs, 700, 0)?;
    let [length, height, depth] = scene.dimensions_m;
    let scale = (430.0 / depth).min(166.0 / height);
    let (width, drawn_h) = (depth * scale, height * scale);
    let x = 64.0 + (430.0 - width) * 0.5;
    let y = 10.0 + (166.0 - drawn_h) * 0.5;
    write!(out, "<section><h2>Dimensioned core and tube placement</h2>")?;
    let shape = rating.inputs.coil_shape.as_ref();
    if shape.is_some() || rating.inputs.rows_differ() {
        draw_plan(out, rating, &scene)?;
    }
    write!(
        out,
        "<figure><svg viewBox=\"0 0 560 216\" role=\"img\" aria-label=\"Y–Z tube-bank section, airflow enters from left\"><rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{drawn_h}\" fill=\"none\" stroke=\"#527187\"/>"
    )?;
    for t in &scene.tubes {
        let [_, ty, tz] = t.center_m;
        let [_, th, td] = t.size_m;
        let cx = x + tz * scale;
        let cy = y + (height - ty) * scale;
        match t.shape {
            TubeShape::Round => write!(
                out,
                "<circle cx=\"{cx:.4}\" cy=\"{cy:.4}\" r=\"{:.4}\" fill=\"#087f76\"/>",
                th * scale * 0.5
            )?,
            TubeShape::Flat => write!(
                out,
                "<rect x=\"{:.4}\" y=\"{:.4}\" width=\"{:.4}\" height=\"{:.4}\" fill=\"#087f76\"/>",
                cx - td * scale * 0.5,
                cy - th * scale * 0.5,
                td * scale,
                th * scale
            )?,
        }
    }
    let right = x + width;
    let bottom = y + drawn_h;
    write!(
        out,
        "<g stroke=\"#527187\" fill=\"none\"><path d=\"M{x},{bottom}V190H{right}V{bottom} M{x},{y}h-8v{drawn_h}h8\"/></g><g fill=\"#19354b\" font-size=\"12\"><text x=\"280\" y=\"206\" text-anchor=\"middle\">Airflow depth {:.3} mm</text><text x=\"10\" y=\"209\">+Z →</text></g></svg>",
        1000.0 * depth
    )?;
    write!(
        out,
        "<figcaption>Tube bank Y–Z{} {:.3} mm, face height {:.3} mm and airflow depth {:.3} mm. Drawing shows {} of {} tubes and {} modeled fin plates {}. Tube envelopes are shown in the section.</figcaption></figure></section>",
        if shape.is_some() {
            ", through a straight face. Developed length"
        } else {
            ". Axial length"
        },
        1000.0 * length,
        1000.0 * height,
        1000.0 * depth,
        scene.tubes.len(),
        scene.total_tubes,
        scene.total_plates,
        if rating.inputs.own_row_lengths().is_some() {
            "along the whole face"
        } else {
            "in the specification"
        }
    )?;
    Ok(())
}

/// Plan of a bent coil, or of one whose tube rows end at different places, to
/// scale and turning as in the application: the `x = 0` end heads right and the
/// bends turn counterclockwise.
fn draw_plan(out: &mut impl Write, rating: &Rating, scene: &CoilScene) -> Result<()> {
    let project = &rating.inputs;
    let flat = CoilShape::flat();
    let shape = project.coil_shape.as_ref().unwrap_or(&flat);
    let [length, height, depth] = scene.dimensions_m;
    // The rows that end together: their fins across the depth, and their end.
    let blocks: Vec<([f64; 2], f64)> = match rating.geometry {
        RatedGeometry::Round(_) => {
            let plan = project.row_plan()?;
            let faces = |(first, last)| project.geometry.fin_depth_m(first, last);
            plan.blocks()
                .map(|rows| (faces(rows), plan.end_m(rows.0)))
                .collect()
        }
        RatedGeometry::Microchannel(_) => vec![([0.0, depth], length)],
    };
    let [low, high] = shape.plan_bounds(length, depth);
    let overall = [high[0] - low[0], high[1] - low[1]];
    let scale = (360.0 / overall[0]).min(300.0 / overall[1]);
    let left = 280.0 - 0.5 * overall[0] * scale;
    let bottom = 44.0 + overall[1] * scale;
    // Page position `offset` m outside mid-depth plus `gap` page units.
    let at = |x: f64, offset: f64, gap: f64| {
        let ([px, pz], heading) = shape.plan_position(depth, x);
        let (sin, cos) = heading.sin_cos();
        [
            left + (px + offset * sin - low[0]) * scale + gap * sin,
            bottom - (pz - offset * cos - low[1]) * scale + gap * cos,
        ]
    };
    let faces = shape.straight_faces(length, depth);
    // A line at constant depth from `start` to `end`: straight faces and true
    // arcs.
    let path = |offset: f64, [start, end]: [f64; 2]| {
        let [x, y] = at(start, offset, 0.0);
        let mut path = format!("M{x:.3},{y:.3}");
        for (index, &[_, to]) in faces.iter().enumerate() {
            if to >= start {
                let [x, y] = at(to.min(end), offset, 0.0);
                path += &format!("L{x:.3},{y:.3}");
            }
            let Some(bend) = shape.bends.get(index).filter(|_| to < end) else {
                break;
            };
            let to = faces[index + 1][0];
            if to > start {
                let r = (CoilShape::mid_radius_m(bend, depth) + offset) * scale;
                let [x, y] = at(to.min(end), offset, 0.0);
                path += &format!("A{r:.3},{r:.3} 0 0 0 {x:.3},{y:.3}");
            }
            // A bend that ends at the coil's end still has its empty face.
            if to > end {
                break;
            }
        }
        path
    };
    // A line across the fins at `x`, between two depths.
    let across = |x: f64, faces: [f64; 2]| {
        let [one, other] = faces.map(|z| shape.offset_m(depth, z));
        let [a, b] = [one.max(other), one.min(other)].map(|offset| at(x, offset, 0.0));
        format!("M{:.3},{:.3}L{:.3},{:.3}", a[0], a[1], b[0], b[1])
    };
    let half = 0.5 * depth;
    let (inlet, side) = match shape.air_inlet {
        AirInletSide::Outside => (half, "outside"),
        AirInletSide::Inside => (-half, "inside"),
    };
    let label = if shape.bends.is_empty() {
        "coil, whose tube rows end at different places".into()
    } else {
        format!("bent coil, air enters from {side} the bends")
    };
    write!(
        out,
        "<figure><svg viewBox=\"0 0 560 {:.1}\" role=\"img\" aria-label=\"Plan view of the {label}\"><g fill=\"none\">",
        bottom + 44.0
    )?;
    for ([near, far], end) in &blocks {
        write!(
            out,
            "<path d=\"{}\" stroke=\"#dfe9ee\" stroke-width=\"{:.3}\"/>",
            path(shape.offset_m(depth, 0.5 * (near + far)), [0.0, *end]),
            (far - near) * scale
        )?;
    }
    if scene.tubes.iter().all(|t| t.shape == TubeShape::Round) {
        let mut rows: Vec<_> = scene
            .tubes
            .iter()
            .map(|t| (t.id.row, t.center_m[2], t.size_m))
            .collect();
        rows.dedup_by_key(|row| row.0);
        for (_, z, [end, _, diameter]) in rows {
            write!(
                out,
                "<path d=\"{}\" stroke=\"#b5703f\" stroke-width=\"{:.3}\"/>",
                path(shape.offset_m(depth, z), [0.0, end]),
                diameter * scale
            )?;
        }
    }
    // The faces that the air leaves and enters. Where a group of rows ends, the
    // rows behind or in front of it have a face of their own.
    let last = blocks.last().map_or(length, |block| block.1);
    let mut outline = path(-inlet, [0.0, last]) + &across(0.0, [0.0, depth]);
    let mut entered = path(inlet, [0.0, blocks[0].1]);
    for (index, (block, end)) in blocks.iter().enumerate() {
        outline += &across(*end, *block);
        let Some((_, next)) = blocks.get(index + 1) else {
            break;
        };
        let step = path(
            shape.offset_m(depth, block[1]),
            [end.min(*next), end.max(*next)],
        );
        if next > end {
            entered += &step;
        } else {
            outline += &step;
        }
    }
    write!(
        out,
        "<path d=\"{outline}\" stroke=\"#527187\"/><path d=\"{entered}\" stroke=\"#087f76\" stroke-width=\"2.5\"/>"
    )?;
    // Air onto each straight face that has room for an arrow beside its length.
    let sign = inlet.signum();
    for [from, to] in &faces {
        // Page length the length label takes up on each side of the face center.
        let (sin, cos) = shape.plan_position(depth, 0.5 * (from + to)).1.sin_cos();
        let label = if sin.abs() > 0.3 {
            10.0 + 52.0 * cos.abs()
        } else {
            32.0
        };
        let face = (to - from) * scale;
        let start = (0.2 * face).min(0.5 * face - label);
        if face > 50.0 && start > 4.0 {
            let x = from + start / scale;
            let wing = 3.0 / scale;
            let [tail, tip, one, two] = [(x, 22.0), (x, 4.0), (x - wing, 9.0), (x + wing, 9.0)]
                .map(|(x, gap)| at(x, inlet, sign * gap));
            write!(
                out,
                "<path d=\"M{:.2},{:.2}L{:.2},{:.2}M{:.2},{:.2}L{:.2},{:.2}L{:.2},{:.2}\" stroke=\"#087f76\" stroke-width=\"1.4\"/>",
                tail[0], tail[1], tip[0], tip[1], one[0], one[1], tip[0], tip[1], two[0], two[1]
            )?;
        }
    }
    write!(out, "</g><g fill=\"#19354b\" font-size=\"11\">")?;
    let mut label = |x: f64, text: String| -> Result<()> {
        let outward = shape.plan_position(depth, x).1.sin();
        let anchor = if outward > 0.3 {
            "start"
        } else if outward < -0.3 {
            "end"
        } else {
            "middle"
        };
        let [px, py] = at(x, half, 11.0);
        write!(
            out,
            "<text x=\"{px:.2}\" y=\"{:.2}\" text-anchor=\"{anchor}\">{text}</text>",
            py + 4.0
        )?;
        Ok(())
    };
    for (index, [from, to]) in faces.iter().enumerate() {
        if to > from {
            label(0.5 * (from + to), format!("{:.1} mm", 1000.0 * (to - from)))?;
        }
        if let Some(bend) = shape.bends.get(index) {
            label(
                0.5 * (to + faces[index + 1][0]),
                format!(
                    "R{:.1} · {:.1}°",
                    1000.0 * bend.inner_radius_m.0,
                    bend.angle_rad.to_degrees()
                ),
            )?;
        }
    }
    let [x, y] = at(0.0, 0.0, 0.0);
    write!(
        out,
        "<text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"end\">x = 0</text></g></svg><figcaption>Plan view to scale, seen from above. Overall {:.1} × {:.1} mm, {:.1} mm high",
        x - 7.0,
        y + 4.0,
        1000.0 * overall[0],
        1000.0 * overall[1],
        1000.0 * height
    )?;
    if shape.bends.is_empty() {
        write!(out, ". Air enters on the green face.")?;
    } else {
        write!(
            out,
            ", from a developed length of {:.1} mm. Straight lengths and inner-face bend radii are labeled. Air enters from {side} the bends, on the green face.",
            1000.0 * length
        )?;
    }
    if blocks.len() > 1 {
        write!(out, " The tube rows end at different places.")?;
    }
    write!(out, "</figcaption></figure>")?;
    Ok(())
}

fn draw_duties(out: &mut impl Write, rating: &Rating) -> Result<()> {
    let mut tubes: Vec<_> = tube_totals(rating).into_iter().collect();
    tubes.sort_unstable_by_key(|(id, _)| *id);
    if tubes.is_empty() {
        return Ok(());
    }
    let (low, high) = tubes
        .iter()
        .map(|(_, t)| t.heat_to_air_w)
        .fold((0.0_f64, 0.0_f64), |(lo, hi), w| (lo.min(w), hi.max(w)));
    let span = (high - low).max(1e-9);
    let y = |w| 145.0 - 125.0 * (w - low) / span;
    let zero = y(0.0);
    let step = tubes.len().div_ceil(300);
    let displayed = tubes.len().div_ceil(step);
    let dx = 445.0 / displayed as f64;
    write!(
        out,
        "<section><h2>Tube duty distribution</h2><figure><svg viewBox=\"0 0 560 170\" role=\"img\" aria-label=\"Heat to air in watts by physical tube order\"><path d=\"M72,{zero:.2}h445\" stroke=\"#527187\"/><g fill=\"#19354b\" font-size=\"12\"><text x=\"5\" y=\"24\">{} W</text><text x=\"5\" y=\"148\">{} W</text><text x=\"250\" y=\"164\">Physical tube order</text></g>",
        figure(high, KEY),
        figure(low, KEY)
    )?;
    for (i, (id, data)) in tubes.iter().step_by(step).enumerate() {
        let end = y(data.heat_to_air_w);
        write!(
            out,
            "<rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" fill=\"#087f76\"><title>Row {}, tube {} · {} W</title></rect>",
            72.0 + i as f64 * dx,
            zero.min(end),
            0.82 * dx,
            (zero - end).abs(),
            id.row + 1,
            id.position + 1,
            figure(data.heat_to_air_w, KEY)
        )?;
    }
    write!(
        out,
        "</svg><figcaption>Each bar sums the accepted cell duties for one physical tube. {} of {} tubes shown.</figcaption></figure></section>",
        displayed,
        tubes.len()
    )?;
    Ok(())
}

/// The calculated air velocity over the unrolled coil face.
fn draw_airflow(out: &mut impl Write, rating: &Rating) -> Result<()> {
    // Light to dark on the white page.
    const LIGHT: [f64; 3] = [235.0, 246.0, 245.0];
    const DARK: [f64; 3] = [6.0, 78.0, 84.0];
    let (Some(flow), Ok(coil)) = (&rating.cabinet_airflow, rating.inputs.coil_size()) else {
        return Ok(());
    };
    let color = |share: f64| {
        let [r, g, b] =
            std::array::from_fn(|n| (LIGHT[n] + share * (DARK[n] - LIGHT[n])).round() as u8);
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    let [nx, ny] = flow.tiles.map(|n| n as usize);
    let scale = (400.0 / coil.length_m).min(260.0 / coil.height_m);
    let (width, height) = (coil.length_m * scale, coil.height_m * scale);
    let (dx, dy) = (width / nx as f64, height / ny as f64);
    let top = flow.greatest_face_velocity_m_s;
    write!(
        out,
        "<section><h2>Air velocity over the coil face</h2><figure><svg viewBox=\"0 0 560 {:.1}\" role=\"img\" aria-label=\"Calculated face velocity, tube length to the right and height upward\">",
        height + 48.0
    )?;
    for j in 0..ny {
        for i in 0..nx {
            let velocity = flow.tile_velocities_m_s[j * nx + i];
            // A small overlap hides the seams between tiles.
            write!(
                out,
                "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" fill=\"{}\"><title>{velocity:.3} m/s</title></rect>",
                60.0 + i as f64 * dx,
                10.0 + height - (j + 1) as f64 * dy,
                dx + 0.3,
                dy + 0.3,
                color((velocity / top).clamp(0.0, 1.0))
            )?;
        }
    }
    let ends: Vec<f64> = match rating.inputs.row_plan() {
        Ok(plan) if rating.inputs.own_row_lengths().is_some() => {
            plan.zones.iter().skip(1).map(|zone| zone.from_m).collect()
        }
        _ => Vec::new(),
    };
    for end in &ends {
        write!(
            out,
            "<path d=\"M{:.2},10v{height:.2}\" stroke=\"#19354b\" stroke-dasharray=\"5 4\"/>",
            60.0 + end * scale
        )?;
    }
    for n in 0..20 {
        write!(
            out,
            "<rect x=\"490\" y=\"{:.2}\" width=\"12\" height=\"{:.2}\" fill=\"{}\"/>",
            10.0 + height * (1.0 - (n + 1) as f64 / 20.0),
            height / 20.0 + 0.3,
            color((n as f64 + 0.5) / 20.0)
        )?;
    }
    write!(
        out,
        "<g fill=\"#19354b\" font-size=\"12\"><text x=\"508\" y=\"20\">{top:.2} m/s</text><text x=\"508\" y=\"{:.1}\">0 m/s</text><text x=\"60\" y=\"{:.1}\">x = 0</text><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{:.0} mm</text><text x=\"54\" y=\"20\" text-anchor=\"end\">{:.0} mm</text></g>",
        10.0 + height,
        height + 28.0,
        60.0 + width,
        height + 28.0,
        1000.0 * coil.length_m,
        1000.0 * coil.height_m
    )?;
    write!(
        out,
        "</svg><figcaption>Calculated cabinet airflow at the inlet air state, with the coil unrolled. Mean {:.3} m/s, standard deviation {:.1}% of the mean.{} Not a measurement.</figcaption></figure></section>",
        flow.mean_face_velocity_m_s,
        100.0 * flow.velocity_variation,
        if ends.is_empty() {
            ""
        } else {
            " Shorter tube rows end at the dashed lines."
        }
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_figures_keep_whole_units_and_drop_noise() {
        for (value, digits, text) in [
            (3956.370301413066, KEY, "3956"),
            (333.486256, KEY, "333.5"),
            (-22087.8198582693, KEY, "-22088"),
            (2427912.1801417307, TABLE, "2427912"),
            (2.357927597964535, TABLE, "2.35793"),
            (999.9999999, TABLE, "1000"),
            (0.02, TABLE, "0.02"),
            (0.00012, INPUT, "0.00012"),
            (0.009760000000000001, INPUT, "0.00976"),
            (0.00006187628946479339, TABLE, "6.18763e-5"),
            (-5.002220859751105e-12, LEFTOVER, "-5e-12"),
            (0.0, TABLE, "0"),
            (-0.0, TABLE, "0"),
        ] {
            assert_eq!(figure(value, digits), text, "{value}");
        }
    }
}
