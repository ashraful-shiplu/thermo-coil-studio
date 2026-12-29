//! The About page: version, developer and what stands behind the results.

use eframe::egui::{Frame, Margin, RichText, ScrollArea, Ui};

use super::style::{app_mark, card, colors, data, icon, icon_button, page_title, strong};

const DEVELOPER: &str = "Mohammad Ashraful Alam Shiplu";
const EMAIL: &str = "ashraful.shiplu@gmail.com";

pub(super) fn page(ui: &mut Ui) {
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(Margin {
                    right: 12,
                    ..Margin::ZERO
                })
                .show(ui, |ui| {
                    ui.set_max_width(720.0);
                    page_title(ui, "About", "");
                    contents(ui);
                });
        });
}

fn contents(ui: &mut Ui) {
    let muted = colors(ui).muted;
    card(ui, |ui| {
        ui.horizontal(|ui| {
            app_mark(ui, 64.0);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.add_space(5.0);
                ui.label(strong("ThermoCoil Studio", 22.0));
                ui.label(
                    RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(muted),
                );
            });
        });
        ui.add_space(6.0);
        ui.label("Rates and designs fin-and-tube and microchannel condensers, evaporators and water coils.");
    });
    ui.add_space(4.0);
    card(ui, |ui| {
        ui.label(strong("Developer", 15.0));
        data(ui, "Name", DEVELOPER);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Contact email").color(muted));
            ui.with_layout(
                eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                |ui| {
                    if icon_button(ui, icon::COPY, "Copy email address").clicked() {
                        ui.ctx().copy_text(EMAIL.to_owned());
                    }
                    ui.hyperlink_to(EMAIL, format!("mailto:{EMAIL}"));
                },
            );
        });
    });
    ui.add_space(4.0);
    card(ui, |ui| {
        ui.label(strong("How results are calculated", 15.0));
        ui.label("The solver divides every tube into short cells. In each cell it balances heat, moisture and pressure with published correlations. The Correlations page lists each one with its source and limits.");
        ui.label("Correlations carry errors of their own, often 10–20 %. Results lists every quantity outside the published test range. Compare a new coil type with measured data before you release a design.");
    });
    ui.add_space(4.0);
    card(ui, |ui| {
        ui.label(strong("License", 15.0));
        ui.label("ThermoCoil Studio is open-source software under the Apache License 2.0. It comes without warranty. LICENSE in the program folder has the full text.");
        ui.label("Refrigerant properties come from CoolProp. The interface uses egui. THIRD-PARTY-NOTICES.md in the program folder lists the main components and their licenses.");
    });
}
