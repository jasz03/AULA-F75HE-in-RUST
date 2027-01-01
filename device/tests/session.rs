use device::{Backup, BackupError, Error, MockKeyboard, Session};
use protocol::{Link, Table, set_led_color};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;

const LINKS: [Link; 2] = [Link::Dongle, Link::Usb];

fn original() -> Backup {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    Backup::load(&root.join("../protocol/tests/fixtures/original-backup.json")).unwrap()
}

fn keyboard(link: Link) -> MockKeyboard {
    let real = original();
    let tables = [Table::Info, Table::Lighting, Table::PerKeyRgb]
        .map(|table| (table, real.table(table).unwrap().to_vec()));
    MockKeyboard::new(link, &tables)
}

/// A session with lighting, per-key RGB and actuation writes enabled.
fn session(link: Link, dir: &TempDir) -> Session<MockKeyboard> {
    let mut session = Session::open(keyboard(link), dir.path(), || false).unwrap();
    session.enable_writes(&[Table::Lighting, Table::PerKeyRgb, Table::Actuation]);
    session
}

fn files(dir: &TempDir) -> Vec<PathBuf> {
    let all = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path());
    all.filter(|path| {
        path.extension()
            .is_some_and(|extension| extension == "json")
    })
    .collect()
}

fn paint(table: &mut [u8]) {
    assert!(set_led_color(table, 16, [1, 2, 3]));
}

#[test]
fn reads_every_table_on_both_links_despite_noise_and_lost_frames() {
    for link in LINKS {
        let dir = TempDir::new().unwrap();
        let mut session = session(link, &dir);
        session.transport().noisy = true;
        for table in Table::ALL {
            session.transport().drop_requests = 2;
            let expected = session.transport().table(table).to_vec();
            assert_eq!(
                session.read_table(table).unwrap(),
                expected,
                "{link:?} {table:?}"
            );
        }
        assert!(session.transport().write_opcodes().is_empty());
    }
}

#[test]
fn gives_up_after_three_attempts() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.transport().sent.clear();
    session.transport().silent = Some(Table::Dks);
    assert!(matches!(
        session.read_table(Table::Dks),
        Err(Error::NoReply(0x18))
    ));
    assert_eq!(session.transport().sent.len(), 3);
}

#[test]
fn refuses_another_keyboard_model() {
    let mut info = original().table(Table::Info).unwrap().to_vec();
    info[6] = 0;
    let other = MockKeyboard::new(Link::Dongle, &[(Table::Info, info)]);
    let result = Session::open(other, Path::new("unused"), || false);
    assert!(matches!(result, Err(Error::WrongDevice)));
}

#[test]
fn backup_file_holds_every_table_and_reloads() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    let (backup, path) = session.back_up().unwrap();
    assert!(backup.missing().is_empty());
    let loaded = Backup::load(&path).unwrap();
    for table in Table::ALL {
        assert_eq!(loaded.table(table), Some(session.transport().table(table)));
    }
    assert!(session.transport().write_opcodes().is_empty());
}

#[test]
fn original_python_backup_loads_as_partial() {
    use Table::*;
    let backup = original();
    assert_eq!(backup.device_info().unwrap().firmware, 155);
    assert_eq!(
        backup.missing(),
        [GameMode, Keymap, Macros, FnKeymap, Actuation, Dks]
    );
}

#[test]
fn damaged_backup_is_refused() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("damaged.json");
    for lighting in ["\"14ff\"", "\"zz\"", "\"é\"", "5"] {
        fs::write(&path, format!("{{\"lighting\":{lighting}}}")).unwrap();
        assert!(matches!(
            Backup::load(&path),
            Err(BackupError::Damaged("lighting"))
        ));
    }
    fs::write(&path, "{").unwrap();
    assert!(matches!(Backup::load(&path), Err(BackupError::Json(_))));
}

#[test]
fn writes_are_off_by_default() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::open(keyboard(Link::Dongle), dir.path(), || false).unwrap();
    for table in Table::ALL {
        let result = session.update(table, |data| data[0] ^= 1);
        assert!(matches!(result, Err(Error::NotEnabled(_))));
    }
    assert!(session.transport().write_opcodes().is_empty());
}

#[test]
fn update_backs_up_first_then_changes_only_the_edit() {
    for link in LINKS {
        let dir = TempDir::new().unwrap();
        let mut session = session(link, &dir);
        let before = session.transport().table(Table::PerKeyRgb).to_vec();
        let report = session.update(Table::PerKeyRgb, paint).unwrap().unwrap();

        let mut expected = before.clone();
        expected[65..68].copy_from_slice(&[1, 2, 3]);
        assert_eq!(session.transport().table(Table::PerKeyRgb), expected);
        assert_eq!((report.before, report.readback), (before.clone(), expected));

        let (_, path) = session.session_backup().unwrap();
        assert_eq!(
            Backup::load(path).unwrap().table(Table::PerKeyRgb),
            Some(&before[..])
        );
        assert_eq!(session.transport().write_opcodes(), [0x24]);

        session
            .update(Table::Actuation, |data| data[2] ^= 1)
            .unwrap();
        assert_eq!(files(&dir).len(), 1, "one automatic backup per session");
    }
}

#[test]
fn per_key_write_is_paced() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.update(Table::PerKeyRgb, paint).unwrap();
    // 504 bytes / 24 = 21 chunks, then the flash settle time.
    assert!(session.transport().paused >= Duration::from_millis(21 * 25 + 300));
}

#[test]
fn unchanged_table_is_not_written() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    assert_eq!(session.update(Table::PerKeyRgb, |_| {}).unwrap(), None);
    assert!(session.transport().write_opcodes().is_empty());
}

#[test]
fn lighting_readback_without_constants_is_accepted() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    let report = session
        .update(Table::Lighting, |data| data[9] = 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        (report.written[4], &report.written[14..]),
        (255, &[0xAA, 0x55][..])
    );
    assert_eq!(
        (report.readback[9], &report.readback[14..]),
        (1, &[0, 0][..])
    );
}

#[test]
fn aula_hub_blocks_writes_but_not_reads() {
    let dir = TempDir::new().unwrap();
    let hub = Arc::new(AtomicBool::new(true));
    let seen = hub.clone();
    let mut session = Session::open(keyboard(Link::Dongle), dir.path(), move || {
        seen.load(Ordering::Relaxed)
    })
    .unwrap();
    session.enable_writes(&[Table::PerKeyRgb]);
    assert!(matches!(
        session.update(Table::PerKeyRgb, paint),
        Err(Error::HubRunning)
    ));
    assert!(matches!(
        session.restore(&changed_backup()),
        Err(Error::HubRunning)
    ));
    assert!(session.transport().write_opcodes().is_empty());
    session.read_table(Table::PerKeyRgb).unwrap();

    hub.store(false, Ordering::Relaxed);
    session.update(Table::PerKeyRgb, paint).unwrap();
}

/// The original backup with one key recolored.
fn changed_backup() -> Backup {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.update(Table::PerKeyRgb, paint).unwrap();
    session.back_up().unwrap().0
}

#[test]
fn table_that_cannot_be_backed_up_is_not_written() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.transport().silent = Some(Table::Actuation);
    let result = session.update(Table::Actuation, |data| data[2] ^= 1);
    assert!(matches!(result, Err(Error::NotBackedUp(Table::Actuation))));
    assert_eq!(
        session.session_backup().unwrap().0.missing(),
        [Table::Actuation]
    );
    assert!(session.transport().write_opcodes().is_empty());
}

#[test]
fn mismatch_halts_writes_until_restored() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    let before = session.transport().table(Table::PerKeyRgb).to_vec();
    session.transport().corrupt = Some((Table::PerKeyRgb, 100));
    match session.update(Table::PerKeyRgb, paint) {
        Err(Error::Mismatch {
            table: Table::PerKeyRgb,
            offsets,
        }) => assert_eq!(offsets, [100]),
        other => panic!("{other:?}"),
    }
    assert!(session.halted());
    let sent = session.transport().sent.len();
    assert!(matches!(
        session.update(Table::Lighting, |d| d[9] = 1),
        Err(Error::Halted)
    ));
    assert_eq!(
        session.transport().sent.len(),
        sent,
        "nothing sent while halted"
    );

    session.transport().corrupt = None;
    let backup = session.session_backup().unwrap().0.clone();
    assert_eq!(session.restore(&backup).unwrap().len(), 1);
    assert_eq!(session.transport().table(Table::PerKeyRgb), before);
    assert!(!session.halted());
    session.update(Table::Lighting, |data| data[9] = 1).unwrap();
}

#[test]
fn write_cut_off_halfway_halts_and_restores() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    let before = session.transport().table(Table::Actuation).to_vec();
    session.transport().writes_left = Some(5);
    let result = session.update(Table::Actuation, |data| data.fill(9));
    assert!(matches!(result, Err(Error::NoReply(0x27))));
    assert!(session.halted());
    assert_ne!(session.transport().table(Table::Actuation), before);

    session.transport().writes_left = None;
    let backup = session.session_backup().unwrap().0.clone();
    session.restore(&backup).unwrap();
    assert_eq!(session.transport().table(Table::Actuation), before);
}

#[test]
fn restore_writes_only_tables_that_differ() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.update(Table::PerKeyRgb, paint).unwrap();
    session.transport().sent.clear();
    session.restore(&original()).unwrap();
    assert_eq!(session.transport().write_opcodes(), [0x24]);
    assert_eq!(
        Some(session.transport().table(Table::PerKeyRgb)),
        original().table(Table::PerKeyRgb)
    );
}

#[test]
fn restore_is_all_or_nothing_when_a_table_is_not_enabled() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.update(Table::Lighting, |data| data[9] = 1).unwrap();
    session.update(Table::PerKeyRgb, paint).unwrap();
    session.enable_writes(&[Table::Lighting]);
    session.transport().sent.clear();
    let result = session.restore(&original());
    assert!(matches!(result, Err(Error::NotEnabled(Table::PerKeyRgb))));
    assert!(session.transport().write_opcodes().is_empty());
}

#[test]
fn restore_refuses_a_backup_from_other_firmware_or_without_info() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    let path = dir.path().join("edited.json");
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../protocol/tests/fixtures/original-backup.json"),
    )
    .unwrap();

    fs::write(&path, text.replace("a63829275501", "a63829275601")).unwrap();
    let result = session.restore(&Backup::load(&path).unwrap());
    assert!(matches!(
        result,
        Err(Error::OtherFirmware {
            backup: 156,
            keyboard: 155
        })
    ));

    fs::write(&path, text.replace("\"info\"", "\"other\"")).unwrap();
    let result = session.restore(&Backup::load(&path).unwrap());
    assert!(matches!(
        result,
        Err(Error::Backup(BackupError::NoDeviceInfo))
    ));
    assert!(session.transport().write_opcodes().is_empty());
}

#[test]
fn restoring_a_backup_without_the_damaged_table_keeps_writes_blocked() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.transport().corrupt = Some((Table::Actuation, 100));
    let result = session.update(Table::Actuation, |data| data[2] ^= 1);
    assert!(matches!(result, Err(Error::Mismatch { .. })));
    session.transport().corrupt = None;

    session.restore(&original()).unwrap();
    assert!(
        session.halted(),
        "the original backup has no actuation table"
    );

    let full = session.session_backup().unwrap().0.clone();
    session.restore(&full).unwrap();
    assert!(!session.halted());
}

#[test]
fn reconnecting_keeps_the_backup_and_the_need_to_restore() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.transport().writes_left = Some(5);
    assert!(session.update(Table::PerKeyRgb, paint).is_err());

    let mut half_written = session.transport().table(Table::PerKeyRgb).to_vec();
    half_written[9] ^= 1;
    let mut info = original().table(Table::Info).unwrap().to_vec();
    let tables = |info: &[u8]| {
        [
            (Table::Info, info.to_vec()),
            (Table::PerKeyRgb, half_written.clone()),
        ]
    };
    session
        .reconnect(MockKeyboard::new(Link::Dongle, &tables(&info)))
        .unwrap();
    assert!(session.halted());
    assert!(matches!(
        session.update(Table::PerKeyRgb, paint),
        Err(Error::Halted)
    ));
    let backup = session.session_backup().unwrap().0.clone();
    session.enable_writes(&Table::ALL);
    session.restore(&backup).unwrap();
    assert_eq!(
        Some(session.transport().table(Table::PerKeyRgb)),
        original().table(Table::PerKeyRgb)
    );
    assert!(!session.halted());

    info[6] ^= 1;
    let other = MockKeyboard::new(Link::Dongle, &tables(&info));
    assert!(matches!(session.reconnect(other), Err(Error::WrongDevice)));
}

#[test]
fn every_write_is_logged_including_a_failed_one() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    session.update(Table::Lighting, |data| data[9] = 1).unwrap();
    session.transport().corrupt = Some((Table::PerKeyRgb, 100));
    session.update(Table::PerKeyRgb, paint).unwrap_err();

    let log = fs::read_to_string(dir.path().join("writes.jsonl")).unwrap();
    let entries: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["table"], "Lighting");
    assert_eq!(entries[0]["before"], "14ffffff000000000105040000000000");
    assert_eq!(entries[0]["written"], "14ffffffff000000010104000000aa55");
    assert_eq!(entries[0]["readback"], "14ffffff000000000101040000000000");
    assert_eq!(entries[1]["differs_at"], serde_json::json!([100]));
}

#[test]
fn nothing_is_written_if_the_log_cannot_be_opened() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("writes.jsonl")).unwrap();
    let mut session = session(Link::Dongle, &dir);
    assert!(matches!(
        session.update(Table::PerKeyRgb, paint),
        Err(Error::Log(_))
    ));
    assert!(session.transport().write_opcodes().is_empty());
    assert!(!session.halted());
}

fn live_session(link: Link, dir: &TempDir) -> Session<MockKeyboard> {
    let mut session = session(link, dir);
    session.enable_live();
    session
}

#[test]
fn live_frames_are_shown_and_cleared_without_storing_anything() {
    let dir = TempDir::new().unwrap();
    let mut session = live_session(Link::Usb, &dir);
    let stored = session.transport().table(Table::PerKeyRgb).to_vec();
    let mut frame = session.start_live().unwrap();
    assert_eq!(frame, stored);
    assert_eq!(files(&dir).len(), 1, "backed up before the first frame");
    paint(&mut frame);
    session.show_live(&frame).unwrap();
    assert_eq!(session.transport().live.as_ref(), Some(&frame));
    session.stop_live().unwrap();
    assert_eq!(session.transport().live, None);
    assert_eq!(session.transport().table(Table::PerKeyRgb), stored);
    assert_eq!(session.transport().write_opcodes(), [0x32, 0x36]);
    assert!(session.show_live(&frame).is_err(), "needs a new start");
}

#[test]
fn live_frames_are_refused_when_unsafe() {
    let dir = TempDir::new().unwrap();
    let mut dongle = live_session(Link::Dongle, &dir);
    assert!(matches!(dongle.start_live(), Err(Error::LiveNeedsUsb)));
    let mut off = session(Link::Usb, &dir);
    assert!(matches!(off.start_live(), Err(Error::LiveNotEnabled)));
    let mut hub = Session::open(keyboard(Link::Usb), dir.path(), || true).unwrap();
    hub.enable_live();
    assert!(matches!(hub.start_live(), Err(Error::HubRunning)));
    let mut effect = live_session(Link::Usb, &dir);
    effect.update(Table::Lighting, |data| data[0] = 1).unwrap();
    effect.transport().sent.clear();
    assert!(matches!(effect.start_live(), Err(Error::LiveNeedsCustom)));
    for session in [&mut dongle, &mut off, &mut hub, &mut effect] {
        assert!(session.transport().write_opcodes().is_empty());
    }
}

#[test]
fn a_missing_live_reply_stops_at_once() {
    let dir = TempDir::new().unwrap();
    let mut session = live_session(Link::Usb, &dir);
    let frame = session.start_live().unwrap();
    session.transport().sent.clear();
    session.transport().writes_left = Some(3);
    assert!(matches!(
        session.show_live(&frame),
        Err(Error::NoReply(0x32))
    ));
    assert_eq!(session.transport().sent.len(), 4, "no second try");
    session.stop_live().unwrap();
}

#[test]
fn a_named_backup_keeps_chosen_tables_and_never_overwrites() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Dongle, &dir);
    let (full, _) = session.back_up().unwrap();
    let profile = full.only(&[Table::Lighting, Table::Keymap]);
    assert_eq!(profile.missing().len(), Table::ALL.len() - 3);
    let now = chrono::Local::now();
    let path = profile.save_as(dir.path(), "Game", now).unwrap();
    assert_eq!(Backup::load(&path).unwrap(), profile);
    assert!(matches!(
        full.save_as(dir.path(), "Game", now),
        Err(BackupError::Exists)
    ));
    assert_eq!(Backup::load(&path).unwrap(), profile);
}

#[test]
fn untested_firmware_can_be_read_and_backed_up_but_never_written() {
    for link in LINKS {
        let dir = TempDir::new().unwrap();
        let mut session = session(link, &dir);
        session.enable_live();
        // Updated after the connection was opened.
        session.transport().set_firmware(0x60, 1);

        let refused = |error| matches!(error, Some(Error::UntestedFirmware(160)));
        assert!(refused(session.update(Table::PerKeyRgb, paint).err()));
        assert!(refused(session.restore(&original()).err()));
        if link == Link::Usb {
            assert!(refused(session.start_live().err()));
        }
        assert!(session.transport().write_opcodes().is_empty());
        assert!(!session.halted());

        assert!(session.read_table(Table::Lighting).is_ok());
        assert!(session.back_up().unwrap().0.missing().is_empty());
    }
}

#[test]
fn reconnects_after_a_firmware_update_without_allowing_writes() {
    let dir = TempDir::new().unwrap();
    let mut session = session(Link::Usb, &dir);
    let mut updated = keyboard(Link::Usb);
    updated.set_firmware(0x60, 1);
    session.reconnect(updated).unwrap();
    assert_eq!(session.info().firmware, 160);
    let result = session.update(Table::PerKeyRgb, paint);
    assert!(matches!(result, Err(Error::UntestedFirmware(160))));
}
