//! Expected values come from f75he-lighting-backup.json, read from the real keyboard.

use protocol::{
    Actuation, DeadZones, DeviceInfo, Lighting, OutOfRange, RECORDS, Table, led_color,
    set_led_color,
};

fn captured(name: &str) -> Vec<u8> {
    hex_field(include_str!("fixtures/original-backup.json"), name)
}

fn hex_field(json: &str, name: &str) -> Vec<u8> {
    let json: serde_json::Value = serde_json::from_str(json).unwrap();
    let hex = json[name].as_str().unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn device_info_from_the_real_keyboard() {
    let info = DeviceInfo::parse(&captured("info").try_into().unwrap());
    assert!(info.is_f75_he());
    assert_eq!(info.firmware, 155);
    assert_eq!(info.battery, Some(100));
    assert!(!info.charging);
}

#[test]
fn battery_is_unknown_when_wired_and_other_models_are_rejected() {
    let mut raw: [u8; 56] = captured("info").try_into().unwrap();
    raw[16] = 0x0A;
    raw[6] = 0x28;
    let info = DeviceInfo::parse(&raw);
    assert_eq!(info.battery, None);
    assert!(!info.is_f75_he());
}

#[test]
fn lighting_from_the_real_keyboard() {
    let light = Lighting::parse(&captured("lighting").try_into().unwrap());
    assert_eq!(
        light,
        Lighting {
            mode: 20,
            color: [255, 255, 255],
            color2: [0, 0, 0],
            color_mode: 1,
            brightness: 5,
            speed: 4,
            direction: 0,
        }
    );
}

#[test]
fn lighting_store_changes_only_its_own_fields() {
    let mut block = [0x77; 16];
    let light = Lighting {
        mode: 1,
        color: [2, 3, 4],
        color2: [5, 6, 7],
        color_mode: 1,
        brightness: 5,
        speed: 0,
        direction: 7,
    };
    light.store(&mut block).unwrap();
    assert_eq!(
        block,
        [
            1, 2, 3, 4, 0x77, 5, 6, 7, 1, 5, 0, 7, 0x77, 0x77, 0x77, 0x77
        ]
    );
}

#[test]
fn lighting_out_of_range_is_refused_and_changes_nothing() {
    let original: [u8; 16] = captured("lighting").try_into().unwrap();
    let good = Lighting::parse(&original);
    for (bad, field) in [
        (
            Lighting {
                mode: 21,
                ..good.clone()
            },
            "mode",
        ),
        (
            Lighting {
                color_mode: 2,
                ..good.clone()
            },
            "color mode",
        ),
        (
            Lighting {
                brightness: 6,
                ..good.clone()
            },
            "brightness",
        ),
        (
            Lighting {
                speed: 6,
                ..good.clone()
            },
            "speed",
        ),
        (
            Lighting {
                direction: 8,
                ..good.clone()
            },
            "direction",
        ),
    ] {
        let mut block = original;
        assert_eq!(bad.store(&mut block), Err(OutOfRange(field)));
        assert_eq!(block, original);
    }
}

#[test]
fn lighting_write_constants_are_added_and_ignored_in_readback() {
    let read = captured("lighting");
    let mut written = read.clone();
    Table::Lighting.prepare_write(&mut written);
    assert_eq!((written[4], &written[14..]), (255, &[0xAA, 0x55][..]));
    assert!(Table::Lighting.differences(&written, &read).is_empty());

    // Static red, as tested on the keyboard: it lit up red and read back as white.
    let red = [1, 0xFF, 0, 0, 0xFF, 0, 0, 0, 0, 5, 4, 0, 0, 0, 0xAA, 0x55];
    let reported = [1, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 1, 5, 4, 0, 0, 0, 0, 0];
    assert!(Table::Lighting.differences(&red, &reported).is_empty());

    written[9] = 1;
    assert_eq!(Table::Lighting.differences(&written, &read), [9]);
}

#[test]
fn other_tables_compare_every_byte() {
    let mut other = vec![0; 504];
    other[4] = 1;
    other[14] = 1;
    assert_eq!(Table::PerKeyRgb.differences(&vec![0; 504], &other), [4, 14]);
    assert_eq!(Table::PerKeyRgb.differences(&[0, 0], &[0]), [1]);
}

#[test]
fn per_key_table_from_the_real_keyboard_lights_80_keys() {
    let table = captured("per_key");
    let lit = (0..RECORDS)
        .filter(|&i| led_color(&table, i) != Some([0, 0, 0]))
        .count();
    assert_eq!(lit, 80);
    assert_eq!(led_color(&table, 0), Some([0x69, 0x11, 0xF9]));
    assert_eq!(led_color(&table, 24), Some([0xFF, 0, 0]));
    assert_eq!(led_color(&table, RECORDS), None);
}

#[test]
fn recoloring_a_key_changes_three_bytes() {
    let original = captured("per_key");
    let mut table = original.clone();
    assert!(set_led_color(&mut table, 16, [1, 2, 3]));
    assert_eq!(table[64..68], [16, 1, 2, 3]);
    assert_eq!(
        Table::PerKeyRgb.differences(&original, &table),
        [65, 66, 67]
    );
    assert!(!set_led_color(&mut table, RECORDS, [1, 2, 3]));
}

/// Tables read before and after Aula Hub set Q to 1.00 mm with Rapid Trigger press
/// 0.30 and release 0.50, and the dead zones to 0.1 (top) and 0.3 (bottom).
fn before_and_after_hub(name: &str) -> [Vec<u8>; 2] {
    [
        hex_field(include_str!("fixtures/full-backup.json"), name),
        hex_field(include_str!("fixtures/hub-q-trigger.json"), name),
    ]
}

const Q: usize = 33;

#[test]
fn actuation_matches_what_aula_hub_wrote() {
    let [mut ours, hub] = before_and_after_hub("actuation");
    let records = ours.as_chunks_mut::<8>().0;
    let old = Actuation::parse(&records[Q]);
    assert_eq!((old.trigger, old.rapid_trigger()), (200, false));
    let new = Actuation {
        trigger: 100,
        press: 30,
        release: 50,
        ..old
    };
    assert!(new.rapid_trigger());
    new.store(&mut records[Q]).unwrap();
    assert_eq!(ours, hub);
}

#[test]
fn dead_zones_match_what_aula_hub_wrote() {
    let [ours, hub] = before_and_after_hub("game_mode");
    let mut ours: [u8; 64] = ours.try_into().unwrap();
    assert_eq!(
        DeadZones::parse(&ours),
        DeadZones {
            top: 20,
            bottom: 20
        }
    );
    DeadZones {
        top: 10,
        bottom: 30,
    }
    .store(&mut ours)
    .unwrap();
    assert_eq!(ours.as_slice(), hub);
}

#[test]
fn unsafe_trigger_values_are_refused_and_change_nothing() {
    let original = [6, 2, 200, 0, 0, 0, 0, 0];
    let good = Actuation::parse(&original);
    for (bad, name) in [
        (Actuation { trigger: 0, ..good }, "actuation point"),
        (Actuation { trigger: 9, ..good }, "actuation point"),
        (
            Actuation {
                trigger: 341,
                ..good
            },
            "actuation point",
        ),
        (Actuation { press: 30, ..good }, "Rapid Trigger release"),
        (
            Actuation {
                press: 341,
                release: 30,
                ..good
            },
            "Rapid Trigger press",
        ),
    ] {
        let mut record = original;
        assert_eq!(bad.store(&mut record), Err(OutOfRange(name)));
        assert_eq!(record, original);
    }
    let mut record = original;
    Actuation {
        trigger: 340,
        press: 10,
        release: 340,
        ..good
    }
    .store(&mut record)
    .unwrap();
    assert_eq!(
        record,
        [6, 2, 0x54, 1, 10, 0, 0x54, 1],
        "switch type and flags are kept"
    );

    let mut table = [7; 64];
    assert!(DeadZones { top: 51, bottom: 0 }.store(&mut table).is_err());
    assert!(DeadZones { top: 0, bottom: 51 }.store(&mut table).is_err());
    assert_eq!(table, [7; 64]);
}

#[test]
fn switch_types_match_what_aula_hub_wrote() {
    let mut ours = hex_field(include_str!("fixtures/full-backup.json"), "actuation");
    // The Hub put one switch on each of Q, W, E and R. All others are Black King.
    let records = ours.as_chunks_mut::<8>().0;
    for (index, name) in [
        (33, "Dragon King Magnetic"),
        (34, "Graywood/Meteor/Wing Chun Magnetic"),
        (35, "Spiritcloud Magnetic"),
        (36, "Mistcloud Magnetic"),
        (37, "Black King Magnetic"),
    ] {
        let (axis, _) = Actuation::SWITCHES
            .into_iter()
            .find(|(_, n)| *n == name)
            .unwrap();
        let key = Actuation {
            axis,
            ..Actuation::parse(&records[index])
        };
        key.store(&mut records[index]).unwrap();
    }
    assert_eq!(
        ours,
        hex_field(include_str!("fixtures/hub-switches.json"), "actuation")
    );
}

#[test]
fn unknown_switch_types_are_kept_but_never_set() {
    let mut record = [3, 0, 200, 0, 0, 0, 0, 0];
    let kept = Actuation {
        trigger: 100,
        ..Actuation::parse(&record)
    };
    kept.store(&mut record).unwrap();
    assert_eq!(record, [3, 0, 100, 0, 0, 0, 0, 0]);
    let bad = Actuation { axis: 7, ..kept };
    assert_eq!(bad.store(&mut record), Err(OutOfRange("switch type")));
    assert_eq!(record, [3, 0, 100, 0, 0, 0, 0, 0]);
}
