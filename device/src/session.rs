use crate::{Backup, BackupError, Transport, backup::to_hex};
use chrono::Local;
use protocol::{
    DeviceInfo, FrameError, Lighting, Link, Request, Table, live_clear_request,
    live_frame_requests, read_requests, write_requests,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const ATTEMPTS: usize = 3;
const WRITE_CHUNK_PAUSE: Duration = Duration::from_millis(25);
/// Time to store a table before reading it back. Needed after 0x24, used for all.
const SETTLE: Duration = Duration::from_millis(300);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("keyboard connection: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Backup(#[from] BackupError),
    #[error("the keyboard did not answer command 0x{0:02X}")]
    NoReply(u8),
    #[error("this is not an AULA F75 HE")]
    WrongDevice,
    #[error("Aula Hub is running. Close it, then try again")]
    HubRunning,
    #[error("writing {0:?} is not enabled")]
    NotEnabled(Table),
    #[error("{0:?} could not be backed up, so it will not be written")]
    NotBackedUp(Table),
    #[error("the last write was not confirmed. Restore the backup before writing again")]
    Halted,
    #[error("{table:?} did not read back as written, at bytes {offsets:?}")]
    Mismatch { table: Table, offsets: Vec<usize> },
    #[error("the backup was made with firmware {backup}, the keyboard has {keyboard}")]
    OtherFirmware { backup: u16, keyboard: u16 },
    #[error("this app was not checked on firmware {}.{:02}, so it changes nothing", .0 / 100, .0 % 100)]
    UntestedFirmware(u16),
    #[error("playing a GIF on the keyboard needs the USB-C cable")]
    LiveNeedsUsb,
    #[error("playing a GIF on the keyboard is not enabled")]
    LiveNotEnabled,
    #[error("the keyboard must use the Custom per-key effect to play a GIF")]
    LiveNeedsCustom,
    #[error("the write log cannot be saved: {0}")]
    Log(io::Error),
}

/// How often a running animation checks for Aula Hub.
const LIVE_HUB_CHECK: Duration = Duration::from_secs(2);

/// An animation in progress. Nothing it shows is stored on the keyboard.
struct Live {
    frames: usize,
    hub_checked: Instant,
}

/// A confirmed write. `written` holds the exact bytes sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteReport {
    pub table: Table,
    pub before: Vec<u8>,
    pub written: Vec<u8>,
    pub readback: Vec<u8>,
}

/// One connection to one keyboard.
///
/// Writes are off until [`Session::enable_writes`] names the tables, and always off on
/// firmware the formats were not checked on. Each write then checks for Aula Hub, backs everything up once, sends the table and compares
/// it with a readback. Every write is added to `writes.jsonl` next to the backups. Any unconfirmed write blocks further writes until
/// [`Session::restore`] repairs that table.
pub struct Session<T> {
    transport: T,
    info: DeviceInfo,
    hub_running: Box<dyn Fn() -> bool + Send>,
    backup_dir: PathBuf,
    backup: Option<(Backup, PathBuf)>,
    enabled: Vec<Table>,
    live_enabled: bool,
    live: Option<Live>,
    /// Tables whose last write was not confirmed.
    unconfirmed: BTreeSet<Table>,
}

impl<T: Transport> Session<T> {
    /// Reads the device info and refuses anything but an F75 HE.
    pub fn open(
        transport: T,
        backup_dir: &Path,
        hub_running: impl Fn() -> bool + Send + 'static,
    ) -> Result<Self, Error> {
        let mut transport = transport;
        let raw = read(&mut transport, Table::Info)?;
        let info = parse_info(&raw)?;
        Ok(Self {
            transport,
            info,
            hub_running: Box::new(hub_running),
            backup_dir: backup_dir.to_owned(),
            backup: None,
            enabled: Vec::new(),
            live_enabled: false,
            live: None,
            unconfirmed: BTreeSet::new(),
        })
    }

    /// Carries on with a new connection to the same keyboard. Keeps the backup, the
    /// enabled tables and any write that still needs a restore. The firmware may have
    /// been updated meanwhile, which each write checks for itself.
    pub fn reconnect(&mut self, mut transport: T) -> Result<(), Error> {
        let info = parse_info(&read(&mut transport, Table::Info)?)?;
        self.transport = transport;
        self.live = None;
        self.info = info;
        Ok(())
    }

    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    pub fn link(&self) -> Link {
        self.transport.link()
    }

    pub fn transport(&mut self) -> &mut T {
        &mut self.transport
    }

    /// True after an unconfirmed write. Offer a restore.
    pub fn halted(&self) -> bool {
        !self.unconfirmed.is_empty()
    }

    pub fn enable_writes(&mut self, tables: &[Table]) {
        self.enabled = tables.to_vec();
    }

    pub fn enable_live(&mut self) {
        self.live_enabled = true;
    }

    /// Prepares an animation and returns the stored colors to draw frames on, so that
    /// records without a key keep their values.
    pub fn start_live(&mut self) -> Result<Vec<u8>, Error> {
        if self.link() != Link::Usb {
            return Err(Error::LiveNeedsUsb);
        }
        if !self.live_enabled {
            return Err(Error::LiveNotEnabled);
        }
        if self.halted() {
            return Err(Error::Halted);
        }
        if (self.hub_running)() {
            return Err(Error::HubRunning);
        }
        self.check_firmware()?;
        if self.read_table(Table::Lighting)?[0] != Lighting::CUSTOM {
            return Err(Error::LiveNeedsCustom);
        }
        self.ensure_backup(Table::PerKeyRgb)?;
        let colors = self.read_table(Table::PerKeyRgb)?;
        self.log_live("start", 0)?;
        self.live = Some(Live {
            frames: 0,
            hub_checked: Instant::now(),
        });
        Ok(colors)
    }

    /// Shows one frame. Every packet must be acknowledged, without a second try. After
    /// an error, call [`Session::stop_live`].
    pub fn show_live(&mut self, colors: &[u8]) -> Result<(), Error> {
        let requests = live_frame_requests(self.transport.link(), colors)?;
        let Some(live) = &mut self.live else {
            return Err(Error::LiveNotEnabled);
        };
        if live.hub_checked.elapsed() >= LIVE_HUB_CHECK {
            live.hub_checked = Instant::now();
            if (self.hub_running)() {
                return Err(Error::HubRunning);
            }
        }
        live.frames += 1;
        for request in &requests {
            exchange(&mut self.transport, request, 1)?;
        }
        Ok(())
    }

    /// Ends the animation. The keyboard goes back to its stored colors.
    pub fn stop_live(&mut self) -> Result<(), Error> {
        let Some(live) = self.live.take() else {
            return Ok(());
        };
        let request = live_clear_request(self.transport.link())?;
        // Whether this command is acknowledged is not known, so silence is fine.
        let cleared = match exchange(&mut self.transport, &request, 1) {
            Ok(_) | Err(Error::NoReply(_)) => Ok(()),
            Err(error) => Err(error),
        };
        self.log_live("stop", live.frames)?;
        cleared
    }

    fn log_live(&self, step: &str, frames: usize) -> Result<(), Error> {
        let time = Local::now().to_rfc3339();
        let entry = serde_json::json!({ "time": time, "live": step, "frames": frames });
        writeln!(self.open_log()?, "{entry}").map_err(Error::Log)
    }

    pub fn read_table(&mut self, table: Table) -> Result<Vec<u8>, Error> {
        read(&mut self.transport, table)
    }

    /// Reads every table. Those the keyboard does not answer for are left out; see
    /// [`Backup::missing`].
    pub fn read_all(&mut self) -> Result<Backup, Error> {
        let mut tables = BTreeMap::new();
        for table in Table::ALL {
            match self.read_table(table) {
                Ok(data) => {
                    tables.insert(table, data);
                }
                Err(Error::NoReply(_)) if table != Table::Info => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Backup::new(tables))
    }

    /// Saves everything from [`Session::read_all`] to a new timestamped file.
    pub fn back_up(&mut self) -> Result<(Backup, PathBuf), Error> {
        let backup = self.read_all()?;
        let path = backup.save(&self.backup_dir, Local::now())?;
        Ok((backup, path))
    }

    /// The backup taken before this session's first write, if there was one.
    pub fn session_backup(&self) -> Option<&(Backup, PathBuf)> {
        self.backup.as_ref()
    }

    /// Reads `table`, lets `edit` change it, writes it and verifies the readback.
    /// Returns `None` if `edit` changed nothing.
    pub fn update(
        &mut self,
        table: Table,
        edit: impl FnOnce(&mut [u8]),
    ) -> Result<Option<WriteReport>, Error> {
        if self.halted() {
            return Err(Error::Halted);
        }
        self.check_write(table)?;
        self.check_firmware()?;
        self.ensure_backup(table)?;
        let before = self.read_table(table)?;
        let mut data = before.clone();
        edit(&mut data);
        if data == before {
            return Ok(None);
        }
        self.write_verified(table, before, data).map(Some)
    }

    /// Writes back every table in `backup` that differs from the keyboard. Nothing
    /// is written unless all of those tables are enabled. This is the only write
    /// allowed after an unconfirmed one.
    pub fn restore(&mut self, backup: &Backup) -> Result<Vec<WriteReport>, Error> {
        let saved = backup.device_info()?;
        if !saved.is_f75_he() {
            return Err(Error::WrongDevice);
        }
        self.check_firmware()?;
        if saved.firmware != self.info.firmware {
            return Err(Error::OtherFirmware {
                backup: saved.firmware,
                keyboard: self.info.firmware,
            });
        }
        let mut changes = Vec::new();
        for table in Table::ALL.into_iter().filter(|table| *table != Table::Info) {
            let Some(data) = backup.table(table) else {
                continue;
            };
            let before = self.read_table(table)?;
            if !table.differences(data, &before).is_empty() {
                self.check_write(table)?;
                changes.push((table, before, data.to_vec()));
            } else {
                self.unconfirmed.remove(&table);
            }
        }
        for (table, ..) in &changes {
            self.ensure_backup(*table)?;
        }
        let mut reports = Vec::new();
        for (table, before, data) in changes {
            reports.push(self.write_verified(table, before, data)?);
        }
        Ok(reports)
    }

    /// Asks the keyboard again, because an update can happen while the dongle stays
    /// connected.
    fn check_firmware(&mut self) -> Result<(), Error> {
        self.info = parse_info(&self.read_table(Table::Info)?)?;
        if self.info.has_tested_firmware() {
            Ok(())
        } else {
            Err(Error::UntestedFirmware(self.info.firmware))
        }
    }

    fn check_write(&self, table: Table) -> Result<(), Error> {
        if !self.enabled.contains(&table) {
            return Err(Error::NotEnabled(table));
        }
        if (self.hub_running)() {
            return Err(Error::HubRunning);
        }
        Ok(())
    }

    fn ensure_backup(&mut self, table: Table) -> Result<(), Error> {
        if self.backup.is_none() {
            self.backup = Some(self.back_up()?);
        }
        match &self.backup {
            Some((backup, _)) if backup.table(table).is_some() => Ok(()),
            _ => Err(Error::NotBackedUp(table)),
        }
    }

    fn open_log(&self) -> Result<File, Error> {
        fs::create_dir_all(&self.backup_dir)
            .and_then(|()| {
                let path = self.backup_dir.join("writes.jsonl");
                File::options().create(true).append(true).open(path)
            })
            .map_err(Error::Log)
    }

    /// The table stays unconfirmed, which halts the session, unless the readback matches.
    fn write_verified(
        &mut self,
        table: Table,
        before: Vec<u8>,
        mut data: Vec<u8>,
    ) -> Result<WriteReport, Error> {
        table.prepare_write(&mut data);
        let requests = write_requests(self.transport.link(), table, &data)?;
        self.check_write(table)?;
        let mut log = self.open_log()?;
        self.unconfirmed.insert(table);
        discard_input(&mut self.transport)?;
        for request in &requests {
            exchange(&mut self.transport, request, ATTEMPTS)?;
            self.transport.pause(WRITE_CHUNK_PAUSE);
        }
        self.transport.pause(SETTLE);
        let readback = self.read_table(table)?;
        let offsets = table.differences(&data, &readback);
        let entry = serde_json::json!({
            "time": Local::now().to_rfc3339(),
            "table": format!("{table:?}"),
            "before": to_hex(&before),
            "written": to_hex(&data),
            "readback": to_hex(&readback),
            "differs_at": offsets,
        });
        let logged = writeln!(log, "{entry}");
        if !offsets.is_empty() {
            return Err(Error::Mismatch { table, offsets });
        }
        self.unconfirmed.remove(&table);
        logged.map_err(Error::Log)?;
        Ok(WriteReport {
            table,
            before,
            written: data,
            readback,
        })
    }
}

fn parse_info(raw: &[u8]) -> Result<DeviceInfo, Error> {
    let info = raw.try_into().map(DeviceInfo::parse).ok();
    info.filter(DeviceInfo::is_f75_he).ok_or(Error::WrongDevice)
}

fn read(transport: &mut impl Transport, table: Table) -> Result<Vec<u8>, Error> {
    discard_input(transport)?;
    let mut data = Vec::with_capacity(table.size());
    for request in read_requests(transport.link(), table)? {
        data.extend(exchange(transport, &request, ATTEMPTS)?);
    }
    Ok(data)
}

/// Drops queued frames so a late reply to an earlier request is not mistaken for a
/// new one.
fn discard_input(transport: &mut impl Transport) -> Result<(), Error> {
    for _ in 0..256 {
        if transport.receive(Duration::ZERO)?.is_none() {
            break;
        }
    }
    Ok(())
}

/// Sends one request and returns the payload of its reply, skipping other traffic.
fn exchange(
    transport: &mut impl Transport,
    request: &Request,
    attempts: usize,
) -> Result<Vec<u8>, Error> {
    let timeout = Duration::from_millis(match transport.link() {
        Link::Dongle => 700,
        Link::Usb => 500,
    });
    for _ in 0..attempts {
        transport.send(request)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let Some(reply) = transport.receive(left)? else {
                break;
            };
            if let Some(payload) = request.accept(&reply) {
                return Ok(payload.to_vec());
            }
        }
    }
    Err(Error::NoReply(request.bytes()[1]))
}
