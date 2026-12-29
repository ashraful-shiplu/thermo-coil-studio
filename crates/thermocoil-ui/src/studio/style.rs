//! Colours, fonts and form widgets shared by every page.

use std::sync::OnceLock;

use eframe::egui::{
    self, Align, Color32, Context, DragValue, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Label, Layout, Margin, Response, RichText, Sense, Shadow, Stroke, TextEdit, TextStyle, Ui,
    UiBuilder, pos2, vec2,
};
use thermocoil_core::units::{LengthM, PressurePa, TemperatureK};

const FIELD_HEIGHT: f32 = 27.0;
const STRONG: &str = "strong";
const ICONS: &str = "icons";

/// Whether a Windows icon font was found.
static ICON_FONT: OnceLock<bool> = OnceLock::new();

#[derive(Clone, Copy)]
pub(super) struct Palette {
    /// Page background behind the cards.
    pub page: Color32,
    /// Bars, side panels, cards and dialogs.
    pub surface: Color32,
    /// Input fields.
    pub field: Color32,
    pub hover: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    /// Text on the accent colour.
    pub on_accent: Color32,
    pub accent_soft: Color32,
    pub warning: Color32,
    pub error: Color32,
}

const LIGHT: Palette = Palette {
    page: Color32::from_rgb(243, 246, 249),
    surface: Color32::WHITE,
    field: Color32::from_rgb(249, 251, 252),
    hover: Color32::from_rgb(237, 242, 246),
    line: Color32::from_rgb(221, 228, 235),
    text: Color32::from_rgb(24, 36, 48),
    muted: Color32::from_rgb(88, 104, 120),
    accent: Color32::from_rgb(12, 122, 111),
    on_accent: Color32::WHITE,
    accent_soft: Color32::from_rgb(223, 243, 239),
    warning: Color32::from_rgb(146, 90, 0),
    error: Color32::from_rgb(179, 38, 30),
};

const DARK: Palette = Palette {
    page: Color32::from_rgb(15, 21, 27),
    surface: Color32::from_rgb(23, 31, 39),
    field: Color32::from_rgb(30, 40, 49),
    hover: Color32::from_rgb(38, 49, 60),
    line: Color32::from_rgb(45, 57, 69),
    text: Color32::from_rgb(228, 235, 241),
    muted: Color32::from_rgb(150, 167, 182),
    accent: Color32::from_rgb(88, 214, 193),
    on_accent: Color32::from_rgb(8, 38, 35),
    accent_soft: Color32::from_rgb(27, 60, 58),
    warning: Color32::from_rgb(240, 190, 90),
    error: Color32::from_rgb(255, 138, 128),
};

pub(super) const fn palette(dark: bool) -> Palette {
    if dark { DARK } else { LIGHT }
}

pub(super) fn colors(ui: &Ui) -> Palette {
    palette(ui.visuals().dark_mode)
}

pub(super) fn muted(dark: bool) -> Color32 {
    palette(dark).muted
}
pub(super) fn accent(dark: bool) -> Color32 {
    palette(dark).accent
}
pub(super) fn warning_color(dark: bool) -> Color32 {
    palette(dark).warning
}
pub(super) fn error_color(dark: bool) -> Color32 {
    palette(dark).error
}

/// Uses the Windows interface fonts when they are installed, and the bundled
/// fonts otherwise.
pub(super) fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let folder = std::env::var_os("WINDIR")
        .map(|windows| std::path::PathBuf::from(windows).join("Fonts"))
        .filter(|_| cfg!(windows));
    let load = |fonts: &mut FontDefinitions, name: &str, files: &[&str]| {
        let data = folder.as_ref().and_then(|folder| {
            files
                .iter()
                .find_map(|f| std::fs::read(folder.join(f)).ok())
        });
        data.map(|data| {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(data).into())
        })
        .is_some()
    };
    let regular = load(&mut fonts, "segoe", &["segoeui.ttf"]);
    let semibold = load(
        &mut fonts,
        "segoe-semibold",
        &["seguisb.ttf", "segoeuib.ttf"],
    );
    let icons = load(
        &mut fonts,
        "segoe-icons",
        &["SegoeIcons.ttf", "segmdl2.ttf"],
    );
    let bundled = fonts.families[&FontFamily::Proportional].clone();
    let with = |found: bool, name: &str, rest: &[String]| {
        let mut list: Vec<String> = found.then(|| name.to_owned()).into_iter().collect();
        list.extend_from_slice(rest);
        list
    };
    let body = with(regular, "segoe", &bundled);
    let strong = with(semibold, "segoe-semibold", &body);
    let symbols = with(icons, "segoe-icons", &body);
    fonts.families.insert(FontFamily::Proportional, body);
    fonts
        .families
        .insert(FontFamily::Name(STRONG.into()), strong);
    fonts
        .families
        .insert(FontFamily::Name(ICONS.into()), symbols);
    ctx.set_fonts(fonts);
    let _ = ICON_FONT.set(icons);
}

pub(super) fn theme(ctx: &Context, dark: bool) {
    let c = palette(dark);
    let (theme, mut visuals) = if dark {
        (egui::Theme::Dark, egui::Visuals::dark())
    } else {
        (egui::Theme::Light, egui::Visuals::light())
    };
    visuals.panel_fill = c.surface;
    visuals.window_fill = c.surface;
    visuals.window_stroke = Stroke::new(1.0_f32, c.line);
    visuals.window_corner_radius = 12.into();
    visuals.menu_corner_radius = 8.into();
    let shadow = |blur: u8, y: i8| Shadow {
        offset: [0, y],
        blur,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 110 } else { 34 }),
    };
    visuals.window_shadow = shadow(28, 8);
    visuals.popup_shadow = shadow(16, 5);
    visuals.extreme_bg_color = c.field;
    visuals.faint_bg_color = c.page;
    visuals.code_bg_color = c.page;
    visuals.hyperlink_color = c.accent;
    visuals.warn_fg_color = c.warning;
    visuals.error_fg_color = c.error;
    visuals.weak_text_color = Some(c.muted);
    visuals.selection.bg_fill = c.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, c.accent);
    visuals.slider_trailing_fill = true;
    let widgets = &mut visuals.widgets;
    for (widget, fill, line, text) in [
        (&mut widgets.noninteractive, c.surface, c.line, c.text),
        (&mut widgets.inactive, c.field, c.line, c.text),
        (&mut widgets.hovered, c.hover, c.accent, c.text),
        (&mut widgets.active, c.accent_soft, c.accent, c.text),
        (&mut widgets.open, c.hover, c.accent, c.text),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, line);
        widget.fg_stroke = Stroke::new(1.0_f32, text);
        widget.corner_radius = 6.into();
        widget.expansion = 0.0;
    }
    ctx.set_theme(theme);
    ctx.set_visuals_of(theme, visuals);
    ctx.style_mut_of(theme, |style| {
        style.spacing.item_spacing = vec2(8.0, 7.0);
        style.spacing.interact_size.y = FIELD_HEIGHT;
        style.spacing.button_padding = vec2(10.0, 4.0);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.window_margin = Margin::same(18);
        style.spacing.icon_width = 17.0;
        style.spacing.icon_width_inner = 10.0;
        style.spacing.icon_spacing = 7.0;
        style.spacing.combo_height = 320.0;
        for (text, font) in [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Heading, strong_font(19.0)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ] {
            style.text_styles.insert(text, font);
        }
    });
}

pub(super) fn strong_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(STRONG.into()))
}

/// Semibold text.
pub(super) fn strong(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(strong_font(size))
}

/// Glyphs of the Windows icon fonts. Without those fonts, buttons show only
/// their text.
pub(super) mod icon {
    pub const ADD: &str = "\u{E710}";
    pub const OPEN: &str = "\u{E838}";
    pub const SAVE: &str = "\u{E74E}";
    pub const SAVE_AS: &str = "\u{E792}";
    pub const EXAMPLES: &str = "\u{E8F1}";
    pub const EXPORT: &str = "\u{EDE1}";
    pub const RUN: &str = "\u{E768}";
    pub const STOP: &str = "\u{E71A}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const LIGHT: &str = "\u{E706}";
    pub const DARK: &str = "\u{E708}";
    pub const REMOVE: &str = "\u{E74D}";
    pub const GEOMETRY: &str = "\u{E7B8}";
    pub const CIRCUITRY: &str = "\u{F003}";
    pub const FLUID: &str = "\u{EB42}";
    pub const AIR: &str = "\u{E9CA}";
    pub const MATERIALS: &str = "\u{E81E}";
    pub const SOLVER: &str = "\u{E9E9}";
    pub const RESULTS: &str = "\u{E9D2}";
    pub const STUDIES: &str = "\u{F0E2}";
    pub const CORRELATIONS: &str = "\u{E82D}";
    pub const ABOUT: &str = "\u{E946}";
    pub const COPY: &str = "\u{E8C8}";
}

fn icon_font(size: f32) -> Option<FontId> {
    ICON_FONT
        .get()
        .copied()
        .unwrap_or(false)
        .then(|| FontId::new(size, FontFamily::Name(ICONS.into())))
}

fn labelled(
    ui: &Ui,
    symbol: &str,
    label: &str,
    color: Color32,
    strong: bool,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let format = |font_id| egui::TextFormat {
        font_id,
        color,
        valign: Align::Center,
        ..Default::default()
    };
    let icon = (!symbol.is_empty()).then(|| icon_font(14.5)).flatten();
    if let Some(font) = &icon {
        job.append(symbol, 0.0, format(font.clone()));
    }
    let font = if strong {
        strong_font(14.0)
    } else {
        TextStyle::Button.resolve(ui.style())
    };
    if !label.is_empty() {
        job.append(label, if icon.is_some() { 7.0 } else { 0.0 }, format(font));
    }
    job
}

/// The application mark: three inclined fins on the accent colour. The window
/// and program icons are drawn to the same proportions by
/// `tools/make-app-icon.ps1`.
pub(super) fn app_mark(ui: &mut Ui, size: f32) {
    let c = colors(ui);
    let (mark, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let unit = size / 30.0;
    ui.painter().rect_filled(mark, 8.0 * unit, c.accent);
    for y in [9.5, 15.0, 20.5] {
        let ends = [vec2(8.0, y + 2.5), vec2(22.0, y - 2.5)].map(|p| mark.left_top() + unit * p);
        ui.painter()
            .line_segment(ends, Stroke::new(2.2 * unit, c.on_accent));
        for end in ends {
            ui.painter().circle_filled(end, 1.1 * unit, c.on_accent);
        }
    }
}

/// A borderless button for the top bar.
pub(super) fn bar_button<'a>(ui: &Ui, symbol: &str, label: &str) -> egui::Button<'a> {
    egui::Button::new(labelled(ui, symbol, label, colors(ui).text, false))
        .frame_when_inactive(false)
        .min_size(vec2(0.0, 32.0))
}

/// An icon with its name on hover. Shows the name when no icon font exists.
pub(super) fn icon_button(ui: &mut Ui, symbol: &str, name: &str) -> Response {
    let text = if icon_font(1.0).is_some() { "" } else { name };
    let button = egui::Button::new(labelled(ui, symbol, text, colors(ui).muted, false))
        .frame_when_inactive(false)
        .min_size(vec2(30.0, FIELD_HEIGHT));
    let response = ui.add(button).on_hover_text(name);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
    response
}

/// An outlined button with an icon.
pub(super) fn action<'a>(ui: &Ui, symbol: &str, label: &str) -> egui::Button<'a> {
    egui::Button::new(labelled(ui, symbol, label, colors(ui).text, false)).min_size(vec2(0.0, 30.0))
}

/// The main action of a page.
pub(super) fn primary<'a>(ui: &Ui, symbol: &str, label: &str) -> egui::Button<'a> {
    let c = colors(ui);
    egui::Button::new(labelled(ui, symbol, label, c.on_accent, true))
        .fill(c.accent)
        .stroke(Stroke::NONE)
        .corner_radius(8)
        .min_size(vec2(0.0, 34.0))
}

pub(super) fn nav_item(ui: &mut Ui, symbol: &str, label: &str, selected: bool) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 8, c.accent_soft);
        let bar =
            egui::Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, 17.0));
        painter.rect_filled(bar, 2, c.accent);
    } else if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, 8, c.hover);
    }
    let color = if selected { c.accent } else { c.text };
    let mut x = rect.left() + 13.0;
    if let Some(font) = icon_font(15.0) {
        painter.text(
            pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            symbol,
            font,
            if selected { c.accent } else { c.muted },
        );
        x += 27.0;
    }
    painter.text(
        pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        if selected {
            strong_font(14.0)
        } else {
            FontId::proportional(14.0)
        },
        color,
    );
    response
}

/// One choice out of a few, as joined buttons.
pub(super) fn segmented<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) {
    let c = colors(ui);
    Frame::new()
        .fill(c.hover)
        .corner_radius(8)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            ui.horizontal_wrapped(|ui| {
                for &(option, label) in options {
                    let selected = *value == option;
                    let text = if selected {
                        strong(label, 13.5).color(c.accent)
                    } else {
                        RichText::new(label).size(13.5).color(c.muted)
                    };
                    let button = egui::Button::new(text)
                        .fill(if selected {
                            c.surface
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE)
                        .min_size(vec2(0.0, 26.0));
                    let response = ui.add(button);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::RadioButton,
                            true,
                            selected,
                            label,
                        )
                    });
                    if response.clicked() {
                        *value = option;
                    }
                }
            });
        });
}

pub(super) fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let c = colors(ui);
    Frame::new()
        .fill(c.surface)
        .stroke(Stroke::new(1.0_f32, c.line))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(18, 15))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The title of a page and a line that says what it shows.
pub(super) fn page_title(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(strong(title, 25.0));
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(colors(ui).muted));
    }
    ui.add_space(8.0);
}

pub(super) fn section(ui: &mut Ui, label: &str) {
    ui.add_space(12.0);
    ui.label(strong(label, 15.0));
}

pub(super) fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).small().color(colors(ui).muted));
}

/// A label on the left and one field on the right. Long labels wrap.
pub(super) fn field<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, egui::Vec2) -> R) -> R {
    ui.horizontal(|ui| {
        // Wide pages keep the field near its label.
        let width = ui.available_width().min(440.0);
        let size = vec2((0.44 * width).clamp(96.0, 150.0), FIELD_HEIGHT);
        let text_width = (width - size.x - ui.spacing().item_spacing.x).max(60.0);
        let font = TextStyle::Body.resolve(ui.style());
        let galley = ui
            .painter()
            .layout(label.to_owned(), font, Color32::PLACEHOLDER, text_width);
        let height = galley.size().y.max(FIELD_HEIGHT);
        let (rect, _) = ui.allocate_exact_size(vec2(text_width, height), Sense::hover());
        ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center)),
        )
        .add(Label::new(label).wrap());
        add(ui, size)
    })
    .inner
}

/// A calculated value. It moves below its label when the line is too long.
pub(super) fn data(ui: &mut Ui, label: &str, value: impl AsRef<str>) {
    let c = colors(ui);
    let value = value.as_ref();
    let font = TextStyle::Body.resolve(ui.style());
    let width = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), c.text)
            .size()
            .x
    };
    let fits = width(label) + width(value) + 18.0 <= ui.available_width();
    if fits {
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.label(RichText::new(label).color(c.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(value));
        });
    } else {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(label).color(c.muted));
            ui.label(value);
        });
    }
}

pub(super) fn number(ui: &mut Ui, label: &str, value: &mut f64, unit: &str, speed: f64) -> bool {
    field(ui, label, |ui, size| {
        ui.add_sized(
            size,
            DragValue::new(value).speed(speed).suffix(suffix(unit)),
        )
        .changed()
    })
}

pub(super) fn suffix(unit: &str) -> String {
    if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    }
}

pub(super) fn integer(ui: &mut Ui, label: &str, value: &mut u32) {
    field(ui, label, |ui, size| {
        ui.add_sized(size, DragValue::new(value).range(1..=u32::MAX));
    });
}

pub(super) fn length(ui: &mut Ui, label: &str, value: &mut LengthM) {
    let mut mm = value.mm();
    if number(ui, label, &mut mm, "mm", 0.05) {
        *value = LengthM::from_mm(mm);
    }
}

pub(super) fn temperature(ui: &mut Ui, label: &str, value: &mut TemperatureK) {
    let mut c = value.celsius();
    if number(ui, label, &mut c, "°C", 0.1) {
        *value = TemperatureK::from_celsius(c);
    }
}

pub(super) fn pressure(ui: &mut Ui, value: &mut PressurePa) {
    let mut kpa = value.kpa_absolute();
    if number(ui, "Absolute pressure", &mut kpa, "kPa", 0.1) {
        *value = PressurePa::from_kpa_absolute(kpa);
    }
}

/// A full-width list below its label. Finish it with `show_ui`.
pub(super) fn choice(ui: &mut Ui, label: &str) -> egui::ComboBox {
    ui.add_space(2.0);
    ui.label(RichText::new(label).color(colors(ui).muted));
    egui::ComboBox::from_id_salt(label)
        .width(ui.available_width())
        .truncate()
}

/// A full-width text box below its label.
pub(super) fn text(ui: &mut Ui, label: &str, value: &mut String, example: &str) -> Response {
    ui.add_space(2.0);
    ui.label(RichText::new(label).color(colors(ui).muted));
    ui.add(
        TextEdit::singleline(value)
            .hint_text(example)
            .margin(Margin::symmetric(8, 5))
            .desired_width(f32::INFINITY),
    )
}

/// Headline values in equal cards, two to a row where one row would cut them
/// off.
pub(super) fn metrics<const N: usize>(ui: &mut Ui, values: [(&str, String); N]) {
    let per_row = if ui.available_width() < 150.0 * N as f32 {
        N.min(2)
    } else {
        N
    };
    for row in values.chunks(per_row) {
        ui.columns(per_row, |columns| {
            for (column, (label, value)) in columns.iter_mut().zip(row) {
                card(column, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let muted = colors(ui).muted;
                    ui.add(Label::new(RichText::new(*label).color(muted)).truncate());
                    ui.add(Label::new(strong(value, 21.0)).truncate());
                });
            }
        });
    }
}

/// Round values inside an interval, about five of them.
pub(super) fn ticks(lo: f64, hi: f64) -> Vec<f64> {
    let raw = (hi - lo) / 5.0;
    let power = 10_f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|n| n * power)
        .find(|step| *step >= raw)
        .unwrap_or(raw);
    let first = (lo / step).ceil() as i64;
    let last = (hi / step).floor() as i64;
    (first..=last).map(|i| i as f64 * step).collect()
}
