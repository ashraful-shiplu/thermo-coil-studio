//! Bent-coil (L, U, G and wraparound) editor with a plan-view sketch.

use eframe::egui::{self, Pos2, Stroke, Ui, pos2, vec2};
use thermocoil_core::{
    model::Project,
    shape::{AirInletSide, CoilBend, CoilShape, MAX_BENDS, ShapePreset},
    units::LengthM,
};

use super::{
    accent, choice, data, error_color, hint, icon, icon_button, length, muted, number, section,
    strong, viewport::Outline,
};

/// Starting inner-face bend radius of a new shape, for the engineer to edit.
const STARTING_INNER_RADIUS_M: f64 = 0.025;

pub(super) fn inspector(ui: &mut Ui, project: &mut Project, dark: bool) {
    section(ui, "Coil shape");
    let extent = project
        .face_extent()
        .ok()
        .filter(|(length, depth)| *length > 0.0 && *depth > 0.0);
    let current = project.coil_shape.as_ref().map_or_else(
        || "Flat".to_string(),
        |shape| match shape.bends.len() {
            1 => "Bent · 1 bend".to_string(),
            n => format!("Bent · {n} bends"),
        },
    );
    let mut chosen = None;
    choice(ui, "Shape")
        .selected_text(current)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(project.coil_shape.is_none(), "Flat")
                .clicked()
            {
                chosen = Some(None);
            }
            for preset in ShapePreset::ALL {
                if ui.selectable_label(false, preset.label()).clicked() {
                    chosen = Some(Some(preset));
                }
            }
        });
    match (chosen, extent) {
        (Some(None), _) => project.coil_shape = None,
        (Some(Some(preset)), Some((length, depth))) => {
            let (radius, side) = project
                .coil_shape
                .as_ref()
                .and_then(|s| s.bends.first().map(|b| (b.inner_radius_m.0, s.air_inlet)))
                .unwrap_or((STARTING_INNER_RADIUS_M, AirInletSide::Outside));
            project.coil_shape = Some(CoilShape::preset(preset, length, depth, radius, side));
        }
        (Some(Some(_)), None) | (None, _) => {}
    }
    let Some(shape) = &mut project.coil_shape else {
        hint(
            ui,
            "Flat coil. Choose L, U (C) or G for a coil that wraps around the unit.",
        );
        if extent.is_none() {
            hint(ui, "Enter the finned length and core depth to place bends.");
        }
        return;
    };
    if project.cabinet.is_some() {
        data(ui, "Air enters", shape.air_inlet.label());
        hint(
            ui,
            "Set by the air direction of the cabinet on the Airside page.",
        );
    } else {
        choice(ui, "Air enters")
            .selected_text(shape.air_inlet.label())
            .show_ui(ui, |ui| {
                for side in AirInletSide::ALL {
                    ui.selectable_value(&mut shape.air_inlet, side, side.label());
                }
            });
    }
    hint(
        ui,
        "Bend starts are developed lengths on the mid-depth line from the x = 0 end. \
             The air flow factor scales the face mass flux over a bend: leave it at 1 \
             unless it is measured.",
    );
    let mut remove = None;
    for (index, bend) in shape.bends.iter_mut().enumerate() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(strong(format!("Bend {}", index + 1), 14.0));
            if icon_button(ui, icon::REMOVE, "Remove this bend").clicked() {
                remove = Some(index);
            }
        });
        length(ui, "Start", &mut bend.start_m);
        let mut degrees = bend.angle_rad.to_degrees();
        if number(ui, "Angle", &mut degrees, "°", 0.5) {
            bend.angle_rad = degrees.to_radians();
        }
        length(ui, "Inner-face radius", &mut bend.inner_radius_m);
        // The cabinet airflow sets the air over the bends.
        if project.cabinet.is_none() || bend.air_flow_factor != 1.0 {
            number(ui, "Air flow factor", &mut bend.air_flow_factor, "", 0.01);
        }
    }
    if let Some(index) = remove {
        shape.bends.remove(index);
    }
    if shape.bends.len() < MAX_BENDS && ui.button("Add bend").clicked() {
        let depth = extent.map_or(0.0, |(_, depth)| depth);
        let next = shape.bends.last().map_or(
            CoilBend {
                start_m: LengthM(0.0),
                angle_rad: std::f64::consts::FRAC_PI_2,
                inner_radius_m: LengthM(STARTING_INNER_RADIUS_M),
                air_flow_factor: 1.0,
            },
            |last| CoilBend {
                start_m: LengthM(last.start_m.0 + CoilShape::arc_m(last, depth)),
                air_flow_factor: 1.0,
                ..*last
            },
        );
        shape.bends.push(next);
    }
    if shape.bends.is_empty() {
        project.coil_shape = None;
        return;
    }
    let Some((length, depth)) = extent else {
        ui.label("Enter the finned length and core depth to place bends.");
        return;
    };
    let shape = project.coil_shape.as_ref().expect("bent coil");
    if let Err(error) = shape.validate(length, depth) {
        ui.colored_label(error_color(dark), error.to_string());
        return;
    }
    if let Ok(outline) = Outline::plan(project) {
        plan(ui, &outline, dark);
    }
    if project.setup.model.is_microchannel() {
        hint(
            ui,
            "Flat tubes bend within their own depth, so the tube length stays.",
        );
        return;
    }
    let Ok(plan) = project.row_plan() else {
        return;
    };
    let own = project.own_row_lengths().is_some();
    for (row, run) in (1..).zip(&plan.rows) {
        let (name, value) = if own {
            ("ends at", run.end_m)
        } else {
            ("tube length", run.length_m)
        };
        data(
            ui,
            &format!("Row {row} {name}"),
            format!("{:.1} mm", value * 1000.0),
        );
    }
    if own {
        hint(
            ui,
            "Row ends are measured on the mid-depth line, as the bend starts are.",
        );
    }
}

/// Plan view of the bent core: the faces that the air enters in the accent
/// colour.
fn plan(ui: &mut Ui, outline: &Outline, dark: bool) {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &[x, y] in &outline.polygon {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    ui.add_space(6.0);
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), 170.0), egui::Sense::hover());
    let area = response.rect.shrink(18.0);
    painter.rect_filled(response.rect, 8.0, super::viewport::DEEP);
    let scale = (f64::from(area.width()) / (max_x - min_x).max(1e-9))
        .min(f64::from(area.height()) / (max_y - min_y).max(1e-9));
    let offset = vec2(
        0.5 * (area.width() - ((max_x - min_x) * scale) as f32),
        0.5 * (area.height() - ((max_y - min_y) * scale) as f32),
    );
    let screen = |[x, y]: [f64; 2]| -> Pos2 {
        pos2(
            area.left() + ((x - min_x) * scale) as f32,
            area.bottom() - ((y - min_y) * scale) as f32,
        ) + vec2(offset.x, -offset.y)
    };
    let line = |points: &[[f64; 2]]| points.iter().copied().map(screen).collect::<Vec<_>>();
    painter.add(egui::Shape::closed_line(
        line(&outline.polygon),
        Stroke::new(1.5_f32, muted(dark)),
    ));
    for inlet in &outline.inlets {
        painter.add(egui::Shape::line(
            line(inlet),
            Stroke::new(3.0_f32, accent(dark)),
        ));
    }
    // Above the x = 0 end, at the inner face of the coil.
    let inner = outline
        .start
        .into_iter()
        .max_by(|a, b| a[1].total_cmp(&b[1]));
    painter.text(
        screen(inner.unwrap_or_default()),
        egui::Align2::LEFT_BOTTOM,
        "x = 0",
        egui::FontId::proportional(11.0),
        muted(dark),
    );
    hint(ui, "Plan view · air-inlet face highlighted");
}
