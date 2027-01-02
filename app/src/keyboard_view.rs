//! Draws the keyboard with its per-key colors.

use crate::theme;
use eframe::egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, epaint::RectShape, pos2, vec2,
};
use protocol::{Actuation, KNOB, Key, LAYOUT_SIZE, Rgb, keys};

/// Case edge around the keys, in key units.
const BEZEL: f32 = 0.35;
/// Largest width of one key, in points.
const MAX_UNIT: f32 = 84.0;

/// Name for tooltips and screen readers, where a bare symbol is unclear.
pub fn spoken_name(key: &Key) -> String {
    match key.label {
        "Shift" | "Ctrl" | "Alt" | "Win" => format!("Left {}", key.label),
        "Caps" => "Caps Lock".into(),
        "Up" | "Down" | "Left" | "Right" => format!("{} arrow", key.label),
        label => label.to_owned(),
    }
}

/// Text printed on the front edge of the cap.
fn legend(key: &Key) -> &'static str {
    match key.label {
        "Right Shift" => "Shift",
        "Right Ctrl" => "Ctrl",
        "Space" => "",
        "Caps" => "CapsLock",
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        label => label,
    }
}

/// What to draw on the keys.
#[derive(Default)]
pub struct Look<'a> {
    /// Light around each key, by record number. Unlit without it.
    pub colors: Option<&'a [Rgb]>,
    /// Shown when hovering a key.
    pub actuation: Option<&'a [Actuation]>,
    /// Marks keys with edits that are not applied yet.
    pub changed: Option<&'a dyn Fn(usize) -> bool>,
    /// Text on top of each key.
    pub caption: Option<&'a dyn Fn(usize) -> String>,
    /// Keys drawn as selected.
    pub selected: Option<&'a dyn Fn(usize) -> bool>,
    /// Reports clicks and drags on keys.
    pub touchable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    Click(usize),
    Drag(usize),
    RightClick(usize),
}

/// Draws the keyboard as large as the space allows, in its center, and returns the key being
/// touched, if any.
pub fn show(ui: &mut Ui, look: &Look<'_>) -> Option<Touch> {
    let units = vec2(LAYOUT_SIZE.0, LAYOUT_SIZE.1) + Vec2::splat(2.0 * BEZEL);
    let available = ui.available_size();
    let unit = (available.x / units.x)
        .min(available.y / units.y)
        .clamp(16.0, MAX_UNIT);
    let sense = if look.touchable {
        Sense::drag()
    } else {
        Sense::hover()
    };
    let (area, board) = ui.allocate_exact_size(available.max(units * unit), sense);
    let case = Rect::from_center_size(area.center(), units * unit);
    // A press only counts as a drag once it moves, so a click is not both.
    let moving = board.dragged() && ui.input(|input| input.pointer.is_decidedly_dragging());
    let brush = moving.then(|| board.interact_pointer_pos()).flatten();
    let mut touch = None;
    let origin = case.min + Vec2::splat(BEZEL * unit);
    let at = |x: f32, y: f32| -> Pos2 { origin + vec2(x, y) * unit };

    let painter = ui.painter().clone();
    let edge = Stroke::new(1.0, theme::EDGE);
    let rounding = CornerRadius::same((unit * 0.28) as u8);
    painter.rect(case, rounding, theme::CASE, edge, StrokeKind::Inside);
    let knob = at(KNOB.0, KNOB.1);
    painter.circle_filled(knob, KNOB.2 * unit, theme::CAP);
    painter.circle(
        knob,
        KNOB.2 * unit * 0.76,
        theme::cap_face(0.5),
        Stroke::new(1.0, theme::CAP_EDGE),
    );

    let lit = |key: &Key| {
        let [r, g, b] = look.colors.map_or([0; 3], |colors| colors[key.index]);
        (r > 0 || g > 0 || b > 0).then(|| Color32::from_rgb(r, g, b))
    };
    // All light lies on the case, under every cap.
    for key in keys() {
        if let Some(color) = lit(&key) {
            let cell = Rect::from_min_size(at(key.x, key.y), vec2(key.width, 1.0) * unit);
            let glow = RectShape::filled(
                cell.expand(unit * 0.06),
                CornerRadius::same((unit * 0.2) as u8),
                color.gamma_multiply(0.6),
            );
            painter.add(glow.with_blur_width(unit * 0.28));
        }
    }

    for key in keys() {
        let cell = Rect::from_min_size(at(key.x, key.y), vec2(key.width, 1.0) * unit);
        let cap = cell.shrink(unit * 0.07);
        let radius = CornerRadius::same((unit * 0.13) as u8);
        let light = lit(&key);
        if let Some(color) = light {
            painter.rect_filled(cap.expand(unit * 0.04), radius, color);
        }
        let sense = if look.touchable {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(cap, ui.scope_id().with(key.index), sense);
        if response.clicked() {
            touch = Some(Touch::Click(key.index));
        } else if response.secondary_clicked() {
            touch = Some(Touch::RightClick(key.index));
        } else if brush.is_some_and(|at| cell.contains(at)) {
            touch = Some(Touch::Drag(key.index));
        }
        let selected = look.selected.is_some_and(|selected| selected(key.index));
        painter.rect_filled(cap, radius, theme::CAP);
        // The top face sits towards the back; the legend is on the front edge below it.
        let mut face = cap.shrink2(vec2(unit * 0.07, 0.0));
        face.min.y += unit * 0.03;
        face.max.y = cap.min.y + unit * 0.53;
        let top = if selected {
            theme::LEGEND
        } else {
            theme::cap_face(key.y / LAYOUT_SIZE.1)
        };
        painter.rect_filled(face, radius, top);
        if let Some(caption) = look.caption {
            let text = caption(key.index);
            let font = FontId::new(unit * 0.2, theme::legend());
            painter.text(
                face.center(),
                Align2::CENTER_CENTER,
                text,
                font,
                theme::text_on(top),
            );
        }
        if response.hovered() || response.has_focus() {
            let outline = Stroke::new(2.0, theme::LEGEND);
            painter.rect_stroke(cap, radius, outline, StrokeKind::Inside);
        }
        painter.text(
            pos2(cap.center().x, cap.max.y - unit * 0.165),
            Align2::CENTER_CENTER,
            legend(&key),
            FontId::new(unit * 0.21, theme::legend()),
            // The light shines through the legend, which has to stay readable.
            light.map_or(theme::LEGEND, |color| {
                color.lerp_to_gamma(theme::LEGEND, 0.65)
            }),
        );

        let changed = look.changed.is_some_and(|changed| changed(key.index));
        if changed {
            // Beside the legend, clear of the caption on the top face.
            let mark = pos2(cap.max.x - unit * 0.1, cap.max.y - unit * 0.1);
            painter.circle_filled(mark, unit * 0.085, theme::CASE);
            painter.circle_filled(mark, unit * 0.065, theme::CHANGED);
        }
        let name = spoken_name(&key);
        let role = if look.touchable {
            Role::Button
        } else {
            Role::Label
        };
        let mut spoken = name.clone();
        if selected {
            spoken += ", selected";
        }
        if changed {
            spoken += ", changed";
        }
        response.widget_info(|| WidgetInfo::labeled(role, true, &spoken));
        if let Some(actuation) = look.actuation {
            let record = actuation[key.index];
            response.on_hover_ui(|ui| {
                ui.strong(&name);
                ui.label(format!(
                    "Actuation point {:.2} mm",
                    record.trigger as f32 / 100.0
                ));
                let rapid = if record.rapid_trigger() { "on" } else { "off" };
                ui.label(format!("Rapid Trigger {rapid}"));
            });
        }
    }
    touch
}
