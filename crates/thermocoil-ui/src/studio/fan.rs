use eframe::egui::{self, Align2, DragValue, FontId, Sense, Shape, Stroke, Ui, pos2, vec2};
use thermocoil_core::fan::{
    FanFlowWindow, FanPoint, FanPressure, FanSpeed, FanSystem, MAX_FAN_POINTS, MAX_FAN_SPEEDS,
};
use thermocoil_solver::FanOperatingPoint;
use thermocoil_ui::study_form::figures;

use super::{
    colors, data, hint, icon, icon_button, number, section, segmented,
    style::{field, suffix, ticks},
    text,
};

const BLANK_POINTS: usize = 4;

/// The unit of the flow fields. Projects always store m³/s.
#[derive(Clone, Copy, PartialEq)]
enum FlowUnit {
    CubicMetresPerHour,
    CubicMetresPerSecond,
}

impl FlowUnit {
    fn symbol(self) -> &'static str {
        match self {
            Self::CubicMetresPerHour => "m³/h",
            Self::CubicMetresPerSecond => "m³/s",
        }
    }

    fn per_m3_s(self) -> f64 {
        match self {
            Self::CubicMetresPerHour => 3600.0,
            Self::CubicMetresPerSecond => 1.0,
        }
    }

    fn drag<'a>(self, shown: &'a mut f64) -> DragValue<'a> {
        let (speed, decimals) = match self {
            Self::CubicMetresPerHour => (10.0, 1),
            Self::CubicMetresPerSecond => (0.005, 5),
        };
        DragValue::new(shown)
            .speed(speed)
            .range(0.0..=f64::MAX)
            .max_decimals(decimals)
    }
}

/// `flows` are the fan flows of a current rating, for the chart. `cabinet` says
/// that the fans stand in a cabinet with a calculated airflow.
pub(super) fn edit(ui: &mut Ui, system: &mut Option<FanSystem>, flows: &[f64], cabinet: bool) {
    section(ui, "Fan");
    let mut enabled = system.is_some();
    if ui
        .checkbox(&mut enabled, "Find the airflow from a fan curve")
        .changed()
    {
        *system = enabled.then(|| FanSystem {
            source: String::new(),
            reference_air_density_kg_m3: 1.2,
            pressure_basis: FanPressure::Static,
            speed_rpm: None,
            points: vec![FanPoint::default(); BLANK_POINTS],
            other_speeds: Vec::new(),
            external_resistance_pa_s2_m6: 0.0,
            flow_window: None,
        });
    }
    let Some(system) = system else { return };
    hint(
        ui,
        if cabinet {
            "The curve is for one fan. Every fan in the cabinet follows it, and its flow comes from the cabinet airflow."
        } else {
            "For a water coil or a complete dry condenser with uniform inlet air and a calculated air film."
        },
    );
    text(
        ui,
        "Fan name and data source",
        &mut system.source,
        "Axial fan 500 mm, supplier chart",
    );
    ui.add_space(4.0);
    ui.label("Pressure on the fan curve");
    segmented(
        ui,
        &mut system.pressure_basis,
        &[
            (FanPressure::Static, "Static"),
            (FanPressure::Total, "Total"),
        ],
    );
    hint(
        ui,
        match system.pressure_basis {
            FanPressure::Static => {
                "The velocity pressure at the fan outlet is lost, as when the fan blows to open air."
            }
            FanPressure::Total if cabinet => {
                "The velocity pressure at the fan opening is taken off, as when the fan blows to open air."
            }
            FanPressure::Total => {
                "Add the loss at the fan outlet to the external resistance. Without it the airflow is too high."
            }
        },
    );
    number(
        ui,
        "Reference air density",
        &mut system.reference_air_density_kg_m3,
        "kg/m³",
        0.01,
    );
    number(
        ui,
        "External resistance at reference density",
        &mut system.external_resistance_pa_s2_m6,
        "Pa·s²/m⁶",
        0.1,
    );

    section(ui, "Fan curves");
    let unit_id = egui::Id::new("fan_flow_unit");
    let mut unit = ui.data_mut(|d| *d.get_temp_mut_or(unit_id, FlowUnit::CubicMetresPerHour));
    segmented(
        ui,
        &mut unit,
        &[
            (FlowUnit::CubicMetresPerHour, "m³/h"),
            (FlowUnit::CubicMetresPerSecond, "m³/s"),
        ],
    );
    ui.data_mut(|d| d.insert_temp(unit_id, unit));
    speeds(ui, system);
    curve(ui, system, unit);
    chart(ui, system, unit, flows);
    if !cabinet {
        flow_window(ui, system, unit);
    }
}

/// Chooses the speed to rate, and adds, renames and removes speeds.
fn speeds(ui: &mut Ui, system: &mut FanSystem) {
    let entered = system.speeds();
    if let Some(current) = system.speed_rpm
        && entered.len() > 1
    {
        ui.add_space(4.0);
        ui.label("Speed to rate (rpm)");
        let labels: Vec<String> = entered.iter().map(|s| figures(*s)).collect();
        let options: Vec<(f64, &str)> = entered
            .iter()
            .zip(&labels)
            .map(|(s, l)| (*s, l.as_str()))
            .collect();
        let mut chosen = current;
        segmented(ui, &mut chosen, &options);
        if chosen != current {
            system.select_speed(chosen);
        }
    }
    let mut rpm = system.speed_rpm.unwrap_or(0.0);
    let changed = field(ui, "Speed of this curve", |ui, size| {
        let drag = DragValue::new(&mut rpm)
            .speed(1.0)
            .range(0.0..=f64::MAX)
            .max_decimals(1)
            // A typed speed passes through values that other curves may have.
            .update_while_editing(false)
            .suffix(suffix("rpm"));
        ui.add_sized(size, drag).changed()
    });
    if changed && !system.other_speeds.iter().any(|s| s.speed_rpm == rpm) {
        if rpm > 0.0 {
            system.speed_rpm = Some(rpm);
        } else if system.other_speeds.is_empty() {
            system.speed_rpm = None;
        }
    }
    ui.horizontal_wrapped(|ui| {
        let room = entered.len() < MAX_FAN_SPEEDS;
        let add = ui
            .add_enabled(
                room && system.speed_rpm.is_some(),
                egui::Button::new("Add speed"),
            )
            .on_hover_text("Starts with the same pressures and empty flows")
            .on_disabled_hover_text("Enter the speed of this curve first");
        if add.clicked() {
            add_speed(system, &entered);
        }
        if !system.other_speeds.is_empty() && ui.button("Remove this speed").clicked() {
            let next = system.other_speeds.remove(0);
            system.speed_rpm = Some(next.speed_rpm);
            system.points = next.points;
        }
    });
}

/// Adds a curve above the fastest one and selects it.
fn add_speed(system: &mut FanSystem, entered: &[f64]) {
    let (Some(fastest), true) = (entered.last(), system.speed_rpm.is_some()) else {
        return;
    };
    let step = match entered {
        [.., a, b] => b - a,
        _ => 50.0,
    };
    let speed_rpm = fastest + step;
    let points = system
        .points
        .iter()
        .map(|p| FanPoint {
            volume_flow_m3_s: 0.0,
            pressure_rise_pa: p.pressure_rise_pa,
            shaft_power_w: p.shaft_power_w.map(|_| 0.0),
        })
        .collect();
    system.other_speeds.push(FanSpeed { speed_rpm, points });
    system.select_speed(speed_rpm);
}

/// The table of the curve being rated.
fn curve(ui: &mut Ui, system: &mut FanSystem, unit: FlowUnit) {
    let mut powered = system.points.iter().any(|p| p.shaft_power_w.is_some());
    if ui
        .checkbox(&mut powered, "Include shaft power")
        .on_hover_text("Results then give the shaft power and fan efficiency")
        .changed()
    {
        if system.points.is_empty() {
            system.points = vec![FanPoint::default(); BLANK_POINTS];
        }
        for point in &mut system.points {
            point.shaft_power_w = powered.then_some(0.0);
        }
    }
    let columns = if powered { 3.0 } else { 2.0 };
    let gap = ui.spacing().item_spacing.x;
    // Leaves room for the remove button, so the table never widens the panel.
    let width = ((ui.available_width() - 48.0 - columns * gap) / columns).clamp(56.0, 120.0);
    let size = vec2(width, 26.0);
    let basis = match system.pressure_basis {
        FanPressure::Static => "Static (Pa)",
        FanPressure::Total => "Total (Pa)",
    };
    let mut remove = None;
    egui::Grid::new("fan_curve_points")
        .num_columns(columns as usize + 1)
        .spacing(vec2(gap, 4.0))
        .show(ui, |ui| {
            ui.label(format!("Flow ({})", unit.symbol()));
            ui.label(basis);
            if powered {
                ui.label("Shaft (W)");
            }
            ui.end_row();
            for (index, point) in system.points.iter_mut().enumerate() {
                let mut flow = point.volume_flow_m3_s * unit.per_m3_s();
                if ui.add_sized(size, unit.drag(&mut flow)).changed() {
                    point.volume_flow_m3_s = flow / unit.per_m3_s();
                }
                ui.add_sized(
                    size,
                    DragValue::new(&mut point.pressure_rise_pa)
                        .speed(0.5)
                        .range(0.0..=f64::MAX),
                );
                if powered {
                    let mut power = point.shaft_power_w.unwrap_or(0.0);
                    let drag = DragValue::new(&mut power).speed(1.0).range(0.0..=f64::MAX);
                    if ui.add_sized(size, drag).changed() || point.shaft_power_w.is_none() {
                        point.shaft_power_w = Some(power);
                    }
                }
                if icon_button(ui, icon::REMOVE, "Remove this point").clicked() {
                    remove = Some(index);
                }
                ui.end_row();
            }
        });
    if let Some(index) = remove {
        system.points.remove(index);
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                system.points.len() < MAX_FAN_POINTS,
                egui::Button::new("Add point"),
            )
            .clicked()
        {
            system.points.push(FanPoint {
                shaft_power_w: powered.then_some(0.0),
                ..FanPoint::default()
            });
        }
        // Charts are often read from high flow to low.
        let filled = system.points.iter().all(|p| p.volume_flow_m3_s > 0.0);
        if filled
            && !system.points.is_sorted_by_key(|p| p.volume_flow_m3_s)
            && ui.button("Sort by flow").clicked()
        {
            system
                .points
                .sort_by(|a, b| a.volume_flow_m3_s.total_cmp(&b.volume_flow_m3_s));
        }
    });
}

/// Pressure against flow for every speed. The rated curve stands out.
fn chart(ui: &mut Ui, system: &FanSystem, unit: FlowUnit, flows: &[f64]) {
    let shown = |points: &[FanPoint]| -> Vec<(f64, f64, Option<f64>)> {
        points
            .iter()
            .filter(|p| p.volume_flow_m3_s > 0.0)
            .map(|p| {
                (
                    p.volume_flow_m3_s * unit.per_m3_s(),
                    p.pressure_rise_pa,
                    p.shaft_power_w,
                )
            })
            .collect()
    };
    let rated = shown(&system.points);
    let others: Vec<_> = system
        .other_speeds
        .iter()
        .map(|s| (s.speed_rpm, shown(&s.points)))
        .filter(|(_, points)| points.len() > 1)
        .collect();
    if rated.len() < 2 && others.is_empty() {
        return;
    }
    let all = || rated.iter().chain(others.iter().flat_map(|(_, p)| p));
    let (x0, x1) = all().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
        (lo.min(p.0), hi.max(p.0))
    });
    let top = all().fold(0.0_f64, |hi, p| hi.max(p.1));
    if !(x1 > x0 && top > 0.0) {
        return;
    }
    let pad = 0.06 * (x1 - x0);
    let (x0, x1, y1) = ((x0 - pad).max(0.0), x1 + pad, 1.15 * top);
    let c = colors(ui);
    let font = FontId::proportional(11.5);
    ui.add_space(6.0);
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), 210.0), Sense::hover());
    let mut area = response.rect;
    area.min += vec2(34.0, 20.0);
    area.max -= vec2(18.0, 38.0);
    let screen = |x: f64, y: f64| {
        pos2(
            area.left() + ((x - x0) / (x1 - x0)) as f32 * area.width(),
            area.bottom() - (y / y1) as f32 * area.height(),
        )
    };
    for tick in ticks(0.0, y1) {
        let at = screen(x0, tick);
        painter.line_segment([at, pos2(area.right(), at.y)], Stroke::new(1.0_f32, c.line));
        painter.text(
            at - vec2(6.0, 0.0),
            Align2::RIGHT_CENTER,
            figures(tick),
            font.clone(),
            c.muted,
        );
    }
    // Five-digit flows need more room than five labels leave.
    for tick in ticks(x0, x1).into_iter().step_by(2) {
        painter.text(
            screen(tick, 0.0) + vec2(0.0, 5.0),
            Align2::CENTER_TOP,
            figures(tick),
            font.clone(),
            c.muted,
        );
    }
    painter.text(
        response.rect.left_top(),
        Align2::LEFT_TOP,
        format!(
            "{} pressure (Pa) at {} kg/m³",
            match system.pressure_basis {
                FanPressure::Static => "Static",
                FanPressure::Total => "Total",
            },
            figures(system.reference_air_density_kg_m3)
        ),
        font.clone(),
        c.text,
    );
    painter.text(
        pos2(area.center().x, response.rect.bottom()),
        Align2::CENTER_BOTTOM,
        format!("Airflow ({})", unit.symbol()),
        font.clone(),
        c.text,
    );
    let draw = |points: &[(f64, f64, Option<f64>)], speed: Option<f64>, rated: bool| {
        let color = if rated { c.accent } else { c.muted };
        let line: Vec<_> = points.iter().map(|p| screen(p.0, p.1)).collect();
        let Some(&start) = line.first() else { return };
        let width = if rated { 2.0_f32 } else { 1.0 };
        painter.add(Shape::line(line.clone(), Stroke::new(width, color)));
        if rated {
            for at in line {
                painter.circle(at, 4.0, color, Stroke::new(1.5_f32, c.surface));
            }
        }
        if let Some(speed) = speed {
            painter.text(
                start - vec2(0.0, 6.0),
                Align2::CENTER_BOTTOM,
                figures(speed),
                font.clone(),
                if rated { c.text } else { c.muted },
            );
        }
    };
    for (speed, points) in &others {
        draw(points, Some(*speed), false);
    }
    draw(&rated, system.speed_rpm, true);
    for flow in flows {
        let flow = flow * unit.per_m3_s();
        let Some(pair) = rated.windows(2).find(|p| (p[0].0..=p[1].0).contains(&flow)) else {
            continue;
        };
        let share = (flow - pair[0].0) / (pair[1].0 - pair[0].0);
        let at = screen(flow, pair[0].1 + share * (pair[1].1 - pair[0].1));
        let diamond = [(0.0, -7.0), (7.0, 0.0), (0.0, 7.0), (-7.0, 0.0)]
            .map(|(dx, dy)| at + vec2(dx, dy))
            .to_vec();
        painter.add(Shape::convex_polygon(
            diamond,
            c.text,
            Stroke::new(2.0_f32, c.surface),
        ));
    }
    if !flows.is_empty() {
        hint(
            ui,
            if flows.len() == 1 {
                "The diamond is the operating point of the last rating."
            } else {
                "The diamonds are the operating points of the fans in the last rating."
            },
        );
    }
    let nearest = response.hover_pos().and_then(|at| {
        others
            .iter()
            .map(|(s, p)| (Some(*s), p))
            .chain([(system.speed_rpm, &rated)])
            .flat_map(|(s, points)| points.iter().map(move |p| (s, *p)))
            .map(|(s, p)| (s, p, screen(p.0, p.1).distance(at)))
            .filter(|(_, _, distance)| *distance < 16.0)
            .min_by(|a, b| a.2.total_cmp(&b.2))
    });
    if let Some((speed, (flow, rise, power), _)) = nearest {
        painter.circle_stroke(screen(flow, rise), 7.0, Stroke::new(1.5_f32, c.text));
        let mut lines = Vec::new();
        if let Some(speed) = speed {
            lines.push(format!("{} rpm", figures(speed)));
        }
        lines.push(format!("{} {}", figures(flow), unit.symbol()));
        lines.push(format!("{} Pa", figures(rise)));
        if let Some(power) = power {
            lines.push(format!("{} W shaft", figures(power)));
        }
        response.on_hover_text_at_pointer(lines.join("\n"));
    }
}

fn flow_window(ui: &mut Ui, system: &mut FanSystem, unit: FlowUnit) {
    let mut bounded = system.flow_window.is_some();
    if ui
        .checkbox(&mut bounded, "Limit flow search")
        .on_hover_text("Only needed when a trial airflow leaves the range of the coil models")
        .changed()
    {
        system.flow_window = bounded.then(|| FanFlowWindow {
            minimum_m3_s: system.points.first().map_or(0.0, |p| p.volume_flow_m3_s),
            maximum_m3_s: system.points.last().map_or(0.0, |p| p.volume_flow_m3_s),
        });
    }
    if let Some(window) = &mut system.flow_window {
        for (label, value) in [
            ("Minimum inlet flow", &mut window.minimum_m3_s),
            ("Maximum inlet flow", &mut window.maximum_m3_s),
        ] {
            let mut flow = *value * unit.per_m3_s();
            let changed = field(ui, label, |ui, size| {
                let drag = unit.drag(&mut flow).suffix(suffix(unit.symbol()));
                ui.add_sized(size, drag).changed()
            });
            if changed {
                *value = flow / unit.per_m3_s();
            }
        }
    }
}

/// `cabinet` says that the point is the mean of the fans in a cabinet.
pub(super) fn results(ui: &mut Ui, point: FanOperatingPoint, cabinet: bool) {
    section(ui, "Fan operating point");
    if let Some(speed) = point.speed_rpm {
        data(ui, "Fan speed", format!("{} rpm", figures(speed)));
    }
    data(
        ui,
        "Inlet volume flow",
        format!(
            "{:.4} m³/s ({:.0} m³/h)",
            point.volume_flow_m3_s,
            point.volume_flow_m3_s * 3600.0
        ),
    );
    data(
        ui,
        "Dry-air mass flow",
        format!("{:.5} kg/s", point.dry_air_mass_flow_kg_s),
    );
    let basis = point.pressure_basis.label();
    data(
        ui,
        &format!("Fan {basis} pressure rise"),
        format!("{:.3} Pa", point.fan_pressure_rise_pa),
    );
    data(
        ui,
        "Coil total pressure loss",
        format!("{:.3} Pa", point.coil_total_pressure_loss_pa),
    );
    data(
        ui,
        if cabinet {
            "Cabinet, outlet and external loss"
        } else {
            "External total pressure loss"
        },
        format!("{:.3} Pa", point.external_total_pressure_loss_pa),
    );
    if let Some(power) = point.shaft_power_w {
        data(ui, "Fan shaft power", format!("{power:.0} W"));
    }
    if let Some(efficiency) = point.fan_efficiency {
        data(
            ui,
            &format!("Fan {basis} efficiency"),
            format!("{:.1} %", 100.0 * efficiency),
        );
    }
    data(
        ui,
        "Pressure balance residual",
        format!(
            "{:.2e} Pa · {} ratings",
            point.pressure_residual_pa, point.evaluations
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_new_speed_keeps_the_pressures_and_the_other_curves() {
        let point = |flow, rise| FanPoint {
            volume_flow_m3_s: flow,
            pressure_rise_pa: rise,
            shaft_power_w: Some(900.0),
        };
        let mut system = FanSystem {
            source: "Analytical check".into(),
            reference_air_density_kg_m3: 1.2,
            pressure_basis: FanPressure::Static,
            speed_rpm: Some(900.0),
            points: vec![point(3.4, 100.0), point(4.7, 0.0)],
            other_speeds: Vec::new(),
            external_resistance_pa_s2_m6: 0.0,
            flow_window: None,
        };
        let first = system.points.clone();
        let entered = system.speeds();
        add_speed(&mut system, &entered);
        assert_eq!(system.speeds(), [900.0, 950.0]);
        assert_eq!(system.speed_rpm, Some(950.0));
        assert_eq!(system.points[0].pressure_rise_pa, 100.0);
        assert_eq!(system.points[0].volume_flow_m3_s, 0.0);
        system.select_speed(900.0);
        assert_eq!(system.points, first);
    }
}
