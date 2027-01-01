//! Remapping on both layers, and SOCD pairs.

use crate::{
    draft::{KeysDraft, Layer},
    keyboard_view::{self, Look, Touch},
    theme,
    worker::Snapshot,
};
use eframe::egui::{self, Button, ComboBox, Ui};
use protocol::{Key, KeyAction, SocdMode, keys};

#[derive(Default)]
pub struct KeysScreen {
    pub draft: KeysDraft,
    layer: Layer,
    selected: Option<usize>,
}

fn key(index: usize) -> Key {
    keys()
        .find(|key| key.index == index)
        .expect("only real keys can be selected")
}

fn describe(action: KeyAction) -> &'static str {
    match action {
        KeyAction::Unset => "Keyboard default",
        KeyAction::Socd { .. } => "SOCD pair",
        KeyAction::Other(_) => "Built-in function",
        named => named.name().unwrap_or("Unknown key"),
    }
}

/// Text on a cap: only what the printed legend does not already say.
fn caption(key: &Key, action: KeyAction) -> String {
    let text = match action {
        KeyAction::Unset => "",
        KeyAction::Socd { .. } => "SOCD",
        KeyAction::Other(_) => "Built-in",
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
    }
}

impl KeysScreen {
    pub fn revert(&mut self) {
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
            }
        });
        ui.add_space(2.0 * theme::GRID);
        theme::deck(
            ui,
            theme::DECK_HEIGHT,
            &[1.0, 1.0, 1.0],
            |ui, panel| match panel {
                0 => self.layer_controls(ui),
                1 => self.action_controls(ui, saved),
                _ => self.socd_controls(ui, saved),
            },
        );
    }

    fn layer_controls(&mut self, ui: &mut Ui) {
        theme::heading(ui, "Layer");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.layer, Layer::Base, "Base");
            ui.selectable_value(&mut self.layer, Layer::Fn, "While holding Fn");
        });
        theme::note(ui, "Click a key to change what it does.");
        theme::note(
            ui,
            "Experimental: media keys, and SOCD choices other than the last key.",
        );
    }

    fn action_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        theme::heading(ui, "New action");
        let Some(index) = self.selected else {
            theme::note(ui, "No key selected.");
            return;
        };
        let action = self.action(saved, index);
        let paired = matches!(action, KeyAction::Socd { .. });
        let name = keyboard_view::spoken_name(&key(index));
        let label = ui.label(format!("{name} acts as")).id;
        let mut wanted = action;
        ui.add_enabled_ui(!action.locked() && !paired, |ui| {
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
            let factory = KeyAction::factory(&key(index));
            if self.layer == Layer::Base
                && ui
                    .add_enabled(action != factory, Button::new("Reset key"))
                    .clicked()
            {
                wanted = factory;
            }
        });
        if wanted != action {
            self.remap(saved, index, wanted);
        }
        if action.locked() {
            theme::note(
                ui,
                "This is one of the keyboard's own functions, so it stays as it is.",
            );
        }
    }

    fn socd_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        theme::heading(ui, "SOCD");
        let Some(index) = self.selected else {
            theme::note(ui, "No key selected.");
            return;
        };
        if self.layer != Layer::Base {
            theme::note(ui, "SOCD pairs are set on the Base layer.");
            return;
        }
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
        let label = ui.label("SOCD pair with").id;
        let name = |index| keyboard_view::spoken_name(&key(index));
        let mut wanted = partner;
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
        let mut mode = SocdMode::Last;
        if let KeyAction::Socd {
            mode: current,
            first,
            second,
        } = action
        {
            mode = current;
            let label = ui.label("When both are held").id;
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
