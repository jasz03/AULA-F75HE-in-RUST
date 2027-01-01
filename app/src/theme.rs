//! Matte graphite. The only strong color on screen is the keyboard's own lighting.

use eframe::egui::{
    self, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Layout,
    Rect, RichText, Sense, Shadow, Stroke, TextStyle, Theme, Ui, UiBuilder, WidgetText, vec2,
};
use std::{fs, sync::Arc};

/// Top and bottom bars.
pub const BAR: Color32 = Color32::from_rgb(0x17, 0x1A, 0x1E);
/// Behind the keyboard.
pub const DESK: Color32 = Color32::from_rgb(0x22, 0x26, 0x2C);
/// Groups of controls.
const PANEL: Color32 = Color32::from_rgb(0x2C, 0x31, 0x39);
const CONTROL: Color32 = Color32::from_rgb(0x3D, 0x44, 0x4F);
const CONTROL_HOVER: Color32 = Color32::from_rgb(0x4B, 0x54, 0x61);
const CONTROL_PRESSED: Color32 = Color32::from_rgb(0x5A, 0x64, 0x73);
pub const MUTED: Color32 = Color32::from_rgb(0xA9, 0xB1, 0xBD);
/// Edits that are not applied yet.
pub const CHANGED: Color32 = Color32::from_rgb(0xF5, 0xB8, 0x4A);
pub const ALERT: Color32 = Color32::from_rgb(0xFF, 0xA0, 0x97);
pub const ALERT_FILL: Color32 = Color32::from_rgb(0x45, 0x1F, 0x22);
pub const CASE: Color32 = Color32::from_rgb(0x0E, 0x10, 0x13);
pub const CAP: Color32 = Color32::from_rgb(0x2E, 0x33, 0x3D);
pub const CAP_EDGE: Color32 = Color32::from_rgb(0x56, 0x5F, 0x6E);
/// Off-white: text, key legends, selection and the main action.
pub const LEGEND: Color32 = Color32::from_rgb(0xF2, 0xF4, 0xF7);

/// Spacing everywhere is a multiple of this.
pub const GRID: f32 = 8.0;
pub const CONTROL_HEIGHT: f32 = 32.0;
/// Height of the control area under the keyboard, the same on every edit screen.
pub const DECK_HEIGHT: f32 = 216.0;
/// The control area stops growing here, so that labels stay close to their controls.
const DECK_WIDTH: f32 = 1400.0;
const LABEL_WIDTH: f32 = 80.0;

/// Top of a keycap: silver in the back row, charcoal in the front row.
pub fn cap_face(depth: f32) -> Color32 {
    Color32::from_rgb(0xA9, 0xA8, 0xAA).lerp_to_gamma(Color32::from_rgb(0x41, 0x48, 0x52), depth)
}

/// Dark or light text, whichever reads better on `fill`.
pub fn text_on(fill: Color32) -> Color32 {
    if fill.intensity() > 0.45 {
        CASE
    } else {
        LEGEND
    }
}

const LEGEND_FONT: &str = "legend";

/// Engineering-style face used on the keycaps and headings.
pub fn legend() -> FontFamily {
    FontFamily::Name(LEGEND_FONT.into())
}

/// Uses fonts that ship with Windows and falls back to egui's own.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut names = fonts.families[&FontFamily::Proportional].clone();
    let mut load = |name: &str, file: &str| {
        let folder = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let data = fs::read(format!(r"{folder}\Fonts\{file}")).ok()?;
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_owned(data)));
        Some(name.to_owned())
    };
    let body = load("body", "segoeui.ttf");
    let caps = load(LEGEND_FONT, "bahnschrift.ttf");
    names.splice(0..0, body);
    fonts
        .families
        .insert(FontFamily::Proportional, names.clone());
    names.splice(0..0, caps);
    fonts.families.insert(legend(), names);
    fonts
}

/// The one filled button on a screen.
pub fn primary(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).color(CASE)).fill(LEGEND)
}

pub fn heading(ui: &mut Ui, text: &str) -> Id {
    let font = FontId::new(16.0, legend());
    ui.label(RichText::new(text).font(font).color(LEGEND)).id
}

pub fn note(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).small().color(MUTED));
}

/// A label in a column of fixed width, so that the controls after it line up.
pub fn field_label(ui: &mut Ui, text: impl Into<WidgetText>) -> Id {
    label_cell(ui, text, LABEL_WIDTH)
}

/// A label that is cut off at `width`, with the full text shown on hover.
pub fn label_cell(ui: &mut Ui, text: impl Into<WidgetText>, width: f32) -> Id {
    let size = vec2(width, CONTROL_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let layout = Layout::left_to_right(egui::Align::Center);
    let mut cell = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    cell.add(egui::Label::new(text).truncate()).id
}

/// One panel for each share of the width in `shares`, side by side.
pub fn deck(ui: &mut Ui, height: f32, shares: &[f32], mut contents: impl FnMut(&mut Ui, usize)) {
    let size = vec2(ui.available_width(), height);
    let (row, _) = ui.allocate_exact_size(size, Sense::hover());
    let width = row.width().min(DECK_WIDTH);
    let gap = 2.0 * GRID;
    let free = width - gap * (shares.len() - 1) as f32;
    let total: f32 = shares.iter().sum();
    let mut left = row.center().x - width / 2.0;
    for (index, share) in shares.iter().enumerate() {
        let size = vec2(free * share / total, height);
        let panel = Rect::from_min_size(egui::pos2(left, row.top()), size);
        ui.painter()
            .rect_filled(panel, CornerRadius::same(8), PANEL);
        let inside = UiBuilder::new()
            .id_salt(index)
            .max_rect(panel.shrink(gap))
            .layout(Layout::top_down(egui::Align::Min));
        let mut child = ui.new_child(inside);
        contents(&mut child, index);
        #[cfg(test)]
        assert!(
            panel.shrink(gap - 2.0).contains_rect(child.min_rect()),
            "panel {index} {panel} is too small for {}",
            child.min_rect()
        );
        left = panel.right() + gap;
    }
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(Theme::Dark);
    ctx.global_style_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, legend())),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(14.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(12.5, FontFamily::Proportional),
            ),
            // Numbers in sliders use this one.
            (TextStyle::Monospace, FontId::new(14.0, legend())),
        ]
        .into();
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.item_spacing = vec2(GRID, GRID);
        // One height for every control, so rows line up.
        style.spacing.interact_size.y = CONTROL_HEIGHT;
        style.spacing.slider_width = 130.0;
        style.spacing.scroll.fade.strength = 0.0;
        let visuals = &mut style.visuals;
        visuals.slider_trailing_fill = true;
        visuals.selection.bg_fill = LEGEND;
        visuals.selection.stroke = Stroke::new(1.0, CASE);
        visuals.extreme_bg_color = BAR;
        visuals.panel_fill = DESK;
        visuals.window_fill = PANEL;
        visuals.window_stroke = Stroke::new(1.0, CONTROL_PRESSED);
        visuals.window_shadow = Shadow::NONE;
        visuals.popup_shadow = Shadow::NONE;
        let widgets = &mut visuals.widgets;
        for (widget, fill) in [
            (&mut widgets.noninteractive, PANEL),
            (&mut widgets.inactive, CONTROL),
            (&mut widgets.hovered, CONTROL_HOVER),
            (&mut widgets.active, CONTROL_PRESSED),
            (&mut widgets.open, CONTROL_HOVER),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::NONE;
            widget.fg_stroke.color = LEGEND;
            widget.corner_radius = CornerRadius::same(6);
            widget.expansion = 0.0;
        }
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, CONTROL);
        widgets.inactive.bg_fill = CONTROL_HOVER;
        // egui draws the control with keyboard focus as active.
        widgets.active.bg_stroke = Stroke::new(2.0, LEGEND);
    });
}
