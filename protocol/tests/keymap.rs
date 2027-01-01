use protocol::{KeyAction, SocdMode, keys};

fn table(json: &str, name: &str) -> Vec<[u8; 4]> {
    let json: serde_json::Value = serde_json::from_str(json).unwrap();
    let hex = json[name].as_str().unwrap();
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    bytes.as_chunks().0.to_vec()
}

const ORIGINAL: &str = include_str!("fixtures/full-backup.json");
/// Read after Aula Hub set Caps Lock to F12, Fn+P to Home, and a SOCD pair of A and D
/// where the last key wins.
const HUB: &str = include_str!("fixtures/hub-keys.json");

#[test]
fn factory_actions_match_the_keyboard() {
    let base = table(ORIGINAL, "keymap");
    for key in keys() {
        let action = KeyAction::parse(&base[key.index]);
        assert_eq!(action, KeyAction::factory(&key), "{}", key.label);
    }
}

#[test]
fn records_match_what_aula_hub_wrote() {
    let mut base = table(ORIGINAL, "keymap");
    let pair = KeyAction::Socd {
        mode: SocdMode::Last,
        first: 0x04,
        second: 0x07,
    };
    base[48] = KeyAction::Key(0x45).to_bytes();
    base[49] = pair.to_bytes();
    base[51] = pair.to_bytes();
    assert_eq!(base, table(HUB, "keymap"));

    let mut fn_layer = table(ORIGINAL, "fn_keymap");
    fn_layer[42] = KeyAction::Key(0x4A).to_bytes();
    assert_eq!(fn_layer, table(HUB, "fn_keymap"));
}

#[test]
fn every_record_survives_parsing() {
    for name in ["keymap", "fn_keymap"] {
        for record in table(HUB, name) {
            assert_eq!(KeyAction::parse(&record).to_bytes(), record);
        }
    }
    for record in [[11, 9, 4, 7], [2, 1, 6, 0], [13, 0, 0, 5], [255; 4]] {
        assert_eq!(KeyAction::parse(&record), KeyAction::Other(record));
        assert_eq!(KeyAction::parse(&record).to_bytes(), record);
    }
}

#[test]
fn the_fn_key_and_built_in_functions_are_locked() {
    let locked = |name| {
        let records = table(ORIGINAL, name);
        keys()
            .filter(|key| KeyAction::parse(&records[key.index]).locked())
            .map(|key| key.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(locked("keymap"), ["Fn"]);
    let fn_layer = locked("fn_keymap");
    assert!(fn_layer.contains(&"Fn") && fn_layer.contains(&"Esc") && !fn_layer.contains(&"P"));
}

#[test]
fn choices_are_named_unique_and_never_locked() {
    let mut names: Vec<_> = KeyAction::choices()
        .map(|choice| {
            assert!(!choice.locked());
            assert_eq!(KeyAction::parse(&choice.to_bytes()), choice);
            choice.name().unwrap()
        })
        .collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count);
}
