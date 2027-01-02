use chrono::{DateTime, Local};
use protocol::{DeviceInfo, Table};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::{self, File},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("backup file: {0}")]
    Io(#[from] io::Error),
    #[error("backup is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("backup field \"{0}\" is damaged")]
    Damaged(&'static str),
    #[error("backup has no device info, so it cannot be matched to this keyboard")]
    NoDeviceInfo,
    #[error("a file with this name already exists")]
    Exists,
    #[error("backup file does not match the data that was saved")]
    NotSaved,
}

/// Raw table contents. The file is flat JSON with one hex string per table, the
/// same shape as f75he-lighting-backup.json, so that file loads too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    tables: BTreeMap<Table, Vec<u8>>,
}

fn field(table: Table) -> &'static str {
    match table {
        Table::Info => "info",
        Table::GameMode => "game_mode",
        Table::Keymap => "keymap",
        Table::Lighting => "lighting",
        Table::PerKeyRgb => "per_key",
        Table::Macros => "macros",
        Table::FnKeymap => "fn_keymap",
        Table::Actuation => "actuation",
        Table::Dks => "dks",
    }
}

pub(crate) fn to_hex(data: &[u8]) -> String {
    data.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|digit| digit as u8))
        .collect();
    let digits = digits?;
    (digits.len() % 2 == 0).then(|| {
        digits
            .chunks(2)
            .map(|pair| pair[0] << 4 | pair[1])
            .collect()
    })
}

impl Backup {
    pub(crate) fn new(tables: BTreeMap<Table, Vec<u8>>) -> Self {
        Self { tables }
    }

    pub fn table(&self, table: Table) -> Option<&[u8]> {
        self.tables.get(&table).map(Vec::as_slice)
    }

    /// Changes a table of this copy. Does nothing if it is missing.
    pub fn edit(&mut self, table: Table, edit: impl FnOnce(&mut [u8])) {
        if let Some(data) = self.tables.get_mut(&table) {
            edit(data);
        }
    }

    /// Tables the keyboard did not answer for.
    pub fn missing(&self) -> Vec<Table> {
        Table::ALL
            .into_iter()
            .filter(|table| !self.tables.contains_key(table))
            .collect()
    }

    /// A copy with only the given tables and the device info.
    pub fn only(&self, tables: &[Table]) -> Self {
        let keep = |table: &Table| *table == Table::Info || tables.contains(table);
        let tables = self.tables.iter().filter(|(table, _)| keep(table));
        Self {
            tables: tables.map(|(table, data)| (*table, data.clone())).collect(),
        }
    }

    pub fn device_info(&self) -> Result<DeviceInfo, BackupError> {
        let raw = self.table(Table::Info).ok_or(BackupError::NoDeviceInfo)?;
        raw.try_into()
            .map(DeviceInfo::parse)
            .map_err(|_| BackupError::Damaged("info"))
    }

    /// Saves to a new timestamped file in `dir`, then reads it back to prove it is
    /// intact. Never overwrites a file.
    pub fn save(&self, dir: &Path, now: DateTime<Local>) -> Result<PathBuf, BackupError> {
        let name = format!("f75he-backup-{}", now.format("%Y%m%d-%H%M%S-%3f"));
        self.save_as(dir, &name, now)
    }

    /// Like [`Backup::save`], with a chosen file name without its extension.
    pub fn save_as(
        &self,
        dir: &Path,
        name: &str,
        now: DateTime<Local>,
    ) -> Result<PathBuf, BackupError> {
        fs::create_dir_all(dir)?;
        let path = dir.join(format!("{name}.json"));
        let mut json = Map::new();
        json.insert("created".into(), now.to_rfc3339().into());
        for (&table, data) in &self.tables {
            json.insert(field(table).into(), to_hex(data).into());
        }
        let mut file = File::create_new(&path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => BackupError::Exists,
            _ => error.into(),
        })?;
        file.write_all(serde_json::to_string_pretty(&json)?.as_bytes())?;
        file.sync_all()?;
        if Self::load(&path)? != *self {
            return Err(BackupError::NotSaved);
        }
        Ok(path)
    }

    /// Loads a full or partial backup. Every table present must have its exact size.
    pub fn load(path: &Path) -> Result<Self, BackupError> {
        let json: Map<String, Value> = serde_json::from_str(&fs::read_to_string(path)?)?;
        let mut tables = BTreeMap::new();
        for table in Table::ALL {
            let name = field(table);
            let Some(value) = json.get(name) else {
                continue;
            };
            let data = value
                .as_str()
                .and_then(from_hex)
                .filter(|data| data.len() == table.size())
                .ok_or(BackupError::Damaged(name))?;
            tables.insert(table, data);
        }
        Ok(Self { tables })
    }
}
