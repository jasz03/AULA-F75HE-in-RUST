//! Actuation, Rapid Trigger, dead zones, polling rate and Stability Mode.

use crate::{
    draft::TriggerDraft,
    keyboard_view::{self, Look, Touch},
    theme,
    worker::Snapshot,
};
use eframe::egui::{self, ComboBox, Id, Response, Slider, Ui};
use protocol::{Actuation, DeadZones, Performance, keys};
use std::collections::BTreeSet;

/// Press and release distance given to a key when Rapid Trigger is turned on.
const FIRST_RAPID: u16 = 30;

#[derive(Default)]
pub struct TriggersScreen {
    pub draft: TriggerDraft,
    selected: BTreeSet<usize>,
    /// The press and release distances move together.
    same: bool,
    /// The right panel shows the performance settings, not the dead zones.
    show_performance: bool,
}

/// A slider in millimetres over a value in 0.01 mm, as wide as the space allows.
fn distance(ui: &mut Ui, label: Id, value: &mut u16, min: u16, max: u16) -> Response {
    let mut mm = f32::from(*value) / 100.0;
    ui.spacing_mut().slider_width = ui.available_width() - 88.0;
    let range = f32::from(min) / 100.0..=f32::from(max) / 100.0;
    let slider = Slider::new(&mut mm, range)
        .step_by(0.01)
        .fixed_decimals(2)
        .suffix(" mm");
    let response = ui.add(slider).labelled_by(label);
    if response.changed() {
        *value = (mm * 100.0).round() as u16;
    }
    response
}

fn switch_name(axis: u8) -> String {
    let known = Actuation::SWITCHES
        .iter()
        .find(|(number, _)| *number == axis);
    known.map_or(format!("Unknown switch {axis}"), |(_, name)| (*name).into())
}

impl TriggersScreen {
    pub fn revert(&mut self) {
        self.draft = TriggerDraft::default();
    }

    fn select(&mut self, labels: &[&str]) {
        self.selected = keys()
            .filter(|key| labels.contains(&key.label))
            .map(|key| key.index)
            .collect();
    }

    /// Changes every selected key in the draft.
    pub fn edit_selected(&mut self, saved: &Snapshot, edit: impl Fn(&mut Actuation)) {
        for &index in &self.selected {
            let mut key = self.draft.key(&saved.actuation, index);
            edit(&mut key);
            self.draft.set_key(&saved.actuation, index, key);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, saved: &Snapshot, keyboard_height: f32) {
        ui.allocate_ui(egui::vec2(ui.available_width(), keyboard_height), |ui| {
            let caption = |index| {
                let key = self.draft.key(&saved.actuation, index);
                let mm = f32::from(key.trigger) / 100.0;
                if key.rapid_trigger() {
                    format!("{mm:.2} RT")
                } else {
                    format!("{mm:.2}")
                }
            };
            let look = Look {
                caption: Some(&caption),
                selected: Some(&|index| self.selected.contains(&index)),
                changed: Some(&|index| self.draft.keys().contains_key(&index)),
                touchable: true,
                ..Look::default()
            };
            match keyboard_view::show(ui, &look) {
                Some(Touch::Click(index)) => {
                    if !self.selected.remove(&index) {
                        self.selected.insert(index);
                    }
                }
                Some(Touch::Drag(index)) => {
                    self.selected.insert(index);
                }
                Some(Touch::RightClick(_)) | None => {}
            }
        });
        ui.add_space(2.0 * theme::GRID);
        theme::deck(
            ui,
            theme::DECK_HEIGHT,
            &[0.36, 0.36, 0.28],
            |ui, panel| match panel {
                0 => self.selection_controls(ui, saved),
                1 => self.key_controls(ui, saved),
                _ => {
                    ui.horizontal(|ui| {
                        let show = &mut self.show_performance;
                        ui.selectable_value(show, false, "Dead zones");
                        ui.selectable_value(show, true, "Performance");
                    });
                    if self.show_performance {
                        self.performance_controls(ui, saved);
                    } else {
                        self.dead_zone_controls(ui, saved);
                    }
                }
            },
        );
    }

    fn selection_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        theme::heading(ui, "Selection");
        ui.horizontal(|ui| {
            if ui.button("Select all").clicked() {
                self.selected = keys().map(|key| key.index).collect();
            }
            if ui.button("Select WASD").clicked() {
                self.select(&["W", "A", "S", "D"]);
            }
            if ui.button("Clear selection").clicked() {
                self.selected.clear();
            }
        });
        let text = match self.selected.len() {
            0 => "Click or drag over keys to select them.".to_owned(),
            1 => "1 key selected.".into(),
            count => format!("{count} keys selected."),
        };
        theme::note(ui, text);
        let Some(&first) = self.selected.first() else {
            return;
        };
        let axis = self.draft.key(&saved.actuation, first).axis;
        let mut chosen = None;
        let label = ui.label("Fitted switch").id;
        ComboBox::from_id_salt("switch")
            .selected_text(switch_name(axis))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (number, name) in Actuation::SWITCHES {
                    if ui.selectable_label(number == axis, name).clicked() {
                        chosen = Some(number);
                    }
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text(
                "Choose the switch that is really in these keys. A wrong one makes them \
                 measure their travel wrongly.",
            );
        if let Some(number) = chosen {
            self.edit_selected(saved, |key| key.axis = number);
        }
    }

    fn key_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        let values: Vec<Actuation> = self
            .selected
            .iter()
            .map(|&i| self.draft.key(&saved.actuation, i))
            .collect();
        ui.scope(|ui| {
            // No taller than the headings of the other panels.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal(|ui| {
                theme::heading(ui, "Key travel");
                if values.windows(2).any(|pair| pair[0] != pair[1]) {
                    theme::note(ui, "Selected keys differ.");
                }
            });
        });
        // With nothing selected the controls still show, switched off.
        let first = values.first().copied().unwrap_or(saved.actuation[0]);
        let (min, max) = (*Actuation::RANGE.start(), *Actuation::RANGE.end());
        if values.is_empty() {
            ui.disable();
        }
        let row = |ui: &mut Ui, name: &str, value: &mut u16| {
            ui.horizontal(|ui| {
                let label = theme::field_label(ui, name);
                distance(ui, label, value, min, max).changed()
            })
            .inner
        };
        let mut wanted = first;
        if row(ui, "Actuation", &mut wanted.trigger) {
            self.edit_selected(saved, |key| key.trigger = wanted.trigger);
        }
        let mut rapid = first.rapid_trigger();
        let toggled = ui
            .horizontal(|ui| {
                let toggled = ui.checkbox(&mut rapid, "Rapid Trigger").changed();
                if rapid && !toggled {
                    let same = ui.checkbox(&mut self.same, "Same press and release");
                    if same.changed() && self.same {
                        self.edit_selected(saved, |key| key.release = key.press);
                    }
                }
                toggled
            })
            .inner;
        if toggled {
            let distance = if rapid { FIRST_RAPID } else { 0 };
            self.edit_selected(saved, |key| (key.press, key.release) = (distance, distance));
        } else if rapid {
            let press = row(ui, "Press", &mut wanted.press);
            let release = row(ui, "Release", &mut wanted.release);
            if self.same && (press || release) {
                let both = if press { wanted.press } else { wanted.release };
                self.edit_selected(saved, |key| (key.press, key.release) = (both, both));
            } else if press || release {
                self.edit_selected(saved, |key| {
                    // A key without Rapid Trigger needs both distances at once.
                    if press || !key.rapid_trigger() {
                        key.press = wanted.press;
                    }
                    if release || key.release == 0 {
                        key.release = wanted.release;
                    }
                });
            }
        }
    }

    fn dead_zone_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        let mut zones = self.draft.dead_zones(saved.dead_zones);
        let max = DeadZones::MAX.into();
        for (name, zone) in [
            ("Top dead zone", &mut zones.top),
            ("Bottom dead zone", &mut zones.bottom),
        ] {
            let label = ui.label(name).id;
            let mut value = u16::from(*zone);
            if distance(ui, label, &mut value, 0, max).changed() {
                *zone = value as u8;
            }
        }
        self.draft.set_dead_zones(saved.dead_zones, zones);
    }

    fn performance_controls(&mut self, ui: &mut Ui, saved: &Snapshot) {
        let mut wanted = self.draft.performance(saved.performance);
        let label = ui.label("Polling rate").id;
        let rate = Performance::RATES.get(usize::from(wanted.rate));
        ComboBox::from_id_salt("rate")
            .selected_text(*rate.unwrap_or(&"Unknown"))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (number, name) in (0..).zip(Performance::RATES) {
                    ui.selectable_value(&mut wanted.rate, number, name);
                }
            })
            .response
            .labelled_by(label);
        ui.checkbox(&mut wanted.stability, "Stability Mode");
        theme::note(ui, "Experimental: rates other than 1, 4 and 8 kHz.");
        self.draft.set_performance(saved.performance, wanted);
    }
}
