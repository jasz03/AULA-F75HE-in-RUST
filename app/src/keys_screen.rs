//! Remapping on both layers, key pairs, Hold/Tap, Toggle, DKS and macros.

use crate::{
    draft::{KeysDraft, Layer},
    key_state,
    keyboard_view::{self, Look, Touch},
    recorder::{LONGEST_DELAY, Recorder},
    theme,
    worker::Snapshot,
};
use eframe::egui::{
    self, Button, ComboBox, DragValue, Id, Role, ScrollArea, Slider, SliderClamping, Ui,
    WidgetInfo, vec2,
};
use protocol::{
    DKS_KEYS, Dks, DksPoint, DksStep, Key, KeyAction, Macro, MacroStep, SocdMode, keys,
};
use std::time::Instant;

/// What the Advanced panel offers.
#[derive(Clone, Copy, Default, PartialEq)]
enum Advanced {
    #[default]
    Pair,
    HoldTap,
    Toggle,
    Dks,
    Macro,
}

impl Advanced {
    fn about(self) -> &'static str {
        match self {
            Self::Pair => "Two keys that never count as held together. Select one of them first.",
            Self::HoldTap => "One key when tapped, another when held. Select a key first.",
            Self::Toggle => "Press once to repeat a key, again to stop. Select a key first.",
            Self::Dks => "Up to 4 keys at different depths of one press. Select a key first.",
            Self::Macro => "A shortcut or a recording on one key. Select a key first.",
        }
    }
}

/// The shortcut that the Macro panel would make.
#[derive(Clone, Copy)]
struct Shortcut {
    /// In the order of [`MODIFIERS`].
    modifiers: [bool; 4],
    usage: u8,
}

const MODIFIERS: [(u8, &str); 4] = [
    (0xE0, "Ctrl"),
    (0xE1, "Shift"),
    (0xE2, "Alt"),
    (0xE3, "Win"),
];
/// Time between the steps of a shortcut, as Aula Hub suggests.
const SHORTCUT_DELAY: u16 = 10;

impl Default for Shortcut {
    fn default() -> Self {
        Self {
            modifiers: [true, false, false, false],
            usage: 0x06,
        }
    }
}

/// Tells which keys are down.
pub struct Pressed(pub fn() -> Vec<usize>);

impl Default for Pressed {
    fn default() -> Self {
        Self(key_state::pressed)
    }
}

#[derive(Default)]
pub struct KeysScreen {
    pub draft: KeysDraft,
    layer: Layer,
    selected: Option<usize>,
    advanced: Advanced,
    shortcut: Shortcut,
    pub pressed: Pressed,
    /// A macro being recorded for this key.
    recorder: Option<(usize, Recorder)>,
}

fn key(index: usize) -> Key {
    keys()
        .find(|key| key.index == index)
        .expect("only real keys can be selected")
}

fn describe(action: KeyAction) -> &'static str {
    match action {
        KeyAction::Unset => "Keyboard default",
        KeyAction::Socd {
            mode: SocdMode::Deeper,
            ..
        } => "Rapid Shift pair",
        KeyAction::Socd { .. } => "SOCD pair",
        KeyAction::HoldTap { .. } => "Hold/Tap",
        KeyAction::Toggle(_) => "Toggle",
        KeyAction::Dks(_) => "DKS",
        KeyAction::Macro(_) => "Macro",
        KeyAction::Other(_) => "Built-in function",
        named => named.name().unwrap_or("Unknown key"),
    }
}

/// Text on a cap: only what the printed legend does not already say.
fn caption(key: &Key, action: KeyAction) -> String {
    let text = match action {
        KeyAction::Unset => "",
        KeyAction::Socd {
            mode: SocdMode::Deeper,
            ..
        } => "RS",
        KeyAction::Socd { .. } => "SOCD",
        KeyAction::Other(_) => "Built-in",
        // Hold/Tap is too wide for a cap.
        KeyAction::HoldTap { .. } => "Hold",
        KeyAction::Mouse(1) => "L click",
        KeyAction::Mouse(2) => "R click",
        KeyAction::Mouse(4) => "M click",
        action if action == KeyAction::factory(key) => "",
        action => describe(action),
    };
    if text.chars().count() <= 8 {
        return text.into();
    }
    text.chars().take(7).chain(['…']).collect()
}

fn mode_name(mode: SocdMode, first: u8, second: u8) -> String {
    let name = |usage| describe(KeyAction::Key(usage));
    match mode {
        SocdMode::Last => "Last key pressed wins".into(),
        SocdMode::First => format!("{} wins", name(first)),
        SocdMode::Second => format!("{} wins", name(second)),
        SocdMode::Neither => "Neither key".into(),
        SocdMode::Deeper => "Deeper key wins (Rapid Shift)".into(),
    }
}

const LEFT_SHIFT: u8 = 0xE1;
/// 400 ms, as Aula Hub starts with.
const FIRST_DELAY: u8 = 40;
const DKS_KEY_WIDTH: f32 = 96.0;
const PAIR_LABEL_WIDTH: f32 = 128.0;

fn point_name(point: DksPoint) -> &'static str {
    match point {
        DksPoint::Press => "Press",
        DksPoint::Bottom => "Bottom",
        DksPoint::Release => "Release",
        DksPoint::Reset => "Reset",
    }
}

/// A list of keyboard keys. Returns the one the user chose.
fn key_choice(
    ui: &mut Ui,
    name: &str,
    current: KeyAction,
    width: f32,
    none: bool,
) -> Option<KeyAction> {
    let mut wanted = current;
    let text = |action| match action {
        KeyAction::Unset => "No key",
        action => describe(action),
    };
    ComboBox::from_id_salt(name)
        .selected_text(text(current))
        .width(width)
        .height(320.0)
        .truncate()
        .show_ui(ui, |ui| {
            let none = none.then_some(KeyAction::Unset);
            for choice in none
                .into_iter()
                .chain(KeyAction::plain_keys().map(KeyAction::Key))
            {
                ui.selectable_value(&mut wanted, choice, text(choice));
            }
        })
        .response
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, name));
    (wanted != current).then_some(wanted)
}

/// A slider that leaves odd values alone until the user moves it.
fn slider(ui: &mut Ui, label: Id, value: &mut f32, range: [f32; 2], step: f64, unit: &str) -> bool {
    ui.spacing_mut().slider_width = ui.available_width() - 88.0;
    let slider = Slider::new(value, range[0]..=range[1])
        .step_by(step)
        // Left alone, egui shows more digits the wider the slider is.
        .fixed_decimals(usize::from(step < 1.0))
        .clamping(SliderClamping::Edits)
        .suffix(unit);
    ui.add(slider).labelled_by(label).changed()
}

fn delay_field(ui: &mut Ui, delay: &mut u16) -> egui::Response {
    ui.add(DragValue::new(delay).range(1..=LONGEST_DELAY).suffix(" ms"))
}

const STEP_HEIGHT: f32 = 24.0;
const STEP_GAP: f32 = 4.0;
const STEP_COLUMNS: usize = 2;
const DELAY_WIDTH: f32 = 72.0;

/// The steps with their times, two in a row. Without any left, the macro is removed.
fn step_list(ui: &mut Ui, steps: &mut Macro) {
    ui.spacing_mut().interact_size.y = STEP_HEIGHT;
    ui.spacing_mut().button_padding = vec2(6.0, 2.0);
    ui.spacing_mut().item_spacing = vec2(STEP_GAP, STEP_GAP);
    let row = STEP_HEIGHT + STEP_GAP;
    let whole_rows = ((ui.available_height() + STEP_GAP) / row).floor().max(1.0);
    let mut removed = None;
    let list = ScrollArea::vertical()
        .id_salt("steps")
        .max_height(whole_rows * row - STEP_GAP);
    list.show(ui, |ui| {
        let width = ui.available_width();
        let cell = (width - 3.0 * STEP_GAP) / STEP_COLUMNS as f32;
        for (at, pair) in steps.steps.chunks_mut(STEP_COLUMNS).enumerate() {
            let (area, _) = ui.allocate_exact_size(vec2(width, STEP_HEIGHT), egui::Sense::hover());
            // A row that is cut off would reach under the bottom bar.
            if !ui.clip_rect().expand(1.0).contains_rect(area) {
                continue;
            }
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
            ui.horizontal(|ui| {
                for (column, step) in pair.iter_mut().enumerate() {
                    let number = at * STEP_COLUMNS + column;
                    if step_cell(ui, number + 1, step, cell) {
                        removed = Some(number);
                    }
                    ui.add_space(2.0 * STEP_GAP);
                }
            });
        }
    });
    if let Some(number) = removed {
        steps.remove(number);
    }
}

/// Returns whether the step should go.
fn step_cell(ui: &mut Ui, number: usize, step: &mut MacroStep, width: f32) -> bool {
    let name = match step.key() {
        Some((usage, true)) => format!("{} down", describe(KeyAction::Key(usage))),
        Some((usage, false)) => format!("{} up", describe(KeyAction::Key(usage))),
        None => "Unknown step".into(),
    };
    let text_width = width - DELAY_WIDTH - STEP_HEIGHT - 2.0 * STEP_GAP;
    let label = ui
        .allocate_ui_with_layout(
            vec2(text_width, STEP_HEIGHT),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(text_width);
                ui.add(egui::Label::new(format!("{number}. {name}")).truncate())
            },
        )
        .inner;
    let mut delay = step.delay();
    let field = DragValue::new(&mut delay)
        .range(1..=LONGEST_DELAY)
        .suffix(" ms");
    let field = ui.add_sized([DELAY_WIDTH, STEP_HEIGHT], field);
    if field.labelled_by(label.id).changed() {
        step.set_delay(delay);
    }
    let remove = ui.add_sized([STEP_HEIGHT; 2], Button::new("×"));
    remove.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Remove step {number}")));
    remove
        .on_hover_text("Removes this key press and its release.")
        .clicked()
}

impl KeysScreen {
    pub fn recording(&self) -> bool {
        self.recorder.is_some()
    }

    /// Drops what was recorded so far.
    pub fn stop_recording(&mut self) {
        self.recorder = None;
    }

    pub fn revert(&mut self) {
        self.recorder = None;
        self.draft = KeysDraft::default();
    }

    fn action(&self, saved: &Snapshot, index: usize) -> KeyAction {
        self.draft
            .action(self.layer, saved.layer(self.layer), index)
    }

    /// Changes one key of the layer on screen. Locked keys and SOCD halves stay as
    /// they are.
    pub fn remap(&mut self, saved: &Snapshot, index: usize, action: KeyAction) {
        let current = self.action(saved, index);
        if !current.locked() && !matches!(current, KeyAction::Socd { .. }) {
            self.set(saved, index, action);
        }
    }

    fn set(&mut self, saved: &Snapshot, index: usize, action: KeyAction) {
        self.draft
            .set(self.layer, saved.layer(self.layer), index, action);
    }

    fn partner(&self, saved: &Snapshot, index: usize) -> Option<usize> {
        let action = self.action(saved, index);
        let paired = matches!(action, KeyAction::Socd { .. });
        keys()
            .map(|key| key.index)
            .find(|&other| paired && other != index && self.action(saved, other) == action)
    }

    /// The usage a key can bring into a pair: only keys that still do what is printed
    /// on them, so that ending the pair can always bring them back.
    fn pairable(&self, saved: &Snapshot, index: usize) -> Option<u8> {
        let action = self.action(saved, index);
        match action {
            KeyAction::Key(usage)
                if !action.locked() && action == KeyAction::factory(&key(index)) =>
            {
                Some(usage)
            }
            _ => None,
        }
    }

    /// Ends the pair that `index` belongs to, if any.
    pub fn unpair(&mut self, saved: &Snapshot, index: usize) {
        if !matches!(self.action(saved, index), KeyAction::Socd { .. }) {
            return;
        }
        for half in self.partner(saved, index).into_iter().chain([index]) {
            self.set(saved, half, KeyAction::factory(&key(half)));
        }
    }

    pub fn pair(&mut self, saved: &Snapshot, first: usize, second: usize, mode: SocdMode) {
        let usages = (self.pairable(saved, first), self.pairable(saved, second));
        if let (Some(a), Some(b)) = usages
            && a != b
            && self.layer == Layer::Base
        {
            let action = KeyAction::Socd {
                mode,
                first: a,
                second: b,
            };
            self.set(saved, first, action);
            self.set(saved, second, action);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, saved: &Snapshot, keyboard_height: f32) {
        let partner = self.selected.and_then(|index| self.partner(saved, index));
        ui.allocate_ui(egui::vec2(ui.available_width(), keyboard_height), |ui| {
            let look = Look {
                caption: Some(&|index| caption(&key(index), self.action(saved, index))),
                selected: Some(&|index| [self.selected, partner].contains(&Some(index))),
                changed: Some(&|index| self.draft.changes(self.layer, index)),
                touchable: true,
                ..Look::default()
            };
            if let Some(Touch::Click(index)) = keyboard_view::show(ui, &look) {
                self.selected = (self.selected != Some(index)).then_some(index);
                self.advanced = match self.action(saved, index) {
                    KeyAction::Socd { .. } => Advanced::Pair,
                    KeyAction::HoldTap { .. } => Advanced::HoldTap,
                    KeyAction::Toggle(_) => Advanced::Toggle,
                    KeyAction::Dks(_) => Advanced::Dks,
                    KeyAction::Macro(_) => Advanced::Macro,
                    _ => self.advanced,
                };
            }
        });
        ui.add_space(2.0 * theme::GRID);
        theme::deck(
            ui,
            theme::DECK_HEIGHT,
            &[0.27, 0.29, 0.44],
            |ui, panel| match panel {
                0 => self.layer_controls(ui),
                1 => self.action_controls(ui, saved),
                _ => self.advanced_controls(ui, saved),
            },
        );
    }

    fn layer_controls(&mut self, ui: &mut Ui) {
        theme::title(ui, "Layer", |_| {});
        let layers = [(Layer::Base, "Base"), (Layer::Fn, "While holding Fn")];
        theme::segments(ui, &mut self.layer, &layers);
        theme::note(
            ui,
            "Experimental: media and browser keys, and pair choices other than the last or deeper key.",
        );
    }

    fn action_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        theme::title(ui, "New action", |_| {});
        let Some(index) = self.selected else {
            theme::empty(ui, "Select a key to change what it does.");
            return;
        };
        let action = self.action(saved, index);
        let paired = matches!(action, KeyAction::Socd { .. });
        let name = keyboard_view::spoken_name(&key(index));
        let mut wanted = action;
        ui.add_enabled_ui(!action.locked() && !paired, |ui| {
            let factory = KeyAction::factory(&key(index));
            let label = ui
                .horizontal(|ui| {
                    let label = theme::label_cell(ui, format!("{name} acts as"), 120.0);
                    if self.layer == Layer::Base
                        && ui
                            .add_enabled(action != factory, Button::new("Reset key"))
                            .clicked()
                    {
                        wanted = factory;
                    }
                    label
                })
                .inner;
            ComboBox::from_id_salt("action")
                .selected_text(describe(action))
                .width(ui.available_width())
                .height(320.0)
                .show_ui(ui, |ui| {
                    for choice in KeyAction::choices() {
                        ui.selectable_value(&mut wanted, choice, describe(choice));
                    }
                })
                .response
                .labelled_by(label);
        });
        if wanted != action {
            self.remap(saved, index, wanted);
        }
        if let (KeyAction::Dks(number), true) = (wanted, wanted == action) {
            self.depth_controls(ui, saved, index, number);
        }
        if action.locked() {
            theme::note(
                ui,
                "This is one of the keyboard's own functions, so it stays as it is.",
            );
        }
    }

    fn dks(&self, saved: &Snapshot, number: u8) -> Dks {
        let edited = self.draft.dks().get(&number).copied();
        edited.unwrap_or(saved.dks[usize::from(number)])
    }

    /// A record that no key uses, on the keyboard or in the draft.
    fn free_dks(&self, saved: &Snapshot) -> Option<u8> {
        let on_base = (0..saved.base.len()).map(|i| self.draft.action(Layer::Base, &saved.base, i));
        let used: Vec<KeyAction> = on_base
            .chain(saved.base.iter().copied())
            .chain(saved.fn_layer.iter().copied())
            .collect();
        (0..saved.dks.len() as u8).find(|number| !used.contains(&KeyAction::Dks(*number)))
    }

    fn depth_controls(&mut self, ui: &mut Ui, saved: &Snapshot, index: usize, number: u8) {
        let mut dks = self.dks(saved, number);
        let (press, bottom) = dks.depths();
        let (min, max) = (*Dks::DEPTH.start(), *Dks::DEPTH.end());
        let mut row = |name: &str, tenths: u8, from: u8, to: u8| {
            let mut mm = f32::from(tenths) / 10.0;
            let range = [from, to].map(|limit| f32::from(limit) / 10.0);
            ui.horizontal(|ui| {
                let label = theme::field_label(ui, name);
                slider(ui, label, &mut mm, range, 0.1, " mm").then(|| (mm * 10.0).round() as u8)
            })
            .inner
        };
        // The bottom point stays below the press point.
        let new_press = row("Press at", press, min, bottom.saturating_sub(1).max(min));
        let new_bottom = row("Bottom at", bottom, (press + 1).min(max), max);
        if new_press.or(new_bottom).is_some() {
            dks.set_depths(new_press.unwrap_or(press), new_bottom.unwrap_or(bottom));
            self.draft.set_dks(saved, index, number, dks);
        }
    }

    fn advanced_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        theme::title(ui, "Advanced", |ui| {
            let kinds = [
                (Advanced::Pair, "Pair"),
                (Advanced::HoldTap, "Hold/Tap"),
                (Advanced::Toggle, "Toggle"),
                (Advanced::Dks, "DKS"),
                (Advanced::Macro, "Macro"),
            ];
            theme::segments(ui, &mut self.advanced, &kinds);
        });
        let Some(index) = self.selected else {
            theme::empty(ui, self.advanced.about());
            return;
        };
        if self.layer != Layer::Base {
            theme::note(ui, "Advanced keys are set on the Base layer.");
            return;
        }
        let action = self.action(saved, index);
        match (self.advanced, action) {
            (Advanced::Macro, _) => self.macro_controls(ui, saved, index),
            (Advanced::Pair, _) => self.pair_controls(ui, saved, index),
            (Advanced::HoldTap, KeyAction::HoldTap { hold, tap, delay }) => {
                self.hold_tap_controls(ui, saved, index, [hold, tap, delay]);
            }
            (Advanced::Toggle, KeyAction::Toggle(usage)) => {
                ui.horizontal(|ui| {
                    theme::field_label(ui, "Repeats");
                    let width = ui.available_width();
                    let current = KeyAction::Key(usage);
                    if let Some(KeyAction::Key(usage)) =
                        key_choice(ui, "Key to repeat", current, width, false)
                    {
                        self.set(saved, index, KeyAction::Toggle(usage));
                    }
                });
                theme::note(ui, "Press once to start, and again to stop.");
            }
            (Advanced::Dks, KeyAction::Dks(number)) => self.dks_controls(ui, saved, index, number),
            (kind, _) => self.start_controls(ui, saved, index, kind),
        }
    }

    /// Turns a normal key into an advanced one that first acts much like before.
    fn start_controls(&mut self, ui: &mut Ui, saved: &Snapshot, index: usize, kind: Advanced) {
        let (what, about) = match kind {
            Advanced::HoldTap => (
                "Hold/Tap",
                "One key when you tap it, another when you hold it.",
            ),
            Advanced::Toggle => ("Toggle", "Press once to repeat a key, and again to stop."),
            _ => (
                "DKS",
                "Dynamic Key Stroke: up to 4 keys, sent at different depths on the way down and up.",
            ),
        };
        theme::note(ui, about);
        let Some(usage) = self.pairable(saved, index) else {
            theme::note(
                ui,
                "Only a key that still does what is printed on it can be changed. Use Reset key first.",
            );
            return;
        };
        let name = keyboard_view::spoken_name(&key(index));
        if !ui.button(format!("Use {what} on {name}")).clicked() {
            return;
        }
        match kind {
            Advanced::HoldTap => {
                let action = KeyAction::HoldTap {
                    hold: LEFT_SHIFT,
                    tap: usage,
                    delay: FIRST_DELAY,
                };
                self.set(saved, index, action);
            }
            Advanced::Toggle => self.set(saved, index, KeyAction::Toggle(usage)),
            _ => {
                if let Some(number) = self.free_dks(saved) {
                    self.draft.set_dks(saved, index, number, Dks::plain(usage));
                }
            }
        }
    }

    fn hold_tap_controls(
        &mut self,
        ui: &mut Ui,
        saved: &Snapshot,
        index: usize,
        [mut hold, mut tap, mut delay]: [u8; 3],
    ) {
        for (label, name, usage) in [
            ("Hold", "Key when held", &mut hold),
            ("Tap", "Key when tapped", &mut tap),
        ] {
            ui.horizontal(|ui| {
                theme::field_label(ui, label);
                let width = ui.available_width();
                let current = KeyAction::Key(*usage);
                if let Some(KeyAction::Key(new)) = key_choice(ui, name, current, width, false) {
                    *usage = new;
                }
            });
        }
        ui.horizontal(|ui| {
            let label = theme::field_label(ui, "Hold after");
            let mut ms = f32::from(delay) * 10.0;
            if slider(ui, label, &mut ms, [100.0, 1000.0], 10.0, " ms") {
                delay = (ms / 10.0).round() as u8;
            }
        });
        self.set(saved, index, KeyAction::HoldTap { hold, tap, delay });
    }

    /// One row for each key, one column for each point of the stroke.
    fn dks_controls(&mut self, ui: &mut Ui, saved: &Snapshot, index: usize, number: u8) {
        let before = self.dks(saved, number);
        let mut dks = before;
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.spacing_mut().interact_size.y = 28.0;
        ui.spacing_mut().button_padding.y = 2.0;
        let gap = ui.spacing().item_spacing.x;
        let cell = (ui.available_width() - DKS_KEY_WIDTH) / 4.0 - gap;
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 16.0;
            ui.horizontal(|ui| {
                ui.add_space(DKS_KEY_WIDTH + gap);
                for point in DksPoint::ALL {
                    let (area, _) = ui.allocate_exact_size(vec2(cell, 16.0), egui::Sense::hover());
                    let text = egui::RichText::new(point_name(point)).small();
                    ui.put(area, egui::Label::new(text.color(theme::MUTED)));
                }
            });
        });
        for slot in 0..DKS_KEYS {
            ui.horizontal(|ui| {
                let name = format!("DKS key {}", slot + 1);
                match key_choice(ui, &name, dks.key(slot), DKS_KEY_WIDTH, true) {
                    Some(KeyAction::Key(usage)) => dks.set_key(slot, Some(usage)),
                    Some(_) => {
                        dks.set_key(slot, None);
                        for point in DksPoint::ALL {
                            dks.set_step(slot, point, DksStep::Off);
                        }
                    }
                    None => {}
                }
                let has_key = dks.key(slot) != KeyAction::Unset;
                for point in DksPoint::ALL {
                    let step = dks.step(slot, point);
                    let (text, next) = match step {
                        DksStep::Off => ("Off", DksStep::Tap),
                        // Nothing follows the last point, so it has no hold.
                        DksStep::Tap if point == DksPoint::Reset => ("Tap", DksStep::Off),
                        DksStep::Tap => ("Tap", DksStep::Hold),
                        DksStep::Hold => ("Hold", DksStep::Off),
                    };
                    let button = Button::selectable(step != DksStep::Off, text)
                        .frame_when_inactive(true)
                        .min_size(vec2(cell, 28.0));
                    let button = ui.add_enabled(has_key, button);
                    let spoken = format!("{name}, {}: {text}", point_name(point));
                    button.widget_info(|| WidgetInfo::labeled(Role::Button, has_key, &spoken));
                    if button.clicked() {
                        dks.set_step(slot, point, next);
                    }
                }
            });
        }
        if dks != before {
            self.draft.set_dks(saved, index, number, dks);
        }
    }

    /// A shortcut, or a recording whose steps can be changed.
    fn macro_controls(&mut self, ui: &mut Ui, saved: &Snapshot, index: usize) {
        let action = self.action(saved, index);
        if action.locked() || matches!(action, KeyAction::Socd { .. }) {
            theme::note(ui, "This key cannot play a macro.");
            return;
        }
        let slot = match action {
            KeyAction::Macro(slot) if usize::from(slot) < saved.macros.len() => Some(slot),
            _ => self.draft.free_slot(saved),
        };
        let Some(slot) = slot else {
            theme::note(ui, "This app cannot read the macros on this keyboard.");
            return;
        };
        let room = self.draft.macro_room(saved, slot);
        self.record(ui, saved, index, slot);
        let recording = self.recorder.is_some();
        let before = match action {
            KeyAction::Macro(_) => self.draft.macro_in(saved, slot),
            _ => Macro::default(),
        };
        let mut steps = before.clone();

        ui.add_enabled_ui(!recording, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (on, (_, name)) in self.shortcut.modifiers.iter_mut().zip(MODIFIERS) {
                    ui.checkbox(on, name);
                }
                let current = KeyAction::Key(self.shortcut.usage);
                if let Some(KeyAction::Key(usage)) =
                    key_choice(ui, "Key of the shortcut", current, 80.0, false)
                {
                    self.shortcut.usage = usage;
                }
                let held = self.shortcut.modifiers.iter().zip(MODIFIERS);
                let held = held.filter(|(on, _)| **on).map(|(_, (usage, _))| usage);
                let usages: Vec<u8> = held.chain([self.shortcut.usage]).collect();
                let fits = 2 * usages.len() <= room;
                let button = ui.add_enabled(fits, Button::new("Use"));
                if button
                    .on_hover_text("Makes this shortcut the macro.")
                    .clicked()
                {
                    steps = Macro::shortcut(&usages, SHORTCUT_DELAY);
                }
            });
        });
        ui.horizontal(|ui| {
            if let Some((_, recorder)) = &self.recorder {
                let text = format!("{} of {room} steps", recorder.steps());
                if ui.button("Stop recording").clicked() {
                    steps = self.finish_recording();
                }
                ui.label(text);
                return;
            }
            let record = ui.add_enabled(room >= 2, Button::new("Record"));
            if record.clicked() {
                let held = (self.pressed.0)();
                self.recorder = Some((index, Recorder::new(held, room, Instant::now())));
            }
            if !steps.steps.is_empty() {
                let mut all = steps.steps[0].delay();
                let label = ui.label("All delays");
                if delay_field(ui, &mut all).labelled_by(label.id).changed() {
                    steps.steps.iter_mut().for_each(|step| step.set_delay(all));
                }
            }
            theme::note(ui, format!("{} of {room} steps", steps.steps.len()));
        });
        if recording {
            theme::note(
                ui,
                "Press the keys now. It stops when this window is no longer in front.",
            );
        } else if steps.steps.is_empty() {
            theme::note(
                ui,
                "Plays once for each press. Some games do not allow macros.",
            );
        } else {
            step_list(ui, &mut steps);
        }
        if steps != before {
            if steps.steps.is_empty() {
                let factory = KeyAction::factory(&key(index));
                self.set(saved, index, factory);
            } else {
                self.draft.set_macro(saved, index, slot, steps);
            }
        }
    }

    fn finish_recording(&mut self) -> Macro {
        let recorder = self.recorder.take();
        recorder.map_or_else(Macro::default, |(_, recorder)| recorder.finish())
    }

    /// Follows the keys while a macro is recorded.
    fn record(&mut self, ui: &Ui, saved: &Snapshot, index: usize, slot: u8) {
        let Some((of, recorder)) = &mut self.recorder else {
            return;
        };
        if *of != index {
            self.recorder = None;
            return;
        }
        let room = recorder.update((self.pressed.0)(), Instant::now());
        ui.ctx().request_repaint();
        if !room || !ui.input(|input| input.focused) {
            let recorded = self.finish_recording();
            if !recorded.steps.is_empty() {
                self.draft.set_macro(saved, index, slot, recorded);
            }
        }
    }

    fn pair_controls(&mut self, ui: &mut Ui, saved: &Snapshot, index: usize) {
        let action = self.action(saved, index);
        let partner = self.partner(saved, index);
        let paired = matches!(action, KeyAction::Socd { .. });
        if !paired && self.pairable(saved, index).is_none() {
            theme::note(
                ui,
                "Only a key that still does what is printed on it can be paired.",
            );
            return;
        }
        let name = |index| keyboard_view::spoken_name(&key(index));
        let mut wanted = partner;
        ui.horizontal(|ui| {
            let label = theme::label_cell(ui, "Pair with", PAIR_LABEL_WIDTH);
            ComboBox::from_id_salt("partner")
                .selected_text(partner.map_or("No pair".into(), name))
                .width(ui.available_width())
                .height(320.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut wanted, None, "No pair");
                    for key in keys() {
                        let free = self.pairable(saved, key.index).is_some();
                        if key.index != index && (free || partner == Some(key.index)) {
                            ui.selectable_value(&mut wanted, Some(key.index), name(key.index));
                        }
                    }
                })
                .response
                .labelled_by(label);
        });
        let mut mode = SocdMode::Last;
        if let KeyAction::Socd {
            mode: current,
            first,
            second,
        } = action
        {
            mode = current;
            ui.horizontal(|ui| {
                let label = theme::label_cell(ui, "When both are held", PAIR_LABEL_WIDTH);
                ComboBox::from_id_salt("mode")
                    .selected_text(mode_name(mode, first, second))
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for choice in SocdMode::ALL {
                            let name = mode_name(choice, first, second);
                            ui.selectable_value(&mut mode, choice, name);
                        }
                    })
                    .response
                    .labelled_by(label);
            });
            if mode != current {
                let changed = KeyAction::Socd {
                    mode,
                    first,
                    second,
                };
                for half in partner.into_iter().chain([index]) {
                    self.set(saved, half, changed);
                }
            }
        }
        if wanted != partner {
            self.unpair(saved, index);
            if let Some(other) = wanted {
                self.pair(saved, index, other, mode);
            }
        }
        theme::note(ui, "Some games, such as CS2, do not allow SOCD.");
    }
}
