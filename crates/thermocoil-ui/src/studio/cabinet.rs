//! The cabinet around the coil: its editor, its drawing and the calculated
//! airflow.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use thermocoil_core::{
    cabinet::{
        AirDirection, AirflowGrid, Cabinet, CabinetBox, CabinetFan, CoilRun, CoilSize, FanPosition,
        KnownCoilDrop, MAX_CABINET_BOXES, MAX_CABINET_FANS, Shroud, Side, VSlab,
    },
    model::Project,
    shape::AirInletSide,
    units::LengthM,
};
use thermocoil_solver::{CabinetAirflow, Field, Slice, Streamline};

use super::{
    data, error_color, hint, icon, icon_button, length, metrics, number, section, segmented,
    strong, text,
    viewport::{self, DEEP},
};

const INSIDE: Color32 = Color32::from_rgb(24, 47, 67);
const WALL: Color32 = Color32::from_rgb(125, 168, 191);
const LABEL: Color32 = Color32::from_rgb(171, 207, 225);
const COIL: Color32 = Color32::from_rgb(236, 154, 104);
const FAN: Color32 = Color32::from_rgb(245, 236, 200);
const SOLID: Color32 = Color32::from_rgb(70, 92, 110);

/// Keeps the cabinet, the coil shape and the lengths of the tube rows
/// consistent while any of them is edited.
pub(super) fn follow_coil(project: &mut Project) {
    if let (Some(cabinet), Some(shape)) = (&project.cabinet, &mut project.coil_shape) {
        shape.air_inlet = cabinet.air_direction.inlet_side();
    }
    // Row lengths that do not make a coil yet leave the finned length as it
    // was. The Geometry page names what is wrong with them.
    let _ = project.resolve_row_lengths();
    let Some(mut cabinet) = project.cabinet.take() else {
        return;
    };
    if let Ok(coil) = project.coil_size() {
        cabinet.fit(coil);
        // The slabs of a V stand on the floor and fill the width.
        if coil.v().is_some() {
            cabinet.coil_from_floor_m = LengthM(0.0);
            cabinet.coil_from_left_m = LengthM(0.0);
        }
    }
    project.cabinet = Some(cabinet);
}

pub(super) fn edit(ui: &mut Ui, project: &mut Project, dark: bool) {
    section(ui, "Cabinet airflow");
    let mut enabled = project.cabinet.is_some();
    let size_known = project
        .coil_size()
        .is_ok_and(|c| c.length_m > 0.0 && c.height_m > 0.0);
    let free = project.air_face_map.is_none() && size_known;
    let toggled = ui
        .add_enabled(
            enabled || free,
            egui::Checkbox::new(&mut enabled, "Calculate the airflow over the coil"),
        )
        .on_disabled_hover_text(if size_known {
            "Remove the entered face map first."
        } else {
            "Enter the coil dimensions on the Geometry page first."
        })
        .changed();
    if toggled {
        project.cabinet = if enabled {
            project
                .coil_size()
                .ok()
                .map(|coil| Cabinet::around(coil, usual_position(project)))
        } else {
            None
        };
    }
    if project.cabinet.is_none() {
        hint(
            ui,
            "Describe the cabinet and the fans. Each run then solves the 3D airflow (CFD) and uses the air velocity it finds over the coil face.",
        );
        return;
    }
    follow_coil(project);
    let bent = project.coil_shape.is_some();
    let v = project.coil_size().is_ok_and(|coil| coil.v().is_some());
    let mut cabinet = project.cabinet.take().expect("cabinet");

    ui.add_space(4.0);
    ui.label("Fan position");
    let mut position = cabinet.fan_position;
    if v {
        position = FanPosition::Top;
        hint(
            ui,
            "On top. The cabinet is the space inside the V: the slabs stand on its floor and lean out to the back and the front, with the tubes along its width.",
        );
    } else {
        segmented(ui, &mut position, &FanPosition::ALL.map(|p| (p, p.label())));
    }
    if position != cabinet.fan_position {
        let untouched = cabinet.shroud == Shroud::for_panel(cabinet.panel());
        cabinet.fan_position = position;
        if untouched {
            cabinet.shroud = Shroud::for_panel(cabinet.panel());
        }
        // The panel changed, so the fans start centred on the new one.
        let [a, b] = cabinet.panel();
        let largest = 0.9 * a.min(b);
        if cabinet.shroud.opening_diameter_m.0 > largest {
            cabinet.shroud.opening_diameter_m.0 = (largest * 100.0).floor() / 100.0;
            cabinet.shroud.hub_diameter_m.0 = cabinet
                .shroud
                .hub_diameter_m
                .0
                .min(0.3 * cabinet.shroud.opening_diameter_m.0);
        }
        spread(&mut cabinet);
    }
    ui.add_space(4.0);
    ui.label("Air direction");
    segmented(
        ui,
        &mut cabinet.air_direction,
        &AirDirection::ALL.map(|d| (d, d.label())),
    );
    if position == FanPosition::Front {
        hint(
            ui,
            "For a horizontal coil with the fan above it, also choose the fan in front and read the front as the top.",
        );
    }

    section(ui, "Cabinet inside dimensions");
    hint(
        ui,
        "Sides without coil are closed panels, so all air passes through the coil. A U coil with the fan on top has a closed front.",
    );
    if bent && let Ok(coil) = project.coil_size() {
        let mut margin = cabinet.coil_margin_m;
        length(ui, "Space around the coil", &mut margin);
        if margin != cabinet.coil_margin_m {
            cabinet.set_margin(margin, coil);
        }
        hint(
            ui,
            "From the inner face of the coil out to the cabinet, on each side with coil. A fan on top can reach over the coil by this much.",
        );
    }
    let fixed = project
        .coil_size()
        .and_then(|coil| cabinet.fixed_size(coil))
        .unwrap_or_default();
    let depth = if bent || v {
        "Depth"
    } else {
        "Depth from coil to front"
    };
    for (label, value, fixed) in [
        ("Width", &mut cabinet.width_m, fixed[0]),
        (depth, &mut cabinet.depth_m, fixed[1]),
        ("Height", &mut cabinet.height_m, None),
    ] {
        if fixed.is_some() {
            data(ui, label, format!("{:.1} mm, from the coil", value.mm()));
        } else {
            length(ui, label, value);
        }
    }
    if v {
        hint(
            ui,
            "The height may exceed that of the V, which leaves room under the fans.",
        );
    } else {
        if !bent {
            length(ui, "Coil from the left side", &mut cabinet.coil_from_left_m);
        }
        length(ui, "Coil from the floor", &mut cabinet.coil_from_floor_m);
    }

    fans(ui, &mut cabinet);
    let margin = project
        .coil_size()
        .map_or(0.0, |coil| cabinet.margins(coil)[0]);
    boxes(ui, &mut cabinet, margin);

    section(ui, "Airflow calculation");
    let mut known = cabinet.known_coil_drop.is_some();
    if ui
        .checkbox(&mut known, "Enter a known coil pressure drop")
        .on_hover_text("Otherwise the fin correlation gives the pressure drop")
        .changed()
    {
        cabinet.known_coil_drop = known.then_some(KnownCoilDrop {
            pressure_drop_pa: 0.0,
            face_velocity_m_s: 0.0,
        });
    }
    if let Some(known) = &mut cabinet.known_coil_drop {
        number(ui, "Pressure drop", &mut known.pressure_drop_pa, "Pa", 0.1);
        number(
            ui,
            "At a face velocity of",
            &mut known.face_velocity_m_s,
            "m/s",
            0.01,
        );
    }
    ui.add_space(4.0);
    ui.label("Airflow grid");
    segmented(
        ui,
        &mut cabinet.grid,
        &AirflowGrid::ALL.map(|g| (g, g.label())),
    );
    hint(
        ui,
        match cabinet.grid {
            AirflowGrid::Coarse => "About 12,000 cells, a few seconds. Good for trying layouts.",
            AirflowGrid::Normal => "About 45,000 cells, about ten seconds.",
            AirflowGrid::Fine => {
                "About 160,000 cells, up to a few minutes. Use it to check a final layout."
            }
        },
    );
    project.cabinet = Some(cabinet);
    follow_coil(project);
    if let Some(error) = problem(project) {
        ui.add_space(4.0);
        ui.colored_label(error_color(dark), error);
    } else if covered_fan(project) {
        ui.add_space(4.0);
        hint(ui, COVERED_FAN);
    }
}

/// Coils around three or four sides usually have their fans on top.
fn usual_position(project: &Project) -> FanPosition {
    let bends = project.coil_shape.as_ref().map_or(0, |s| s.bends.len());
    let v = project.coil_size().is_ok_and(|coil| coil.v().is_some());
    if bends > 1 || v {
        FanPosition::Top
    } else {
        FanPosition::Front
    }
}

const COVERED_FAN: &str = "The coil covers part of a fan opening: it stands higher than the edge of the shroud there. Raise the cabinet or shorten the shroud.";

fn covered_fan(project: &Project) -> bool {
    let coil = project.coil_size().ok();
    (project.cabinet.as_ref().zip(coil))
        .is_some_and(|(cabinet, coil)| cabinet.coil_covers_fan(coil))
}

/// Why the cabinet cannot hold the coil and the fans.
fn problem(project: &Project) -> Option<String> {
    let cabinet = project.cabinet.as_ref()?;
    project
        .coil_size()
        .and_then(|coil| cabinet.validate(coil))
        .err()
        .map(|error| error.to_string())
}

/// Places the fans evenly along the longer side of their panel.
fn spread(cabinet: &mut Cabinet) {
    let [a, b] = cabinet.panel();
    let count = cabinet.fans.len() as f64;
    for (index, fan) in cabinet.fans.iter_mut().enumerate() {
        let share = (index as f64 + 0.5) / count;
        let at = if a >= b {
            [share * a, 0.5 * b]
        } else {
            [0.5 * a, share * b]
        };
        fan.from_left_m = LengthM(at[0]);
        fan.across_m = LengthM(at[1]);
    }
}

fn fans(ui: &mut Ui, cabinet: &mut Cabinet) {
    section(ui, "Fans and shroud");
    let shroud = &mut cabinet.shroud;
    length(ui, "Opening diameter", &mut shroud.opening_diameter_m);
    length(ui, "Hub diameter", &mut shroud.hub_diameter_m);
    length(
        ui,
        "Shroud depth into the cabinet",
        &mut shroud.depth_inside_m,
    );
    let mut separate = shroud.inlet_radius_m.is_some();
    if ui
        .checkbox(&mut separate, "Fan curve measured without this shroud")
        .on_hover_text("Adds the entrance loss of the shroud edge from its radius")
        .changed()
    {
        shroud.inlet_radius_m = separate.then_some(LengthM(0.0));
    }
    if let Some(radius) = &mut shroud.inlet_radius_m {
        length(ui, "Shroud inlet radius", radius);
    }
    let across = match cabinet.fan_position {
        FanPosition::Front => "Centre from the floor",
        FanPosition::Top => "Centre from the back",
    };
    let many = cabinet.fans.len() > 1;
    let mut remove = None;
    for (index, fan) in cabinet.fans.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.add_space(4.0);
            if many {
                ui.horizontal(|ui| {
                    ui.label(strong(format!("Fan {}", index + 1), 14.0));
                    if icon_button(ui, icon::REMOVE, "Remove this fan").clicked() {
                        remove = Some(index);
                    }
                });
            }
            length(ui, "Centre from the left side", &mut fan.from_left_m);
            length(ui, across, &mut fan.across_m);
        });
    }
    if let Some(index) = remove {
        cabinet.fans.remove(index);
    }
    ui.horizontal_wrapped(|ui| {
        if cabinet.fans.len() < MAX_CABINET_FANS && ui.button("Add fan").clicked() {
            cabinet.fans.push(CabinetFan {
                from_left_m: LengthM(0.0),
                across_m: LengthM(0.0),
            });
            spread(cabinet);
        }
        if ui
            .button(if many { "Space evenly" } else { "Centre" })
            .clicked()
        {
            spread(cabinet);
        }
    });
}

/// `margin` is the distance of the coil from the left side.
fn boxes(ui: &mut Ui, cabinet: &mut Cabinet, margin: f64) {
    section(ui, "Parts in the airflow");
    if cabinet.boxes.is_empty() {
        hint(
            ui,
            "Add a box for each large part between the coil and the fans, such as a compressor or an electrical box. A plate or box against the coil closes the part of the coil that it covers.",
        );
    }
    let mut remove = None;
    for (index, part) in cabinet.boxes.iter_mut().enumerate() {
        ui.push_id(("box", index), |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(strong(format!("Box {}", index + 1), 14.0));
                if icon_button(ui, icon::REMOVE, "Remove this box").clicked() {
                    remove = Some(index);
                }
            });
            text(ui, "Name", &mut part.name, "Compressor");
            length(ui, "From the left side", &mut part.from_left_m);
            length(ui, "From the back", &mut part.from_back_m);
            length(ui, "From the floor", &mut part.from_floor_m);
            length(ui, "Width", &mut part.width_m);
            length(ui, "Depth", &mut part.depth_m);
            length(ui, "Height", &mut part.height_m);
        });
    }
    if let Some(index) = remove {
        cabinet.boxes.remove(index);
    }
    if cabinet.boxes.len() < MAX_CABINET_BOXES && ui.button("Add box").clicked() {
        let size = cabinet.size();
        cabinet.boxes.push(CabinetBox {
            name: String::new(),
            from_left_m: LengthM(margin),
            from_back_m: LengthM(round(0.3 * size[1])),
            from_floor_m: LengthM(0.0),
            width_m: LengthM(round(0.25 * size[0])),
            depth_m: LengthM(round(0.4 * size[1])),
            height_m: LengthM(round(0.25 * size[2])),
        });
    }
}

/// Whole centimetres.
fn round(metres: f64) -> f64 {
    (100.0 * metres).round().max(1.0) / 100.0
}

pub(super) fn results(ui: &mut Ui, flow: &CabinetAirflow) {
    section(ui, "Cabinet airflow");
    data(
        ui,
        "Inlet volume flow",
        format!(
            "{:.4} m³/s ({:.0} m³/h)",
            flow.inlet_volume_flow_m3_s,
            flow.inlet_volume_flow_m3_s * 3600.0
        ),
    );
    data(
        ui,
        "Mean face velocity",
        format!("{:.2} m/s", flow.mean_face_velocity_m_s),
    );
    data(
        ui,
        "Slowest to fastest part",
        format!(
            "{:.2}–{:.2} m/s",
            flow.least_face_velocity_m_s, flow.greatest_face_velocity_m_s
        ),
    );
    data(
        ui,
        "Variation over the face",
        format!(
            "±{:.0}% (standard deviation)",
            100.0 * flow.velocity_variation
        ),
    );
    if flow.starved_share > 0.0 {
        data(
            ui,
            "Face without useful air",
            format!("{:.1}%", 100.0 * flow.starved_share),
        );
    }
    data(
        ui,
        "Coil pressure loss",
        format!(
            "{:.1} Pa, {}",
            flow.coil_pressure_loss_pa,
            flow.coil_loss_source.label()
        ),
    );
    data(
        ui,
        "Cabinet and shroud loss",
        format!("{:.1} Pa", flow.cabinet_pressure_loss_pa + 0.0),
    );
    for (index, fan) in flow.fans.iter().enumerate() {
        data(
            ui,
            &if flow.fans.len() == 1 {
                "Fan".into()
            } else {
                format!("Fan {}", index + 1)
            },
            format!(
                "{:.4} m³/s at {:.1} Pa static",
                fan.volume_flow_m3_s, fan.static_pressure_pa
            ),
        );
    }
    data(
        ui,
        "Airflow solution",
        format!(
            "{} cells · {} iterations · {}",
            flow.grid_cells,
            flow.iterations,
            if flow.converged {
                "settled"
            } else {
                "not settled"
            }
        ),
    );
}

/// Colour ramps for the dark drawing background, from low to high.
const SPEED: [[f32; 3]; 5] = [
    [20.0, 44.0, 64.0],
    [27.0, 88.0, 106.0],
    [46.0, 142.0, 143.0],
    [116.0, 205.0, 187.0],
    [226.0, 250.0, 240.0],
];
/// Against and along the normal of the section, dark where the air only
/// moves in the plane.
const ACROSS: [[f32; 3]; 5] = [
    [130.0, 196.0, 255.0],
    [58.0, 112.0, 176.0],
    [34.0, 46.0, 60.0],
    [178.0, 98.0, 62.0],
    [255.0, 178.0, 112.0],
];
const PRESSURE: [[f32; 3]; 5] = [
    [32.0, 28.0, 74.0],
    [92.0, 52.0, 124.0],
    [172.0, 72.0, 112.0],
    [236.0, 134.0, 82.0],
    [250.0, 222.0, 150.0],
];
const CUT: Color32 = Color32::from_rgb(255, 214, 102);

fn ramp(stops: &[[f32; 3]], share: f64) -> Color32 {
    let place = share.clamp(0.0, 1.0) as f32 * (stops.len() - 1) as f32;
    let low = (place as usize).min(stops.len() - 2);
    let part = place - low as f32;
    let [r, g, b] =
        std::array::from_fn(|n| (stops[low][n] + part * (stops[low + 1][n] - stops[low][n])) as u8);
    Color32::from_rgb(r, g, b)
}

/// A colour scale between two values.
struct Scale {
    low: f64,
    high: f64,
    stops: &'static [[f32; 3]],
    unit: &'static str,
}

impl Scale {
    fn colour(&self, value: f64) -> Color32 {
        ramp(
            self.stops,
            (value - self.low) / (self.high - self.low).max(1e-9),
        )
    }
}

/// Round values between `low` and `high`, at least four of them, and the
/// decimals they need.
fn ticks(low: f64, high: f64) -> (Vec<f64>, usize) {
    let span = (high - low).max(1e-9);
    let count = |step: f64| ((high + 1e-9 * span) / step).floor() - (low / step).ceil() + 1.0;
    let size = 10_f64.powf(span.log10().floor());
    let step = [1.0, 0.1, 0.01]
        .into_iter()
        .flat_map(|power| [5.0, 2.5, 2.0, 1.0].map(|m| m * power * size))
        .find(|step| count(*step) >= 4.0)
        .unwrap_or(0.001 * size);
    let mut decimals = 0;
    while decimals < 4 {
        let scaled = step * 10_f64.powi(decimals as i32);
        if (scaled - scaled.round()).abs() < 1e-6 * scaled.max(1.0) {
            break;
        }
        decimals += 1;
    }
    let first = (low / step).ceil() * step;
    let values = (0..)
        .map(|n| first + f64::from(n) * step)
        .take_while(|v| *v <= high + 1e-9 * span)
        .collect();
    (values, decimals)
}

fn write(p: &Painter, at: Pos2, align: Align2, text: impl ToString) {
    p.text(
        at,
        align,
        text.to_string(),
        FontId::proportional(12.5),
        LABEL,
    );
}

/// Tube rows of a coil that end together.
struct RowBlock {
    /// Both faces of their fins, outward from the inner face of the coil (m).
    outward_m: [f64; 2],
    /// Where they end, from the coil's `x = 0` end (m).
    end_m: f64,
}

impl RowBlock {
    fn of(project: &Project, coil: CoilSize<'_>) -> Vec<Self> {
        let depth = coil.depth_m;
        let inlet = project
            .cabinet
            .as_ref()
            .map(|c| c.air_direction.inlet_side());
        let outward = |[near, far]: [f64; 2]| match inlet {
            Some(AirInletSide::Inside) => [near, far],
            _ => [depth - far, depth - near],
        };
        match project.row_plan() {
            Ok(plan) if project.own_row_lengths().is_some() => plan
                .blocks()
                .map(|(first, last)| Self {
                    outward_m: outward(project.geometry.fin_depth_m(first, last)),
                    end_m: plan.end_m(first),
                })
                .collect(),
            _ => vec![Self {
                outward_m: [0.0, depth],
                end_m: coil.length_m,
            }],
        }
    }

    /// The part of a run that the rows cover, along the cabinet's side.
    fn along(&self, run: &CoilRun) -> Option<[f64; 2]> {
        let [from, to] = run.developed_m;
        let part = ((self.end_m - from) / (to - from)).min(1.0);
        let [start, end] = run.along_m;
        let end = if part < 1.0 {
            start + part * (end - start)
        } else {
            end
        };
        (part > 0.0).then_some([start.min(end), start.max(end)])
    }
}

/// A drawing of one plane of the cabinet, with its second axis up.
struct Plane {
    title: String,
    /// Cabinet axes to the right and up.
    axes: [usize; 2],
    /// Position of the calculated section across this plane (m).
    cut: Option<f64>,
    rect: Rect,
}

impl Plane {
    fn at(&self, size: [f64; 3], point: [f64; 2]) -> Pos2 {
        let [h, v] = self.axes;
        pos2(
            self.rect.left() + (point[0] / size[h]) as f32 * self.rect.width(),
            self.rect.bottom() - (point[1] / size[v]) as f32 * self.rect.height(),
        )
    }

    fn area(&self, size: [f64; 3], low: [f64; 2], high: [f64; 2]) -> Rect {
        Rect::from_two_pos(self.at(size, low), self.at(size, high))
    }

    /// The point of the plane under the pointer (m).
    fn point(&self, size: [f64; 3], at: Pos2) -> [f64; 2] {
        let [h, v] = self.axes;
        [
            f64::from((at.x - self.rect.left()) / self.rect.width()) * size[h],
            f64::from((self.rect.bottom() - at.y) / self.rect.height()) * size[v],
        ]
    }
}

/// Space around the drawings for titles and dimensions.
const GAP: f32 = 46.0;
const TOP: f32 = 60.0;
const BOTTOM: f32 = 50.0;
/// Samples along the longer side of a section, and streamlines across it.
const CUT_SAMPLES: f64 = 120.0;
const CUT_LINES: f64 = 26.0;

/// The layout of the cabinet with the velocities of a current rating, and the
/// velocity over the coil face. `headline` adds the main values above.
pub(super) fn view(
    ui: &mut Ui,
    project: &Project,
    result: Option<&CabinetAirflow>,
    running: bool,
    headline: bool,
    height: f32,
) {
    let Some(cabinet) = &project.cabinet else {
        return;
    };
    // A layout that does not fit yet is still drawn, to show what to move.
    let drawable = cabinet.size().iter().all(|s| (0.02..=20.0).contains(s));
    let runs = project
        .coil_size()
        .ok()
        .filter(|_| drawable)
        .and_then(|coil| Some((coil, cabinet.coil_runs(coil).ok()?)));
    let problem = problem(project);
    let Some((coil, runs)) = runs else {
        viewport::message(
            ui,
            problem
                .as_deref()
                .unwrap_or("Enter the cabinet dimensions."),
            height,
        );
        return;
    };
    let top = ui.cursor().top();
    if let Some(flow) = result.filter(|_| headline) {
        metrics(
            ui,
            [
                (
                    "Airflow",
                    format!("{:.0} m³/h", 3600.0 * flow.inlet_volume_flow_m3_s),
                ),
                (
                    "Mean face velocity",
                    format!("{:.2} m/s", flow.mean_face_velocity_m_s),
                ),
                (
                    "Slowest to fastest",
                    format!(
                        "{:.2}–{:.2} m/s",
                        flow.least_face_velocity_m_s, flow.greatest_face_velocity_m_s
                    ),
                ),
                (
                    "Fan static pressure",
                    format!(
                        "{:.1} Pa",
                        flow.fans
                            .iter()
                            .map(|f| f.static_pressure_pa)
                            .fold(0.0, f64::max)
                    ),
                ),
            ],
        );
        ui.add_space(6.0);
    }
    let field = result.and_then(|r| r.field.clone());
    let shown = field.as_ref().map(|field| {
        let view = section_controls(ui, cabinet);
        ui.add_space(4.0);
        (view, cut(ui, field, view.normal, view.at(cabinet)))
    });
    let height = height - (ui.cursor().top() - top);
    let layout_height = if result.is_some() {
        (0.6 * height).clamp(360.0, 620.0)
    } else {
        height.clamp(260.0, 520.0)
    };
    let rows = RowBlock::of(project, coil);
    layout(
        ui,
        cabinet,
        coil,
        &runs,
        &rows,
        shown.as_ref(),
        layout_height,
    );
    ui.add_space(8.0);
    if let Some(problem) = problem {
        ui.colored_label(error_color(ui.visuals().dark_mode), problem);
        return;
    }
    if covered_fan(project) {
        hint(ui, COVERED_FAN);
    }
    match result {
        Some(flow) => face(
            ui,
            flow,
            &runs,
            [
                coil.length_m * (1 + runs.iter().map(|run| run.segment).max().unwrap_or(0)) as f64,
                coil.height_m,
            ],
            &rows,
            (height - layout_height - 16.0).clamp(230.0, 480.0),
        ),
        None => hint(
            ui,
            if running {
                "The airflow is being calculated."
            } else {
                "Run the rating to calculate the airflow in the cabinet and over the coil face."
            },
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Colour {
    Speed,
    /// The velocity component across the section.
    Across,
    Pressure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lines {
    Streamlines,
    Arrows,
    Off,
}

/// How the calculated airflow is cut and coloured.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SectionView {
    /// Cabinet axis across the section: 0 a side view, 1 a view parallel to
    /// the back, 2 a plan.
    normal: usize,
    /// Position of the section along each axis (m), `None` for the usual one.
    position: [Option<f64>; 3],
    colour: Colour,
    lines: Lines,
}

impl Default for SectionView {
    fn default() -> Self {
        Self {
            normal: 2,
            position: [None; 3],
            colour: Colour::Speed,
            lines: Lines::Streamlines,
        }
    }
}

impl SectionView {
    /// Position of the section across its plane (m).
    fn at(&self, cabinet: &Cabinet) -> f64 {
        let size = cabinet.size()[self.normal];
        self.position[self.normal]
            .unwrap_or_else(|| usual_cut(cabinet, self.normal))
            .clamp(0.0, size)
    }
}

/// Through fan 1, or half-way between the coil and the fan panel.
fn usual_cut(cabinet: &Cabinet, normal: usize) -> f64 {
    let size = cabinet.size();
    let fan = cabinet.fans.first().copied().unwrap_or(CabinetFan {
        from_left_m: LengthM(0.5 * size[0]),
        across_m: LengthM(0.5 * size[1]),
    });
    let floor = cabinet.coil_from_floor_m.0;
    match (normal, cabinet.fan_position) {
        (0, _) => fan.from_left_m.0,
        (1, FanPosition::Front) => 0.5 * size[1],
        (1, FanPosition::Top) => fan.across_m.0,
        (_, FanPosition::Front) => fan.across_m.0,
        (_, FanPosition::Top) => floor + 0.5 * (size[2] - floor),
    }
}

const AXIS_PLACE: [&str; 3] = ["from the left", "from the back", "above the floor"];

fn section_controls(ui: &mut Ui, cabinet: &Cabinet) -> SectionView {
    let id = egui::Id::new("cabinet airflow section");
    let mut view: SectionView = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let size = cabinet.size();
    egui::Grid::new("cabinet airflow section controls")
        .num_columns(2)
        .spacing(vec2(12.0, 6.0))
        .show(ui, |ui| {
            ui.label("Section");
            segmented(
                ui,
                &mut view.normal,
                &[(2, "Plan"), (0, "Side"), (1, "Parallel to the back")],
            );
            ui.end_row();
            let n = view.normal;
            ui.label("Position");
            ui.horizontal(|ui| {
                // Leave room for the value box and the reset button.
                ui.spacing_mut().slider_width = (ui.available_width() - 300.0).clamp(120.0, 480.0);
                let mut mm = 1000.0 * view.at(cabinet);
                let slider = egui::Slider::new(&mut mm, 0.0..=1000.0 * size[n])
                    .fixed_decimals(0)
                    .suffix(format!(" mm {}", AXIS_PLACE[n]));
                if ui.add(slider).changed() {
                    view.position[n] = Some(mm / 1000.0);
                }
                if view.position[n].is_some() && ui.small_button("Through fan 1").clicked() {
                    view.position[n] = None;
                }
            });
            ui.end_row();
            ui.label("Colour");
            segmented(
                ui,
                &mut view.colour,
                &[
                    (Colour::Speed, "Speed"),
                    (Colour::Across, "Velocity across the section"),
                    (Colour::Pressure, "Static pressure"),
                ],
            );
            ui.end_row();
            ui.label("Lines");
            segmented(
                ui,
                &mut view.lines,
                &[
                    (Lines::Streamlines, "Streamlines"),
                    (Lines::Arrows, "Arrows"),
                    (Lines::Off, "None"),
                ],
            );
            ui.end_row();
        });
    ui.data_mut(|d| d.insert_temp(id, view));
    view
}

/// A section of the calculated airflow and its streamlines, kept between
/// frames.
#[derive(Clone)]
struct Cut {
    key: (usize, usize, usize, u64),
    slice: Arc<Slice>,
    lines: Arc<Vec<Streamline>>,
}

fn cut(ui: &Ui, field: &Arc<Field>, normal: usize, position: f64) -> Cut {
    let key = (
        Arc::as_ptr(field) as usize,
        field.counts().iter().product(),
        normal,
        position.to_bits(),
    );
    let id = egui::Id::new("cabinet airflow cut");
    if let Some(cut) = ui.data(|d| d.get_temp::<Cut>(id)).filter(|c| c.key == key) {
        return cut;
    }
    let size = field.size();
    let longer = (0..3)
        .filter(|d| *d != normal)
        .map(|d| size[d])
        .fold(0.0, f64::max);
    let slice = field.slice(normal, position, longer / CUT_SAMPLES);
    let lines = slice.streamlines(longer / CUT_LINES);
    let cut = Cut {
        key,
        slice: Arc::new(slice),
        lines: Arc::new(lines),
    };
    ui.data_mut(|d| d.insert_temp(id, cut.clone()));
    cut
}

/// A value at the given share of the sorted values.
fn quantile(mut values: Vec<f64>, share: f64) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let last = values.len().checked_sub(1)?;
    Some(values[(last as f64 * share).round() as usize])
}

/// The scale of a section. A few cells at the shroud edge are much faster
/// than the rest, so the ends lie at the 2% and 98% points.
fn section_scale(slice: &Slice, colour: Colour) -> Scale {
    let values: Vec<[f32; 4]> = slice.values.iter().flatten().copied().collect();
    let pick = |f: &dyn Fn([f32; 4]) -> f64| values.iter().map(|v| f(*v)).collect::<Vec<_>>();
    match colour {
        Colour::Speed => Scale {
            low: 0.0,
            high: quantile(pick(&speed), 0.98).unwrap_or(1.0).max(1e-3),
            stops: &SPEED,
            unit: "m/s",
        },
        Colour::Across => {
            let reach = quantile(pick(&|v| f64::from(v[2]).abs()), 0.98)
                .unwrap_or(1.0)
                .max(1e-3);
            Scale {
                low: -reach,
                high: reach,
                stops: &ACROSS,
                unit: "m/s",
            }
        }
        Colour::Pressure => {
            let pressures = pick(&|v| f64::from(v[3]));
            let low = quantile(pressures.clone(), 0.02).unwrap_or(-1.0);
            let high = quantile(pressures, 0.98).unwrap_or(0.0).max(low + 0.1);
            Scale {
                low,
                high,
                stops: &PRESSURE,
                unit: "Pa",
            }
        }
    }
}

fn speed(v: [f32; 4]) -> f64 {
    v[..3]
        .iter()
        .map(|c| f64::from(*c).powi(2))
        .sum::<f64>()
        .sqrt()
}

fn coloured(colour: Colour, v: [f32; 4]) -> f64 {
    match colour {
        Colour::Speed => speed(v),
        Colour::Across => f64::from(v[2]),
        Colour::Pressure => f64::from(v[3]),
    }
}

fn layout(
    ui: &mut Ui,
    cabinet: &Cabinet,
    coil: CoilSize<'_>,
    runs: &[CoilRun],
    rows: &[RowBlock],
    shown: Option<&(SectionView, Cut)>,
    height: f32,
) {
    let size = cabinet.size();
    let normal = shown.map(|(view, _)| view.normal);
    let title = |axes: [usize; 2], usual: &str| {
        let across = 3 - axes[0] - axes[1];
        match shown {
            Some((view, cut)) if view.normal == across => {
                let what = match across {
                    0 => "Side",
                    1 => "Parallel to the back",
                    _ => "Plan",
                };
                format!(
                    "{what}, {:.0} mm {}",
                    1000.0 * cut.slice.position,
                    AXIS_PLACE[across]
                )
            }
            _ => usual.to_owned(),
        }
    };
    let mut planes = Vec::new();
    if cabinet.fan_position == FanPosition::Front {
        planes.push((title([0, 2], "Fan panel, seen from the coil"), [0, 2]));
    } else if shown.is_some() {
        planes.push((title([0, 2], "Parallel to the back"), [0, 2]));
    }
    planes.push((title([0, 1], "Plan"), [0, 1]));
    planes.push((title([1, 2], "Side"), [1, 2]));
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), height), egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 12, DEEP);
    let p = painter.with_clip_rect(rect.shrink(6.0));
    let legend = if shown.is_some() { 70.0 } else { 0.0 };
    let area = Rect::from_min_max(rect.min, rect.max - vec2(legend, 0.0));
    let axes: Vec<[usize; 2]> = planes.iter().map(|(_, axes)| *axes).collect();
    let places = match normal {
        Some(normal) => featured(area, size, &axes, normal),
        None => in_a_row(area, size, &axes),
    };
    let planes: Vec<Plane> = planes
        .into_iter()
        .zip(places)
        .map(|((title, axes), place)| {
            let across = 3 - axes[0] - axes[1];
            Plane {
                title,
                axes,
                cut: shown
                    .filter(|(view, _)| view.normal == across)
                    .map(|(_, cut)| cut.slice.position),
                rect: place,
            }
        })
        .collect();
    let colours = shown.map(|(view, cut)| section_scale(&cut.slice, view.colour));
    for plane in &planes {
        p.rect_filled(plane.rect, 0, INSIDE);
        if let (Some((view, cut)), Some(colours), Some(_)) = (shown, &colours, plane.cut) {
            draw_section(&p, plane, size, &cut.slice, colours, view.colour);
            match view.lines {
                Lines::Streamlines => draw_streamlines(&p, plane, size, &cut.lines),
                Lines::Arrows => draw_arrows(&p, plane, size, &cut.slice),
                Lines::Off => {}
            }
        }
        for solid in &cabinet.boxes {
            let [low, high] = solid.corners();
            let across = 3 - plane.axes[0] - plane.axes[1];
            let cut = plane
                .cut
                .is_none_or(|at| (low[across]..=high[across]).contains(&at));
            let pick = |corner: [f64; 3]| plane.axes.map(|d| corner[d]);
            let area = plane.area(size, pick(low), pick(high));
            if cut {
                p.rect_filled(area, 2, SOLID);
            }
            p.rect_stroke(area, 2, Stroke::new(1.0_f32, WALL), StrokeKind::Inside);
            if cut && area.width() > 60.0 && area.height() > 16.0 {
                p.with_clip_rect(area).text(
                    area.center(),
                    Align2::CENTER_CENTER,
                    &solid.name,
                    FontId::proportional(11.5),
                    Color32::WHITE,
                );
            }
        }
        p.rect_stroke(
            plane.rect,
            0,
            Stroke::new(1.5_f32, WALL),
            StrokeKind::Middle,
        );
        draw_coil(&p, plane, cabinet, size, coil, (runs, rows));
        draw_fans(&p, plane, cabinet, size);
        // Where the section cuts the other drawings.
        if let (Some((_, cut)), Some(normal)) = (shown, normal) {
            let at = cut.slice.position;
            let line = if plane.axes[0] == normal {
                Some([
                    plane.at(size, [at, 0.0]),
                    plane.at(size, [at, size[plane.axes[1]]]),
                ])
            } else if plane.axes[1] == normal {
                Some([
                    plane.at(size, [0.0, at]),
                    plane.at(size, [size[plane.axes[0]], at]),
                ])
            } else {
                None
            };
            if let Some(line) = line {
                p.extend(Shape::dashed_line(
                    &line,
                    Stroke::new(1.5_f32, CUT),
                    6.0,
                    4.0,
                ));
            }
        }
        // Clear of the fan arrow above and the coil below.
        let fan_above = match cabinet.fan_position {
            FanPosition::Front => plane.axes[1] == 1,
            FanPosition::Top => plane.axes[1] == 2,
        };
        let above = if fan_above { 34.0 } else { 8.0 };
        let coil_below = if plane.axes[1] == 1 {
            let scale = f64::from(plane.rect.width()) / size[plane.axes[0]];
            (coil.depth_m - cabinet.margins(coil)[1]).max(0.0) * scale
        } else {
            0.0
        };
        let below = 8.0 + coil_below as f32;
        write(
            &p,
            pos2(plane.rect.center().x, plane.rect.top() - above),
            Align2::CENTER_BOTTOM,
            &plane.title,
        );
        write(
            &p,
            pos2(plane.rect.center().x, plane.rect.bottom() + below),
            Align2::CENTER_TOP,
            format!(
                "{:.0} × {:.0} mm",
                1000.0 * size[plane.axes[0]],
                1000.0 * size[plane.axes[1]]
            ),
        );
    }
    if let Some(colours) = &colours {
        draw_legend(&p, rect, colours);
    }
    let (Some(at), Some((_, cut))) = (response.hover_pos(), shown) else {
        return;
    };
    let Some(plane) = planes
        .iter()
        .find(|plane| plane.cut.is_some() && plane.rect.contains(at))
    else {
        return;
    };
    let point = plane.point(size, at);
    if let Some(v) = cut.slice.at(point) {
        response.on_hover_text_at_pointer(readout(&cut.slice, point, v));
    }
}

/// Places drawings of the planes side by side at one scale, along the bottom.
fn in_a_row(area: Rect, size: [f64; 3], planes: &[[usize; 2]]) -> Vec<Rect> {
    let wide: f64 = planes.iter().map(|axes| size[axes[0]]).sum();
    let tall = planes.iter().map(|axes| size[axes[1]]).fold(0.0, f64::max);
    let room = area.width() - GAP * (planes.len() + 1) as f32;
    let scale = (f64::from(room) / wide).min(f64::from(area.height() - TOP - BOTTOM) / tall);
    let used = (wide * scale) as f32 + GAP * (planes.len() - 1) as f32;
    let mut left = area.left() + 0.5 * (area.width() - used).max(0.0);
    let bottom = area.center().y + 0.5 * (TOP - BOTTOM) + 0.5 * (tall * scale) as f32;
    planes
        .iter()
        .map(|axes| {
            let extent = vec2(
                (size[axes[0]] * scale) as f32,
                (size[axes[1]] * scale) as f32,
            );
            let place = Rect::from_min_size(pos2(left, bottom - extent.y), extent);
            left += extent.x + GAP;
            place
        })
        .collect()
}

/// Places the plane across axis `normal` large at the left and the others
/// small in a column beside it, each at its own scale.
fn featured(area: Rect, size: [f64; 3], planes: &[[usize; 2]], normal: usize) -> Vec<Rect> {
    let main_width = 0.64 * (area.width() - 3.0 * GAP);
    let side_width = area.width() - 3.0 * GAP - main_width;
    let fit = |axes: [usize; 2], width: f32, height: f32| {
        let scale = (f64::from(width) / size[axes[0]]).min(f64::from(height) / size[axes[1]]);
        vec2(
            (size[axes[0]] * scale) as f32,
            (size[axes[1]] * scale) as f32,
        )
    };
    let across = |axes: &[usize; 2]| 3 - axes[0] - axes[1];
    let others = planes.iter().filter(|a| across(a) != normal).count().max(1) as f32;
    let slot = ((area.height() - others * (TOP + BOTTOM)) / others).max(20.0);
    let mut top = area.top();
    planes
        .iter()
        .map(|axes| {
            if across(axes) == normal {
                let height = area.height() - TOP - BOTTOM;
                let centre = pos2(
                    area.left() + GAP + 0.5 * main_width,
                    area.top() + TOP + 0.5 * height,
                );
                Rect::from_center_size(centre, fit(*axes, main_width, height))
            } else {
                let centre = pos2(
                    area.left() + 2.0 * GAP + main_width + 0.5 * side_width,
                    top + TOP + 0.5 * slot,
                );
                top += slot + TOP + BOTTOM;
                Rect::from_center_size(centre, fit(*axes, side_width, slot))
            }
        })
        .collect()
}

/// The position, velocity and pressure at a point of a section.
fn readout(slice: &Slice, point: [f64; 2], v: [f64; 4]) -> String {
    let mut place = [0.0; 3];
    let mut velocity = [0.0; 3];
    for (n, d) in slice.axes.into_iter().enumerate() {
        place[d] = if n < 2 { point[n] } else { slice.position };
        velocity[d] = v[n];
    }
    let speed = velocity.iter().map(|c| c * c).sum::<f64>().sqrt();
    format!(
        "{:.0} mm from the left, {:.0} mm from the back, {:.0} mm above the floor\nSpeed {speed:.2} m/s\nVelocity x {:+.2}, y {:+.2}, z {:+.2} m/s\nStatic pressure {:+.1} Pa against the outside air",
        1000.0 * place[0],
        1000.0 * place[1],
        1000.0 * place[2],
        velocity[0],
        velocity[1],
        velocity[2],
        v[3]
    )
}

/// The section's colours, smoothly shaded between its samples.
fn draw_section(
    p: &Painter,
    plane: &Plane,
    size: [f64; 3],
    slice: &Slice,
    scale: &Scale,
    colour: Colour,
) {
    let [nx, ny] = slice.points;
    let spacing = [0, 1].map(|n| slice.size[n] / (slice.points[n] - 1).max(1) as f64);
    let mut mesh = Mesh::default();
    let mut index = vec![u32::MAX; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            if let Some(v) = slice.values[j * nx + i] {
                index[j * nx + i] = mesh.vertices.len() as u32;
                let at = plane.at(size, [i as f64 * spacing[0], j as f64 * spacing[1]]);
                mesh.colored_vertex(at, scale.colour(coloured(colour, v)));
            }
        }
    }
    for j in 0..ny.saturating_sub(1) {
        for i in 0..nx.saturating_sub(1) {
            let corners = [
                index[j * nx + i],
                index[j * nx + i + 1],
                index[(j + 1) * nx + i + 1],
                index[(j + 1) * nx + i],
            ];
            if corners.contains(&u32::MAX) {
                continue;
            }
            mesh.add_triangle(corners[0], corners[1], corners[2]);
            mesh.add_triangle(corners[0], corners[2], corners[3]);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// Streamlines with a light core and a dark edge, which show on both ends of
/// the colour scale, and chevrons in the direction of the air.
fn draw_streamlines(p: &Painter, plane: &Plane, size: [f64; 3], lines: &[Streamline]) {
    const CHEVRON_EVERY: f32 = 70.0;
    let edge = Stroke::new(2.6_f32, Color32::from_black_alpha(110));
    let core = Stroke::new(1.1_f32, Color32::from_white_alpha(210));
    for line in lines {
        let points: Vec<Pos2> = line.iter().map(|q| plane.at(size, *q)).collect();
        p.add(Shape::line(points.clone(), edge));
        p.add(Shape::line(points.clone(), core));
        let mut travelled = 0.5 * CHEVRON_EVERY;
        for pair in points.windows(2) {
            let step = pair[1] - pair[0];
            travelled -= step.length();
            if travelled > 0.0 || step.length() < 1e-3 {
                continue;
            }
            travelled = CHEVRON_EVERY;
            let along = step.normalized() * 4.5;
            let tip = pair[1];
            for side in [along.rot90(), -along.rot90()] {
                p.line_segment([tip, tip - along + 0.7 * side], core);
            }
        }
    }
}

/// Arrows of the velocity in the plane, their length growing with its root.
fn draw_arrows(p: &Painter, plane: &Plane, size: [f64; 3], slice: &Slice) {
    const ACROSS_ARROWS: f64 = 24.0;
    let step = slice.size[0].max(slice.size[1]) / ACROSS_ARROWS;
    let counts = slice.size.map(|s| ((s / step).floor() as usize).max(1));
    let in_plane: Vec<f64> = slice
        .values
        .iter()
        .flatten()
        .map(|v| f64::from(v[0]).hypot(f64::from(v[1])))
        .collect();
    let top = quantile(in_plane, 0.98).unwrap_or(1.0).max(1e-6);
    let pixels = plane.rect.width() / size[plane.axes[0]] as f32 * step as f32;
    for j in 0..counts[1] {
        for i in 0..counts[0] {
            let point = [
                slice.size[0] * (i as f64 + 0.5) / counts[0] as f64,
                slice.size[1] * (j as f64 + 0.5) / counts[1] as f64,
            ];
            let Some(v) = slice.at(point) else { continue };
            let flat = v[0].hypot(v[1]);
            let share = (flat / top).min(1.0);
            let length = 0.85 * pixels * share.sqrt() as f32;
            if length < 2.0 {
                continue;
            }
            let along = vec2(v[0] as f32, -(v[1] as f32)) / flat as f32;
            let centre = plane.at(size, point);
            let (start, end) = (centre - 0.5 * length * along, centre + 0.5 * length * along);
            let stroke = Stroke::new(1.2_f32, Color32::from_white_alpha(220));
            p.line_segment([start, end], stroke);
            let tip = along * (0.35 * length).min(5.0);
            for side in [tip.rot90(), -tip.rot90()] {
                p.line_segment([end, end - tip + 0.6 * side], stroke);
            }
        }
    }
}

/// A colour bar at the right of a drawing, with round values.
fn draw_legend(p: &Painter, rect: Rect, scale: &Scale) {
    let bar = Rect::from_min_max(
        pos2(rect.right() - 56.0, rect.top() + 40.0),
        pos2(rect.right() - 44.0, rect.bottom() - 30.0),
    );
    let mut mesh = Mesh::default();
    const STEPS: usize = 40;
    for n in 0..STEPS {
        let y = |n: usize| bar.bottom() - bar.height() * n as f32 / STEPS as f32;
        let share = (n as f64 + 0.5) / STEPS as f64;
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(bar.left(), y(n + 1)), pos2(bar.right(), y(n))),
            ramp(scale.stops, share),
        );
    }
    p.add(Shape::mesh(mesh));
    p.rect_stroke(bar, 0, Stroke::new(1.0_f32, WALL), StrokeKind::Outside);
    write(
        p,
        pos2(bar.center().x, bar.top() - 8.0),
        Align2::CENTER_BOTTOM,
        scale.unit,
    );
    let (values, decimals) = ticks(scale.low, scale.high);
    for value in values {
        let share = (value - scale.low) / (scale.high - scale.low).max(1e-9);
        let y = bar.bottom() - bar.height() * share as f32;
        p.line_segment(
            [pos2(bar.right(), y), pos2(bar.right() + 4.0, y)],
            Stroke::new(1.0_f32, LABEL),
        );
        write(
            p,
            pos2(bar.right() + 6.0, y),
            Align2::LEFT_CENTER,
            format!("{:.*}", decimals, value + 0.0),
        );
    }
}

fn draw_coil(
    p: &Painter,
    plane: &Plane,
    cabinet: &Cabinet,
    size: [f64; 3],
    coil: CoilSize<'_>,
    (runs, rows): (&[CoilRun], &[RowBlock]),
) {
    let (depth, height) = (coil.depth_m, coil.height_m);
    if let Some(slabs) = coil.v_slabs() {
        draw_v(p, plane, size, depth, &slabs);
        return;
    }
    // Positions of the inner faces.
    let [left, back, right, front] = cabinet.margins(coil);
    let (right, front) = (size[0] - right, size[1] - front);
    let floor = cabinet.coil_from_floor_m.0;
    let outline = |low: [f64; 2], high: [f64; 2]| {
        p.rect_stroke(
            plane.area(size, low, high),
            0,
            Stroke::new(1.5_f32, COIL),
            StrokeKind::Inside,
        );
    };
    for run in runs {
        let (low, high) = (
            run.along_m[0].min(run.along_m[1]),
            run.along_m[0].max(run.along_m[1]),
        );
        let floor = floor + run.raise_m;
        if plane.axes == [0, 1] {
            // Seen from above, the rows reach to their own ends.
            for block in rows {
                let Some([low, high]) = block.along(run) else {
                    continue;
                };
                let [near, far] = block.outward_m;
                let (low, high) = match run.side {
                    Side::Back => ([low, back - far], [high, back - near]),
                    Side::Front => ([low, front + near], [high, front + far]),
                    Side::Left => ([left - far, low], [left - near, high]),
                    Side::Right => ([right + near, low], [right + far, high]),
                };
                p.rect_filled(plane.area(size, low, high), 0, COIL);
            }
            continue;
        }
        // The coil stands outward from its inner face.
        let band = match (plane.axes, run.side) {
            ([1, 2], Side::Back) => Some(([back - depth, floor], [back, floor + height])),
            ([1, 2], Side::Front) => Some(([front, floor], [front + depth, floor + height])),
            ([0, 2], Side::Left) => Some(([left - depth, floor], [left, floor + height])),
            ([0, 2], Side::Right) => Some(([right, floor], [right + depth, floor + height])),
            ([1, 2], Side::Left | Side::Right) | ([0, 2], Side::Back | Side::Front) => {
                outline([low, floor], [high, floor + height]);
                None
            }
            _ => None,
        };
        if let Some((low, high)) = band {
            p.rect_filled(plane.area(size, low, high), 0, COIL);
        }
    }
}

/// The points of a convex polygon in clockwise order on the screen, which
/// the painter's edge smoothing expects.
fn clockwise(mut points: Vec<Pos2>) -> Vec<Pos2> {
    let twice_area: f32 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum();
    if twice_area < 0.0 {
        points.reverse();
    }
    points
}

/// The slabs of a V: in section across the tubes, and as outlines where they
/// lie beneath or behind the drawing.
fn draw_v(p: &Painter, plane: &Plane, size: [f64; 3], depth: f64, slabs: &[VSlab; 2]) {
    for slab in slabs {
        let [y, z] = [0, 1].map(|n| [slab.lower[n], slab.upper[n]]);
        match plane.axes {
            [1, 2] => {
                let length = (y[1] - y[0]).hypot(z[1] - z[0]);
                // Outward from the inner face, away from the cabinet.
                let up = [(y[1] - y[0]) / length, (z[1] - z[0]) / length];
                let out = if up[0] >= 0.0 {
                    [up[1], -up[0]]
                } else {
                    [-up[1], up[0]]
                };
                let corner = |at: [f64; 2], away: f64| {
                    plane.at(size, [at[0] + away * out[0], at[1] + away * out[1]])
                };
                // No cabinet air lies between the slab and the wall below it.
                let wall = if up[0] < 0.0 { 0.0 } else { size[1] };
                let outside = vec![
                    corner(slab.lower, 0.0),
                    corner(slab.upper, 0.0),
                    plane.at(size, [wall, 0.0]),
                ];
                p.add(Shape::convex_polygon(
                    clockwise(outside),
                    DEEP,
                    Stroke::NONE,
                ));
                // The slab, cut off at the floor that its lower edge stands on.
                let clip = p.clip_rect();
                let above = p.with_clip_rect(Rect::from_min_max(
                    clip.min,
                    pos2(clip.max.x, plane.rect.bottom()),
                ));
                let points = vec![
                    corner(slab.lower, 0.0),
                    corner(slab.upper, 0.0),
                    corner(slab.upper, depth),
                    corner(slab.lower, depth),
                ];
                above.add(Shape::convex_polygon(clockwise(points), COIL, Stroke::NONE));
            }
            [0, 1] | [0, 2] => {
                let across = if plane.axes[1] == 1 { y } else { z };
                let low = [0.0, across[0].min(across[1])];
                let high = [size[0], across[0].max(across[1])];
                let area = plane.area(size, low, high);
                p.rect_filled(area, 0, COIL.gamma_multiply(0.12));
                p.rect_stroke(area, 0, Stroke::new(1.5_f32, COIL), StrokeKind::Inside);
            }
            _ => {}
        }
    }
}

fn draw_fans(p: &Painter, plane: &Plane, cabinet: &Cabinet, size: [f64; 3]) {
    let shroud = &cabinet.shroud;
    let radius = 0.5 * shroud.opening_diameter_m.0;
    let stroke = Stroke::new(2.0_f32, FAN);
    let scale = plane.rect.width() / size[plane.axes[0]] as f32;
    // Axis through the fan panel, and the panel axes.
    let (normal, panel) = match cabinet.fan_position {
        FanPosition::Front => (1, [0, 2]),
        FanPosition::Top => (2, [0, 1]),
    };
    for (index, fan) in cabinet.fans.iter().enumerate() {
        let centre = [fan.from_left_m.0, fan.across_m.0];
        if plane.axes == panel {
            let at = plane.at(size, centre);
            p.circle_stroke(at, radius as f32 * scale, stroke);
            p.circle(
                at,
                0.5 * shroud.hub_diameter_m.0 as f32 * scale,
                FAN.gamma_multiply(0.25),
                Stroke::new(1.0_f32, FAN),
            );
            if cabinet.fans.len() > 1 {
                write(p, at, Align2::CENTER_CENTER, index + 1);
            }
            continue;
        }
        // Seen from the side: the ring, and an arrow outside the panel.
        let along = if plane.axes[0] == normal {
            plane.axes[1]
        } else {
            plane.axes[0]
        };
        let middle = centre[usize::from(panel[1] == along)];
        let to = |outward: f64, across: f64| {
            let mut point = [0.0; 3];
            point[normal] = size[normal] + outward;
            point[along] = across;
            plane.at(size, plane.axes.map(|d| point[d]))
        };
        let outside = 8.0 / f64::from(scale);
        for across in [middle - radius, middle + radius] {
            p.line_segment(
                [to(-shroud.depth_inside_m.0, across), to(outside, across)],
                stroke,
            );
        }
        p.line_segment(
            [to(0.0, middle - radius), to(0.0, middle + radius)],
            Stroke::new(3.0_f32, DEEP),
        );
        let far = 26.0 / f64::from(scale);
        let (from, end) = match cabinet.air_direction {
            AirDirection::Draw => (to(0.3 * outside, middle), to(far, middle)),
            AirDirection::Blow => (to(far, middle), to(0.3 * outside, middle)),
        };
        p.arrow(from, end - from, stroke);
    }
}

/// The calculated velocity over the unrolled coil face. Dashed lines mark the
/// ends of shorter tube rows.
fn face(
    ui: &mut Ui,
    flow: &CabinetAirflow,
    runs: &[CoilRun],
    [length, coil_height]: [f64; 2],
    rows: &[RowBlock],
    height: f32,
) {
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), height), egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 12, DEEP);
    let p = painter.with_clip_rect(rect.shrink(6.0));
    let room = Rect::from_min_max(rect.min + vec2(70.0, 54.0), rect.max - vec2(90.0, 40.0));
    let scale = (f64::from(room.width()) / length).min(f64::from(room.height()) / coil_height);
    let area = Rect::from_center_size(
        room.center(),
        vec2((length * scale) as f32, (coil_height * scale) as f32),
    );
    let [nx, ny] = flow.tiles.map(|n| n as usize);
    let top = flow.greatest_face_velocity_m_s.max(1e-3);
    let corner = |i: usize, j: usize| {
        pos2(
            area.left() + area.width() * i as f32 / nx as f32,
            area.bottom() - area.height() * j as f32 / ny as f32,
        )
    };
    let colours = Scale {
        low: 0.0,
        high: top,
        stops: &SPEED,
        unit: "m/s",
    };
    let mut mesh = Mesh::default();
    for j in 0..ny {
        for i in 0..nx {
            mesh.add_colored_rect(
                Rect::from_two_pos(corner(i, j), corner(i + 1, j + 1)),
                colours.colour(flow.tile_velocities_m_s[j * nx + i]),
            );
        }
    }
    p.add(Shape::mesh(mesh));
    p.rect_stroke(area, 0, Stroke::new(1.0_f32, COIL), StrokeKind::Outside);
    write(
        &p,
        pos2(rect.center().x, rect.top() + 12.0),
        Align2::CENTER_TOP,
        "Air velocity over the coil face",
    );
    if runs.len() > 1 {
        // Two segments stand side by side on the unrolled face.
        let pair = runs.iter().any(|run| run.segment > 0);
        let single = if pair { 0.5 * length } else { length };
        for (index, run) in runs.iter().enumerate() {
            let x = |m: f64| area.left() + area.width() * (m / length) as f32;
            let shift = run.segment as f64 * single;
            let [from, to] = run.developed_m.map(|m| m + shift);
            if index > 0 {
                p.line_segment(
                    [
                        pos2(x(from), area.top() - 4.0),
                        pos2(x(from), area.bottom()),
                    ],
                    Stroke::new(1.0_f32, COIL),
                );
            }
            write(
                &p,
                pos2(x(0.5 * (from + to)), area.top() - 5.0),
                Align2::CENTER_BOTTOM,
                if pair {
                    format!("{} · {}", run.segment + 1, run.side.label())
                } else {
                    run.side.label().to_string()
                },
            );
        }
    }
    // Two segments are drawn side by side, each from its own x = 0 end.
    let pair = runs.iter().any(|run| run.segment > 0);
    let single = if pair { 0.5 * length } else { length };
    let farthest = rows.iter().map(|block| block.end_m).fold(0.0, f64::max);
    let mut stepped = false;
    for block in rows.iter().filter(|block| block.end_m < farthest) {
        stepped = true;
        for start in if pair { vec![0.0, single] } else { vec![0.0] } {
            let x = area.left() + area.width() * ((start + block.end_m) / length) as f32;
            p.extend(Shape::dashed_line(
                &[pos2(x, area.top()), pos2(x, area.bottom())],
                Stroke::new(1.5_f32, Color32::WHITE),
                6.0,
                4.0,
            ));
        }
    }
    let ends = if stepped {
        " · shorter tube rows end at the dashed lines"
    } else {
        ""
    };
    // The slabs of a V, measured up the slab from its lower edge.
    let v = runs.len() == 2 && runs[1].segment == 1 && runs[1].side == Side::Front;
    let up = if v { "up the slab" } else { "above the bottom" };
    write(
        &p,
        area.center_bottom() + vec2(0.0, 8.0),
        Align2::CENTER_TOP,
        if pair {
            format!(
                "{:.0} mm along the tubes of each segment from its x = 0 end{ends}",
                1000.0 * single
            )
        } else {
            format!(
                "{:.0} mm along the tubes from the x = 0 end{ends}",
                1000.0 * length
            )
        },
    );
    write(
        &p,
        area.left_center() - vec2(8.0, 0.0),
        Align2::RIGHT_CENTER,
        format!("{:.0} mm", 1000.0 * coil_height),
    );
    draw_legend(&p, rect, &colours);
    if let Some(at) = response.hover_pos().filter(|at| area.contains(*at)) {
        let share = vec2(
            (at.x - area.left()) / area.width(),
            (area.bottom() - at.y) / area.height(),
        );
        let i = ((share.x * nx as f32) as usize).min(nx - 1);
        let j = ((share.y * ny as f32) as usize).min(ny - 1);
        let velocity = flow.tile_velocities_m_s[j * nx + i];
        let along = length * f64::from(share.x);
        let (segment, along) = if pair && along >= single {
            ("Segment 2, ", along - single)
        } else if pair {
            ("Segment 1, ", along)
        } else {
            ("", along)
        };
        response.on_hover_text_at_pointer(format!(
            "{velocity:.2} m/s, {:+.0}% from the mean\n{segment}{:.0} mm along the tubes\n{:.0} mm {up}",
            100.0 * (velocity / flow.mean_face_velocity_m_s - 1.0),
            1000.0 * along,
            1000.0 * coil_height * f64::from(share.y)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(text: &str) -> Project {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn analytical_legend_ticks_are_round_and_inside_the_scale() {
        let (values, decimals) = ticks(0.0, 2.43);
        assert_eq!((values, decimals), (vec![0.0, 0.5, 1.0, 1.5, 2.0], 1));
        let (values, decimals) = ticks(-21.7, -13.2);
        assert_eq!((values, decimals), (vec![-20.0, -18.0, -16.0, -14.0], 0));
        let (values, decimals) = ticks(-3.0, 3.0);
        assert_eq!(decimals, 0);
        assert_eq!(values, vec![-3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0]);
        let (values, _) = ticks(12.0, 130.0);
        assert_eq!(values, vec![25.0, 50.0, 75.0, 100.0, 125.0]);
    }

    #[test]
    fn illustrative_sections_start_through_the_fan_and_between_coil_and_fan() {
        let front = example(include_str!(
            "../../../../examples/r410a-front-fan-cabinet.thermocoil.json"
        ));
        let cabinet = front.cabinet.as_ref().unwrap();
        let fan = cabinet.fans[0];
        assert_eq!(usual_cut(cabinet, 0), fan.from_left_m.0);
        assert_eq!(usual_cut(cabinet, 1), 0.5 * cabinet.size()[1]);
        assert_eq!(usual_cut(cabinet, 2), fan.across_m.0);
        let top = example(include_str!(
            "../../../../examples/r410a-top-fan-cabinet.thermocoil.json"
        ));
        let cabinet = top.cabinet.as_ref().unwrap();
        let view = SectionView {
            normal: 1,
            ..SectionView::default()
        };
        assert_eq!(view.at(cabinet), cabinet.fans[0].across_m.0);
        // An entered position outside a smaller cabinet stays inside it.
        let moved = SectionView {
            position: [None, Some(9.0), None],
            ..view
        };
        assert_eq!(moved.at(cabinet), cabinet.size()[1]);
    }

    #[test]
    fn illustrative_included_cabinets_fit_their_coils() {
        for text in [
            include_str!("../../../../examples/r410a-front-fan-cabinet.thermocoil.json"),
            include_str!("../../../../examples/r410a-top-fan-cabinet.thermocoil.json"),
        ] {
            assert_eq!(problem(&example(text)), None);
        }
    }

    #[test]
    fn analytical_fans_spread_along_the_longer_side_without_overlap() {
        let mut project = example(include_str!(
            "../../../../examples/r410a-front-fan-cabinet.thermocoil.json"
        ));
        let cabinet = project.cabinet.as_mut().unwrap();
        cabinet.fan_position = FanPosition::Top;
        cabinet.shroud.opening_diameter_m = LengthM(0.22);
        cabinet.shroud.hub_diameter_m = LengthM(0.05);
        cabinet.fans.resize(4, cabinet.fans[0]);
        spread(cabinet);
        assert!((cabinet.fans[1].from_left_m.0 - 0.3375).abs() < 1e-12);
        assert!((cabinet.fans[1].across_m.0 - 0.125).abs() < 1e-12);
        assert_eq!(problem(&project), None);
    }

    #[test]
    fn illustrative_bent_coils_take_the_air_side_and_size_from_the_cabinet_direction() {
        let mut project = example(include_str!(
            "../../../../examples/r410a-top-fan-cabinet.thermocoil.json"
        ));
        let cabinet = project.cabinet.as_mut().unwrap();
        cabinet.air_direction = AirDirection::Blow;
        cabinet.width_m = LengthM(2.0);
        follow_coil(&mut project);
        assert_eq!(problem(&project), None);
    }

    /// Row 1 is the outer row of a bent coil when the fan draws the air in, and
    /// the inner one when it blows. Its end then moves along the coil. The rows
    /// are 22 mm apart, and the two bends turn by 180°.
    #[test]
    fn analytical_row_ends_follow_the_air_to_the_other_side() {
        let mut project = example(include_str!(
            "../../../../examples/r410a-top-fan-cabinet.thermocoil.json"
        ));
        project.geometry.row_lengths_m = Some([1.95, 1.6].map(LengthM).to_vec());
        let offset = 0.011 * std::f64::consts::PI;
        for (direction, end) in [
            (AirDirection::Draw, 1.95 - offset),
            (AirDirection::Blow, 1.95 + offset),
        ] {
            project.cabinet.as_mut().unwrap().air_direction = direction;
            follow_coil(&mut project);
            let length = project.geometry.finned_length_m.0;
            assert!((length - end).abs() < 1e-12, "{length} and {end} m");
        }
    }

    /// Two rows 22 mm apart. The fan draws the air in through the outer row.
    #[test]
    fn analytical_a_shorter_row_covers_less_of_the_cabinet_sides() {
        let near = |a: [f64; 2], b: [f64; 2]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-12);
        let covered = |project: &Project| {
            let coil = project.coil_size().unwrap();
            let runs = project.cabinet.as_ref().unwrap().coil_runs(coil).unwrap();
            let blocks = RowBlock::of(project, coil);
            blocks
                .into_iter()
                .map(|block| {
                    let along: Vec<_> = runs.iter().map(|run| block.along(run)).collect();
                    (block.outward_m, along)
                })
                .collect::<Vec<_>>()
        };
        // A flat coil of 850 mm in the back wall.
        let mut flat = example(include_str!(
            "../../../../examples/r410a-front-fan-cabinet.thermocoil.json"
        ));
        assert_eq!(covered(&flat).len(), 1);
        flat.geometry.row_lengths_m = Some([0.85, 0.65].map(LengthM).to_vec());
        follow_coil(&mut flat);
        assert_eq!(flat.geometry.finned_length_m.0, 0.85);
        assert_eq!(problem(&flat), None);
        for (direction, outer_row) in [(AirDirection::Draw, 0), (AirDirection::Blow, 1)] {
            flat.cabinet.as_mut().unwrap().air_direction = direction;
            let rows = covered(&flat);
            assert_eq!(rows.len(), 2);
            for (row, end) in [(0, 0.85), (1, 0.65)] {
                let (outward, along) = &rows[row];
                let faces = if row == outer_row {
                    [0.022, 0.044]
                } else {
                    [0.0, 0.022]
                };
                assert!(near(*outward, faces), "{direction:?} {row}: {outward:?}");
                assert!(near(along[0].unwrap(), [0.0, end]), "{row}: {along:?}");
            }
        }
        // A U coil. The inner row ends 1.2 m along the mid-depth line, before
        // the second bend, 11 mm inside it and after a turn of 90°. The bends
        // still fix the cabinet.
        let mut bent = example(include_str!(
            "../../../../examples/r410a-top-fan-cabinet.thermocoil.json"
        ));
        let before = bent.clone();
        let mut lengths: Vec<LengthM> = bent
            .row_plan()
            .unwrap()
            .rows
            .iter()
            .map(|row| LengthM(row.length_m))
            .collect();
        lengths[1].0 = 1.2 - 0.011 * std::f64::consts::FRAC_PI_2;
        bent.geometry.row_lengths_m = Some(lengths);
        follow_coil(&mut bent);
        assert_eq!(bent.cabinet, before.cabinet);
        let length = |project: &Project| project.geometry.finned_length_m.0;
        assert!((length(&bent) - length(&before)).abs() < 1e-12);
        assert_eq!(problem(&bent), None);
        let (rows, whole) = (covered(&bent), covered(&before).remove(0).1);
        assert_eq!((rows.len(), whole.len()), (2, 3));
        let [outer, inner] = [0, 1].map(|row| &rows[row].1);
        for (row, coil) in outer.iter().zip(&whole) {
            assert!(near(row.unwrap(), coil.unwrap()));
        }
        assert!(near(inner[0].unwrap(), whole[0].unwrap()));
        assert_eq!(inner[2], None);
        let covers = |ends: Option<[f64; 2]>| ends.map_or(0.0, |[from, to]| to - from);
        let part = covers(inner[1]) / covers(whole[1]);
        assert!(part > 0.8 && part < 1.0, "{part}");
    }
}
