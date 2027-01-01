//! Checks the drawn layout against tables read from the real keyboard.

use protocol::{Key, LAYOUT_SIZE, RECORDS, keys};
use std::collections::BTreeMap;

fn captured(name: &str) -> Vec<u8> {
    let json: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/full-backup.json")).unwrap();
    let hex = json[name].as_str().unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// USB HID keyboard usage names, from the USB HID Usage Tables.
fn usage_name(usage: u8) -> String {
    let named = match usage {
        0x04..=0x1D => return ((b'A' + usage - 0x04) as char).to_string(),
        0x1E..=0x26 => return (usage - 0x1D).to_string(),
        0x27 => "0",
        0x28 => "Enter",
        0x29 => "Esc",
        0x2A => "Backspace",
        0x2B => "Tab",
        0x2C => "Space",
        0x2D => "-",
        0x2E => "=",
        0x2F => "[",
        0x30 => "]",
        0x31 => "\\",
        0x33 => ";",
        0x34 => "'",
        0x35 => "`",
        0x36 => ",",
        0x37 => ".",
        0x38 => "/",
        0x39 => "Caps",
        0x4B => "PgUp",
        0x4C => "Del",
        0x4D => "End",
        0x4E => "PgDn",
        0x4F => "Right",
        0x50 => "Left",
        0x51 => "Down",
        0x52 => "Up",
        0xAF => "Fn", // Vendor value, not in the USB tables.
        0xE0 => "Ctrl",
        0xE1 => "Shift",
        0xE2 => "Alt",
        0xE3 => "Win",
        0xE4 => "Right Ctrl",
        0xE5 => "Right Shift",
        other => panic!("unexpected usage {other:#x}"),
    };
    named.to_string()
}

#[test]
fn layout_has_exactly_the_keys_the_keyboard_reports() {
    let actuation = captured("actuation");
    let present: Vec<usize> = (0..RECORDS)
        .filter(|i| actuation[i * 8..i * 8 + 8] != [0; 8])
        .collect();
    let mut drawn: Vec<usize> = keys().map(|key| key.index).collect();
    drawn.sort();
    assert_eq!(drawn.len(), 80);
    assert_eq!(drawn, present);
}

#[test]
fn labels_match_the_stored_keymap() {
    let keymap = captured("keymap");
    let by_index: BTreeMap<usize, Key> = keys().map(|key| (key.index, key)).collect();
    let mut checked = 0;
    for (index, key) in by_index {
        let record = &keymap[index * 4..index * 4 + 4];
        if record == [0; 4] {
            // The keyboard stores no base binding for the function row.
            assert_eq!(key.label, format!("F{index}"));
            continue;
        }
        assert_eq!((record[0], record[1], record[3]), (2, 0, 0));
        assert_eq!(key.label, usage_name(record[2]), "index {index}");
        checked += 1;
    }
    assert_eq!(checked, 68);
}

#[test]
fn red_keys_match_a_photo_of_the_keyboard() {
    let colors = captured("per_key");
    let red: Vec<&str> = keys()
        .filter(|key| protocol::led_color(&colors, key.index) == Some([255, 0, 0]))
        .map(|key| key.label)
        .collect();
    let photo = [
        "8", "9", "-", "=", "U", "I", "O", "P", "[", "]", "K", "L", ";", "'", ",", ".", "/", "Fn",
    ];
    assert_eq!(red, photo);
}

#[test]
fn keys_do_not_overlap_and_stay_inside_the_case() {
    let all: Vec<Key> = keys().collect();
    for (i, a) in all.iter().enumerate() {
        assert!(a.x + a.width <= LAYOUT_SIZE.0 && a.y + 1.0 <= LAYOUT_SIZE.1);
        for b in &all[i + 1..] {
            let apart = a.x + a.width <= b.x
                || b.x + b.width <= a.x
                || a.y + 1.0 <= b.y
                || b.y + 1.0 <= a.y;
            assert!(apart, "{a:?} overlaps {b:?}");
        }
    }
}
