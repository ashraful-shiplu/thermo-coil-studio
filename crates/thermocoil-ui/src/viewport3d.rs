mod gpu;

use std::{
    collections::HashMap,
    f32::consts::{FRAC_PI_2, PI},
    sync::{Arc, Weak},
};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, Ui, pos2, vec2};
use glam::{Mat4, Vec3};
use thermocoil_core::{
    model::Project,
    scene::{
        CoilScene, PathAssignment, PhysicalTube, TubeId, TubeShape, explicit_assignments,
        serial_round_assignment,
    },
    shape::AirInletSide,
};
use thermocoil_solver::{
    Rating,
    postprocess::{TubeTotals, tube_totals},
};

use gpu::{CameraUniform, Instance, Instances};
use thermocoil_ui::{
    camera::{Camera, FOV},
    sweep::Sweep,
};

const MAX_TUBES: u32 = 8192;
const MAX_PLATES: u32 = 96;
const COPPER: [f32; 3] = [0.92, 0.60, 0.36];
const TEAL: [f32; 3] = [0.34, 0.83, 0.76];

#[derive(Clone, Copy, PartialEq)]
struct Appearance {
    overlay: bool,
    fins: bool,
    transparent: bool,
    explode: f32,
    isolate: bool,
    selected: Option<TubeId>,
}

struct Geometry {
    project: Project,
    detail: u32,
    scene: CoilScene,
    paths: HashMap<TubeId, PathAssignment>,
    sweep: Sweep,
}

impl Geometry {
    /// Developed centre and size of a tube. Its z is the offset toward the
    /// outside of the bends, or downstream in a flat coil.
    fn tube_transform(&self, tube: &PhysicalTube, explode: f32) -> (Vec3, Vec3) {
        let [length, height, _] = self.scene.dimensions_m;
        let [x, y, z] = tube.center_m;
        let center = Vec3::new(
            self.scaled(x - 0.5 * length),
            self.scaled(y - 0.5 * height),
            self.offset(z),
        ) * Vec3::new(1.0, 1.0 + explode, self.sweep.spread(explode));
        (
            center,
            Vec3::from_array(tube.size_m.map(|m| self.scaled(m))),
        )
    }

    /// Drawn offset from mid-depth, as in [`Self::tube_transform`], of a point
    /// `z_m` from the air inlet face.
    fn offset(&self, z_m: f64) -> f32 {
        let depth = self.scene.dimensions_m[2];
        self.scaled(match &self.project.coil_shape {
            Some(shape) => shape.offset_m(depth, z_m),
            None => z_m - 0.5 * depth,
        })
    }

    fn scaled(&self, m: f64) -> f32 {
        (m / self.sweep.scale_m) as f32
    }

    fn assignment(&self, id: TubeId) -> PathAssignment {
        self.paths
            .get(&id)
            .copied()
            .unwrap_or_else(|| serial_round_assignment(&self.project.geometry, id))
    }

    fn half_width(&self) -> f32 {
        self.scaled(0.5 * self.scene.dimensions_m[0])
    }

    /// Spacing factor of the fins along the tubes. Fins of a bent coil stay at
    /// their place around the bends.
    fn fin_spread(&self, explode: f32) -> f32 {
        if self.sweep.bent {
            1.0
        } else {
            1.0 + 0.28 * explode
        }
    }
}

pub struct Viewer {
    available: bool,
    adapter: String,
    camera: Camera,
    fit_pending: bool,
    /// Return to the starting direction, which depends on the coil shape.
    turn_pending: bool,
    orthographic: bool,
    detail: u32,
    cut: f32,
    arrows: bool,
    appearance: Appearance,
    geometry: Option<Geometry>,
    data: Option<(Weak<Rating>, HashMap<TubeId, TubeTotals>)>,
    limits: Option<(f64, f64)>,
    previous: Option<Appearance>,
    instances: Arc<Instances>,
}

impl Viewer {
    pub fn new(state: Option<&eframe::egui_wgpu::RenderState>) -> Self {
        if let Some(state) = state {
            gpu::install(state);
        }
        Self {
            available: state.is_some(),
            adapter: state.map_or_else(String::new, |r| {
                let info = r.adapter.get_info();
                format!("{} · {:?}", info.name, info.backend)
            }),
            camera: Camera::default(),
            fit_pending: true,
            turn_pending: true,
            orthographic: false,
            detail: 2,
            cut: 1.0,
            arrows: false,
            appearance: Appearance {
                overlay: true,
                fins: true,
                transparent: false,
                explode: 0.0,
                isolate: false,
                selected: None,
            },
            geometry: None,
            data: None,
            limits: None,
            previous: None,
            instances: Arc::default(),
        }
    }

    pub fn available(&self) -> bool {
        self.available
    }

    pub fn selected(&self) -> Option<TubeId> {
        self.appearance.selected
    }

    pub fn reset(&mut self) {
        self.fit_pending = true;
        self.turn_pending = true;
        self.appearance.selected = None;
        self.appearance.isolate = false;
        self.cut = 1.0;
        self.clear_results();
    }

    pub fn clear_results(&mut self) {
        self.data = None;
        self.limits = None;
        self.previous = None;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        rating: Option<&Arc<Rating>>,
        height: f32,
    ) {
        self.controls(ui);
        // The controls take one line of the requested height.
        let height = (height - 36.0).max(200.0);
        if self
            .geometry
            .as_ref()
            .is_none_or(|g| g.detail != self.detail || g.project != *project)
        {
            let (tubes, fins) = match self.detail {
                0 => (512, 12),
                1 => (3072, 32),
                _ => (MAX_TUBES, MAX_PLATES),
            };
            // A bent tube needs a longer mesh, so draw fewer of them.
            let segments = Sweep::segments(project.coil_shape.as_ref());
            let tubes = tubes.min(4 * MAX_TUBES / segments).max(1);
            match CoilScene::build(project, tubes, fins) {
                Ok(scene) => {
                    if self
                        .appearance
                        .selected
                        .is_some_and(|id| !scene.tubes.iter().any(|tube| tube.id == id))
                    {
                        self.appearance.selected = None;
                        self.appearance.isolate = false;
                    }
                    let sweep = Sweep::new(project.coil_shape.as_ref(), scene.dimensions_m);
                    if self
                        .geometry
                        .as_ref()
                        .is_some_and(|old| old.sweep.bent != sweep.bent)
                    {
                        self.turn_pending = true;
                    }
                    self.geometry = Some(Geometry {
                        project: project.clone(),
                        detail: self.detail,
                        scene,
                        paths: explicit_assignments(project).map(|p| (p.tube, p)).collect(),
                        sweep,
                    });
                    self.previous = None;
                    self.fit_pending = true;
                }
                Err(error) => {
                    self.geometry = None;
                    ui.label(error.to_string());
                    return;
                }
            }
        }
        if self.data.as_ref().map(|(r, _)| r.as_ptr()) != rating.map(Arc::as_ptr) {
            self.data = rating.map(|r| (Arc::downgrade(r), tube_totals(r)));
            self.limits = self.data.as_ref().map(|(_, data)| {
                data.values()
                    .map(|v| v.mean_surface_k())
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), t| {
                        (lo.min(t), hi.max(t))
                    })
            });
            self.previous = None;
        }
        let Some(g) = &self.geometry else {
            return;
        };
        let (response, painter) = ui.allocate_painter(
            vec2(ui.available_width(), height),
            egui::Sense::click_and_drag(),
        );
        let rect = response.rect;
        painter.rect_filled(rect, 12, super::viewport::DEEP);
        if rect.width() < 10.0 {
            return;
        }
        let aspect = rect.width() / rect.height();
        if self.turn_pending {
            // Front right and above: a bent coil's x = 0 end is at the front left.
            self.camera = Camera::default();
            if g.sweep.bent {
                self.camera.yaw = PI - self.camera.yaw;
            }
            self.turn_pending = false;
        }
        if self.fit_pending {
            let half_height = g.scaled(0.5 * g.scene.dimensions_m[1]);
            let bounds = g.sweep.half_size(half_height, self.appearance.explode);
            self.camera.fit(aspect, bounds);
            self.fit_pending = false;
        }
        let used_drag = |button| response.dragged_by(button) || response.drag_stopped_by(button);
        let drag = if response.drag_stopped() {
            ui.input(|i| i.pointer.delta())
        } else {
            response.drag_delta()
        };
        if used_drag(egui::PointerButton::Primary) {
            self.camera.yaw = (self.camera.yaw - drag.x * 0.007).rem_euclid(std::f32::consts::TAU);
            self.camera.pitch = (self.camera.pitch + drag.y * 0.007).clamp(-1.565, 1.565);
        }
        if used_drag(egui::PointerButton::Secondary) || used_drag(egui::PointerButton::Middle) {
            let (_, right, up) = self.camera.axes();
            let extent = if self.orthographic {
                self.camera.fit_extent
            } else {
                self.camera.fit_distance * (0.5 * FOV).tan()
            };
            let scale = 2.0 * extent / (rect.height() * self.camera.zoom);
            self.camera.target = (self.camera.target + scale * (-right * drag.x + up * drag.y))
                .clamp(Vec3::splat(-8.0), Vec3::splat(8.0));
        }
        if response.hovered() {
            let zoom = ui.input(|i| i.smooth_scroll_delta.y);
            self.camera.zoom = (self.camera.zoom * (zoom * 0.006).exp()).clamp(0.3, 16.0);
            if zoom != 0.0 {
                ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
            }
        }
        let matrix = self.camera.view_projection(aspect, self.orthographic);
        let half = g.half_width();
        let cut = if self.cut == 1.0 {
            f32::MAX
        } else {
            half * (2.0 * self.cut - 1.0)
        };
        if response.clicked_by(egui::PointerButton::Primary)
            && let Some(point) = response.interact_pointer_pos()
        {
            let normal = Vec3::new(
                2.0 * (point.x - rect.left()) / rect.width() - 1.0,
                1.0 - 2.0 * (point.y - rect.top()) / rect.height(),
                0.0,
            );
            let inverse = matrix.inverse();
            let start = inverse.project_point3(normal);
            let end = inverse.project_point3(normal + Vec3::Z);
            let ray = (end - start).normalize_or_zero();
            let found = g
                .scene
                .tubes
                .iter()
                .filter(|t| visible(t.id, self.appearance))
                .filter_map(|t| {
                    let tube = g.tube_transform(t, self.appearance.explode);
                    let distance = g.sweep.pick(start, ray, tube, t.shape, cut)?;
                    Some((distance, t.id))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, id)| id);
            self.appearance.selected = found;
            if found.is_none() {
                self.appearance.isolate = false;
            }
        }
        if self.previous != Some(self.appearance) {
            let values = self.data.as_ref().map(|(_, values)| values);
            self.instances = Arc::new(build_instances(g, self.appearance, values, self.limits));
            self.previous = Some(self.appearance);
        }
        let (path, pieces) = g.sweep.uniform();
        let light_z = if g.sweep.bent { 0.48 } else { -0.48 };
        painter.add(gpu::callback(
            rect,
            CameraUniform {
                view_projection: matrix.to_cols_array_2d(),
                settings: [
                    cut,
                    light_z,
                    pieces as f32,
                    2.0 * half * g.fin_spread(self.appearance.explode),
                ],
                path,
            },
            Arc::clone(&self.instances),
        ));
        if self.arrows {
            flow_arrows(&painter, rect, matrix, g, self.appearance, cut);
        }
        let [l, h, d] = g.scene.dimensions_m.map(|m| m * 1000.0);
        let key = Color32::from_rgb(171, 207, 225);
        // Bends start from the x = 0 end, and so do rows that end at different
        // places.
        if g.sweep.bent || g.project.rows_differ() {
            let spread = 1.0 + self.appearance.explode;
            let low = g.scaled(-h / 2000.0) * spread;
            // Below the nearer face of a flat coil, whose tubes hide the other.
            let face = if g.sweep.bent {
                0.0
            } else {
                g.scaled(d / 2000.0) * spread
            };
            let [end, inside] = [0.0, 0.05].map(|x| {
                [-face, face]
                    .map(|depth| g.sweep.point(x - g.half_width(), low, depth))
                    .into_iter()
                    .filter_map(|corner| to_screen(rect, matrix, corner))
                    .max_by(|a, b| a.y.total_cmp(&b.y))
            });
            if let (Some(end), Some(inside)) = (end, inside)
                && rect.contains(end)
            {
                painter.text(
                    end + vec2(0.0, 12.0),
                    // On the side away from the tubes.
                    if inside.x < end.x {
                        Align2::LEFT_TOP
                    } else {
                        Align2::RIGHT_TOP
                    },
                    "x = 0",
                    FontId::proportional(12.5),
                    key,
                );
            }
        }
        let size = if g.sweep.bent {
            let [w, b] = g
                .sweep
                .plan_half
                .to_array()
                .map(|half| 2000.0 * f64::from(half) * g.sweep.scale_m);
            format!(
                "{w:.1} × {h:.1} × {b:.1} mm overall (width, height, depth), {l:.1} mm developed length"
            )
        } else {
            format!("{l:.1} × {h:.1} × {d:.1} mm (length, height, depth)")
        };
        painter.text(
            rect.left_bottom() + vec2(14.0, -12.0),
            Align2::LEFT_BOTTOM,
            size,
            FontId::proportional(12.5),
            key,
        );
        painter.text(
            rect.left_top() + vec2(14.0, 12.0),
            Align2::LEFT_TOP,
            format!(
                "{} of {} tubes and {} of {} fins drawn",
                self.instances.tubes.len(),
                g.scene.total_tubes,
                self.instances.plates.len(),
                g.scene.total_plates
            ),
            FontId::proportional(12.5),
            key,
        );
        if self.appearance.overlay
            && let Some((low, high)) = self.limits
        {
            let width = 150.0_f32.min(rect.width() * 0.35);
            let x = rect.right() - width - 14.0;
            let y = rect.bottom() - 27.0;
            for i in 0..20 {
                let c = ramp((f64::from(i) + 0.5) / 20.0);
                let start = x + width * i as f32 / 20.0;
                painter.rect_filled(
                    Rect::from_min_size(pos2(start, y - 8.0), vec2(width / 20.0 + 0.25, 8.0)),
                    0,
                    color(c),
                );
            }
            painter.text(
                pos2(rect.right() - 14.0, y - 11.0),
                Align2::RIGHT_BOTTOM,
                format!("Mean tube surface {low:.2}–{high:.2} K"),
                FontId::proportional(12.5),
                key,
            );
        }
        if let Some(id) = self.appearance.selected {
            let assignment = g.assignment(id);
            let group = if assignment.sequence.is_some() {
                "Circuit"
            } else {
                "Pass"
            };
            ui.label(format!(
                "Row {} · tube {} · {group} {}",
                id.row + 1,
                id.position + 1,
                assignment.group + 1
            ));
            if let Some((_, data)) = &self.data
                && let Some(t) = data.get(&id)
            {
                ui.label(format!(
                    "{:.3} W to air · mean surface {:.2} K · outlet {:.3} kPa absolute",
                    t.heat_to_air_w,
                    t.mean_surface_k(),
                    t.fluid_outlet_pa_absolute / 1000.0
                ));
            }
        }
    }

    fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.orthographic, false, "Perspective");
            ui.selectable_value(&mut self.orthographic, true, "Orthographic");
            // A bent coil's first face looks along +Z, a flat coil's along -Z.
            let front = match &self.geometry {
                Some(g) if g.sweep.bent => PI,
                _ => 0.0,
            };
            for (name, yaw, pitch) in [
                ("Front", front, 0.0),
                ("End", -FRAC_PI_2, 0.0),
                ("Top", front, FRAC_PI_2),
            ] {
                if ui.button(name).clicked() {
                    self.camera.yaw = yaw;
                    self.camera.pitch = pitch;
                    self.orthographic = true;
                    self.fit_pending = true;
                }
            }
            if ui.button("Fit").clicked() {
                self.fit_pending = true;
            }
            // A menu button wraps with the row; a drop-down box would be cut
            // off in a narrow window.
            let details = ["Low detail", "Medium detail", "High detail"];
            ui.menu_button(details[self.detail as usize], |ui| {
                for (i, label) in details.into_iter().enumerate() {
                    ui.selectable_value(&mut self.detail, i as u32, label);
                }
            });
            ui.menu_button("Display", |ui| {
                ui.checkbox(&mut self.appearance.fins, "Representative fin plates");
                ui.checkbox(&mut self.appearance.transparent, "Translucent tubes");
                ui.checkbox(&mut self.arrows, "Flow arrows");
                ui.checkbox(&mut self.appearance.overlay, "Tube surface temperature");
                ui.add_enabled(
                    self.appearance.selected.is_some(),
                    egui::Checkbox::new(&mut self.appearance.isolate, "Isolate selected tube"),
                );
                ui.add(
                    egui::Slider::new(&mut self.appearance.explode, 0.0..=2.0)
                        .text("Explode spacing"),
                );
                ui.add(egui::Slider::new(&mut self.cut, 0.0..=1.0).text("Axial section"));
                ui.separator();
                ui.small(&self.adapter);
            });
        });
    }
}

fn visible(id: TubeId, look: Appearance) -> bool {
    !look.isolate || look.selected == Some(id)
}

fn build_instances(
    g: &Geometry,
    look: Appearance,
    values: Option<&HashMap<TubeId, TubeTotals>>,
    limits: Option<(f64, f64)>,
) -> Instances {
    let tubes = g
        .scene
        .tubes
        .iter()
        .filter(|t| visible(t.id, look))
        .map(|t| {
            let (center, size) = g.tube_transform(t, look.explode);
            let default = if t.shape == TubeShape::Round {
                COPPER
            } else {
                TEAL
            };
            let [r, g, b] = if look.selected == Some(t.id) {
                [1.0, 0.91, 0.37]
            } else if look.overlay
                && let (Some(v), Some((lo, hi))) = (values.and_then(|v| v.get(&t.id)), limits)
            {
                ramp(if hi == lo {
                    0.5
                } else {
                    (v.mean_surface_k() - lo) / (hi - lo)
                })
            } else {
                default
            };
            Instance {
                center: center.to_array(),
                size: size.to_array(),
                color: [r, g, b, if look.transparent { 0.32 } else { 1.0 }],
            }
        })
        .collect();
    let mut plates = Vec::new();
    if look.fins && !look.isolate {
        let alpha = (1.8 / g.scene.plates.len().max(1) as f32).clamp(0.016, 0.15);
        let [l, h, _] = g.scene.dimensions_m;
        let spread = g.fin_spread(look.explode);
        let apart = g.sweep.spread(look.explode);
        plates = g
            .scene
            .plates
            .iter()
            .map(|p| {
                let [near, far] = p.depth_m;
                Instance {
                    center: [
                        g.scaled(p.center_x_m - 0.5 * l) * spread,
                        0.0,
                        g.offset(0.5 * (near + far)) * apart,
                    ],
                    size: [p.thickness_m, h, far - near].map(|m| g.scaled(m)),
                    color: [0.44, 0.68, 0.80, alpha],
                }
            })
            .collect();
    }
    Instances {
        tubes,
        plates,
        round: g
            .scene
            .tubes
            .first()
            .is_some_and(|t| t.shape == TubeShape::Round),
        translucent_tubes: look.transparent,
        stations: g
            .sweep
            .stations
            .iter()
            .map(|x| 0.5 * x / g.half_width())
            .collect(),
    }
}

fn ramp(t: f64) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0) as f32;
    [
        0.16 + 0.83 * t,
        0.58 - 0.18 * t + 0.22 * (1.0 - (2.0 * t - 1.0).abs()),
        0.93 - 0.69 * t,
    ]
}

fn color(rgb: [f32; 3]) -> Color32 {
    let [r, g, b] = rgb.map(|n| (n * 255.0) as u8);
    Color32::from_rgb(r, g, b)
}

fn to_screen(rect: Rect, matrix: Mat4, v: Vec3) -> Option<Pos2> {
    let ndc = matrix.project_point3(v);
    ((0.0..=1.0).contains(&ndc.z) && ndc.x.is_finite() && ndc.y.is_finite()).then(|| {
        pos2(
            rect.left() + (ndc.x + 1.0) * 0.5 * rect.width(),
            rect.top() + (1.0 - ndc.y) * 0.5 * rect.height(),
        )
    })
}

fn flow_arrows(
    p: &egui::Painter,
    rect: Rect,
    matrix: Mat4,
    g: &Geometry,
    look: Appearance,
    cut: f32,
) {
    let p = p.with_clip_rect(rect);
    let arrow = |a, b, rgb| {
        if let (Some(a), Some(b)) = (to_screen(rect, matrix, a), to_screen(rect, matrix, b))
            && a.distance(b) > 5.0
        {
            p.arrow(a, b - a, Stroke::new(1.7_f32, rgb));
        }
    };
    let stride = g.scene.tubes.len().div_ceil(18).max(1);
    for (i, tube) in g.scene.tubes.iter().enumerate() {
        if !visible(tube.id, look) || (!i.is_multiple_of(stride) && look.selected != Some(tube.id))
        {
            continue;
        }
        let (c, size) = g.tube_transform(tube, look.explode);
        let y = c.y + size.y * 0.65;
        // One arrow along the middle of the tube on each straight face.
        let end = c.x + 0.5 * size.x;
        for &[from, to] in &g.sweep.faces {
            let to = to.min(end);
            let (middle, reach) = (0.5 * (from + to), 0.30 * (to - from));
            if to <= from || cut <= middle - reach {
                continue;
            }
            let mut a = g.sweep.point(middle - reach, y, c.z);
            let mut b = g.sweep.point((middle + reach).min(cut), y, c.z);
            if g.assignment(tube.id).reverse {
                std::mem::swap(&mut a, &mut b);
            }
            arrow(a, b, Color32::from_rgb(254, 201, 104));
        }
    }
    let air = Color32::from_rgb(93, 231, 206);
    let h = g.scaled(0.5 * g.scene.dimensions_m[1]);
    let d = g.scaled(0.5 * g.scene.dimensions_m[2]);
    if let Some(shape) = &g.project.coil_shape {
        // Air onto the inlet side of every straight face.
        let side = match shape.air_inlet {
            AirInletSide::Outside => 1.0,
            AirInletSide::Inside => -1.0,
        };
        let face = d * g.sweep.spread(look.explode);
        for &[from, to] in &g.sweep.faces {
            let at = |offset| g.sweep.point(0.5 * (from + to), h * 0.8, side * offset);
            arrow(at(face + 0.16), at(face + 0.01), air);
        }
        return;
    }
    let x = -g.half_width() - 0.07;
    arrow(
        Vec3::new(x, h * 0.8, -d - 0.22),
        Vec3::new(x, h * 0.8, d + 0.08),
        air,
    );
}
