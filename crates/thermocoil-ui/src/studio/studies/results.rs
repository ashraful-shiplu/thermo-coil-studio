//! Study results: a chart, a sortable table and the selected design.

use eframe::egui::{
    self, Align2, ComboBox, CornerRadius, FontId, Sense, Shape, Stroke, Ui, pos2, vec2,
};
use thermocoil_core::model::Project;
use thermocoil_solver::study::{Case, Constraint, Level, Metric, Sampling, Status, StudyReport};
use thermocoil_ui::study_form as study;

use super::{
    super::style::{Palette, card, colors, hint, icon, metrics, primary, section, strong, ticks},
    level_number,
};

const ROW: f32 = 27.0;

/// A quantity of a design: its number, a varied parameter or a result.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Id,
    /// The generation of a genetic search.
    Generation,
    Level(usize),
    Result(Metric),
    State,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    Best,
    Meets,
    Outside,
    Failed,
}

impl Standing {
    /// The confirmed rating decides where there is one, as for the values.
    fn of(report: &StudyReport, case: &Case) -> Self {
        if report.verified_front.contains(&case.id) {
            Self::Best
        } else {
            match latest(report, case).status {
                Status::Feasible => Self::Meets,
                Status::Infeasible => Self::Outside,
                Status::Failed => Self::Failed,
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Best => "Best",
            Self::Meets => "Meets limits",
            Self::Outside => "Outside limits",
            Self::Failed => "Not rated",
        }
    }
}

pub(super) struct View {
    selected: Option<usize>,
    x: Column,
    y: Metric,
    sort: Column,
    descending: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            selected: None,
            x: Column::Id,
            y: Metric::HeatToAirW,
            sort: Column::Id,
            descending: false,
        }
    }
}

/// The confirmed rating of a design when there is one.
fn latest<'a>(report: &'a StudyReport, case: &'a Case) -> &'a Case {
    report
        .verified
        .iter()
        .find(|v| v.id == case.id)
        .unwrap_or(case)
}

fn value(report: &StudyReport, case: &Case, column: Column) -> Option<f64> {
    match column {
        Column::Id => Some(case.id as f64),
        Column::Generation => report.spec.generation(case.id).map(|g| g as f64),
        Column::Level(index) => {
            let shown = study::variable(report.spec.axes.get(index)?.variable);
            case.levels.get(index).map(|level| match level {
                Level::Number(n) => shown.shown(*n),
                other => level_number(other),
            })
        }
        Column::Result(metric) => latest(report, case)
            .metric(metric)
            .map(|v| study::metric(metric).shown(v)),
        Column::State => Some(f64::from(Standing::of(report, case) as u8)),
    }
}

/// Results with a value in at least one design.
fn known(report: &StudyReport) -> Vec<Metric> {
    Metric::ALL
        .into_iter()
        .filter(|&m| {
            // A heating coil's cooling capacity is its heat with a minus sign.
            let sign = m != Metric::CoolingDutyW && m != Metric::HeatToAirW;
            report
                .baseline
                .iter()
                .chain(report.designs())
                .filter_map(|c| c.metric(m))
                .any(|v| sign || v > 0.0)
        })
        .collect()
}

impl View {
    pub(super) fn for_report(report: &StudyReport) -> Self {
        let known = known(report);
        let goals: Vec<Metric> = report.spec.objectives.iter().map(|o| o.metric).collect();
        let y = goals
            .iter()
            .chain(&known)
            .copied()
            .find(|m| known.contains(m))
            .unwrap_or(Metric::HeatToAirW);
        Self {
            selected: report.verified_front.first().copied(),
            x: Column::Level(0),
            y,
            ..Self::default()
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        report: &StudyReport,
        busy: bool,
    ) -> Option<Result<Project, String>> {
        let known = known(report);
        let meets = report
            .designs()
            .filter(|c| matches!(Standing::of(report, c), Standing::Best | Standing::Meets))
            .count();
        let heat = study::metric(self.y);
        metrics(
            ui,
            [
                (
                    "Designs rated",
                    format!("{} of {}", report.designs().count(), report.candidate_count),
                ),
                ("Meet the limits", meets.to_string()),
                ("Best designs", report.verified_front.len().to_string()),
                (
                    "Current design",
                    report
                        .baseline
                        .as_ref()
                        .and_then(|b| b.metric(self.y))
                        .map_or_else(|| "–".into(), |v| heat.text(v)),
                ),
            ],
        );
        ui.add_space(4.0);
        card(ui, |ui| self.chart(ui, report, &known));
        let mut opened = None;
        let selected = self
            .selected
            .and_then(|id| report.designs().find(|c| c.id == id));
        if let Some(case) = selected {
            card(ui, |ui| opened = design(ui, report, case, &known, busy));
        }
        if report.spec.sampling == Sampling::LocalSensitivity && !report.sensitivity.is_empty() {
            card(ui, |ui| sensitivity(ui, report));
        }
        card(ui, |ui| self.table(ui, report, &known));
        opened
    }

    fn chart(&mut self, ui: &mut Ui, report: &StudyReport, known: &[Metric]) {
        let name = |column| match column {
            Column::Level(i) => report
                .spec
                .axes
                .get(i)
                .map_or_else(String::new, |a| study::variable(a.variable).heading()),
            Column::Result(m) => study::metric(m).heading(),
            Column::Generation => "Generation".into(),
            Column::Id | Column::State => "Design number".into(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            ComboBox::from_id_salt("study-y")
                .width(200.0)
                .selected_text(name(Column::Result(self.y)))
                .show_ui(ui, |ui| {
                    for &m in known {
                        ui.selectable_value(&mut self.y, m, name(Column::Result(m)));
                    }
                });
            ui.label("against");
            ComboBox::from_id_salt("study-x")
                .width(200.0)
                .selected_text(name(self.x))
                .show_ui(ui, |ui| {
                    let levels = (0..report.spec.axes.len()).map(Column::Level);
                    let results = known.iter().map(|&m| Column::Result(m));
                    let generation = report.spec.generation(1).map(|_| Column::Generation);
                    for column in levels.chain(results).chain([Column::Id]).chain(generation) {
                        ui.selectable_value(&mut self.x, column, name(column));
                    }
                });
        });
        let points: Vec<(usize, Standing, f64, f64)> = report
            .designs()
            .filter_map(|c| {
                let x = value(report, c, self.x)?;
                let y = value(report, c, Column::Result(self.y))?;
                Some((c.id, Standing::of(report, c), x, y))
            })
            .collect();
        let now = report.baseline.as_ref().and_then(|b| {
            let y = value(report, b, Column::Result(self.y))?;
            let x = match self.x {
                Column::Level(i) => {
                    let v = report.spec.axes.get(i)?.variable;
                    match v.get(&report.project).ok()? {
                        Level::Number(n) => study::variable(v).shown(n),
                        other => level_number(&other),
                    }
                }
                Column::Result(_) => value(report, b, self.x)?,
                Column::Id | Column::Generation | Column::State => return None,
            };
            Some((x, y))
        });
        let c = colors(ui);
        let (response, painter) =
            ui.allocate_painter(vec2(ui.available_width(), 300.0), Sense::click());
        let font = FontId::proportional(12.0);
        if points.is_empty() {
            painter.text(
                response.rect.center(),
                Align2::CENTER_CENTER,
                "No design has a value for this result.",
                FontId::proportional(14.0),
                c.muted,
            );
            return;
        }
        let bounds = |values: &mut dyn Iterator<Item = f64>| {
            let (lo, hi) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                (lo.min(v), hi.max(v))
            });
            let pad = if hi > lo {
                0.06 * (hi - lo)
            } else {
                0.05 * hi.abs().max(1e-6)
            };
            (lo - pad, hi + pad)
        };
        let (x0, x1) = bounds(&mut points.iter().map(|p| p.2).chain(now.map(|n| n.0)));
        let (y0, y1) = bounds(&mut points.iter().map(|p| p.3).chain(now.map(|n| n.1)));
        let mut area = response.rect;
        area.min += vec2(62.0, 10.0);
        area.max -= vec2(12.0, 42.0);
        let screen = |x: f64, y: f64| {
            pos2(
                area.left() + ((x - x0) / (x1 - x0)) as f32 * area.width(),
                area.bottom() - ((y - y0) / (y1 - y0)) as f32 * area.height(),
            )
        };
        let grid = Stroke::new(1.0_f32, c.line);
        for tick in ticks(y0, y1) {
            let at = screen(x0, tick);
            painter.line_segment([at, pos2(area.right(), at.y)], grid);
            painter.text(
                at - vec2(8.0, 0.0),
                Align2::RIGHT_CENTER,
                study::figures(tick),
                font.clone(),
                c.muted,
            );
        }
        let arrangement = match self.x {
            Column::Level(i) => points
                .first()
                .and_then(|p| report.designs().find(|c| c.id == p.0))
                .is_some_and(|c| matches!(c.levels.get(i), Some(Level::Arrangement(_)))),
            _ => false,
        };
        if arrangement {
            let axis = match self.x {
                Column::Level(i) => i,
                _ => 0,
            };
            let mut named: Vec<f64> = Vec::new();
            for case in report.designs() {
                let level = case.levels[axis];
                let x = level_number(&level);
                if !named.contains(&x) {
                    named.push(x);
                    painter.text(
                        screen(x, y0) + vec2(0.0, 7.0),
                        Align2::CENTER_TOP,
                        study::level_text(report.spec.axes[axis].variable, level),
                        font.clone(),
                        c.muted,
                    );
                }
            }
        } else {
            for tick in ticks(x0, x1) {
                painter.text(
                    screen(tick, y0) + vec2(0.0, 7.0),
                    Align2::CENTER_TOP,
                    study::figures(tick),
                    font.clone(),
                    c.muted,
                );
            }
        }
        painter.line_segment([area.left_bottom(), area.right_bottom()], grid);
        painter.text(
            pos2(area.center().x, response.rect.bottom()),
            Align2::CENTER_BOTTOM,
            name(self.x),
            font.clone(),
            c.text,
        );
        let surface = Stroke::new(2.0_f32, c.surface);
        // The best designs are drawn last, on top.
        for layer in [Standing::Outside, Standing::Meets, Standing::Best] {
            for &(_, _, x, y) in points.iter().filter(|p| p.1 == layer) {
                mark(&painter, screen(x, y), layer, &c);
            }
        }
        if let Some((x, y)) = now {
            let at = screen(x, y);
            let diamond = [(0.0, -7.0), (7.0, 0.0), (0.0, 7.0), (-7.0, 0.0)]
                .map(|(dx, dy)| at + vec2(dx, dy))
                .to_vec();
            painter.add(Shape::convex_polygon(diamond, c.text, surface));
        }
        if let Some(p) = points.iter().find(|p| Some(p.0) == self.selected) {
            let ring = Stroke::new(2.0_f32, c.text);
            painter.circle_stroke(screen(p.2, p.3), 9.0, ring);
        }
        let nearest = response.hover_pos().and_then(|at| {
            points
                .iter()
                .map(|p| (p, screen(p.2, p.3).distance(at)))
                .filter(|(_, distance)| *distance < 24.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(p, _)| *p)
        });
        if let Some((id, standing, x, y)) = nearest
            && let Some(case) = report.designs().find(|case| case.id == id)
        {
            painter.circle_stroke(screen(x, y), 9.0, Stroke::new(1.5_f32, c.muted));
            if response.clicked() {
                self.selected = Some(id);
            }
            let mut lines = vec![format!("Design {id}: {}", standing.label().to_lowercase())];
            for (axis, level) in report.spec.axes.iter().zip(&case.levels) {
                lines.push(format!(
                    "{}: {}",
                    study::variable(axis.variable).name,
                    study::level_text(axis.variable, *level)
                ));
            }
            for m in [Some(self.y), result_of(self.x)].into_iter().flatten() {
                if let Some(v) = latest(report, case).metric(m) {
                    let q = study::metric(m);
                    lines.push(format!("{}: {}", q.name, q.text(v)));
                }
            }
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text_at_pointer(lines.join("\n"));
        }
        legend(ui, report, now.is_some());
    }

    fn table(&mut self, ui: &mut Ui, report: &StudyReport, known: &[Metric]) {
        ui.label(strong("All designs", 16.0));
        hint(ui, "Select a heading to sort, or a row to see the design.");
        let mut columns = vec![Column::Id];
        if report.spec.generation(1).is_some() {
            columns.push(Column::Generation);
        }
        columns.extend((0..report.spec.axes.len()).map(Column::Level));
        let mut wanted: Vec<Metric> = Vec::new();
        let asked = report.spec.objectives.iter().map(|o| o.metric);
        let limited = report.spec.constraints.iter().map(|c| c.metric);
        let usual = [
            Metric::HeatToAirW,
            Metric::CoolingDutyW,
            Metric::FluidPressureLossPa,
            Metric::AirPressureLossPa,
        ];
        for m in asked.chain(limited).chain(usual) {
            if known.contains(&m) && !wanted.contains(&m) {
                wanted.push(m);
            }
        }
        columns.extend(wanted.into_iter().map(Column::Result));
        columns.push(Column::State);

        let mut order: Vec<(&Case, f64)> = report
            .designs()
            .map(|c| (c, value(report, c, self.sort).unwrap_or(f64::NAN)))
            .collect();
        // Designs without a value stay at the end in both directions.
        order.sort_by(|a, b| match (a.1.is_nan(), b.1.is_nan()) {
            (false, false) if self.descending => b.1.total_cmp(&a.1),
            (false, false) => a.1.total_cmp(&b.1),
            (a, b) => a.cmp(&b),
        });

        let c = colors(ui);
        let narrow = |column: &Column| match column {
            Column::Id | Column::Generation => 46.0,
            Column::State => 108.0,
            _ => 112.0,
        };
        let natural: f32 = columns.iter().map(narrow).sum();
        // Room for the vertical scroll bar, so no horizontal one appears.
        let stretch = ((ui.available_width() - 16.0) / natural).max(1.0);
        let widths: Vec<f32> = columns.iter().map(|c| narrow(c) * stretch).collect();
        let total = natural * stretch;
        egui::ScrollArea::horizontal()
            .id_salt("study-table-x")
            .show(ui, |ui| {
                ui.set_width(total);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.horizontal(|ui| {
                    for (column, width) in columns.iter().zip(&widths) {
                        self.heading(ui, report, *column, *width, &c);
                    }
                });
                let (line, _) = ui.allocate_exact_size(vec2(total, 1.0), Sense::hover());
                ui.painter().rect_filled(line, 0, c.line);
                egui::ScrollArea::vertical()
                    .id_salt("study-table-y")
                    .max_height(12.0 * ROW)
                    // Inside the scrolling page the room left can be a
                    // sliver; the table still shows up to twelve rows.
                    .min_scrolled_height(12.0 * ROW)
                    .auto_shrink([false, true])
                    .show_rows(ui, ROW, order.len(), |ui, rows| {
                        for (case, _) in &order[rows] {
                            self.row(ui, report, case, &columns, &widths, &c);
                        }
                    });
            });
    }

    fn heading(
        &mut self,
        ui: &mut Ui,
        report: &StudyReport,
        column: Column,
        width: f32,
        c: &Palette,
    ) {
        let (name, unit) = match column {
            Column::Id => ("No.", ""),
            Column::Generation => ("Gen.", ""),
            Column::Level(i) => {
                let q = study::variable(report.spec.axes[i].variable);
                (q.name, q.unit)
            }
            Column::Result(m) => {
                let q = study::metric(m);
                (q.name, q.unit)
            }
            Column::State => ("Standing", ""),
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, 52.0), Sense::click());
        let arrow = match (self.sort == column, self.descending) {
            (false, _) => "",
            (true, false) => " ↑",
            (true, true) => " ↓",
        };
        let unit = if unit.is_empty() {
            String::new()
        } else {
            format!(" ({unit})")
        };
        let color = if response.hovered() {
            c.accent
        } else {
            c.muted
        };
        let galley = ui.painter().layout(
            format!("{name}{unit}{arrow}"),
            FontId::proportional(12.0),
            color,
            width - 10.0,
        );
        let at = rect.left_bottom() + vec2(6.0, -galley.size().y - 6.0);
        ui.painter().with_clip_rect(rect).galley(at, galley, color);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Sort by {name}"))
        });
        if response.clicked() {
            // Results start with the largest value, everything else in order.
            let first = matches!(column, Column::Result(_));
            self.descending = if self.sort == column {
                !self.descending
            } else {
                first
            };
            self.sort = column;
        }
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        report: &StudyReport,
        case: &Case,
        columns: &[Column],
        widths: &[f32],
        c: &Palette,
    ) {
        let width = widths.iter().sum();
        let (rect, response) = ui.allocate_exact_size(vec2(width, ROW), Sense::click());
        let selected = self.selected == Some(case.id);
        if selected || response.hovered() {
            let fill = if selected { c.accent_soft } else { c.hover };
            ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
        }
        let standing = Standing::of(report, case);
        let mut x = rect.left();
        for (column, width) in columns.iter().zip(widths) {
            let shown = match column {
                Column::Id => case.id.to_string(),
                Column::Generation => value(report, case, *column)
                    .map_or_else(String::new, |g| (g as usize).to_string()),
                Column::State => standing.label().into(),
                Column::Level(i) => match case.levels[*i] {
                    Level::Number(_) => {
                        value(report, case, *column).map_or_else(String::new, study::figures)
                    }
                    level => study::level_text(report.spec.axes[*i].variable, level),
                },
                Column::Result(_) => {
                    value(report, case, *column).map_or_else(|| "–".into(), study::figures)
                }
            };
            let mut left = x + 6.0;
            if *column == Column::State {
                mark(ui.painter(), pos2(left + 5.0, rect.center().y), standing, c);
                left += 18.0;
            }
            ui.painter()
                .with_clip_rect(egui::Rect::from_min_size(
                    pos2(x, rect.top()),
                    vec2(*width, ROW),
                ))
                .text(
                    pos2(left, rect.center().y),
                    Align2::LEFT_CENTER,
                    shown,
                    FontId::proportional(13.5),
                    if standing == Standing::Failed {
                        c.muted
                    } else {
                        c.text
                    },
                );
            x += width;
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                true,
                selected,
                format!("Design {}", case.id),
            )
        });
        if response.clicked() {
            self.selected = Some(case.id);
        }
    }
}

fn result_of(column: Column) -> Option<Metric> {
    match column {
        Column::Result(m) => Some(m),
        _ => None,
    }
}

/// Shape and fill both tell the standing, so it does not depend on colour.
fn mark(painter: &egui::Painter, at: egui::Pos2, standing: Standing, c: &Palette) {
    let surface = Stroke::new(1.5_f32, c.surface);
    match standing {
        Standing::Best => {
            painter.circle(at, 6.0, c.accent, surface);
        }
        Standing::Meets => {
            painter.circle(at, 4.5, c.muted, surface);
        }
        Standing::Outside => {
            painter.circle_stroke(at, 4.0, Stroke::new(1.5_f32, c.muted));
        }
        Standing::Failed => {
            let stroke = Stroke::new(1.5_f32, c.muted);
            painter.line_segment([at + vec2(-3.5, -3.5), at + vec2(3.5, 3.5)], stroke);
            painter.line_segment([at + vec2(-3.5, 3.5), at + vec2(3.5, -3.5)], stroke);
        }
    }
}

fn legend(ui: &mut Ui, report: &StudyReport, now: bool) {
    let c = colors(ui);
    ui.horizontal_wrapped(|ui| {
        for standing in [Standing::Best, Standing::Meets, Standing::Outside] {
            if !report
                .designs()
                .any(|case| Standing::of(report, case) == standing)
            {
                continue;
            }
            let (rect, _) = ui.allocate_exact_size(vec2(13.0, 18.0), Sense::hover());
            mark(ui.painter(), rect.center(), standing, &c);
            hint(ui, standing.label());
            ui.add_space(8.0);
        }
        if now {
            let (rect, _) = ui.allocate_exact_size(vec2(13.0, 18.0), Sense::hover());
            let at = rect.center();
            let diamond = [(0.0, -6.0), (6.0, 0.0), (0.0, 6.0), (-6.0, 0.0)]
                .map(|(dx, dy)| at + vec2(dx, dy))
                .to_vec();
            ui.painter()
                .add(Shape::convex_polygon(diamond, c.text, Stroke::NONE));
            hint(ui, "Current design");
        }
    });
}

/// How a design misses a limit, in shown units.
fn missed(case: &Case, limit: &Constraint) -> Option<String> {
    let q = study::metric(limit.metric);
    let Some(v) = case.metric(limit.metric) else {
        return Some(format!("{} has no value in this rating.", q.name));
    };
    if let Some(min) = limit.min.filter(|min| v < *min) {
        return Some(format!(
            "{} is {}, below the limit of {}.",
            q.name,
            q.text(v),
            q.text(min)
        ));
    }
    let max = limit.max.filter(|max| v > *max)?;
    Some(format!(
        "{} is {}, above the limit of {}.",
        q.name,
        q.text(v),
        q.text(max)
    ))
}

fn design(
    ui: &mut Ui,
    report: &StudyReport,
    case: &Case,
    known: &[Metric],
    busy: bool,
) -> Option<Result<Project, String>> {
    let c = colors(ui);
    let best = latest(report, case);
    let standing = Standing::of(report, case);
    let mut opened = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(strong(format!("Design {}", case.id), 16.0));
        hint(ui, standing.label());
        if best.segments_per_leg != case.segments_per_leg {
            let outcome = if best.rating.is_some() {
                "Confirmed"
            } else {
                "Could not be confirmed"
            };
            hint(
                ui,
                format!("{outcome} with {} cells per tube", best.segments_per_leg),
            );
        }
    });
    let baseline = report.baseline.as_ref();
    egui::Grid::new("study-design")
        .num_columns(3)
        .spacing([26.0, 5.0])
        .show(ui, |ui| {
            ui.label("");
            hint(ui, "This design");
            hint(ui, "Current design");
            ui.end_row();
            for (axis, level) in report.spec.axes.iter().zip(&case.levels) {
                ui.colored_label(c.muted, study::variable(axis.variable).name);
                ui.label(strong(study::level_text(axis.variable, *level), 14.0));
                if let Ok(now) = axis.variable.get(&report.project) {
                    ui.label(study::level_text(axis.variable, now));
                }
                ui.end_row();
            }
            if let Some(model) = report.air_film_model {
                let shown = |case: &Case| {
                    let film = case.air_film_w_m2k;
                    film.map_or_else(|| "–".to_owned(), |film| format!("{film:.1} W/(m²·K)"))
                };
                ui.colored_label(c.muted, "Air film")
                    .on_hover_text(format!("Calculated for each design by {}.", model.label()));
                ui.label(strong(shown(best), 14.0));
                ui.label(baseline.map_or_else(String::new, shown));
                ui.end_row();
            }
            for &m in known {
                let q = study::metric(m);
                let shown =
                    |case: &Case| case.metric(m).map_or_else(|| "–".to_owned(), |v| q.text(v));
                ui.colored_label(c.muted, q.name);
                ui.label(strong(shown(best), 14.0));
                ui.label(baseline.map_or_else(String::new, shown));
                ui.end_row();
            }
        });
    if best.rating.is_some() {
        for limit in &report.spec.constraints {
            if let Some(text) = missed(best, limit) {
                ui.colored_label(c.warning, text);
            }
        }
    } else {
        // Reasons of a design that was not rated: a geometry or solver message.
        for reason in &best.reasons {
            ui.colored_label(c.warning, reason);
        }
    }
    if let Some(cost) = &best.cost {
        ui.collapsing("Cost lines", |ui| {
            for line in &cost.lines {
                ui.label(format!(
                    "{}: {} {} at {:.2} = {:.2} {}",
                    line.name,
                    study::figures(line.quantity),
                    line.unit,
                    line.rate,
                    line.amount,
                    cost.currency
                ))
                .on_hover_text(&line.source);
            }
        });
    }
    ui.add_space(4.0);
    let open = primary(ui, icon::OPEN, "Open this design");
    if ui
        .add_enabled(!busy && best.rating.is_some(), open)
        .on_hover_text(
            "Opens the design as a new project. Your current project file stays as it is.",
        )
        .clicked()
    {
        let project = if standing == Standing::Best {
            report.recommended_project(case.id)
        } else {
            report.candidate_project(case.id)
        };
        opened = Some(project.map_err(|e| e.to_string()));
    }
    opened
}

fn sensitivity(ui: &mut Ui, report: &StudyReport) {
    ui.label(strong("Sensitivity", 16.0));
    hint(ui, "Change of each result around the current design.");
    let mut last = None;
    for s in &report.sensitivity {
        let (v, m) = (study::variable(s.variable), study::metric(s.metric));
        if last != Some(s.variable) {
            section(ui, v.name);
            last = Some(s.variable);
        }
        let text = s.derivative_per_si_unit.map_or_else(
            || "No value".to_owned(),
            |slope| {
                let slope = m.slope(v, slope);
                let sign = if slope > 0.0 { "+" } else { "" };
                let per = if v.unit.is_empty() { "step" } else { v.unit };
                let unit = if m.unit.is_empty() {
                    String::new()
                } else {
                    format!(" {}", m.unit)
                };
                format!("{sign}{}{unit} per {per}", study::figures(slope))
            },
        );
        ui.horizontal(|ui| {
            ui.colored_label(colors(ui).muted, m.name);
            ui.label(text);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use thermocoil_core::application::Application;
    use thermocoil_properties::{IdealMoistAir, WaterTable};
    use thermocoil_solver::{
        selection::{AirFilmMode, configure},
        study::{Axis, Domain, Study, StudyControl, StudySpec, Variable},
    };

    use super::{super::tests::texts, *};

    /// Everything the page writes while design `id` is selected.
    fn page(report: &StudyReport, id: usize) -> Vec<String> {
        let mut view = View::for_report(report);
        view.selected = Some(id);
        texts(|ui| {
            view.show(ui, report, false);
        })
    }

    /// The texts that follow `label`.
    fn after<'a>(page: &'a [String], label: &str) -> &'a [String] {
        &page[page.iter().position(|text| text == label).unwrap() + 1..]
    }

    fn run(project: &Project, spec: &StudySpec) -> StudyReport {
        let study = Study::prepare(project, spec, &WaterTable, &IdealMoistAir).unwrap();
        let mut report = study.empty_report();
        let cancelled = AtomicBool::new(false);
        let control = StudyControl {
            cancelled: &cancelled,
            workers: 4,
            budget_mib: 32,
            rated: None,
        };
        study.run(&mut report, &control, |_| Ok(())).unwrap();
        report
    }

    /// Fouled fins: automatic selection stores the film as a number, and the
    /// study calculates it for each design.
    #[test]
    fn illustrative_the_page_shows_the_air_film_that_a_study_calculated() {
        let mut project = Project::illustrative_predicted_airside(false);
        project.setup.air_fouling_m2k_w = 1e-4;
        project.setup.segments_per_leg = 4;
        let application = Application::of_model(project.setup.model);
        let automatic = AirFilmMode::Automatic;
        configure(&mut project, application, automatic, &IdealMoistAir);
        let pitch = project.geometry.fin.as_ref().unwrap().pitch_m.0;
        let mut spec = StudySpec::illustrative();
        (spec.objectives, spec.constraints) = (vec![], vec![]);
        spec.verification = None;
        spec.axes = vec![Axis {
            variable: Variable::FinPitchM,
            domain: Domain::Levels {
                values: [0.8 * pitch, pitch].map(Level::Number).to_vec(),
            },
        }];
        let report = run(&project, &spec);
        let film = |case: &Case| format!("{:.1} W/(m²·K)", case.air_film_w_m2k.unwrap());
        let [open, close] = [report.baseline.as_ref().unwrap(), &report.cases[0]].map(film);
        assert_ne!(open, close);
        assert_eq!(after(&page(&report, 1), "Air film")[..2], [close, open]);
        // Without a calculated film there is nothing to compare.
        spec.keep_air_film = true;
        let shown = page(&run(&project, &spec), 1);
        assert!(!shown.iter().any(|text| text == "Air film"));
    }

    #[test]
    fn illustrative_the_confirmed_rating_decides_how_a_design_stands() {
        let mut report = run(&Project::illustrative(), &StudySpec::illustrative());
        let at = report
            .verified
            .iter()
            .position(|c| c.status == Status::Feasible && !report.verified_front.contains(&c.id))
            .unwrap();
        let id = report.verified[at].id;
        let design = format!("Design {id}");
        let shown = page(&report, id);
        let confirmed = ["Meets limits", "Confirmed with 64 cells per tube"];
        assert_eq!(after(&shown, &design)[..2], confirmed);
        let meets: usize = after(&shown, "Meet the limits")[0].parse().unwrap();

        // It met the limits while screening, but the finer mesh does not.
        report.verified[at].status = Status::Infeasible;
        let shown = page(&report, id);
        assert_eq!(after(&shown, &design)[0], "Outside limits");
        assert_eq!(after(&shown, "Meet the limits")[0], (meets - 1).to_string());

        // The rating on the finer mesh fails.
        let case = &mut report.verified[at];
        (case.status, case.rating) = (Status::Failed, None);
        case.reasons = vec!["a program error".into()];
        let shown = page(&report, id);
        let failed = ["Not rated", "Could not be confirmed with 64 cells per tube"];
        assert_eq!(after(&shown, &design)[..2], failed);
        assert!(shown.iter().any(|text| text == "a program error"));
        assert_eq!(after(&shown, "Meet the limits")[0], (meets - 1).to_string());
    }
}
