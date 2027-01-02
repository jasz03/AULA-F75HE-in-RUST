//! The profiles and backups on this PC: what is in them, and moving them to the Recycle Bin.

use device::Backup;
use protocol::Table;
use std::{
    collections::BTreeMap,
    fs,
    path::{self, Path, PathBuf},
    thread,
};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    SHFILEOPSTRUCTW, SHFileOperationW,
};

/// What a backup holds compared with the one before it.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    First,
    Same,
    Tables(Vec<Table>),
    Unreadable,
}

pub struct BackupFile {
    pub path: PathBuf,
    /// "20:29:10", or the file name if it was not made by this app.
    pub time: String,
    pub change: Change,
}

/// The backups of one day, newest first.
pub struct Day {
    pub name: String,
    pub files: Vec<BackupFile>,
}

impl Day {
    /// Backups that hold the same as the one before them.
    pub fn unchanged(&self) -> Vec<PathBuf> {
        let same = self.files.iter().filter(|f| f.change == Change::Same);
        same.map(|file| file.path.clone()).collect()
    }
}

/// Files that were read already, because a backup never changes.
#[derive(Default)]
pub struct Backups(BTreeMap<PathBuf, Option<Backup>>);

pub fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// "20270101" and "153055" of an automatic backup.
pub fn stamp(path: &Path) -> Option<(String, String)> {
    let name = stem(path);
    let mut parts = name.strip_prefix("f75he-backup-")?.split('-');
    let mut digits = |count: usize| {
        let part = parts.next()?;
        let right = part.len() == count && part.bytes().all(|b| b.is_ascii_digit());
        right.then(|| part.to_owned())
    };
    let found = (digits(8)?, digits(6)?);
    digits(3)?;
    parts.next().is_none().then_some(found)
}

/// "Saturday 2 January 2027" for "20270102".
fn day_name(date: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let number = |from: usize, to: usize| date.get(from..to)?.parse::<usize>().ok();
    let (year, month, day) = (number(0, 4)?, number(4, 6)?, number(6, 8)?);
    let name = MONTHS.get(month.checked_sub(1)?)?;
    // Sakamoto's method: January and February count with the year before.
    let shift = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][month - 1];
    let y = if month < 3 {
        year.checked_sub(1)?
    } else {
        year
    };
    let weekday = (y + y / 4 - y / 100 + y / 400 + shift + day) % 7;
    Some(format!("{} {day} {name} {year}", DAYS[weekday]))
}

/// "1 January 2027, 15:59", from what this app writes into each file.
pub fn saved_on(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let (_, rest) = text.split_once("\"created\"")?;
    let created = rest.split('"').nth(1)?;
    let date = created.get(..10)?.replace('-', "");
    let name = day_name(&date)?;
    let (_, date) = name.split_once(' ')?;
    Some(format!("{date}, {}", created.get(11..16)?))
}

impl Backups {
    /// Groups `files`, which must be sorted from old to new, by day.
    pub fn by_day(&mut self, files: &[PathBuf]) -> Vec<Day> {
        self.0.retain(|path, _| files.contains(path));
        for path in files {
            self.0
                .entry(path.clone())
                .or_insert_with(|| Backup::load(path).ok());
        }
        let mut days: Vec<Day> = Vec::new();
        let mut before: Option<&Backup> = None;
        for path in files {
            let stamp = stamp(path);
            let name = stamp.as_ref().and_then(|(date, _)| day_name(date));
            let time = match &stamp {
                Some((_, t)) if name.is_some() => format!("{}:{}:{}", &t[..2], &t[2..4], &t[4..]),
                _ => stem(path),
            };
            let now = self.0.get(path).and_then(Option::as_ref);
            let change = match (before, now) {
                (_, None) => Change::Unreadable,
                (None, _) => Change::First,
                (Some(before), Some(now)) => compare(before, now),
            };
            before = now.or(before);
            let file = BackupFile {
                path: path.clone(),
                time,
                change,
            };
            let name = name.unwrap_or_else(|| "Other files".into());
            match days.iter_mut().find(|day| day.name == name) {
                Some(day) => day.files.insert(0, file),
                None => days.insert(
                    0,
                    Day {
                        name,
                        files: vec![file],
                    },
                ),
            }
        }
        days
    }
}

fn compare(before: &Backup, now: &Backup) -> Change {
    // The device info holds the battery level, which is not a setting.
    let tables = Table::ALL.into_iter().filter(|table| *table != Table::Info);
    let changed: Vec<Table> = tables
        .filter(|table| before.table(*table) != now.table(*table))
        .collect();
    if changed.is_empty() {
        Change::Same
    } else {
        Change::Tables(changed)
    }
}

/// Moves files to the Recycle Bin. Windows asks first if it could only delete them for good.
pub fn recycle(files: &[PathBuf]) -> Result<(), String> {
    let mut from = Vec::new();
    for file in files {
        let full = path::absolute(file).map_err(|error| error.to_string())?;
        from.extend(full.to_string_lossy().encode_utf16().chain([0]));
    }
    from.push(0);
    // On its own thread, because Windows may handle window messages meanwhile.
    thread::spawn(move || move_to_bin(&from))
        .join()
        .map_err(|_| "Windows stopped".to_owned())?
}

/// `from` holds full paths, each with a 0 after it, and one more 0 at the end.
#[allow(unsafe_code)]
fn move_to_bin(from: &[u16]) -> Result<(), String> {
    let flags =
        FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING;
    let mut operation = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: flags as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    // SAFETY: `operation` and the list it points to live until the call returns, and the
    // list ends with two zeros.
    let result = unsafe { SHFileOperationW(&mut operation) };
    match (result, operation.fAnyOperationsAborted) {
        (0, 0) => Ok(()),
        (0, _) => Err("it was canceled".into()),
        (code, _) => Err(format!("Windows error {code}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_written_out() {
        assert_eq!(
            day_name("20270102").as_deref(),
            Some("Saturday 2 January 2027")
        );
        assert_eq!(
            day_name("20280229").as_deref(),
            Some("Tuesday 29 February 2028")
        );
        assert_eq!(
            day_name("20261231").as_deref(),
            Some("Thursday 31 December 2026")
        );
        assert_eq!(day_name("20271301"), None);
    }

    #[test]
    fn backups_are_grouped_by_day_and_compared_with_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let real = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../protocol/tests/fixtures/full-backup.json");
        let text = fs::read_to_string(real).unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.path().join(format!("{name}.json"));
            fs::write(&path, text).unwrap();
            path
        };
        let mut backup = Backup::load(&file("source", &text)).unwrap();
        backup.edit(Table::Keymap, |table| table[2] ^= 1);
        backup.edit(Table::Info, |table| table[1] ^= 1);
        let other = backup.save_as(dir.path(), "other", std::time::SystemTime::now().into());
        let other = fs::read_to_string(other.unwrap()).unwrap();
        let files = [
            file("f75he-backup-20270101-235900-001", &text),
            file("f75he-backup-20270102-080000-001", &text),
            file("f75he-backup-20270102-090000-001", "broken"),
            file("f75he-backup-20270102-100000-001", &other),
            file("mine", &other),
        ];
        let days = Backups::default().by_day(&files);
        let found: Vec<_> = days
            .iter()
            .flat_map(|day| {
                let row = |f: &BackupFile| (day.name.clone(), f.time.clone(), f.change.clone());
                day.files.iter().map(row)
            })
            .collect();
        let row = |day: &str, time: &str, change| (day.to_owned(), time.to_owned(), change);
        let (friday, saturday) = ("Friday 1 January 2027", "Saturday 2 January 2027");
        let expected = [
            row("Other files", "mine", Change::Same),
            row(saturday, "10:00:00", Change::Tables(vec![Table::Keymap])),
            row(saturday, "09:00:00", Change::Unreadable),
            row(saturday, "08:00:00", Change::Same),
            row(friday, "23:59:00", Change::First),
        ];
        assert_eq!(found, expected);
        assert_eq!(days[1].unchanged(), [files[1].clone()]);
    }

    /// Leaves one small file in the Recycle Bin.
    #[test]
    #[ignore = "uses the real Recycle Bin"]
    fn files_go_to_the_recycle_bin() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["f75he test 1.json", "f75he test 2.json"].map(|name| dir.path().join(name));
        for file in &files {
            fs::write(file, "test").unwrap();
        }
        recycle(&files).unwrap();
        assert!(files.iter().all(|file| !file.exists()));
        assert!(recycle(&files).is_err(), "already gone");
    }
}
