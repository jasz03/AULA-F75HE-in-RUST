//! Matte graphite. The only strong color on screen is the keyboard's own lighting.

use eframe::egui::{
    self, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Id,
    Layout, Rect, Response, RichText, Sense, Shadow, Stroke, StrokeKind, TextEdit, TextStyle,
    Theme, Ui, UiBuilder, WidgetText, style::HandleShape, vec2,
};
use std::{fs, sync::Arc};

/// Top and bottom bars.
pub const BAR: Color32 = Color32::from_rgb(0x10, 0x12, 0x15);
/// Behind the keyboard.
pub const DESK: Color32 = Color32::from_rgb(0x16, 0x18, 0x1C);
/// Groups of controls.
const PANEL: Color32 = Color32::from_rgb(0x1F, 0x22, 0x27);
/// Hairline around panels and the keyboard case.
pub const EDGE: Color32 = Color32::from_rgb(0x2E, 0x32, 0x3A);
const CONTROL: Color32 = Color32::from_rgb(0x30, 0x34, 0x3C);
pub const CONTROL_HOVER: Color32 = Color32::from_rgb(0x3E, 0x44, 0x4E);
const CONTROL_PRESSED: Color32 = Color32::from_rgb(0x4D, 0x55, 0x61);
pub const MUTED: Color32 = Color32::from_rgb(0xA9, 0xB1, 0xBD);
/// Edits that are not applied yet.
pub const CHANGED: Color32 = Color32::from_rgb(0xF5, 0xB8, 0x4A);
pub const ALERT: Color32 = Color32::from_rgb(0xFF, 0xA0, 0x97);
pub const ALERT_FILL: Color32 = Color32::from_rgb(0x45, 0x1F, 0x22);
pub const CASE: Color32 = Color32::from_rgb(0x0A, 0x0B, 0x0D);
pub const CAP: Color32 = Color32::from_rgb(0x1D, 0x20, 0x25);
pub const CAP_EDGE: Color32 = Color32::from_rgb(0x56, 0x5F, 0x6E);
/// Off-white: text, key legends, selection and the main action.
pub const LEGEND: Color32 = Color32::from_rgb(0xF2, 0xF4, 0xF7);

/// Spacing everywhere is a multiple of this.
pub const GRID: f32 = 8.0;
pub const CONTROL_HEIGHT: f32 = 32.0;
/// Height of the control area under the keyboard, the same on every edit screen.
pub const DECK_HEIGHT: f32 = 224.0;
/// Height of the first row of a panel, with or without a switch in it.
const TITLE_HEIGHT: f32 = 28.0;
/// The control area stops growing here, so that labels stay close to their controls.
const DECK_WIDTH: f32 = 1400.0;
const LABEL_WIDTH: f32 = 80.0;
const FACT_WIDTH: f32 = 128.0;

/// Top of a keycap: gray in the back row, charcoal in the front row. Dark enough that a
/// selected key stands out in every row.
pub fn cap_face(depth: f32) -> Color32 {
    Color32::from_rgb(0x6C, 0x6F, 0x76).lerp_to_gamma(Color32::from_rgb(0x34, 0x38, 0x40), depth)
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
        let mut data = FontData::from_owned(fs::read(format!(r"{folder}\Fonts\{file}")).ok()?);
        if name == LEGEND_FONT {
            // Its capitals sit high in their row, which shows next to the body font.
            data.tweak.y_offset_factor = 0.08;
        }
        fonts.font_data.insert(name.into(), Arc::new(data));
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

/// The one filled button on a screen. It looks like any other button while it is off.
pub fn primary(text: &str, on: bool) -> Button<'_> {
    if on {
        Button::new(RichText::new(text).color(CASE)).fill(LEGEND)
    } else {
        Button::new(text)
    }
}

pub fn heading(ui: &mut Ui, text: &str) -> Id {
    let font = FontId::new(16.0, legend());
    ui.label(RichText::new(text).font(font).color(LEGEND)).id
}

/// The first row of a panel: its heading, and what belongs next to it.
pub fn title(ui: &mut Ui, text: &str, rest: impl FnOnce(&mut Ui)) -> Id {
    title_row(ui, |ui| {
        let id = heading(ui, text);
        rest(ui);
        id
    })
}

/// A first row without a heading, as high as the others.
pub fn title_row<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = TITLE_HEIGHT;
        ui.horizontal(contents).inner
    })
    .inner
}

/// A switch between a few choices, in a track that shows they belong together.
pub fn segments<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, choices: &[(T, &str)]) {
    const INSET: f32 = 2.0;
    let track = Frame::new()
        .fill(BAR)
        .corner_radius(CornerRadius::same(7))
        .inner_margin(INSET);
    track.show(ui, |ui| {
        ui.spacing_mut().interact_size.y = TITLE_HEIGHT - 2.0 * INSET;
        ui.spacing_mut().button_padding = vec2(10.0, 1.0);
        ui.spacing_mut().item_spacing.x = INSET;
        ui.horizontal(|ui| {
            for (choice, name) in choices {
                let color = if value == choice { CASE } else { MUTED };
                ui.selectable_value(value, *choice, RichText::new(*name).color(color));
            }
        });
    });
}

/// A window over the screen that has to be closed first. Nothing behind it is dimmed,
/// because the app uses no transparency.
pub fn dialog<R>(
    ctx: &egui::Context,
    name: &str,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    let frame = Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, CAP_EDGE))
        .corner_radius(10)
        .inner_margin(2.0 * GRID);
    egui::Modal::new(Id::unique(name))
        .backdrop_color(Color32::TRANSPARENT)
        .frame(frame)
        .show(ctx, contents)
}

/// Says in the middle of a panel why it has nothing to show.
pub fn empty(ui: &mut Ui, text: &str) {
    let layout = Layout::centered_and_justified(egui::Direction::TopDown);
    ui.allocate_ui_with_layout(ui.available_size(), layout, |ui| note(ui, text));
}

/// The first column of a [`fact_row`].
pub fn fact_name(ui: &mut Ui, name: &str) {
    label_cell(ui, RichText::new(name).color(MUTED), FACT_WIDTH);
}

/// A name and its value, for reading only.
pub fn fact_row(ui: &mut Ui, name: &str, value: &str) {
    ui.horizontal(|ui| {
        fact_name(ui, name);
        ui.add(egui::Label::new(value).truncate());
    });
}

/// A text field with an outline, so that it is easy to find and shows the focus.
pub fn text_field(ui: &mut Ui, field: TextEdit<'_>) -> Response {
    let response = ui.add(field);
    let outline = if response.has_focus() {
        Stroke::new(2.0, LEGEND)
    } else {
        Stroke::new(1.0, CONTROL_HOVER)
    };
    ui.painter()
        .rect_stroke(response.rect, 6, outline, StrokeKind::Inside);
    response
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
            .rect(panel, 10, PANEL, Stroke::new(1.0, EDGE), StrokeKind::Inside);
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
        style.spacing.icon_width = 16.0;
        style.spacing.slider_width = 130.0;
        style.spacing.scroll.fade.strength = 0.0;
        let visuals = &mut style.visuals;
        visuals.slider_trailing_fill = true;
        visuals.handle_shape = HandleShape::Rect { aspect_ratio: 0.45 };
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
        // Slider rails and empty checkboxes.
        widgets.inactive.bg_fill = CONTROL_PRESSED;
        // egui draws the control with keyboard focus as active.
        widgets.active.bg_stroke = Stroke::new(2.0, LEGEND);
    });
}
