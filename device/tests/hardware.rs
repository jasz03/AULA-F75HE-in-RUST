//! Read-only check against the real keyboard. Run it with:
//! `cargo test -p device --test hardware -- --ignored --nocapture`

use device::{HidKeyboard, Session, aula_hub_running};
use protocol::Table;
use std::path::Path;

#[test]
#[ignore = "needs the real keyboard"]
fn reads_and_backs_up_every_table() {
    assert!(!aula_hub_running(), "close Aula Hub first");
    let keyboard = HidKeyboard::open().unwrap().expect("keyboard not found");
    let backups = Path::new(env!("CARGO_MANIFEST_DIR")).join("../backups");
    let mut session = Session::open(keyboard, &backups, aula_hub_running).unwrap();
    println!("{:?} {:?}", session.link(), session.info());

    let (backup, path) = session.back_up().unwrap();
    println!("saved {}, missing {:?}", path.display(), backup.missing());
    for table in Table::ALL {
        let Some(saved) = backup.table(table) else {
            continue;
        };
        let changed = table.differences(saved, &session.read_table(table).unwrap());
        println!(
            "{table:?}: {} bytes, second read differs at {changed:?}",
            saved.len()
        );
        // Battery and charge state may change between reads.
        assert!(table == Table::Info || changed.is_empty());
    }
}

/// Writes brightness, reads it back, then restores it. Only command 0x23 is enabled.
#[test]
#[ignore = "writes to the real keyboard"]
fn brightness_write_reads_back_and_restores() {
    let mut session = writable_session(Table::Lighting);
    let original = session.read_table(Table::Lighting).unwrap();
    let dimmer = if original[9] == 2 { 4 } else { 2 };
    let report = session
        .update(Table::Lighting, |data| data[9] = dimmer)
        .unwrap()
        .unwrap();
    println!(
        "before   {:02x?}\nwritten  {:02x?}\nreadback {:02x?}",
        report.before, report.written, report.readback
    );
    std::thread::sleep(std::time::Duration::from_secs(4));
    restore_and_check(&mut session, Table::Lighting, &original);
}

/// Turns Q green, reads it back, then restores it. Only command 0x24 is enabled.
#[test]
#[ignore = "writes to the real keyboard"]
fn one_key_color_write_reads_back_and_restores() {
    let mut session = writable_session(Table::PerKeyRgb);
    let original = session.read_table(Table::PerKeyRgb).unwrap();
    let green = |data: &mut [u8]| {
        protocol::set_led_color(data, 33, [0, 255, 0]);
    };
    let report = session.update(Table::PerKeyRgb, green).unwrap().unwrap();
    let changed = Table::PerKeyRgb.differences(&report.before, &report.readback);
    println!("bytes changed on the keyboard: {changed:?}");
    std::thread::sleep(std::time::Duration::from_secs(4));
    restore_and_check(&mut session, Table::PerKeyRgb, &original);
}

fn writable_session(table: Table) -> Session<HidKeyboard> {
    let keyboard = HidKeyboard::open().unwrap().expect("keyboard not found");
    let backups = Path::new(env!("CARGO_MANIFEST_DIR")).join("../backups");
    let mut session = Session::open(keyboard, &backups, aula_hub_running).unwrap();
    session.enable_writes(&[table]);
    session
}

fn restore_and_check(session: &mut Session<HidKeyboard>, table: Table, original: &[u8]) {
    let (backup, path) = session.session_backup().unwrap().clone();
    session.restore(&backup).unwrap();
    assert_eq!(session.read_table(table).unwrap(), original);
    println!("restored from {}", path.display());
}

/// Shows Static red with each color mode value and prints what is read back.
/// Only command 0x23 is enabled.
#[test]
#[ignore = "writes to the real keyboard"]
fn static_red_with_each_color_mode() {
    let mut session = writable_session(Table::Lighting);
    let original = session.read_table(Table::Lighting).unwrap();
    for color_mode in [0, 1] {
        let report = session.update(Table::Lighting, |data| {
            let block: &mut [u8; 16] = data.try_into().unwrap();
            let mut light = protocol::Lighting::parse(block);
            light.mode = 1;
            light.color = [255, 0, 0];
            light.color_mode = color_mode;
            light.store(block).unwrap();
        });
        let report = report.unwrap().unwrap();
        println!(
            "written  {:02x?}\nreadback {:02x?}",
            report.written, report.readback
        );
        std::thread::sleep(std::time::Duration::from_secs(5));
        restore_and_check(&mut session, Table::Lighting, &original);
    }
}

/// Sets trigger values given as `index:trigger:press:release,...` in 0.01 mm and
/// leaves them in place to be felt. Only command 0x27 is enabled.
#[test]
#[ignore = "writes to the real keyboard and needs F75HE_KEYS"]
fn set_triggers() {
    let keys: Vec<Vec<u16>> = std::env::var("F75HE_KEYS")
        .unwrap()
        .split(',')
        .map(|key| {
            key.split(':')
                .map(|number| number.parse().unwrap())
                .collect()
        })
        .collect();
    let mut session = writable_session(Table::Actuation);
    let edit = |data: &mut [u8]| {
        for key in &keys {
            let record = &mut data.as_chunks_mut::<8>().0[usize::from(key[0])];
            let mut new = protocol::Actuation::parse(record);
            (new.trigger, new.press, new.release) = (key[1], key[2], key[3]);
            new.store(record).unwrap();
        }
    };
    let report = session.update(Table::Actuation, edit).unwrap().unwrap();
    let changed = Table::Actuation.differences(&report.before, &report.readback);
    println!("bytes changed on the keyboard: {changed:?}");
    for key in &keys {
        let at = usize::from(key[0]) * 8;
        let (old, new) = (&report.before[at..at + 8], &report.readback[at..at + 8]);
        println!("key {}: {old:02x?} -> {new:02x?}", key[0]);
    }
}

/// Restores the trigger tables from the backup file named in F75HE_BACKUP. Only
/// commands 0x27 and 0x21 are enabled.
#[test]
#[ignore = "writes to the real keyboard and needs F75HE_BACKUP"]
fn restore_triggers() {
    let path = std::env::var("F75HE_BACKUP").unwrap();
    let backup = device::Backup::load(Path::new(&path)).unwrap();
    let mut session = writable_session(Table::Actuation);
    session.enable_writes(&[Table::Actuation, Table::GameMode]);
    for report in session.restore(&backup).unwrap() {
        let changed = report.table.differences(&report.before, &report.readback);
        println!("{:?} restored, bytes changed: {changed:?}", report.table);
    }
    for table in [Table::Actuation, Table::GameMode] {
        assert_eq!(
            Some(session.read_table(table).unwrap().as_slice()),
            backup.table(table)
        );
    }
    println!("trigger tables match {path}");
}

/// Makes Caps Lock and Fn+P type X and pairs A and D so that the last key wins, and
/// leaves it in place to be tried. Only commands 0x22 and 0x26 are enabled.
#[test]
#[ignore = "writes to the real keyboard"]
fn set_test_keys() {
    use protocol::{KeyAction, SocdMode};
    let mut session = writable_session(Table::Keymap);
    session.enable_writes(&[Table::Keymap, Table::FnKeymap]);
    let x = KeyAction::Key(0x1B).to_bytes();
    let pair = KeyAction::Socd {
        mode: SocdMode::Last,
        first: 0x04,
        second: 0x07,
    };
    let base = [(48, x), (49, pair.to_bytes()), (51, pair.to_bytes())];
    for (table, edits) in [(Table::Keymap, &base[..]), (Table::FnKeymap, &[(42, x)])] {
        let edit = |data: &mut [u8]| {
            for (index, record) in edits {
                data.as_chunks_mut().0[*index] = *record;
            }
        };
        let report = session.update(table, edit).unwrap().unwrap();
        let changed = table.differences(&report.before, &report.readback);
        println!("{table:?} written and read back, bytes changed: {changed:?}");
    }
}

/// Restores both key layers from the backup file named in F75HE_BACKUP. Only commands
/// 0x22 and 0x26 are enabled.
#[test]
#[ignore = "writes to the real keyboard and needs F75HE_BACKUP"]
fn restore_keys() {
    let layers = [Table::Keymap, Table::FnKeymap];
    let path = std::env::var("F75HE_BACKUP").unwrap();
    let backup = device::Backup::load(Path::new(&path))
        .unwrap()
        .only(&layers);
    let mut session = writable_session(Table::Keymap);
    session.enable_writes(&layers);
    for report in session.restore(&backup).unwrap() {
        println!("{:?} restored", report.table);
    }
    for table in layers {
        assert_eq!(
            Some(session.read_table(table).unwrap().as_slice()),
            backup.table(table)
        );
    }
    println!("both key layers match {path}");
}

/// Gives F8 to F12 shortcuts and mouse buttons that Aula Hub was not seen to store. Only
/// command 0x22 is enabled. `restore_keys` puts the keys back.
///
/// All three mouse buttons worked. Of both shortcuts, Windows saw only C and S, without the
/// modifiers, so the app stores shortcuts as macros.
#[test]
#[ignore = "writes to the real keyboard"]
fn set_shortcut_and_mouse_keys() {
    let records = [
        [2, 0x01, 0x06, 0],
        [2, 0x0A, 0x16, 0],
        [1, 1, 1, 0],
        [1, 1, 2, 0],
        [1, 1, 4, 0],
    ];
    let mut session = writable_session(Table::Keymap);
    session
        .update(Table::Keymap, |table| {
            table.as_chunks_mut().0[8..13].copy_from_slice(&records);
        })
        .unwrap();
    let table = session.read_table(Table::Keymap).unwrap();
    assert_eq!(table.as_chunks().0[8..13], records);
    println!("F8 to F12 written and read back");
}

/// Times the plug check. Sends nothing to the keyboard.
#[test]
#[ignore = "needs the real keyboard"]
fn plug_check_is_quick() {
    for _ in 0..5 {
        let start = std::time::Instant::now();
        let link = HidKeyboard::available().unwrap();
        println!("{link:?} found in {:?}", start.elapsed());
    }
}

/// Sets the dead zones given as `top:bottom` in 0.01 mm and leaves them in place to be
/// felt. Only command 0x21 is enabled.
#[test]
#[ignore = "writes to the real keyboard and needs F75HE_ZONES"]
fn set_dead_zones() {
    let zones = std::env::var("F75HE_ZONES").unwrap();
    let (top, bottom) = zones.split_once(':').unwrap();
    let wanted = protocol::DeadZones {
        top: top.parse().unwrap(),
        bottom: bottom.parse().unwrap(),
    };
    let mut session = writable_session(Table::GameMode);
    let edit = |data: &mut [u8]| wanted.store(data.try_into().unwrap()).unwrap();
    let report = session.update(Table::GameMode, edit).unwrap().unwrap();
    let changed = Table::GameMode.differences(&report.before, &report.readback);
    println!(
        "dead zones {:?} -> {:?}, bytes changed: {changed:?}",
        &report.before[8..10],
        &report.readback[8..10]
    );
}

/// Shows the effect numbered in F75HE_EFFECT and leaves it on. Only command 0x23 is
/// enabled.
#[test]
#[ignore = "writes to the real keyboard and needs F75HE_EFFECT"]
fn set_effect() {
    let mode: u8 = std::env::var("F75HE_EFFECT").unwrap().parse().unwrap();
    assert!(mode <= 20);
    let mut session = writable_session(Table::Lighting);
    let edit = |data: &mut [u8]| data[0] = mode;
    let report = session.update(Table::Lighting, edit).unwrap().unwrap();
    println!("effect {} -> {}", report.before[0], report.readback[0]);
}

/// Restores the effect and key colors from the backup file named in F75HE_BACKUP. Only
/// commands 0x23 and 0x24 are enabled.
#[test]
#[ignore = "writes to the real keyboard and needs F75HE_BACKUP"]
fn restore_lighting() {
    let tables = [Table::Lighting, Table::PerKeyRgb];
    let path = std::env::var("F75HE_BACKUP").unwrap();
    let backup = device::Backup::load(Path::new(&path))
        .unwrap()
        .only(&tables);
    let mut session = writable_session(Table::Lighting);
    session.enable_writes(&tables);
    for report in session.restore(&backup).unwrap() {
        println!("{:?} restored", report.table);
    }
    for table in tables {
        let now = session.read_table(table).unwrap();
        assert!(
            table
                .differences(backup.table(table).unwrap(), &now)
                .is_empty()
        );
    }
    println!("lighting matches {path}");
}
