//! Edits that have not been applied yet.

use crate::worker::Snapshot;
use protocol::{Actuation, DeadZones, Dks, KeyAction, Lighting, Rgb};
use std::collections::BTreeMap;

/// Color of a built-in effect. The keyboard never reports it, so the app can only
/// know what it sent itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectColor {
    Multicolor,
    One(Rgb),
}

/// Holds only what differs from the keyboard, so applying it touches nothing else
/// and a refresh from the keyboard never overwrites it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    mode: Option<u8>,
    brightness: Option<u8>,
    speed: Option<u8>,
    pub effect_color: Option<EffectColor>,
    keys: BTreeMap<usize, Rgb>,
}

impl Draft {
    pub fn changes_effect(&self) -> bool {
        self.mode.is_some()
            || self.brightness.is_some()
            || self.speed.is_some()
            || self.effect_color.is_some()
    }

    pub fn keys(&self) -> &BTreeMap<usize, Rgb> {
        &self.keys
    }

    /// `saved` with this draft's effect settings on top.
    pub fn lighting(&self, saved: &Lighting) -> Lighting {
        let (color, color_mode) = match self.effect_color {
            None => (saved.color, saved.color_mode),
            Some(EffectColor::Multicolor) => ([255; 3], 1),
            Some(EffectColor::One(color)) => (color, 0),
        };
        Lighting {
            color,
            color_mode,
            mode: self.mode.unwrap_or(saved.mode),
            brightness: self.brightness.unwrap_or(saved.brightness),
            speed: self.speed.unwrap_or(saved.speed),
            ..saved.clone()
        }
    }

    /// Records where the mode, brightness and speed in `wanted` differ from `saved`.
    pub fn set_lighting(&mut self, saved: &Lighting, wanted: &Lighting) {
        let changed = |new: u8, old: u8| (new != old).then_some(new);
        self.mode = changed(wanted.mode, saved.mode);
        self.brightness = changed(wanted.brightness, saved.brightness);
        self.speed = changed(wanted.speed, saved.speed);
    }

    pub fn color(&self, saved: &[Rgb], index: usize) -> Rgb {
        self.keys.get(&index).copied().unwrap_or(saved[index])
    }

    pub fn set_color(&mut self, saved: &[Rgb], index: usize, color: Rgb) {
        if saved[index] == color {
            self.keys.remove(&index);
        } else {
            self.keys.insert(index, color);
        }
    }

    /// "the effect and 3 keys", or `None` if nothing changed.
    pub fn summary(&self) -> Option<String> {
        summary("the effect", self.changes_effect(), self.keys.len())
    }
}

fn summary(other: &str, other_changed: bool, keys: usize) -> Option<String> {
    let keys = match keys {
        0 => None,
        1 => Some("1 key".to_owned()),
        count => Some(format!("{count} keys")),
    };
    match (other_changed, keys) {
        (true, Some(keys)) => Some(format!("{other} and {keys}")),
        (true, None) => Some(other.into()),
        (false, keys) => keys,
    }
}

/// Trigger edits. Like [`Draft`], it holds only what differs from the keyboard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriggerDraft {
    keys: BTreeMap<usize, Actuation>,
    dead_zones: Option<DeadZones>,
}

impl TriggerDraft {
    pub fn keys(&self) -> &BTreeMap<usize, Actuation> {
        &self.keys
    }

    pub fn key(&self, saved: &[Actuation], index: usize) -> Actuation {
        self.keys.get(&index).copied().unwrap_or(saved[index])
    }

    pub fn set_key(&mut self, saved: &[Actuation], index: usize, key: Actuation) {
        if saved[index] == key {
            self.keys.remove(&index);
        } else {
            self.keys.insert(index, key);
        }
    }

    pub fn changes_dead_zones(&self) -> bool {
        self.dead_zones.is_some()
    }

    pub fn dead_zones(&self, saved: DeadZones) -> DeadZones {
        self.dead_zones.unwrap_or(saved)
    }

    pub fn set_dead_zones(&mut self, saved: DeadZones, wanted: DeadZones) {
        self.dead_zones = (wanted != saved).then_some(wanted);
    }

    pub fn summary(&self) -> Option<String> {
        summary("the dead zones", self.changes_dead_zones(), self.keys.len())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    #[default]
    Base,
    Fn,
}

/// Key edits on both layers, holding only what differs from the keyboard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeysDraft {
    keys: BTreeMap<(Layer, usize), KeyAction>,
    dks: BTreeMap<u8, Dks>,
}

impl KeysDraft {
    pub fn on(&self, layer: Layer) -> impl Iterator<Item = (usize, KeyAction)> {
        let keys = self.keys.iter().filter(move |((l, _), _)| *l == layer);
        keys.map(|((_, index), action)| (*index, *action))
    }

    pub fn changes(&self, layer: Layer, index: usize) -> bool {
        self.keys.contains_key(&(layer, index))
    }

    pub fn action(&self, layer: Layer, saved: &[KeyAction], index: usize) -> KeyAction {
        self.keys
            .get(&(layer, index))
            .copied()
            .unwrap_or(saved[index])
    }

    pub fn set(&mut self, layer: Layer, saved: &[KeyAction], index: usize, action: KeyAction) {
        if let KeyAction::Dks(record) = self.action(layer, saved, index) {
            self.dks.remove(&record);
        }
        if saved[index] == action {
            self.keys.remove(&(layer, index));
        } else {
            self.keys.insert((layer, index), action);
        }
    }

    /// Changed DKS records by their number.
    pub fn dks(&self) -> &BTreeMap<u8, Dks> {
        &self.dks
    }

    /// Gives a key of the base layer the DKS record `number` with these contents.
    pub fn set_dks(&mut self, saved: &Snapshot, index: usize, number: u8, dks: Dks) {
        let action = KeyAction::Dks(number);
        self.set(Layer::Base, &saved.base, index, action);
        if saved.dks[usize::from(number)] != dks {
            self.dks.insert(number, dks);
            // The key counts as changed even if only its record is.
            self.keys.insert((Layer::Base, index), action);
        }
    }

    pub fn summary(&self) -> Option<String> {
        summary("", false, self.keys.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: Lighting = Lighting {
        mode: 20,
        color: [255; 3],
        color2: [0; 3],
        color_mode: 1,
        brightness: 5,
        speed: 4,
        direction: 0,
    };

    #[test]
    fn undoing_an_edit_by_hand_empties_the_draft() {
        let saved = vec![[1, 1, 1]; 3];
        let mut draft = Draft::default();
        draft.set_color(&saved, 2, [9, 9, 9]);
        draft.set_lighting(
            &SAVED,
            &Lighting {
                brightness: 2,
                ..SAVED
            },
        );
        assert_eq!(draft.color(&saved, 2), [9, 9, 9]);
        assert_eq!(draft.color(&saved, 1), [1, 1, 1]);
        assert_eq!(draft.summary().unwrap(), "the effect and 1 key");

        draft.set_color(&saved, 2, [1, 1, 1]);
        draft.set_lighting(&SAVED, &SAVED);
        assert_eq!(draft, Draft::default());
        assert_eq!(draft.summary(), None);
    }

    #[test]
    fn effect_color_sets_the_color_and_its_mode() {
        let mut draft = Draft {
            effect_color: Some(EffectColor::One([1, 2, 3])),
            ..Draft::default()
        };
        assert_eq!(
            draft.lighting(&SAVED),
            Lighting {
                color: [1, 2, 3],
                color_mode: 0,
                ..SAVED
            }
        );
        assert!(draft.changes_effect());
        draft.effect_color = Some(EffectColor::Multicolor);
        assert_eq!(draft.lighting(&SAVED), SAVED);
    }

    #[test]
    fn unedited_settings_follow_the_keyboard() {
        let mut draft = Draft::default();
        draft.set_lighting(&SAVED, &Lighting { mode: 3, ..SAVED });
        let changed_by_fn_key = Lighting {
            brightness: 1,
            ..SAVED
        };
        assert_eq!(
            draft.lighting(&changed_by_fn_key),
            Lighting {
                mode: 3,
                brightness: 1,
                ..SAVED
            }
        );
    }
}
