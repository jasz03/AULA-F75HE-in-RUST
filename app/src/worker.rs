//! Owns the keyboard connection on its own thread so the window never waits for it.

use crate::{
    draft::{Draft, EffectColor, KeysDraft, Layer, TriggerDraft},
    gif_import::{self, Gif, KeyColors, MIN_DELAY},
    music::Music,
    ripple::Ripple,
    sound::Listener,
};
use device::{Backup, Error, Session, Transport};
use protocol::{
    Actuation, DeadZones, DeviceInfo, Dks, KeyAction, Lighting, Link, Macro, OutOfRange,
    Performance, RECORDS, Rgb, Table, keys, led_color, set_led_color,
};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant, SystemTime},
};

const RETRY: Duration = Duration::from_secs(1);
/// How often to look for a cable or dongle being plugged in or out.
const PLUG_CHECK: Duration = Duration::from_secs(1);
const BATTERY_POLL: Duration = Duration::from_secs(60);
/// A live frame is sent again after this long. Others saw the keyboard drop back to an
/// effect after a few seconds of silence.
const LIVE_REPEAT: Duration = Duration::from_millis(750);

/// How often an effect looks for pressed keys or new sound. Short enough to catch a quick
/// tap.
const INPUT_CHECK: Duration = Duration::from_millis(10);

/// Music sync looks for a new sound device after this much silence.
const LISTEN_AGAIN: Duration = Duration::from_secs(2);

/// Keys that keep their own color on top of every live effect, by record number. The window
/// changes them while an effect runs.
pub type FixedKeys = Arc<Mutex<BTreeMap<usize, Rgb>>>;

/// What the worker may do, and where it saves files.
pub struct Config {
    pub backup_dir: PathBuf,
    pub profile_dir: PathBuf,
    pub hub_running: fn() -> bool,
    /// Only these tables can ever be written. Profiles hold the same ones.
    pub writable: Vec<Table>,
    /// Allows GIF playback and the other live effects over USB-C.
    pub live: bool,
    pub fixed: FixedKeys,
    /// Record numbers of the keys that are down. Asked only while the ripple runs.
    pub pressed: fn() -> Vec<usize>,
    /// Key colors from the main screen. Asked only during screen sync.
    pub screen: fn() -> io::Result<KeyColors>,
    /// Listens to what the PC is playing. Used only during music sync.
    pub listen: fn() -> io::Result<Listener>,
}

#[derive(Clone)]
pub enum Request {
    Reload,
    BackUp,
    ApplyLighting(Draft),
    ApplyTriggers(TriggerDraft),
    ApplyKeys(KeysDraft),
    /// Puts back the backup made before this session's first write.
    Restore,
    SaveProfile(String),
    Compare(PathBuf),
    RestoreFile(PathBuf),
    /// Puts only the triggers and keys of a profile on the keyboard.
    SwitchProfile(String),
    /// Plays until the next request.
    Play(Gif),
    /// Opens a GIF file and plays it until the next request.
    PlayFile(PathBuf),
    /// Runs Dark Ripple until the next request.
    Ripple(EffectColor),
    /// Follows the sound the PC plays until the next request.
    Music(EffectColor),
    /// Follows the colors of the main screen until the next request.
    Screen,
    Stop,
}

/// Every request is answered by a `State`, after its own result if it has one.
pub enum Event {
    State(State),
    BackedUp(Result<SavedBackup, String>),
    AppliedLighting(Result<(), String>),
    AppliedTriggers(Result<(), String>),
    AppliedKeys(Result<(), String>),
    /// The tables that were written.
    Restored(Result<Vec<Table>, String>),
    SavedProfile(Result<String, String>),
    SwitchedProfile(String, Result<(), String>),
    /// The tables that differ from the keyboard.
    Compared(PathBuf, Result<Vec<Table>, String>),
    Playing,
    Stopped(Result<(), String>),
}

pub struct SavedBackup {
    pub path: PathBuf,
    pub missing: Vec<Table>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Searching,
    NotFound,
    /// Two programs reading at once can mix up each other's answers, so this app waits.
    HubRunning,
    /// The dongle or cable is there but the keyboard does not answer.
    Silent,
    Failed(String),
    Connected(Box<Snapshot>),
}

/// Everything the window shows, as last read from the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub link: Link,
    pub info: DeviceInfo,
    pub lighting: Lighting,
    pub colors: Vec<Rgb>,
    pub actuation: Vec<Actuation>,
    pub dead_zones: DeadZones,
    pub performance: Performance,
    pub base: Vec<KeyAction>,
    pub fn_layer: Vec<KeyAction>,
    pub dks: Vec<Dks>,
    /// Every slot for macros. Empty if this app cannot read the table.
    pub macros: Vec<Macro>,
    /// The last write was not confirmed, so only a restore is allowed.
    pub needs_restore: bool,
}

impl Snapshot {
    pub fn layer(&self, layer: Layer) -> &[KeyAction] {
        match layer {
            Layer::Base => &self.base,
            Layer::Fn => &self.fn_layer,
        }
    }
}

fn key_actions<T: Transport>(
    session: &mut Session<T>,
    table: Table,
) -> Result<Vec<KeyAction>, Error> {
    let records = session.read_table(table)?;
    Ok(records.as_chunks().0.iter().map(KeyAction::parse).collect())
}

fn snapshot<T: Transport>(session: &mut Session<T>) -> Result<Snapshot, Error> {
    let info = read_info(session)?;
    let lighting = session.read_table(Table::Lighting)?;
    let colors = session.read_table(Table::PerKeyRgb)?;
    let actuation = session.read_table(Table::Actuation)?;
    let game_mode = session.read_table(Table::GameMode)?;
    let game_mode: &[u8; 64] = game_mode
        .as_slice()
        .try_into()
        .expect("table size is fixed");
    let dks = session.read_table(Table::Dks)?;
    let macros = session.read_table(Table::Macros)?;
    Ok(Snapshot {
        link: session.link(),
        info,
        lighting: Lighting::parse(lighting.as_slice().try_into().expect("table size is fixed")),
        colors: (0..RECORDS)
            .filter_map(|index| led_color(&colors, index))
            .collect(),
        actuation: actuation
            .as_chunks()
            .0
            .iter()
            .map(Actuation::parse)
            .collect(),
        dead_zones: DeadZones::parse(game_mode),
        performance: Performance::parse(game_mode),
        base: key_actions(session, Table::Keymap)?,
        fn_layer: key_actions(session, Table::FnKeymap)?,
        dks: dks.as_chunks().0.iter().map(Dks::parse).collect(),
        macros: Macro::parse_table(&macros).unwrap_or_default(),
        needs_restore: session.halted(),
    })
}

fn read_info<T: Transport>(session: &mut Session<T>) -> Result<DeviceInfo, Error> {
    let raw = session.read_table(Table::Info)?;
    Ok(DeviceInfo::parse(
        raw.as_slice().try_into().expect("table size is fixed"),
    ))
}

/// Writes only what the draft changes. Colors go first so that a switch to custom
/// lighting never shows the old ones.
fn apply_lighting<T: Transport>(session: &mut Session<T>, draft: &Draft) -> Result<(), String> {
    if !draft.keys().is_empty() {
        let paint = |table: &mut [u8]| {
            for (&index, &color) in draft.keys() {
                set_led_color(table, index, color);
            }
        };
        session
            .update(Table::PerKeyRgb, paint)
            .map_err(|error| error.to_string())?;
    }
    if draft.changes_effect() {
        update_checked(session, Table::Lighting, |table| {
            let block: &mut [u8; 16] = table.try_into().expect("table size is fixed");
            draft.lighting(&Lighting::parse(block)).store(block)
        })?;
    }
    Ok(())
}

fn apply_triggers<T: Transport>(
    session: &mut Session<T>,
    draft: &TriggerDraft,
) -> Result<(), String> {
    if !draft.keys().is_empty() {
        update_checked(session, Table::Actuation, |table| {
            let records = table.as_chunks_mut::<8>().0;
            draft
                .keys()
                .iter()
                .try_for_each(|(&index, key)| key.store(&mut records[index]))
        })?;
    }
    if draft.changes_dead_zones() || draft.changes_performance() {
        update_checked(session, Table::GameMode, |table| {
            let table: &mut [u8; 64] = table.try_into().expect("table size is fixed");
            if draft.changes_dead_zones() {
                draft.dead_zones(DeadZones::parse(table)).store(table)?;
            }
            draft.performance(Performance::parse(table)).store(table)
        })?;
    }
    Ok(())
}

fn apply_keys<T: Transport>(session: &mut Session<T>, draft: &KeysDraft) -> Result<(), String> {
    // First, so that no key ever points to a record that is not there yet.
    if !draft.dks().is_empty() {
        let edit = |data: &mut [u8]| {
            for (number, dks) in draft.dks() {
                data.as_chunks_mut().0[usize::from(*number)] = dks.to_bytes();
            }
        };
        session
            .update(Table::Dks, edit)
            .map_err(|error| error.to_string())?;
    }
    if !draft.macros().is_empty() {
        let mut fits = false;
        let edit = |data: &mut [u8]| {
            let Some(mut macros) = Macro::parse_table(data) else {
                return;
            };
            for (slot, one) in draft.macros() {
                macros[usize::from(*slot)] = one.clone();
            }
            if let Some(table) = Macro::build_table(&macros) {
                data.copy_from_slice(&table);
                fits = true;
            }
        };
        session
            .update(Table::Macros, edit)
            .map_err(|error| error.to_string())?;
        if !fits {
            return Err("there is no room for this macro".into());
        }
    }
    for (layer, table) in [(Layer::Base, Table::Keymap), (Layer::Fn, Table::FnKeymap)] {
        if draft.on(layer).next().is_none() {
            continue;
        }
        let edit = |data: &mut [u8]| {
            let records = data.as_chunks_mut().0;
            for (index, action) in draft.on(layer) {
                // Checked again here because a locked key must never be lost.
                if !KeyAction::parse(&records[index]).locked() {
                    records[index] = action.to_bytes();
                }
            }
        };
        session
            .update(table, edit)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Updates a table, or writes nothing if `edit` finds a value out of range.
fn update_checked<T: Transport>(
    session: &mut Session<T>,
    table: Table,
    edit: impl FnOnce(&mut [u8]) -> Result<(), OutOfRange>,
) -> Result<(), String> {
    let mut valid = Ok(());
    let guarded = |data: &mut [u8]| {
        let mut edited = data.to_vec();
        valid = edit(&mut edited);
        if valid.is_ok() {
            data.copy_from_slice(&edited);
        }
    };
    session
        .update(table, guarded)
        .map_err(|error| error.to_string())?;
    valid.map_err(|error| error.to_string())
}

fn restore_session<T: Transport>(session: &mut Session<T>) -> Result<Vec<Table>, String> {
    let (backup, _) = session
        .session_backup()
        .ok_or("no backup was made in this session")?;
    let backup = backup.clone();
    restore(session, &backup)
}

fn restore<T: Transport>(session: &mut Session<T>, backup: &Backup) -> Result<Vec<Table>, String> {
    let reports = session.restore(backup).map_err(|error| error.to_string())?;
    Ok(reports.iter().map(|report| report.table).collect())
}

/// What an automatic switch may write. Never the lighting, because the user wants colors
/// stored only by a click on Apply.
const AUTOMATIC: [Table; 6] = [
    Table::Macros,
    Table::Dks,
    Table::GameMode,
    Table::Keymap,
    Table::FnKeymap,
    Table::Actuation,
];

/// Writes only what differs. Nothing is written while a restore is needed. The polling rate
/// and Stability Mode are not triggers or keys, so they stay as they are.
fn switch_profile<T: Transport>(
    session: &mut Session<T>,
    config: &Config,
    name: &str,
) -> Result<(), String> {
    if session.halted() {
        return Err(Error::Halted.to_string());
    }
    let profile = load(&config.profile_dir.join(format!("{name}.json")))?;
    let allowed = AUTOMATIC.map(|table| config.writable.contains(&table).then_some(table));
    let tables: Vec<Table> = allowed.into_iter().flatten().collect();
    let mut profile = profile.only(&tables);
    let now = session
        .read_table(Table::GameMode)
        .map_err(|error| error.to_string())?;
    profile.edit(Table::GameMode, |table| {
        for byte in Performance::BYTES {
            table[byte] = now[byte];
        }
    });
    restore(session, &profile).map(drop)
}

fn load(path: &Path) -> Result<Backup, String> {
    Backup::load(path).map_err(|error| error.to_string())
}

fn save_profile<T: Transport>(
    session: &mut Session<T>,
    config: &Config,
    name: &str,
) -> Result<String, String> {
    let all = session.read_all().map_err(|error| error.to_string())?;
    let missing = all.missing();
    if config.writable.iter().any(|table| missing.contains(table)) {
        return Err(format!("the keyboard did not send {missing:?}"));
    }
    all.only(&config.writable)
        .save_as(&config.profile_dir, name, SystemTime::now().into())
        .map_err(|error| error.to_string())?;
    Ok(name.to_owned())
}

fn compare<T: Transport>(session: &mut Session<T>, path: &Path) -> Result<Vec<Table>, String> {
    let backup = load(path)?;
    let mut differs = Vec::new();
    for table in Table::ALL.into_iter().filter(|table| *table != Table::Info) {
        if let Some(saved) = backup.table(table) {
            let now = session
                .read_table(table)
                .map_err(|error| error.to_string())?;
            if !table.differences(saved, &now).is_empty() {
                differs.push(table);
            }
        }
    }
    Ok(differs)
}

/// Runs `show` between the start and end of a live animation, and returns the request
/// that ended it. Nothing is stored on the keyboard.
fn live<T: Transport>(
    session: &mut Session<T>,
    emit: &mut impl FnMut(Event),
    show: impl FnOnce(&mut Session<T>, Vec<u8>) -> Result<Option<Request>, Error>,
) -> Option<Request> {
    let shown = session.start_live().and_then(|colors| {
        emit(Event::Playing);
        show(session, colors)
    });
    let stopped = session.stop_live();
    let (next, result) = match shown {
        Ok(next) => (next, stopped),
        Err(error) => (None, Err(error)),
    };
    emit(Event::Stopped(result.map_err(|error| error.to_string())));
    next
}

/// Puts `frame` into the table `colors`, with the fixed keys on top.
fn paint(colors: &mut [u8], frame: &KeyColors, fixed: &FixedKeys) {
    for (key, color) in keys().zip(frame) {
        set_led_color(colors, key.index, *color);
    }
    let fixed = fixed.lock().unwrap_or_else(PoisonError::into_inner);
    for (&index, &color) in &*fixed {
        set_led_color(colors, index, color);
    }
}

/// Plays `gif` over and over until a request arrives.
fn play<T: Transport>(
    session: &mut Session<T>,
    gif: &Gif,
    fixed: &FixedKeys,
    requests: &Receiver<Request>,
    emit: &mut impl FnMut(Event),
) -> Option<Request> {
    live(session, emit, |session, mut colors| {
        for (frame, delay) in gif.frames.iter().zip(&gif.delays).cycle() {
            let end = Instant::now() + *delay;
            while Instant::now() < end {
                paint(&mut colors, frame, fixed);
                session.show_live(&colors)?;
                let left = end.saturating_duration_since(Instant::now());
                match requests.recv_timeout(left.min(LIVE_REPEAT)) {
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(request) => return Ok(Some(request)),
                    Err(RecvTimeoutError::Disconnected) => return Ok(None),
                }
            }
        }
        Ok(None)
    })
}

/// Runs an effect until a request arrives. `draw` is called often with the time and
/// whether a frame is due, and returns the frame if it is.
fn animate<T: Transport, D: FnMut(Instant, bool) -> io::Result<Option<KeyColors>>>(
    session: &mut Session<T>,
    fixed: &FixedKeys,
    requests: &Receiver<Request>,
    emit: &mut impl FnMut(Event),
    start: impl FnOnce() -> io::Result<D>,
) -> Option<Request> {
    live(session, emit, |session, mut colors| {
        let mut draw = start()?;
        let mut shown: Option<(Vec<u8>, Instant)> = None;
        loop {
            let now = Instant::now();
            let age = shown.as_ref().map(|(_, at)| now.duration_since(*at));
            if let Some(frame) = draw(now, age.is_none_or(|age| age >= MIN_DELAY))? {
                paint(&mut colors, &frame, fixed);
                let same = shown.as_ref().is_some_and(|(last, _)| *last == colors);
                if !same || age.is_none_or(|age| age >= LIVE_REPEAT) {
                    session.show_live(&colors)?;
                    shown = Some((colors.clone(), now));
                }
            }
            match requests.recv_timeout(INPUT_CHECK) {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(request) => return Ok(Some(request)),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
            }
        }
    })
}

/// Dark Ripple.
fn ripple(
    color: EffectColor,
    pressed: fn() -> Vec<usize>,
) -> impl FnMut(Instant, bool) -> io::Result<Option<KeyColors>> {
    let mut ripple = Ripple::new(color, pressed());
    move |now, due| {
        ripple.press(pressed(), now);
        Ok(due.then(|| ripple.frame(now)))
    }
}

/// Music sync. Listens again after a silence, because the sound may now come from another
/// device, such as headphones that were just plugged in.
fn music(
    color: EffectColor,
    listen: fn() -> io::Result<Listener>,
) -> io::Result<impl FnMut(Instant, bool) -> io::Result<Option<KeyColors>>> {
    let mut listener = Some(listen()?);
    let mut music = Music::new(color, Instant::now());
    let mut heard = Instant::now();
    Ok(move |now: Instant, due: bool| {
        match listener.as_mut().map(|listener| listener()) {
            Some(Ok(samples)) if !samples.is_empty() => {
                music.hear(&samples);
                heard = now;
            }
            Some(Err(_)) => listener = None,
            _ => {}
        }
        if now.duration_since(heard) >= LISTEN_AGAIN {
            listener = listen().ok();
            heard = now;
        }
        Ok(due.then(|| music.frame(now)))
    })
}

/// Screen sync. Goes dark while Windows hides the screen, for example when it is locked.
fn screen(
    colors: fn() -> io::Result<KeyColors>,
) -> io::Result<impl FnMut(Instant, bool) -> io::Result<Option<KeyColors>>> {
    colors()?;
    Ok(move |_, due: bool| {
        let dark = || vec![[0; 3]; keys().count()];
        Ok(due.then(|| colors().unwrap_or_else(|_| dark())))
    })
}

/// Answers one request, or polls the battery if there is none. A request that ended
/// playback is left in `next`.
fn handle<T: Transport>(
    session: &mut Session<T>,
    last: &Snapshot,
    request: Option<Request>,
    config: &Config,
    requests: &Receiver<Request>,
    next: &mut Option<Request>,
    emit: &mut impl FnMut(Event),
) -> Result<Snapshot, Error> {
    match request {
        None => {
            return Ok(Snapshot {
                info: read_info(session)?,
                ..last.clone()
            });
        }
        Some(Request::Reload | Request::Stop) => {}
        Some(Request::BackUp) => {
            let result = session.back_up();
            emit(Event::BackedUp(match &result {
                Ok((backup, path)) => Ok(SavedBackup {
                    path: path.clone(),
                    missing: backup.missing(),
                }),
                Err(error) => Err(error.to_string()),
            }));
        }
        Some(Request::ApplyLighting(draft)) => {
            emit(Event::AppliedLighting(apply_lighting(session, &draft)));
        }
        Some(Request::ApplyTriggers(draft)) => {
            emit(Event::AppliedTriggers(apply_triggers(session, &draft)));
        }
        Some(Request::ApplyKeys(draft)) => {
            emit(Event::AppliedKeys(apply_keys(session, &draft)));
        }
        Some(Request::Restore) => emit(Event::Restored(restore_session(session))),
        Some(Request::SaveProfile(name)) => {
            emit(Event::SavedProfile(save_profile(session, config, &name)));
        }
        Some(Request::Compare(path)) => {
            let result = compare(session, &path);
            emit(Event::Compared(path, result));
        }
        Some(Request::RestoreFile(path)) => {
            let result =
                load(&path).and_then(|backup| restore(session, &backup.only(&config.writable)));
            emit(Event::Restored(result));
        }
        Some(Request::SwitchProfile(name)) => {
            let result = switch_profile(session, config, &name);
            emit(Event::SwitchedProfile(name, result));
        }
        Some(Request::Play(gif)) => *next = play(session, &gif, &config.fixed, requests, emit),
        Some(Request::PlayFile(path)) => match gif_import::load(&path) {
            Ok(gif) => *next = play(session, &gif, &config.fixed, requests, emit),
            Err(error) => emit(Event::Stopped(Err(error))),
        },
        Some(Request::Ripple(color)) => {
            let start = || Ok(ripple(color, config.pressed));
            *next = animate(session, &config.fixed, requests, emit, start);
        }
        Some(Request::Music(color)) => {
            let start = || music(color, config.listen);
            *next = animate(session, &config.fixed, requests, emit, start);
        }
        Some(Request::Screen) => {
            let start = || screen(config.screen);
            *next = animate(session, &config.fixed, requests, emit, start);
        }
    }
    snapshot(session)
}

/// Runs until the sender of `requests` is dropped. `connect` returns `None` while
/// no keyboard is plugged in. `available` names the connection that `connect` would use,
/// without talking to the keyboard.
pub fn run<T: Transport>(
    mut connect: impl FnMut() -> io::Result<Option<T>>,
    available: impl Fn() -> io::Result<Option<Link>>,
    config: &Config,
    requests: &Receiver<Request>,
    mut emit: impl FnMut(Event),
) {
    // Kept while the keyboard is away, so a write cut off by a lost connection still
    // has to be restored after it comes back.
    let mut session: Option<Session<T>> = None;
    let mut online: Option<Snapshot> = None;
    let mut request = None;
    let mut next = None;
    loop {
        if (config.hub_running)() {
            online = None;
            emit(Event::State(State::HubRunning));
            // A request made meanwhile is dropped, not kept to surprise the user later.
            match requests.recv_timeout(RETRY) {
                Err(RecvTimeoutError::Disconnected) => return,
                _ => request = None,
            }
            continue;
        }
        let result = match (&mut session, online.take()) {
            (Some(session), Some(last)) => handle(
                session, &last, request, config, requests, &mut next, &mut emit,
            ),
            (existing, _) => match connect() {
                Ok(None) => {
                    emit(Event::State(State::NotFound));
                    request = match requests.recv_timeout(RETRY) {
                        Ok(request) => Some(request),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    };
                    continue;
                }
                Ok(Some(transport)) => match existing {
                    Some(session) => session
                        .reconnect(transport)
                        .and_then(|()| snapshot(session)),
                    None => Session::open(transport, &config.backup_dir, config.hub_running)
                        .and_then(|mut new| {
                            new.enable_writes(&config.writable);
                            if config.live {
                                new.enable_live();
                            }
                            let first = snapshot(&mut new);
                            *existing = Some(new);
                            first
                        }),
                },
                Err(error) => Err(error.into()),
            },
        };
        emit(Event::State(match result {
            Ok(new) => {
                online = Some(new.clone());
                State::Connected(Box::new(new))
            }
            Err(Error::NoReply(_)) => State::Silent,
            Err(other) => State::Failed(other.to_string()),
        }));
        if next.is_some() {
            request = next.take();
            continue;
        }
        let wait = if online.is_some() {
            BATTERY_POLL
        } else {
            RETRY
        };
        let end = Instant::now() + wait;
        request = loop {
            match requests.recv_timeout(PLUG_CHECK) {
                Ok(request) => break Some(request),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let current = online.as_ref().map(|last| last.link);
            if current.is_some() && available().is_ok_and(|link| link != current) {
                online = None;
                emit(Event::State(State::Searching));
                break None;
            }
            if Instant::now() >= end {
                break None;
            }
        };
    }
}
