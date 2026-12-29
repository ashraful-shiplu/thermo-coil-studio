use eframe::egui::{self, Color32, RichText, Ui, pos2, vec2};
use thermocoil_core::{
    microchannel::{
        DistributedHeaders, HeaderLayout, LouverFin, MAX_PASSES, MAX_TUBES, MAX_TUBES_PER_PASS,
        MicrochannelCore, WebFin, WebFinProfile, WetMicrochannelAirside,
    },
    model::{AirsideModel, Project},
};
use thermocoil_solver::MicrochannelRating;

use super::{
    FIXED_FILM, choice, data, hint, integer, length, metrics, number, page_title, section, text,
};

pub(super) struct Editor {
    requested_tubes: u32,
    requested_passes: usize,
    selected: Option<u32>,
    destination: usize,
    error: Option<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            requested_tubes: 12,
            requested_passes: 2,
            selected: None,
            destination: 0,
            error: None,
        }
    }
}

impl Editor {
    pub fn for_project(project: &Project) -> Self {
        let mut editor = Self::default();
        if let Some(core) = &project.microchannel {
            editor.requested_tubes = core.tube_count;
            editor.requested_passes = core.passes.len();
        }
        editor
    }

    pub fn pass_inspector(&mut self, ui: &mut Ui, project: &mut Project) {
        let Some(core) = &mut project.microchannel else {
            return;
        };
        let distributed = core.distributed_headers.is_some();
        if let Some(headers) = core.distributed_headers {
            self.requested_passes = 1;
            self.requested_tubes = self.requested_tubes.clamp(2, MAX_TUBES_PER_PASS as u32);
            ui.label(match headers.layout {
                HeaderLayout::OppositeEnd => "Supply at tube 1, discharge at the last tube.",
                HeaderLayout::SameEnd => "Supply and discharge at tube 1.",
            });
        } else {
            hint(
                ui,
                "Each pass has parallel tubes between common headers. Adjacent passes reverse axial direction.",
            );
        }
        ui.horizontal(|ui| {
            ui.label("Tubes to assign");
            let range = if distributed {
                2..=MAX_TUBES_PER_PASS as u32
            } else {
                1..=MAX_TUBES as u32
            };
            ui.add(egui::DragValue::new(&mut self.requested_tubes).range(range));
        });
        if !distributed {
            ui.horizontal(|ui| {
                ui.label("Passes to generate");
                ui.add(egui::DragValue::new(&mut self.requested_passes).range(1..=MAX_PASSES));
            });
        }
        if ui.button("Generate passes").clicked() {
            match core.generate_passes(self.requested_tubes, self.requested_passes) {
                Ok(()) => {
                    self.selected = None;
                    self.error = None;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        if let Some(error) = &self.error {
            ui.label(error);
        }
        let Some(tube) = self.selected else {
            hint(ui, "Select a tube to edit its pass and entry loss.");
            return;
        };
        let Some((pass, index)) = core.passes.iter().enumerate().find_map(|(i, pass)| {
            pass.tubes
                .iter()
                .position(|b| b.position == tube)
                .map(|j| (i, j))
        }) else {
            return;
        };
        section(ui, "Selected flat tube");
        data(ui, "Tube / pass", format!("{} / {}", tube + 1, pass + 1));
        number(
            ui,
            "Tube entry loss K",
            &mut core.passes[pass].tubes[index].entry_loss_k,
            "",
            0.1,
        );
        if distributed {
            return;
        }
        self.destination = self.destination.min(core.passes.len() - 1);
        choice(ui, "Move to pass")
            .selected_text(format!("Pass {}", self.destination + 1))
            .show_ui(ui, |ui| {
                for i in 0..core.passes.len() {
                    ui.selectable_value(&mut self.destination, i, format!("Pass {}", i + 1));
                }
            });
        let valid = self.destination != pass
            && core.passes[pass].tubes.len() > 1
            && core.passes[self.destination].tubes.len() < MAX_TUBES_PER_PASS;
        if ui
            .add_enabled(valid, egui::Button::new("Move tube"))
            .clicked()
        {
            let branch = core.passes[pass].tubes.remove(index);
            let target = &mut core.passes[self.destination].tubes;
            target.push(branch);
            target.sort_unstable_by_key(|b| b.position);
        }
    }

    pub fn pass_view(&mut self, ui: &mut Ui, project: &Project) {
        page_title(
            ui,
            "Microchannel passes",
            "Tube positions count upward from the bottom of the slab",
        );
        let Some(core) = &project.microchannel else {
            return;
        };
        egui::ScrollArea::horizontal().show(ui, |ui| {
            egui::Grid::new("flat-pass-map")
                .spacing([6.0, 5.0])
                .show(ui, |ui| {
                    for (i, pass) in core.passes.iter().enumerate() {
                        let direction = if i.is_multiple_of(2) { "+X" } else { "-X" };
                        ui.label(format!("Pass {} · {direction}", i + 1));
                        let color = Color32::from(egui::ecolor::Hsva::new(
                            (i as f32 * 0.618).fract(),
                            0.55,
                            0.20,
                            1.0,
                        ));
                        for tube in &pass.tubes {
                            let button = egui::Button::new(
                                RichText::new(format!("Tube {}", tube.position + 1))
                                    .color(Color32::WHITE),
                            )
                            .fill(color)
                            .selected(self.selected == Some(tube.position));
                            if ui
                                .add_sized([60.0, 32.0], button)
                                .on_hover_text(format!("Entry K {:.3}", tube.entry_loss_k))
                                .clicked()
                            {
                                self.selected = Some(tube.position);
                            }
                        }
                        ui.end_row();
                    }
                });
        });
    }
}

/// Returns whether the fin profile changed.
pub(super) fn geometry_inspector(
    ui: &mut Ui,
    core: &mut MicrochannelCore,
    airside: &mut AirsideModel,
    evaporator: bool,
    fixed_film: bool,
) -> bool {
    section(ui, "Flat tubes");
    let tube = &mut core.tube;
    length(ui, "Tube length", &mut tube.length_m);
    length(ui, "Tube depth along airflow", &mut tube.width_m);
    length(ui, "Tube thickness", &mut tube.height_m);
    length(ui, "Transverse pitch", &mut core.transverse_pitch_m);
    data(
        ui,
        "Tubes / passes",
        format!("{} / {}", core.tube_count, core.passes.len()),
    );
    section(ui, "Rectangular ports");
    integer(ui, "Ports per tube", &mut tube.ports);
    length(ui, "Port width", &mut tube.port_width_m);
    length(ui, "Port height", &mut tube.port_height_m);
    length(ui, "Minimum outer wall", &mut tube.wall_m);
    length(ui, "Partition web", &mut tube.web_m);
    section(ui, "Airside surface");
    let old_profile = core.web_fin.as_ref().map_or(
        if core.louver_fin.is_some() { 1 } else { 0 },
        |fin| match fin.profile {
            WebFinProfile::Plain => 2,
            WebFinProfile::Corrugated => 3,
        },
    );
    let labels = ["Bare tubes", "Louvered", "Plain", "Wavy (corrugated)"];
    let mut profile = old_profile;
    choice(ui, "Fin profile")
        .selected_text(labels[profile])
        .show_ui(ui, |ui| {
            for (index, label) in labels.into_iter().enumerate() {
                ui.selectable_value(&mut profile, index, label);
            }
        });
    if profile != old_profile {
        core.louver_fin = (profile == 1).then(LouverFin::illustrative);
        let previous = core.web_fin.take();
        if profile >= 2 {
            let mut fin = previous.unwrap_or_else(|| WebFin {
                profile: WebFinProfile::Plain,
                pitch_m: thermocoil_core::units::LengthM(0.0),
                thickness_m: thermocoil_core::units::LengthM(0.0),
                material: thermocoil_core::geometry::Material::aluminum(),
            });
            fin.profile = if profile == 2 {
                WebFinProfile::Plain
            } else {
                WebFinProfile::Corrugated
            };
            core.web_fin = Some(fin);
        }
        *airside = if profile == 1 {
            AirsideModel::KimBullardLouverDry
        } else {
            AirsideModel::Prescribed
        };
    }
    if fixed_film {
        hint(ui, FIXED_FILM);
    }
    if let Some(fin) = &mut core.web_fin {
        length(ui, "Fin pitch", &mut fin.pitch_m);
        length(ui, "Fin thickness", &mut fin.thickness_m);
        ui.label("Set the measured or supplier air film in Simulation setup.");
    }
    if let Some(fin) = &mut core.louver_fin {
        length(ui, "Fin pitch", &mut fin.fin_pitch_m);
        length(ui, "Fin thickness", &mut fin.thickness_m);
        length(ui, "Louver pitch", &mut fin.louver_pitch_m);
        length(ui, "Louver cut length", &mut fin.louver_length_m);
        number(ui, "Louver angle", &mut fin.angle_deg, "°", 0.1);
        number(
            ui,
            "Air contraction loss K",
            &mut fin.contraction_loss_k,
            "",
            0.01,
        );
        number(
            ui,
            "Air expansion loss K",
            &mut fin.expansion_loss_k,
            "",
            0.01,
        );
    }
    if evaporator && *airside != AirsideModel::KimBullardLouverWet {
        section(ui, "Wet airside characterization");
        let mut provided = core.wet_airside.is_some();
        if ui
            .checkbox(&mut provided, "Specify effective mass transfer")
            .on_hover_text("Sourced wet-surface data let the evaporator rate air-side condensation with a saturated two-phase inlet.")
            .changed()
        {
            core.wet_airside = provided.then(|| WetMicrochannelAirside {
                mass_film_kg_m2s: 0.0,
                source: String::new(),
            });
        }
        if let Some(wet) = &mut core.wet_airside {
            number(
                ui,
                "Effective wet mass coefficient",
                &mut wet.mass_film_kg_m2s,
                "kg/(m²·s)",
                0.001,
            );
            text(
                ui,
                "Airside data source",
                &mut wet.source,
                "Supplier and test report",
            );
        }
    }
    section(ui, "Liquid headers");
    let mut distributed = core.distributed_headers.is_some();
    if ui
        .add_enabled(
            distributed || (core.passes.len() == 1 && core.tube_count >= 2),
            egui::Checkbox::new(&mut distributed, "Distributed headers"),
        )
        .on_disabled_hover_text("Generate one pass with 2–16 tubes first.")
        .changed()
    {
        core.distributed_headers = distributed.then(DistributedHeaders::illustrative);
    }
    if let Some(headers) = &mut core.distributed_headers {
        choice(ui, "Collector discharge")
            .selected_text(match headers.layout {
                HeaderLayout::OppositeEnd => "Opposite end",
                HeaderLayout::SameEnd => "Same end",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut headers.layout,
                    HeaderLayout::OppositeEnd,
                    "Opposite end",
                );
                ui.selectable_value(&mut headers.layout, HeaderLayout::SameEnd, "Same end");
            });
        for (side, pipe) in [
            ("Supply", &mut headers.supply),
            ("Collector", &mut headers.collector),
        ] {
            length(
                ui,
                &format!("{side} inside diameter"),
                &mut pipe.inside_diameter_m,
            );
            let mut roughness_um = pipe.roughness_m.0 * 1e6;
            if number(
                ui,
                &format!("{side} roughness"),
                &mut roughness_um,
                "µm",
                0.1,
            ) {
                pipe.roughness_m.0 = roughness_um * 1e-6;
            }
            number(
                ui,
                &format!("{side} run loss K"),
                &mut pipe.run_loss_k,
                "",
                0.01,
            );
        }
    }
    if core.tube.length_m.0 == 0.0 {
        ui.label("Enter the tube and port dimensions.");
    } else if let Err(error) = core.derive() {
        ui.label(error.to_string());
    }
    profile != old_profile
}

pub(super) fn geometry_view(ui: &mut Ui, project: &Project, height: f32) {
    let Some(core) = &project.microchannel else {
        return;
    };
    let Ok(d) = core.derive() else {
        super::viewport::message(
            ui,
            "Enter the tube and port dimensions to show the section.",
            height,
        );
        return;
    };
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), height), egui::Sense::hover());
    let area = response.rect;
    painter.rect_filled(area, 12.0, super::viewport::DEEP);
    let tube = &core.tube;
    let width = (area.width() - 70.0).max(10.0);
    let scale = (f64::from(width) / tube.width_m.0).min(120.0 / tube.height_m.0);
    let tube_rect = egui::Rect::from_center_size(
        area.center(),
        vec2(
            (tube.width_m.0 * scale) as f32,
            (tube.height_m.0 * scale) as f32,
        ),
    );
    painter.rect_filled(tube_rect, 2.0, Color32::from_rgb(116, 155, 171));
    let stride = tube.port_width_m.0 + tube.web_m.0;
    let span = f64::from(tube.ports - 1) * stride + tube.port_width_m.0;
    let offset = 0.5 * (tube.width_m.0 - span);
    let width_px = (tube.port_width_m.0 * scale) as f32;
    let height_px = (tube.port_height_m.0 * scale) as f32;
    for port in (0..tube.ports).step_by(tube.ports.div_ceil(512) as usize) {
        let left = tube_rect.left() + ((offset + f64::from(port) * stride) * scale) as f32;
        let rect = egui::Rect::from_min_size(
            pos2(left, area.center().y - height_px * 0.5),
            vec2(width_px, height_px),
        );
        painter.rect_filled(rect, 0.0, super::viewport::DEEP);
    }
    ui.add_space(6.0);
    metrics(
        ui,
        [
            ("Frontal area", format!("{:.4} m²", d.frontal_area_m2)),
            (
                "Port hydraulic diameter",
                format!("{:.4} mm", d.tube.hydraulic_diameter_m * 1000.0),
            ),
            ("Metal mass", format!("{:.3} kg", d.metal_mass_kg)),
        ],
    );
}

pub(super) fn results(ui: &mut Ui, rating: &MicrochannelRating, tube_position: u32) {
    for pass in &rating.passes {
        data(
            ui,
            &format!("Pass {} outlet", pass.pass_index + 1),
            format!("{:.3} kPa abs", pass.mixed_out.pressure_pa.kpa_absolute()),
        );
        data(
            ui,
            "Flow CV / pressure spread",
            format!(
                "{:.2}% / {:.2e} Pa",
                100.0 * pass.flow_coefficient_of_variation,
                pass.outlet_pressure_spread_pa
            ),
        );
        if let Some(tube) = pass.tubes.iter().find(|t| t.position == tube_position) {
            data(
                ui,
                &format!("Tube {}", tube.position + 1),
                format!(
                    "{:.4} g/s · {:.2} W",
                    1000.0 * tube.mass_flow_kg_s,
                    tube.heat_to_air_w
                ),
            );
        }
        if let Some(headers) = &pass.distributed_headers {
            let discharge = if headers.layout.is_opposite_end() {
                headers.stations.last()
            } else {
                headers.stations.first()
            };
            if let Some(discharge) = discharge {
                data(
                    ui,
                    "Collector discharge",
                    format!("Tube {}", discharge.position + 1),
                );
            }
            data(
                ui,
                "Equivalent header pressure change",
                format!("{:.3} Pa", headers.equivalent_header_pressure.total()),
            );
            if let Some(station) = headers
                .stations
                .iter()
                .find(|station| station.position == tube_position)
            {
                data(
                    ui,
                    "Tube supply / collector",
                    format!(
                        "{:.5} / {:.5} kPa abs",
                        station.supply_absolute_pa / 1000.0,
                        station.collector_absolute_pa / 1000.0
                    ),
                );
            }
        }
    }
}
