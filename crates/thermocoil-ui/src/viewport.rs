use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2, vec2,
};
use thermocoil_core::{
    geometry::{RoundDerived, RoundTube},
    model::Project,
    rows::RowPlan,
    shape::{AirInletSide, CoilShape},
};
use thermocoil_solver::Rating;

pub const DEEP: Color32 = Color32::from_rgb(15, 29, 44);
const GRID: Color32 = Color32::from_rgb(19, 35, 51);
const TECH: Color32 = Color32::from_rgb(125, 168, 191);
const STROKE: Color32 = Color32::from_rgb(64, 108, 131);
const TEAL: Color32 = Color32::from_rgb(77, 218, 194);
const COPPER: Color32 = Color32::from_rgb(236, 154, 104);
/// Fins of the core seen from the air inlet and from the air outlet.
const INLET_FACE: Color32 = Color32::from_rgb(27, 52, 74);
const OUTLET_FACE: Color32 = Color32::from_rgb(21, 41, 59);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum View {
    #[default]
    Isometric,
    Front,
    TubeBank,
    /// Where the two segments of a coil stand.
    Segments,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Plot {
    #[default]
    Temperature,
    Pressure,
}

fn canvas(ui: &mut egui::Ui, height: f32) -> (Rect, egui::Painter, egui::Response) {
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), height), egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 12, DEEP);
    let inner = rect.shrink(10.0);
    let p = painter.with_clip_rect(inner);
    for x in (0..(inner.width() as usize / 22)).map(|i| inner.left() + 11.0 + i as f32 * 22.0) {
        p.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0_f32, GRID),
        );
    }
    for y in (0..(inner.height() as usize / 22)).map(|i| inner.top() + 11.0 + i as f32 * 22.0) {
        p.line_segment(
            [pos2(inner.left(), y), pos2(inner.right(), y)],
            Stroke::new(1.0_f32, GRID),
        );
    }
    (inner, p, response)
}

fn label(p: &egui::Painter, at: Pos2, align: Align2, text: impl AsRef<str>, color: Color32) {
    p.text(at, align, text.as_ref(), FontId::proportional(12.5), color);
}

fn dimension(p: &egui::Painter, a: Pos2, b: Pos2, text: &str) {
    let normal = (b - a).normalized().rot90() * 4.0;
    let stroke = Stroke::new(1.0_f32, TECH);
    p.line_segment([a, b], stroke);
    p.line_segment([a - normal, a + normal], stroke);
    p.line_segment([b - normal, b + normal], stroke);
    let at = a.lerp(b, 0.5) + normal.normalized() * 15.0;
    let galley = p.layout_no_wrap(text.to_owned(), FontId::proportional(12.5), TECH);
    let place = Rect::from_center_size(at, galley.size());
    p.rect_filled(place.expand2(vec2(5.0, 1.0)), 4, DEEP);
    p.galley(place.min, galley, TECH);
}

/// A drawing area with only a message.
pub fn message(ui: &mut egui::Ui, text: &str, height: f32) {
    let (r, p, _) = canvas(ui, height);
    let galley = p.layout(
        text.to_owned(),
        FontId::proportional(15.0),
        TECH,
        (r.width() - 40.0).max(80.0),
    );
    let place = Rect::from_center_size(r.center(), galley.size());
    p.galley(place.min, galley, TECH);
}

/// Names tube rows, counted from 1 at the air inlet: "rows 1–3, 5".
pub fn row_names(rows: &[u32]) -> String {
    let groups: Vec<String> = rows
        .chunk_by(|a, b| *b == *a + 1)
        .map(|group| match (group[0] + 1, group[group.len() - 1] + 1) {
            (first, last) if first == last => first.to_string(),
            (first, last) => format!("{first}–{last}"),
        })
        .collect();
    let name = if rows.len() == 1 { "row" } else { "rows" };
    format!("{name} {}", groups.join(", "))
}

pub fn geometry(ui: &mut egui::Ui, project: &Project, view: View, height: f32) {
    if view == View::Segments {
        segments(ui, project, height);
        return;
    }
    let g = &project.geometry;
    let (r, p, _) = canvas(ui, height);
    let title = match view {
        View::Segments => unreachable!("drawn above"),
        View::Isometric => "Isometric schematic",
        View::Front if project.coil_shape.is_some() => "Front elevation, developed",
        View::Front => "Front elevation",
        View::TubeBank => "Tube bank, Y and Z",
    };
    label(
        &p,
        r.left_top() + vec2(10.0, 10.0),
        Align2::LEFT_TOP,
        title,
        TEAL,
    );
    let (Ok(d), Ok(plan)) = (project.derive_geometry(), project.row_plan()) else {
        label(
            &p,
            r.center(),
            Align2::CENTER_CENTER,
            "Enter valid coil dimensions to preview the core.",
            TECH,
        );
        return;
    };
    // Room for the caption and a dimension line below the core.
    let mut bounded = r.shrink2(vec2(39.0, 47.0));
    bounded.max.y -= 22.0;
    let flat = CoilShape::flat();

    let shape = project.coil_shape.as_ref().unwrap_or(&flat);
    let bent = view == View::Isometric && project.coil_shape.is_some();
    if bent && shape.validate(g.finned_length_m.0, d.depth_m).is_err() {
        label(
            &p,
            r.center(),
            Align2::CENTER_CENTER,
            "Correct the bends under Coil shape to preview the core.",
            TECH,
        );
        return;
    }
    match view {
        View::Isometric => iso(&p, bounded, g, d, shape, &plan),
        View::Front => front(&p, bounded, g, d, &plan),
        View::TubeBank => bank(&p, bounded, g, d),
        View::Segments => {}
    }
    label(
        &p,
        r.left_bottom() + vec2(10.0, -10.0),
        Align2::LEFT_BOTTOM,
        if bent {
            format!(
                "{:.0} mm developed length. Teal tubes mark the air inlet face.",
                g.finned_length_m.0 * 1000.0
            )
        } else {
            "X along the tubes, Z along the airflow".into()
        },
        TECH,
    );
    // In the other top corner, clear of a long caption in a narrow window.
    label(
        &p,
        r.right_top() + vec2(-10.0, 10.0),
        Align2::RIGHT_TOP,
        "Dimensions in mm",
        TECH,
    );
}

/// The outline of a core and the faces that the air enters, in drawing metres
/// with y up.
pub struct Outline {
    pub polygon: Vec<[f64; 2]>,
    pub inlets: Vec<Vec<[f64; 2]>>,
    /// Both corners of the `x = 0` end of a core seen from above.
    pub start: [[f64; 2]; 2],
}

impl Outline {
    /// A core seen from above, with its `x = 0` end at the origin. Where the
    /// tube rows end at different places, its faces step.
    pub fn plan(project: &Project) -> thermocoil_core::Result<Self> {
        let (length, depth) = project.face_extent()?;
        let flat = CoilShape::flat();
        let shape = project.coil_shape.as_ref().unwrap_or(&flat);
        let place = |x: f64, z: f64| {
            let ([px, pz], heading) = shape.plan_position(depth, x);
            let offset = shape.offset_m(depth, z);
            [px + offset * heading.sin(), pz - offset * heading.cos()]
        };
        let corners = project.outline_m()?;
        let mut outline = Self {
            polygon: Vec::new(),
            inlets: Vec::new(),
            start: [place(0.0, 0.0), place(0.0, depth)],
        };
        for (index, &[from, z]) in corners.iter().enumerate() {
            let [to, next_z] = corners[(index + 1) % corners.len()];
            // Short enough to follow the bends.
            let steps = (480.0 * (to - from).abs() / length).ceil().max(1.0) as usize;
            let mut edge: Vec<[f64; 2]> = (0..=steps)
                .map(|k| k as f64 / steps as f64)
                .map(|part| place(from + part * (to - from), z + part * (next_z - z)))
                .collect();
            if to > from {
                outline.inlets.push(edge.clone());
            }
            edge.pop();
            outline.polygon.extend(edge);
        }
        Ok(outline)
    }

    /// Turned by `angle` about the origin and then moved by `shift`.
    fn moved(mut self, angle: f64, shift: [f64; 2]) -> Self {
        let (sin, cos) = angle.sin_cos();
        let lines = self.inlets.iter_mut().chain([&mut self.polygon]);
        for point in lines.flatten().chain(&mut self.start) {
            let [x, y] = *point;
            *point = [cos * x - sin * y + shift[0], sin * x + cos * y + shift[1]];
        }
        self
    }
}

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> Outline {
    Outline {
        polygon: vec![
            [x, y],
            [x + width, y],
            [x + width, y + height],
            [x, y + height],
        ],
        inlets: Vec::new(),
        start: [[x, y], [x, y + height]],
    }
}

/// Where the two segments of a coil stand: a front elevation of flat segments
/// side by side or stacked, an end view of a V, and a plan of facing bent coils.
pub fn segments(ui: &mut egui::Ui, project: &Project, height: f32) {
    use thermocoil_core::segments::SegmentPlacement;
    let (r, p, _) = canvas(ui, height);
    let Some(second) = &project.second_segment else {
        return;
    };
    let title = match second.placement {
        SegmentPlacement::SideBySide { .. } | SegmentPlacement::Stacked { .. } => {
            "Front elevation of both segments"
        }
        SegmentPlacement::V { .. } => "End view of the V, tubes into the page",
        SegmentPlacement::Facing { .. } => "Plan view of both segments, seen from above",
    };
    label(
        &p,
        r.left_top() + vec2(10.0, 10.0),
        Align2::LEFT_TOP,
        title,
        TEAL,
    );
    // Each segment seen from above, with its length along the tubes, face
    // height and depth.
    let part = |index: usize| -> Option<(Outline, [f64; 3])> {
        let part = project.segment_project(index).ok()?;
        let size = part.coil_size().ok()?;
        let size = [size.length_m, size.height_m, size.depth_m];
        size.iter()
            .all(|v| v.is_finite() && *v > 0.0)
            .then_some((Outline::plan(&part).ok()?, size))
    };
    let (Some((plan1, [l1, h1, d1])), Some((plan2, [l2, h2, d2]))) = (part(0), part(1)) else {
        label(
            &p,
            r.center(),
            Align2::CENTER_CENTER,
            "Enter valid dimensions of both segments to preview them.",
            TECH,
        );
        return;
    };
    let (outlines, caption) = match second.placement {
        SegmentPlacement::SideBySide { gap_m } => (
            vec![
                rectangle(0.0, 0.0, l1, h1),
                rectangle(l1 + gap_m.0, 0.0, l2, h2),
            ],
            format!("{:.0} mm between the segments along the tubes", gap_m.mm()),
        ),
        SegmentPlacement::Stacked { gap_m } => (
            vec![
                rectangle(0.0, 0.0, l1, h1),
                rectangle(0.0, h1 + gap_m.0, l2, h2),
            ],
            format!("{:.0} mm between the segments", gap_m.mm()),
        ),
        SegmentPlacement::V {
            included_angle_rad,
            apex_gap_m,
        } => {
            let half = 0.5 * included_angle_rad;
            let (sin, cos) = half.sin_cos();
            let g = 0.5 * apex_gap_m.0;
            // Each slab rises from its lower edge and leans outward.
            let slab = |side: f64, height: f64, depth: f64| {
                let start = [side * g, 0.0];
                let up = [side * sin, cos];
                let out = [side * cos, -sin];
                let at = |a: f64, b: f64| {
                    [
                        start[0] + a * up[0] + b * out[0],
                        start[1] + a * up[1] + b * out[1],
                    ]
                };
                Outline {
                    polygon: vec![
                        at(0.0, 0.0),
                        at(height, 0.0),
                        at(height, depth),
                        at(0.0, depth),
                    ],
                    inlets: Vec::new(),
                    start: [at(0.0, 0.0), at(0.0, depth)],
                }
            };
            (
                vec![slab(-1.0, h1, d1), slab(1.0, h2, d2)],
                format!(
                    "{:.1}° between the faces · {:.0} mm between the lower edges · the air divides by face area",
                    included_angle_rad.to_degrees(),
                    apex_gap_m.mm()
                ),
            )
        }
        SegmentPlacement::Facing { gap_m } => {
            let Some(shape) = project.coil_shape.as_ref() else {
                return;
            };
            let turn = -std::f64::consts::FRAC_PI_2 * shape.bends.len() as f64;
            let (sin, cos) = turn.sin_cos();
            let ([x, y], _) = shape.plan_position(d1, l1);
            let end = [cos * x - sin * y, sin * x + cos * y];
            (
                vec![plan1.moved(turn, [-gap_m.0 - end[0], -end[1]]), plan2],
                format!(
                    "{:.0} mm between the leg ends · the thick line marks the air inlet face",
                    gap_m.mm()
                ),
            )
        }
    };
    let mut bounds = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
    for point in outlines.iter().flat_map(|o| &o.polygon) {
        for n in 0..2 {
            bounds[0][n] = bounds[0][n].min(point[n]);
            bounds[1][n] = bounds[1][n].max(point[n]);
        }
    }
    let area = r.shrink2(vec2(30.0, 44.0));
    let span = [bounds[1][0] - bounds[0][0], bounds[1][1] - bounds[0][1]];
    let scale = (f64::from(area.width()) / span[0].max(1e-9))
        .min(f64::from(area.height()) / span[1].max(1e-9));
    let offset = vec2(
        0.5 * (area.width() - (span[0] * scale) as f32),
        0.5 * (area.height() - (span[1] * scale) as f32),
    );
    let screen = |[x, y]: [f64; 2]| -> Pos2 {
        pos2(
            area.left() + offset.x + ((x - bounds[0][0]) * scale) as f32,
            area.bottom() - offset.y - ((y - bounds[0][1]) * scale) as f32,
        )
    };
    for (index, outline) in outlines.iter().enumerate() {
        let color = if index == 0 { TEAL } else { COPPER };
        let points: Vec<Pos2> = outline.polygon.iter().copied().map(screen).collect();
        p.add(Shape::closed_line(
            points.clone(),
            Stroke::new(1.5_f32, color),
        ));
        for inlet in &outline.inlets {
            p.add(Shape::line(
                inlet.iter().copied().map(screen).collect(),
                Stroke::new(3.0_f32, color),
            ));
        }
        let centre =
            points.iter().fold(Pos2::ZERO, |sum, q| sum + q.to_vec2()) / points.len() as f32;
        let text = format!("{}", index + 1);
        let galley = p.layout_no_wrap(text, FontId::proportional(15.0), color);
        let place = Rect::from_center_size(centre, galley.size());
        p.rect_filled(place.expand2(vec2(5.0, 2.0)), 4, DEEP);
        p.galley(place.min, galley, color);
    }
    label(
        &p,
        r.left_bottom() + vec2(10.0, -10.0),
        Align2::LEFT_BOTTOM,
        caption,
        TECH,
    );
}

/// Developed positions that cut the core into short lengths, and its straight
/// faces. Bends are cut every few degrees. Straight faces of a bent coil are
/// cut too, so that the lengths can be drawn from back to front.
fn stations(shape: &CoilShape, length: f64, depth: f64) -> (Vec<f64>, Vec<[f64; 2]>) {
    let faces = shape.straight_faces(length, depth);
    let mut cuts = vec![0.0];
    let mut cut = |to: f64, parts: f64| {
        let from = cuts[cuts.len() - 1];
        let parts = parts.ceil().max(1.0) as usize;
        if to > from {
            cuts.extend((1..=parts).map(|k| from + (to - from) * k as f64 / parts as f64));
        }
    };
    let parts = if shape.bends.is_empty() { 1.0 } else { 48.0 };
    for (index, [from, to]) in faces.iter().enumerate() {
        cut(*to, parts * (to - from) / length);
        if let Some(bend) = shape.bends.get(index) {
            cut(faces[index + 1][0], bend.angle_rad.to_degrees() / 6.0);
        }
    }
    (cuts, faces)
}

/// Draws the core swept along its plan shape. The x = 0 end is at the front
/// left and the bends turn away from the viewer, as in the plan view.
fn iso(
    p: &egui::Painter,
    area: Rect,
    g: &RoundTube,
    d: RoundDerived,
    shape: &CoilShape,
    plan: &RowPlan,
) {
    // Oblique view from the front, above and to the right: +z goes back.
    const BACK: [f64; 2] = [0.72, 0.51];
    const TUBE: Color32 = Color32::from_rgb(63, 172, 160);
    const OUTLET_TUBE: Color32 = Color32::from_rgb(62, 96, 116);
    let (l, h, depth) = (g.finned_length_m.0, d.height_m, d.depth_m);
    let bent = !shape.bends.is_empty();
    let half = 0.5 * depth;
    // A point at developed position `x`, `offset` toward the outside of the
    // bends from mid-depth and `y` up, before scaling to the screen.
    let project = |x: f64, offset: f64, y: f64| {
        let ([px, pz], heading) = shape.plan_position(depth, x);
        let (px, pz) = (px + offset * heading.sin(), pz - offset * heading.cos());
        [px + BACK[0] * pz, y + BACK[1] * pz]
    };
    let toward_viewer = |[x, z]: [f64; 2]| x * BACK[0] - z;
    let (mut cuts, faces) = stations(shape, l, depth);
    if plan.differs() {
        cuts.extend(plan.zones.iter().map(|zone| zone.to_m));
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|b, a| *b - *a < 1e-6);
    }
    let (mut min, mut max) = ([f64::MAX; 2], [f64::MIN; 2]);
    for &x in &cuts {
        for corner in [(half, 0.0), (half, h), (-half, 0.0), (-half, h)] {
            let point = project(x, corner.0, corner.1);
            for axis in 0..2 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
    }
    let scale = (f64::from(area.width()) / (max[0] - min[0]))
        .min(f64::from(area.height()) / (max[1] - min[1]));
    let v = |x: f64, offset: f64, y: f64| {
        let point = project(x, offset, y);
        area.center()
            + Vec2::new(
                ((point[0] - 0.5 * (min[0] + max[0])) * scale) as f32,
                (-(point[1] - 0.5 * (min[1] + max[1])) * scale) as f32,
            )
    };
    let edge = Stroke::new(1.0_f32, STROKE);
    // The outline matches the fill, so neighbouring lengths join without a seam.
    let face = |points: Vec<Pos2>, color| {
        p.add(Shape::convex_polygon(
            points,
            color,
            Stroke::new(1.0_f32, color),
        ))
    };
    let fin_lines = d.fin_count.min(70);
    let fins: Vec<f64> = (0..fin_lines)
        .map(|index| l * (index as f64 + 0.5) / fin_lines as f64)
        .collect();
    let sampled = |row: u32| {
        (0..g.tubes_per_row)
            .step_by(g.tubes_per_row.div_ceil(90) as usize)
            .map(move |position| g.tube_center_yz(row, position))
    };
    let radius = (d.airside_tube_diameter_m * scale * 0.27).clamp(1.6, 8.0) as f32;

    let middle = |k: usize| shape.plan_position(depth, 0.5 * (cuts[k] + cuts[k + 1]));
    // The zone between two row ends in which a length lies.
    let zone_of = |k: usize| {
        let x = 0.5 * (cuts[k] + cuts[k + 1]);
        let zones = &plan.zones;
        zones
            .partition_point(|zone| zone.to_m <= x)
            .min(zones.len() - 1)
    };
    // Outer and inner face of the fins on rows `first` to `last`.
    let offsets = |first: u32, last: u32| {
        let [a, b] = g.fin_depth_m(first, last).map(|z| shape.offset_m(depth, z));
        [a.max(b), a.min(b)]
    };
    let blocks: Vec<(u32, u32)> = plan.blocks().collect();
    let mut order: Vec<usize> = (0..cuts.len() - 1).collect();
    order.sort_by(|&a, &b| toward_viewer(middle(a).0).total_cmp(&toward_viewer(middle(b).0)));
    for k in order {
        let (a, b) = (cuts[k], cuts[k + 1]);
        let heading = middle(k).1;
        let outside = toward_viewer([heading.sin(), -heading.cos()]) > 0.0;
        let inlet = outside == (shape.air_inlet == AirInletSide::Outside);
        let zone = zone_of(k);
        // Lines that run on past the end of another row overlap by half a
        // pixel there, so that no gap shows.
        let overlap = 0.5 / scale;
        let start = if k > 0 && zone_of(k - 1) != zone {
            a - overlap
        } else {
            a
        };
        let stop = if k + 2 < cuts.len() && zone_of(k + 1) != zone {
            b + overlap
        } else {
            b
        };
        // The rows that lie behind one another, the farthest from the viewer
        // first.
        let mut groups: Vec<&[u32]> = plan.zones[zone].groups().collect();
        if inlet {
            groups.reverse();
        }
        // The rows next to the visible faces.
        let mut visible = Vec::with_capacity(groups.len());
        for group in groups {
            let (first, last) = (group[0], group[group.len() - 1]);
            let [outer, inner] = offsets(first, last);
            let side = if outside { outer } else { inner };
            face(
                vec![
                    v(a, outer, h),
                    v(b, outer, h),
                    v(b, inner, h),
                    v(a, inner, h),
                ],
                Color32::from_rgb(40, 68, 88),
            );
            face(
                vec![v(a, side, 0.), v(b, side, 0.), v(b, side, h), v(a, side, h)],
                if inlet { INLET_FACE } else { OUTLET_FACE },
            );
            for &x in &fins[fins.partition_point(|&x| x < a)..fins.partition_point(|&x| x < b)] {
                p.line_segment(
                    [v(x, side, 0.), v(x, side, h)],
                    Stroke::new(0.8_f32, Color32::from_rgb(48, 88, 107)),
                );
                p.line_segment(
                    [v(x, outer, h), v(x, inner, h)],
                    Stroke::new(0.8_f32, Color32::from_rgb(91, 124, 140)),
                );
            }
            for (offset, y) in [(outer, h), (inner, h), (side, 0.0)] {
                p.line_segment([v(start, offset, y), v(stop, offset, y)], edge);
            }
            let row = if inlet { first } else { last };
            visible.push(row);
            let color = if inlet { TUBE } else { OUTLET_TUBE };
            for [y, _] in sampled(row) {
                p.line_segment(
                    [v(start, side, y), v(stop, side, y)],
                    Stroke::new((radius * 0.9).max(1.0), color),
                );
            }
            if a == 0.0 {
                p.line_segment([v(0., side, 0.), v(0., side, h)], edge);
                p.line_segment([v(0., outer, h), v(0., inner, h)], edge);
                for [y, _] in sampled(row) {
                    p.circle_filled(v(0., side, y), radius, TEAL);
                }
            }
        }
        if k + 2 < cuts.len() && zone_of(k + 1) == zone {
            continue;
        }
        // Some rows end here.
        let end = shape.plan_position(depth, b).1;
        let faces_viewer = toward_viewer([end.cos(), end.sin()]) > 0.0;
        for &(first, last) in &blocks {
            if plan.rows[first as usize].zones != zone + 1 {
                continue;
            }
            let [outer, inner] = offsets(first, last);
            if faces_viewer {
                let corners = vec![
                    v(b, outer, 0.),
                    v(b, inner, 0.),
                    v(b, inner, h),
                    v(b, outer, h),
                ];
                p.add(Shape::convex_polygon(
                    corners,
                    Color32::from_rgb(24, 50, 73),
                    edge,
                ));
                let rows = (0..g.rows).step_by(g.rows.div_ceil(12) as usize);
                for row in rows.filter(|row| (first..=last).contains(row)) {
                    for [y, z] in sampled(row) {
                        p.circle_filled(v(b, shape.offset_m(depth, z), y), radius, COPPER);
                    }
                }
                continue;
            }
            // Of an end that faces away, the viewer sees the edges.
            let side = if outside { outer } else { inner };
            let row = visible.iter().find(|row| (first..=last).contains(row));
            if row.is_some() {
                p.line_segment([v(b, side, 0.), v(b, side, h)], edge);
            }
            p.line_segment([v(b, outer, h), v(b, inner, h)], edge);
            for [y, _] in row.into_iter().flat_map(|&row| sampled(row)) {
                p.circle_filled(v(b, side, y), radius, COPPER);
            }
        }
    }
    if !bent {
        let offset = vec2(0.0, 20.0);
        dimension(
            p,
            v(0., half, 0.) + offset,
            v(l, half, 0.) + offset,
            &format!("{:.0} mm", l * 1000.0),
        );
        return;
    }
    // Straight lengths: below the faces whose outside is visible, above the others.
    for [from, to] in faces {
        let heading = shape.plan_position(depth, 0.5 * (from + to)).1;
        let below = toward_viewer([heading.sin(), -heading.cos()]) > 0.0;
        let y = if below { 0.0 } else { h };
        let (mut a, mut b) = (v(from, half, y), v(to, half, y));
        if (b - a).length() < 30.0 {
            continue;
        }
        // `dimension` writes its text on the `rot90` side of the line.
        if ((b - a).rot90().y > 0.0) != below {
            (a, b) = (b, a);
        }
        let away = (b - a).normalized().rot90() * 10.0;
        dimension(
            p,
            a + away,
            b + away,
            &format!("{:.0} mm", (to - from) * 1000.0),
        );
    }
    label(
        p,
        v(0., half, 0.) - vec2(8.0, 0.0),
        Align2::RIGHT_TOP,
        "x = 0",
        TECH,
    );
}

/// The face seen from the air inlet. Beyond the end of the first row, the rows
/// behind it show. Dashed lines mark the ends of rows that are hidden.
fn front(p: &egui::Painter, area: Rect, g: &RoundTube, d: RoundDerived, plan: &RowPlan) {
    let l = plan.length_m();
    let scale = (f64::from(area.width()) / l).min(f64::from(area.height()) / d.height_m);
    let rect = Rect::from_center_size(
        area.center(),
        vec2((l * scale) as f32, (d.height_m * scale) as f32),
    );
    let across = |x: f64| rect.left() + (x / l) as f32 * rect.width();
    // The stretches that show the same row, with its number.
    let shown: Vec<(u32, [f32; 2])> = plan
        .zones
        .chunk_by(|a, b| a.rows[0] == b.rows[0])
        .map(|zones| {
            let ends = [zones[0].from_m, zones[zones.len() - 1].to_m];
            (zones[0].rows[0], ends.map(across))
        })
        .collect();
    p.rect_filled(rect, 2, INLET_FACE);
    for &(_, [left, right]) in shown.iter().filter(|(row, _)| *row > 0) {
        let behind = Rect::from_x_y_ranges(left..=right, rect.y_range());
        p.rect_filled(behind, 0, OUTLET_FACE);
    }
    p.rect_stroke(rect, 2, Stroke::new(1.0_f32, STROKE), StrokeKind::Inside);
    let lines = d.fin_count.min(85);
    for i in 0..lines {
        let x = rect.left() + rect.width() * (i as f32 + 0.5) / lines as f32;
        p.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(0.8_f32, STROKE),
        );
    }
    for &(row, [left, right]) in &shown {
        for index in (0..g.tubes_per_row).step_by(g.tubes_per_row.div_ceil(160) as usize) {
            let [y, _] = g.tube_center_yz(row, index);
            let y = rect.bottom() - (y * scale) as f32;
            p.line_segment([pos2(left, y), pos2(right, y)], Stroke::new(2.0_f32, TEAL));
        }
    }
    if plan.differs() {
        for (index, zone) in plan.zones.iter().enumerate() {
            let [left, right] = [zone.from_m, zone.to_m].map(across);
            if let Some(next) = plan.zones.get(index + 1) {
                let end = [pos2(right, rect.top()), pos2(right, rect.bottom())];
                let stroke = Stroke::new(1.4_f32, TECH);
                if next.rows[0] == zone.rows[0] {
                    p.extend(Shape::dashed_line(&end, stroke, 6.0, 4.0));
                } else {
                    p.line_segment(end, stroke);
                }
            }
            let font = FontId::proportional(12.5);
            let name = p.layout_no_wrap(row_names(&zone.rows), font, TECH);
            if name.size().x + 6.0 < right - left {
                let place = Rect::from_center_size(
                    pos2(0.5 * (left + right), rect.top() - 11.0),
                    name.size(),
                );
                p.galley(place.min, name, TECH);
            }
        }
    }
    dimension(
        p,
        rect.left_bottom() + vec2(0., 20.),
        rect.right_bottom() + vec2(0., 20.),
        &format!("{:.0} mm", l * 1000.0),
    );
}

fn bank(p: &egui::Painter, area: Rect, g: &RoundTube, d: RoundDerived) {
    let scale = (f64::from(area.width()) / d.depth_m).min(f64::from(area.height()) / d.height_m);
    let rect = Rect::from_center_size(
        area.center(),
        vec2((d.depth_m * scale) as f32, (d.height_m * scale) as f32),
    );
    p.rect_stroke(rect, 2, Stroke::new(1.0_f32, STROKE), StrokeKind::Inside);
    for row in (0..g.rows).step_by(g.rows.div_ceil(35) as usize) {
        for column in (0..g.tubes_per_row).step_by(g.tubes_per_row.div_ceil(70) as usize) {
            let [y, z] = g.tube_center_yz(row, column);
            let point = pos2(
                rect.left() + (z * scale) as f32,
                rect.bottom() - (y * scale) as f32,
            );
            let radius = (d.airside_tube_diameter_m * scale / 2.0) as f32;
            p.circle_filled(point, radius.max(1.0), Color32::from_rgb(40, 80, 96));
            p.circle_stroke(point, radius.max(1.0), Stroke::new(1.0_f32, TEAL));
        }
    }
    dimension(
        p,
        rect.left_bottom() + vec2(0., 20.),
        rect.right_bottom() + vec2(0., 20.),
        &format!("{:.0} mm", d.depth_m * 1000.0),
    );
}

/// A colour halfway to white.
fn paler(colour: Color32) -> Color32 {
    let mix = |c: u8| ((u16::from(c) + 255) / 2) as u8;
    Color32::from_rgb(mix(colour.r()), mix(colour.g()), mix(colour.b()))
}

/// The cells of one coil segment. A two-segment rating lists the cells of
/// segment 1 and then those of segment 2, each with its own path distances,
/// circuits and tubes.
pub fn segment_cells(rating: &Rating, segment: u32) -> &[thermocoil_solver::Segment] {
    let start = rating
        .segments
        .partition_point(|s| s.coil_segment < segment);
    let end = rating
        .segments
        .partition_point(|s| s.coil_segment <= segment);
    &rating.segments[start..end]
}

pub fn result_chart(
    ui: &mut egui::Ui,
    rating: &Rating,
    segment: u32,
    circuit: u32,
    tube: Option<thermocoil_core::scene::TubeId>,
    plot: Plot,
    height: f32,
) {
    let cells = segment_cells(rating, segment);
    let circuits =
        rating.circuits.is_some() || rating.coil_segments.iter().any(|s| s.circuits.is_some());
    let segments = if let Some(tube) = tube {
        let same =
            |s: &thermocoil_solver::Segment| s.row == tube.row && s.position == tube.position;
        let Some(start) = cells.iter().position(same) else {
            return;
        };
        let rest = &cells[start..];
        let count = rest.iter().take_while(|s| same(s)).count();
        &rest[..count]
    } else if rating.microchannel.is_some() {
        let start = cells.partition_point(|s| s.position < circuit);
        let end = cells.partition_point(|s| s.position <= circuit);
        &cells[start..end]
    } else if circuits {
        let start = cells.partition_point(|s| s.circuit_index < Some(circuit));
        let end = cells.partition_point(|s| s.circuit_index <= Some(circuit));
        &cells[start..end]
    } else {
        cells
    };
    if segments.is_empty() {
        return;
    }
    let (r, p, response) = canvas(ui, height);
    label(
        &p,
        r.left_top() + vec2(10.0, 10.0),
        Align2::LEFT_TOP,
        if plot == Plot::Temperature {
            "Temperature (°C)"
        } else {
            "Fluid pressure (kPa absolute)"
        },
        TEAL,
    );
    // Path 2 of a Y-joint runs from the header to the joint. Its cells
    // follow those of the main path, with distances from its own inlet, so
    // it is drawn as a line of its own from the header.
    let split = segments.partition_point(|s| !s.second_inlet);
    let (path, inlet) = if split == 0 {
        (segments, &segments[..0])
    } else {
        segments.split_at(split)
    };
    let series = |segment: &thermocoil_solver::Segment| match plot {
        Plot::Temperature => [
            segment.fluid_out.temperature_k.celsius(),
            segment.air_out.temperature_k.celsius(),
        ],
        Plot::Pressure => [
            segment.fluid_out.pressure_pa.kpa_absolute(),
            segment.fluid_out.pressure_pa.kpa_absolute(),
        ],
    };
    let (min, max) = segments
        .iter()
        .flat_map(series)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), value| {
            (min.min(value), max.max(value))
        });
    // The foot holds the distance values and the axis title below them.
    let mut area = r.shrink2(vec2(57.0, 40.0));
    area.max.y -= 14.0;
    let span = (max - min).max(0.01);
    let offset = tube.map_or(0.0, |_| path[0].path_distance_m - 0.5 * path[0].length_m);
    let end_distance = |segment: &thermocoil_solver::Segment| {
        segment.path_distance_m + 0.5 * segment.length_m - offset
    };
    let total_length = segments.iter().map(end_distance).fold(0.0, f64::max);
    let distance_x = |m: f64| area.left() + area.width() * (m / total_length) as f32;
    let x = |segment: &thermocoil_solver::Segment| distance_x(end_distance(segment));
    let y = |value: f64| area.bottom() - ((value - min) / span) as f32 * area.height();
    for i in 0..=4 {
        let value = min + span * f64::from(i) / 4.0;
        let y = y(value);
        p.line_segment(
            [pos2(area.left(), y), pos2(area.right(), y)],
            Stroke::new(0.8_f32, STROKE),
        );
        label(
            &p,
            pos2(area.left() - 8.0, y),
            Align2::RIGHT_CENTER,
            format!("{value:.1}"),
            TECH,
        );
    }
    for i in 0..=4 {
        let distance = total_length * f64::from(i) / 4.0;
        label(
            &p,
            pos2(distance_x(distance), area.bottom() + 6.0),
            Align2::CENTER_TOP,
            format!("{distance:.2}"),
            TECH,
        );
    }
    // The rating keeps the zone boundaries of segment 1 only; those of
    // segment 2 are marked where its cells change condenser zone, or where
    // they reach the dew point in an evaporator.
    let boundaries: Vec<f64> = if segment == 0 {
        rating
            .condenser_boundaries
            .iter()
            .map(|b| b.path_distance_m)
            .chain(rating.saturated_vapor_boundary.map(|b| b.path_distance_m))
            .collect()
    } else {
        path.windows(2)
            .filter(|pair| {
                let dry = |s: &thermocoil_solver::Segment| {
                    s.evaporator_zone == Some(thermocoil_solver::EvaporatorZone::Superheated)
                };
                pair[0].condenser_zone != pair[1].condenser_zone || dry(&pair[0]) != dry(&pair[1])
            })
            .map(|pair| pair[1].path_distance_m - 0.5 * pair[1].length_m)
            .collect()
    };
    for distance in boundaries
        .into_iter()
        .map(|distance| distance - offset)
        .filter(|distance| (0.0..=total_length).contains(distance))
    {
        let boundary_x = distance_x(distance);
        p.line_segment(
            [
                pos2(boundary_x, area.top()),
                pos2(boundary_x, area.bottom()),
            ],
            Stroke::new(1.0_f32, TECH.gamma_multiply(0.65)),
        );
    }
    let points = |cells: &[thermocoil_solver::Segment], stream: usize| -> Vec<Pos2> {
        let n = cells.len();
        let step = (n / area.width().max(1.0) as usize).max(1);
        (0..n)
            .step_by(step)
            .chain((n - 1)..n)
            .map(|i| pos2(x(&cells[i]), y(series(&cells[i])[stream])))
            .collect()
    };
    let streams: &[(usize, Color32)] = if plot == Plot::Temperature {
        &[(0, COPPER), (1, TEAL)]
    } else {
        &[(0, COPPER)]
    };
    for &(stream, colour) in streams {
        let width = if stream == 0 { 2.2_f32 } else { 1.7 };
        p.add(Shape::line(
            points(path, stream),
            Stroke::new(width, colour),
        ));
        if !inlet.is_empty() {
            // Paler dashes stay visible where both inlets run alike.
            p.extend(Shape::dashed_line(
                &points(inlet, stream),
                Stroke::new(width - 0.4, paler(colour)),
                6.0,
                4.0,
            ));
        }
    }
    let mut legend: Vec<(&str, Color32, bool)> = Vec::new();
    if !inlet.is_empty() {
        legend.push(("Path 2 to Y-joint", paler(COPPER), true));
    }
    if plot == Plot::Temperature {
        legend.extend([("Air", TEAL, false), ("Fluid", COPPER, false)]);
    }
    let mut right = r.right() - 10.0;
    for (name, color, dashed) in legend {
        let at = pos2(right, r.top() + 17.0);
        let place = p.text(
            at,
            Align2::RIGHT_CENTER,
            name,
            FontId::proportional(12.5),
            TECH,
        );
        let end = pos2(place.left() - 6.0, at.y);
        let stroke = Stroke::new(2.4_f32, color);
        if dashed {
            p.extend(Shape::dashed_line(
                &[end - vec2(18.0, 0.0), end],
                stroke,
                5.0,
                3.0,
            ));
        } else {
            p.line_segment([end - vec2(16.0, 0.0), end], stroke);
        }
        right = end.x - 34.0;
    }
    label(
        &p,
        r.center_bottom() - vec2(0.0, 8.0),
        Align2::CENTER_BOTTOM,
        "Distance along the fluid path (m)",
        TECH,
    );
    if let Some(mouse) = response.hover_pos().filter(|&p| area.contains(p)) {
        let target = f64::from((mouse.x - area.left()) / area.width()) * total_length;
        let nearest = |cells: &[thermocoil_solver::Segment]| -> Option<usize> {
            let n = cells.len();
            let mut i = cells
                .partition_point(|s| end_distance(s) < target)
                .min(n.checked_sub(1)?);
            if i > 0
                && (target - end_distance(&cells[i - 1])).abs()
                    < (target - end_distance(&cells[i])).abs()
            {
                i -= 1;
            }
            Some(i)
        };
        // Where both inlets run, the line nearer the pointer is read.
        let main = &path[nearest(path).unwrap_or(0)];
        let reach = inlet.last().map_or(f64::NEG_INFINITY, end_distance);
        let gap = |s: &thermocoil_solver::Segment| (y(series(s)[0]) - mouse.y).abs();
        let segment = match nearest(inlet).map(|i| &inlet[i]) {
            Some(other) if target <= reach && gap(other) < gap(main) => other,
            _ => main,
        };
        let xx = x(segment);
        p.line_segment(
            [pos2(xx, area.top()), pos2(xx, area.bottom())],
            Stroke::new(1.0_f32, TECH),
        );
        p.circle_filled(pos2(xx, y(series(segment)[0])), 4.0, COPPER);
        let which = if segment.second_inlet {
            "Path 2 · "
        } else {
            ""
        };
        let zone = segment.evaporator_zone.map_or("", |zone| zone.label());
        let wet = segment
            .airside_condensation
            .map_or_else(String::new, |wet| {
                let fin = wet.fin.map_or_else(String::new, |f| {
                    format!(
                        "\nWet fin area {:.1}% · fin efficiency {:.1}%",
                        100.0 * f.wet_area_fraction,
                        100.0 * f.efficiency
                    )
                });
                format!(
                    "\nWet contact {:.1}% · condensate {:.3} g/h{fin}",
                    100.0 * wet.wet_contact_fraction,
                    3_600_000.0 * wet.condensate_kg_s
                )
            });
        response.on_hover_text(format!("{which}Row {}, tube {}, cell {} · {:.3} m  {zone}\nFluid {:.2} °C · {:.2} kPa abs\nAir {:.2} °C · {:.2} W to air\nTube-side film {:.1} W/(m²·K) at Re {:.0} · air film {:.1} W/(m²·K){wet}",
            segment.row + 1, segment.position + 1, segment.axial_index + 1, end_distance(segment), segment.fluid_out.temperature_k.celsius(),
            segment.fluid_out.pressure_pa.kpa_absolute(), segment.air_out.temperature_k.celsius(), segment.heat_to_air_w,
            segment.fluid_film_w_m2k, segment.reynolds, segment.air_film_w_m2k));
    }
}

#[cfg(test)]
mod tests {
    use thermocoil_core::units::LengthM;

    use super::*;

    #[test]
    fn analytical_rows_are_named_from_one_at_the_air_inlet() {
        let named = |rows: &[u32]| row_names(rows);
        assert_eq!(named(&[0]), "row 1");
        assert_eq!(named(&[0, 2]), "rows 1, 3");
        assert_eq!(named(&[0, 1, 2]), "rows 1–3");
        assert_eq!(named(&[0, 1, 2, 4]), "rows 1–3, 5");
    }

    /// A flat core of three rows 22 mm apart, from above. One row is 200 mm
    /// shorter than the others, so 200 mm × 22 mm of the core are missing. The
    /// air enters where the core is open toward it.
    #[test]
    fn analytical_outline_steps_where_a_row_ends() {
        let outline = |lengths: [f64; 3]| {
            let mut project = Project::illustrative();
            project.geometry.row_lengths_m = Some(lengths.map(LengthM).to_vec());
            project.resolve_row_lengths().unwrap();
            let outline = Outline::plan(&project).unwrap();
            let next = outline.polygon.iter().cycle().skip(1);
            let area: f64 = outline
                .polygon
                .iter()
                .zip(next)
                .map(|(a, b)| 0.5 * (a[0] * b[1] - a[1] * b[0]))
                .sum();
            let inlets: Vec<f64> = outline
                .inlets
                .iter()
                .map(|line| line[line.len() - 1][0] - line[0][0])
                .collect();
            (area.abs(), inlets)
        };
        for (lengths, missing, inlets) in [
            ([0.6, 0.6, 0.6], 0.0, vec![0.6]),
            ([0.6, 0.6, 0.4], 0.2 * 0.022, vec![0.6]),
            ([0.4, 0.6, 0.6], 0.2 * 0.022, vec![0.4, 0.2]),
        ] {
            let (area, entered) = outline(lengths);
            assert!(
                (area - (0.6 * 0.066 - missing)).abs() < 1e-12,
                "{lengths:?}"
            );
            assert_eq!(entered.len(), inlets.len(), "{lengths:?}");
            let apart = entered.iter().zip(&inlets).map(|(a, b)| (a - b).abs());
            assert!(apart.fold(0.0, f64::max) < 1e-12, "{entered:?}");
        }
    }
}
