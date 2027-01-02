use crate::{
    animation_screen::{AnimationScreen, Outcome},
    auto_profiles::Light,
    keyboard_view::{self, Look},
    keys_screen::KeysScreen,
    lighting_screen::{LightingScreen, effect_name},
    profiles_screen::{Folders, ProfilesScreen},
    theme,
    tray::{Tray, TrayEvent},
    triggers_screen::TriggersScreen,
    worker::{Event, FixedKeys, Request, Snapshot, State},
};
use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, FontId, Frame, Layout, Margin, Panel, Rect,
    RichText, Sense, Ui, UiBuilder, ViewportCommand, vec2,
};
use protocol::{DeviceInfo, KeyAction, Lighting, Link, Performance, Rgb, Table, keys};
use std::collections::BTreeMap;
use std::mem;
use std::sync::{
    PoisonError,
    mpsc::{Receiver, Sender},
};

/// Tables this app may write.
pub const WRITABLE: [Table; 8] = [
    Table::GameMode,
    Table::Keymap,
    Table::Lighting,
    Table::PerKeyRgb,
    Table::FnKeymap,
    Table::Actuation,
    Table::Dks,
    Table::Macros,
];

/// Space kept under the keyboard, the same on each screen so that it never moves.
const FOOTER: f32 = theme::DECK_HEIGHT + 2.0 * theme::GRID;
const BAR_HEIGHT: f32 = 56.0;
/// How many of the key colors the Keyboard screen shows.
const MAIN_COLORS: usize = 6;
/// Space at the left and right edge of the window.
const SIDE: i8 = 24;

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Keyboard,
    Lighting,
    Animation,
    Triggers,
    Keys,
    Profiles,
}

/// Whether an interrupted animation goes on.
#[derive(Clone, Copy, PartialEq)]
enum Resume {
    No,
    /// Once the request that interrupted it has a result.
    AfterResult,
    /// As soon as the keyboard has been read again.
    Ready,
}

/// Lighting that a rule for an app started.
struct AutoLight {
    light: Light,
    /// The user's own live effect, which comes back afterwards.
    before: Option<Request>,
}

/// The result of the last action.
struct Notice {
    text: String,
    problem: bool,
}

pub struct App {
    requests: Sender<Request>,
    events: Receiver<Event>,
    /// Names of the apps that the user settles in.
    apps: Receiver<String>,
    tray: Tray,
    /// Shared with the worker, which reads it for every live frame.
    fixed: FixedKeys,
    /// Exit was chosen, so the window may really close.
    exiting: bool,
    /// Hides the window as soon as it opens.
    pub start_hidden: bool,
    state: State,
    screen: Screen,
    lighting: LightingScreen,
    animation: AnimationScreen,
    triggers: TriggersScreen,
    keys: KeysScreen,
    profiles: ProfilesScreen,
    busy: bool,
    notice: Option<Notice>,
    /// The live effect last started.
    live: Option<Request>,
    /// `None` while the user's own choice shows.
    auto_light: Option<AutoLight>,
    resume: Resume,
}

impl App {
    pub fn new(
        requests: Sender<Request>,
        events: Receiver<Event>,
        apps: Receiver<String>,
        tray: Tray,
        fixed: FixedKeys,
        folders: Folders,
    ) -> Self {
        Self {
            requests,
            events,
            apps,
            tray,
            fixed,
            exiting: false,
            start_hidden: false,
            state: State::Searching,
            screen: Screen::Keyboard,
            lighting: LightingScreen::new(folders.gifs.clone()),
            animation: AnimationScreen::new(folders.gifs.clone()),
            triggers: TriggersScreen::default(),
            keys: KeysScreen::default(),
            profiles: ProfilesScreen::new(folders),
            busy: false,
            notice: None,
            live: None,
            auto_light: None,
            resume: Resume::No,
        }
    }

    /// Every request interrupts an animation. Those that do not replace it or the
    /// lighting let it go on afterwards.
    fn ask(&mut self, request: Request) {
        self.notice = None;
        self.resume = match &request {
            Request::Play(_)
            | Request::PlayFile(_)
            | Request::Ripple(_)
            | Request::Music(_)
            | Request::Screen => {
                self.live = Some(request.clone());
                self.take_over_light();
                Resume::No
            }
            Request::Stop | Request::Restore | Request::RestoreFile(_) => {
                self.take_over_light();
                Resume::No
            }
            _ if !self.lighting.playing => self.resume,
            Request::Reload => Resume::Ready,
            _ => Resume::AfterResult,
        };
        self.busy = self.requests.send(request).is_ok();
    }

    /// The user chose lighting by hand, which counts more than a rule until the next app.
    fn take_over_light(&mut self) {
        self.auto_light = None;
        self.profiles.auto.waiting_light = None;
    }

    fn notify(&mut self, result: Result<String, String>) {
        let problem = result.is_err();
        let text = result.unwrap_or_else(|error| error);
        self.notice = Some(Notice { text, problem });
    }

    /// Switches to the profile of the app in front, once the keyboard is free.
    fn switch_profile(&mut self) {
        while let Ok(app) = self.apps.try_recv() {
            self.profiles.auto.entered(app);
        }
        let free = match &self.state {
            State::Connected(saved) => {
                !self.busy
                    && self.resume == Resume::No
                    && !saved.needs_restore
                    && saved.info.has_tested_firmware()
            }
            _ => false,
        };
        if free && let Some(profile) = self.profiles.auto.waiting.take() {
            self.ask(Request::SwitchProfile(profile));
        } else if free && self.live_possible() {
            self.switch_light();
        }
    }

    fn live_possible(&self) -> bool {
        matches!(&self.state, State::Connected(saved) if saved.link == Link::Usb
            && saved.lighting.mode == Lighting::CUSTOM
            && !saved.needs_restore)
    }

    /// Shows the live lighting of the app in front, or the user's own again if it has none.
    fn switch_light(&mut self) {
        let Some(wanted) = self.profiles.auto.waiting_light.take() else {
            return;
        };
        if wanted.as_ref() == self.auto_light.as_ref().map(|auto| &auto.light) {
            return;
        }
        let playing = self.lighting.playing;
        let before = match self.auto_light.take() {
            Some(auto) => auto.before,
            None => self.live.clone().filter(|_| playing),
        };
        let request = match &wanted {
            None => before.clone(),
            Some(Light::Off) => None,
            Some(Light::Ripple(color)) => Some(Request::Ripple(*color)),
            Some(Light::Music(color)) => Some(Request::Music(*color)),
            Some(Light::Screen) => Some(Request::Screen),
            Some(Light::Gif(name)) => Some(Request::PlayFile(self.lighting.gif_file(name))),
        };
        self.auto_light = wanted.map(|light| AutoLight { light, before });
        // Sent without `ask`, to keep the result of the last action on screen.
        if let Some(request) = request {
            self.live = Some(request.clone());
            self.busy = self.requests.send(request).is_ok();
        } else if playing {
            self.busy = self.requests.send(Request::Stop).is_ok();
        }
    }

    /// Closing the window only hides it, so that live lighting and auto profiles go on.
    fn follow_tray(&mut self, ctx: &egui::Context) {
        if mem::take(&mut self.start_hidden) && self.tray.shown() {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        while let Some(event) = self.tray.event() {
            match event {
                TrayEvent::Open => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                TrayEvent::Exit => {
                    self.exiting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        let closing = ctx.input(|input| input.viewport().close_requested());
        if closing && !self.exiting && self.tray.shown() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.tray.window_hidden();
        }
    }

    fn go_on(&mut self) {
        let possible = self.live_possible();
        self.resume = Resume::No;
        if let Some(live) = self.live.clone().filter(|_| possible) {
            // Sent without `ask`, to keep the result of the last action on screen.
            self.busy = self.requests.send(live).is_ok();
        } else {
            self.lighting.stopped(false);
        }
    }

    fn receive(&mut self, event: Event) {
        let result = !matches!(event, Event::State(_) | Event::Playing | Event::Stopped(_));
        if result && self.resume == Resume::AfterResult {
            self.resume = Resume::Ready;
        }
        match event {
            Event::State(state) => {
                self.busy = false;
                self.state = state;
                if self.resume == Resume::Ready {
                    self.go_on();
                }
            }
            Event::BackedUp(result) => {
                self.profiles.refresh();
                self.notify(match result {
                    Ok(saved) if saved.missing.is_empty() => {
                        Ok(format!("Full backup saved to {}", saved.path.display()))
                    }
                    Ok(saved) => Err(format!(
                        "Backup saved to {}, but the keyboard did not send: {:?}",
                        saved.path.display(),
                        saved.missing
                    )),
                    Err(error) => Err(format!("Backup failed: {error}")),
                });
            }
            Event::AppliedLighting(result) => {
                if result.is_ok() {
                    self.lighting.applied();
                }
                self.notify(applied(result));
            }
            Event::AppliedTriggers(result) => {
                if result.is_ok() {
                    self.triggers.revert();
                }
                self.notify(applied(result));
            }
            Event::AppliedKeys(result) => {
                if result.is_ok() {
                    self.keys.revert();
                }
                self.notify(applied(result));
            }
            Event::Restored(result) => {
                self.profiles.outdated();
                self.profiles.refresh();
                if let Ok(written) = &result
                    && written.contains(&Table::Lighting)
                {
                    self.lighting.restored();
                }
                self.notify(match result {
                    Ok(_) => Ok("Done. The keyboard matches the saved file.".into()),
                    Err(error) => Err(format!("Not restored: {error}")),
                });
            }
            Event::SavedProfile(result) => {
                if result.is_ok() {
                    self.profiles.saved();
                }
                self.notify(match result {
                    Ok(name) => Ok(format!("Profile \"{name}\" saved.")),
                    Err(error) => Err(format!("Profile not saved: {error}")),
                });
            }
            Event::SwitchedProfile(name, result) => {
                self.profiles.outdated();
                let result = match result {
                    Ok(()) => {
                        let text = format!("Switched to the triggers and keys of \"{name}\".");
                        self.profiles.auto.switched(name);
                        Ok(text)
                    }
                    Err(error) => {
                        // If this cannot be saved, it is still off until the next start.
                        let _ = self.profiles.auto.failed();
                        Err(format!(
                            "Auto profiles are now off. Cannot use \"{name}\": {error}"
                        ))
                    }
                };
                self.notify(result);
            }
            Event::Compared(path, result) => match result {
                Ok(differs) => self.profiles.compared(&path, differs),
                Err(error) => {
                    self.profiles.outdated();
                    self.notify(Err(format!("Cannot use this file: {error}")));
                }
            },
            Event::Playing => {
                self.busy = false;
                self.lighting.playing = true;
            }
            Event::Stopped(result) => {
                if result.is_err() {
                    self.auto_light = None;
                    self.resume = Resume::No;
                }
                self.lighting.stopped(self.resume != Resume::No);
                if let Err(error) = result {
                    self.notify(Err(format!("Playing stopped: {error}")));
                }
            }
        }
    }

    /// Name and connection on the left, the screens in the middle, the keyboard's state
    /// on the right.
    fn top_bar(&mut self, ui: &mut Ui, snapshot: Option<&Snapshot>) {
        let bar = ui.max_rect();
        let cell = |layout| UiBuilder::new().max_rect(bar).layout(layout);

        let mut left = ui.new_child(cell(Layout::left_to_right(Align::Center)));
        left.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(theme::GRID);
            ui.heading("AULA F75 HE");
            theme::note(ui, connection(&self.state));
        });

        let mut right = ui.new_child(cell(Layout::right_to_left(Align::Center)));
        let ready = matches!(self.state, State::Connected(_)) && !self.busy;
        let backup = Button::new("Back up keyboard");
        if right.add_enabled(ready, backup).clicked() {
            self.ask(Request::BackUp);
        }
        if right.add_enabled(ready, Button::new("Reload")).clicked() {
            self.ask(Request::Reload);
        }
        if let Some(snapshot) = snapshot {
            right.add_space(theme::GRID);
            fact(&mut right, "Firmware", version(snapshot.info.firmware));
            right.add_space(theme::GRID);
            fact(&mut right, "Battery", battery(snapshot));
        }
        if self.busy {
            right.spinner();
        }

        // Centered between the two, which also holds in the narrowest window.
        let (from, to) = (left.min_rect().right(), right.min_rect().left());
        let space = Rect::from_x_y_ranges(from..=to, bar.y_range());
        let id = ui.scope_id().with("tabs");
        let width: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
        let place = space.shrink2(vec2(((space.width() - width) / 2.0).max(0.0), 0.0));
        let builder = UiBuilder::new()
            .max_rect(place)
            .layout(Layout::left_to_right(Align::Center));
        let mut tabs = ui.new_child(builder);
        tabs.spacing_mut().item_spacing.x = 0.0;
        for (screen, name) in [
            (Screen::Keyboard, "Keyboard"),
            (Screen::Lighting, "Lighting"),
            (Screen::Animation, "Animation"),
            (Screen::Triggers, "Triggers"),
            (Screen::Keys, "Keys"),
            (Screen::Profiles, "Profiles"),
        ] {
            self.tab(&mut tabs, bar, screen, name);
        }
        let used = tabs.min_rect().width();
        if (used - width).abs() > 0.5 {
            ui.data_mut(|data| data.insert_temp(id, used));
            ui.ctx().request_repaint();
        }
    }

    /// Text only, with a line at the bottom of the bar under the open one.
    fn tab(&mut self, ui: &mut Ui, bar: Rect, screen: Screen, name: &str) {
        let open = self.screen == screen;
        let color = if open { theme::LEGEND } else { theme::MUTED };
        let text = RichText::new(name)
            .font(FontId::new(16.0, theme::legend()))
            .color(color);
        let mut response = ui.add(Button::selectable(open, text).fill(theme::BAR));
        if self.summary(screen).flatten().is_some() {
            let dot = response.rect.right_center() + vec2(-6.0, -6.0);
            ui.painter().circle_filled(dot, 3.0, theme::CHANGED);
            response = response.on_hover_text("Has changes that are not applied yet.");
        }
        if response.clicked() {
            self.screen = screen;
        }
        let mark = if open {
            theme::LEGEND
        } else if response.hovered() {
            theme::CAP_EDGE
        } else {
            return;
        };
        let x = response.rect.shrink(12.0).x_range();
        let line = Rect::from_x_y_ranges(x, bar.bottom() - 2.0..=bar.bottom());
        ui.painter().rect_filled(line, 0, mark);
    }

    fn keyboard_screen(&self, ui: &mut Ui, snapshot: Option<&Snapshot>) {
        let height = (ui.available_height() - FOOTER).max(0.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            let lit =
                |s: &&Snapshot| s.lighting.mode == Lighting::CUSTOM && s.lighting.brightness > 0;
            let look = Look {
                colors: snapshot.filter(lit).map(|s| s.colors.as_slice()),
                actuation: snapshot.map(|s| s.actuation.as_slice()),
                ..Look::default()
            };
            keyboard_view::show(ui, &look);
        });
        ui.add_space(2.0 * theme::GRID);
        let Some(snapshot) = snapshot else { return };
        let shares = [1.0; 3];
        theme::deck(ui, theme::DECK_HEIGHT, &shares, |ui, panel| match panel {
            0 => light_facts(ui, snapshot),
            1 => travel_facts(ui, snapshot),
            _ => other_facts(ui, snapshot),
        });
    }

    fn edit_screen(&mut self, ui: &mut Ui, snapshot: Option<&Snapshot>) {
        let height = (ui.available_height() - FOOTER).max(0.0);
        if self.screen == Screen::Animation {
            let lighting = &mut self.lighting;
            match self.animation.show(ui, snapshot, lighting, height) {
                Some(Outcome::Ask(request)) if !self.busy => self.ask(request),
                Some(Outcome::Say(result)) => {
                    self.lighting.list_gifs();
                    self.notify(result);
                }
                _ => {}
            }
            return;
        }
        let Some(snapshot) = snapshot else {
            ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                keyboard_view::show(ui, &Look::default());
            });
            return;
        };
        match self.screen {
            Screen::Lighting => match self.lighting.show(ui, snapshot, height) {
                Some(Ok(request)) if !self.busy => self.ask(request),
                Some(Err(problem)) => self.notify(Err(problem)),
                _ => {}
            },
            Screen::Triggers => self.triggers.show(ui, snapshot, height),
            _ => self.keys.show(ui, snapshot, height),
        }
    }

    /// What an edit screen would change, or `None` for the other screens.
    fn summary(&self, screen: Screen) -> Option<Option<String>> {
        match screen {
            Screen::Lighting => Some(self.lighting.draft.summary()),
            Screen::Triggers => Some(self.triggers.draft.summary()),
            Screen::Keys => Some(self.keys.draft.summary()),
            Screen::Keyboard | Screen::Animation | Screen::Profiles => None,
        }
    }

    /// Fills the bottom bar of a screen without changes to apply.
    fn hint(&self) -> Option<&'static str> {
        match self.screen {
            Screen::Keyboard => {
                Some("Point at a key to see its actuation point and Rapid Trigger.")
            }
            Screen::Animation => {
                Some("Animations are saved as GIFs on this PC, not on the keyboard.")
            }
            Screen::Profiles => Some("Profiles and backups are files on this PC."),
            Screen::Lighting | Screen::Triggers | Screen::Keys => None,
        }
    }

    /// Unapplied changes and the last result on the left, Revert and Apply on the right.
    fn bottom_bar(&mut self, ui: &mut Ui, snapshot: Option<&Snapshot>) {
        let edits = snapshot.zip(self.summary(self.screen));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some((snapshot, summary)) = &edits {
                let ready = summary.is_some() && !self.busy;
                let allowed = !snapshot.needs_restore && snapshot.info.has_tested_firmware();
                let apply = theme::primary("Apply to keyboard", ready && allowed);
                if ui.add_enabled(ready && allowed, apply).clicked() {
                    self.apply();
                }
                if ui.add_enabled(ready, Button::new("Revert")).clicked() {
                    self.revert();
                }
                ui.add_space(2.0 * theme::GRID);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let two = edits.is_some() && self.notice.is_some();
                    ui.add_space(if two { theme::GRID } else { 2.0 * theme::GRID });
                    if let Some((_, summary)) = edits {
                        let (text, color) = match summary {
                            Some(changes) => (
                                format!("You changed {changes}. Not applied yet."),
                                theme::CHANGED,
                            ),
                            None => ("No changes to apply.".into(), theme::MUTED),
                        };
                        ui.label(RichText::new(text).color(color));
                    }
                    if let Some(notice) = &self.notice {
                        let color = if notice.problem {
                            theme::ALERT
                        } else {
                            theme::LEGEND
                        };
                        ui.label(RichText::new(&notice.text).color(color));
                    } else if let Some(hint) = self.hint() {
                        ui.label(RichText::new(hint).color(theme::MUTED));
                    }
                    ui.add_space(theme::GRID);
                });
            });
        });
    }

    fn apply(&mut self) {
        self.ask(match self.screen {
            Screen::Lighting => Request::ApplyLighting(self.lighting.to_apply()),
            Screen::Triggers => Request::ApplyTriggers(self.triggers.draft.clone()),
            _ => Request::ApplyKeys(self.keys.draft.clone()),
        });
    }

    fn revert(&mut self) {
        match self.screen {
            Screen::Lighting => self.lighting.revert(),
            Screen::Triggers => self.triggers.revert(),
            _ => self.keys.revert(),
        }
    }

    /// Problems that stay until they are solved, right under the top bar.
    fn alerts(&mut self, ui: &mut Ui, snapshot: Option<&Snapshot>) {
        let alert = |text: String| RichText::new(text).color(theme::ALERT);
        if let Some(problem) = connection_problem(&self.state) {
            ui.label(alert(problem));
        }
        let Some(snapshot) = snapshot else { return };
        if let Some(warning) = firmware_warning(&snapshot.info) {
            ui.label(alert(warning));
        }
        if snapshot.needs_restore {
            ui.horizontal(|ui| {
                let text = "The last write was not confirmed, so Apply is off until you restore.";
                ui.label(alert(text.into()));
                let ready = !self.busy && snapshot.info.has_tested_firmware();
                let restore = Button::new("Restore the backup");
                if ui.add_enabled(ready, restore).clicked() {
                    self.ask(Request::Restore);
                }
            });
        }
    }
}

/// The lighting as it is stored on the keyboard.
fn light_facts(ui: &mut Ui, saved: &Snapshot) {
    let light = &saved.lighting;
    theme::title(ui, "Light", |_| {});
    theme::fact_row(ui, "Effect", &effect_name(light.mode));
    theme::fact_row(ui, "Brightness", &format!("{} of 5", light.brightness));
    theme::fact_row(ui, "Speed", &format!("{} of 5", light.speed));
    if light.mode != Lighting::CUSTOM {
        return;
    }
    ui.horizontal(|ui| {
        theme::fact_name(ui, "Main colors");
        let colors = main_colors(&saved.colors);
        if colors.is_empty() {
            ui.label("All keys are dark");
        }
        for [red, green, blue] in colors {
            let (place, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
            let color = Color32::from_rgb(red, green, blue);
            ui.painter().rect_filled(place, 5, color);
        }
    });
}

/// The colors on most keys, the most used one first.
fn main_colors(colors: &[Rgb]) -> Vec<Rgb> {
    let mut counts = BTreeMap::new();
    for key in keys() {
        *counts.entry(colors[key.index]).or_insert(0) += 1;
    }
    counts.remove(&[0; 3]);
    let mut colors: Vec<(Rgb, i32)> = counts.into_iter().collect();
    colors.sort_by_key(|(_, count)| -count);
    colors.truncate(MAIN_COLORS);
    colors.into_iter().map(|(color, _)| color).collect()
}

fn travel_facts(ui: &mut Ui, saved: &Snapshot) {
    let mm = |hundredths: u16| f32::from(hundredths) / 100.0;
    let triggers = || keys().map(|key| saved.actuation[key.index].trigger);
    let (low, high) = (
        triggers().min().unwrap_or_default(),
        triggers().max().unwrap_or_default(),
    );
    let actuation = if low == high {
        format!("{:.2} mm", mm(low))
    } else {
        format!("{:.2} to {:.2} mm", mm(low), mm(high))
    };
    let rapid = keys()
        .filter(|key| saved.actuation[key.index].rapid_trigger())
        .count();
    let zones = saved.dead_zones;
    theme::title(ui, "Travel", |_| {});
    theme::fact_row(ui, "Actuation", &actuation);
    theme::fact_row(ui, "Rapid Trigger", &key_count(rapid));
    for (name, zone) in [
        ("Top dead zone", zones.top),
        ("Bottom dead zone", zones.bottom),
    ] {
        theme::fact_row(ui, name, &format!("{:.2} mm", mm(zone.into())));
    }
}

fn other_facts(ui: &mut Ui, saved: &Snapshot) {
    let rate = Performance::RATES.get(usize::from(saved.performance.rate));
    let stability = if saved.performance.stability {
        "On"
    } else {
        "Off"
    };
    let remapped = keys()
        .filter(|key| {
            let action = saved.base[key.index];
            action != KeyAction::Unset && action != KeyAction::factory(key)
        })
        .count();
    theme::title(ui, "Response and keys", |_| {});
    theme::fact_row(ui, "Polling rate", rate.unwrap_or(&"Unknown"));
    theme::fact_row(ui, "Stability Mode", stability);
    theme::fact_row(ui, "Remapped", &key_count(remapped));
}

fn key_count(count: usize) -> String {
    match count {
        0 => "No keys".into(),
        1 => "1 key".into(),
        count if count == keys().count() => "All keys".into(),
        count => format!("{count} keys"),
    }
}

/// A small name with its value below.
fn fact(ui: &mut Ui, name: &str, value: String) {
    let font = FontId::new(15.0, theme::legend());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let width = |text: &str, font: FontId| {
        let galley = ui
            .painter()
            .layout_no_wrap(text.into(), font, theme::LEGEND);
        galley.size().x
    };
    // Measured first, because a row filled from the right needs the width up front.
    let width = width(name, small).max(width(&value, font.clone())).ceil() + 1.0;
    let size = vec2(width, 36.0);
    ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        theme::note(ui, name);
        ui.label(RichText::new(value).font(font));
    });
}

fn applied(result: Result<(), String>) -> Result<String, String> {
    match result {
        Ok(()) => Ok("Applied. The keyboard confirmed the change.".into()),
        Err(error) => Err(format!("Not applied: {error}")),
    }
}

fn version(firmware: u16) -> String {
    format!("{}.{:02}", firmware / 100, firmware % 100)
}

/// Shown on every screen while the keyboard runs firmware this app was not checked on.
fn firmware_warning(info: &DeviceInfo) -> Option<String> {
    (!info.has_tested_firmware()).then(|| {
        format!(
            "This keyboard has firmware {}, but this app was only checked on {}. Values may be \
             wrong. Changes are off until the app has been checked again. Backups still work.",
            version(info.firmware),
            version(DeviceInfo::TESTED_FIRMWARE)
        )
    })
}

/// Short text under the name of the app.
fn connection(state: &State) -> &'static str {
    match state {
        State::Searching => "Looking for your keyboard",
        State::Connected(snapshot) => match snapshot.link {
            Link::Dongle => "Connected by 2.4 GHz dongle",
            Link::Usb => "Connected by USB-C",
        },
        _ => "Not connected",
    }
}

fn connection_problem(state: &State) -> Option<String> {
    Some(match state {
        State::Searching | State::Connected(_) => return None,
        State::NotFound => {
            "Keyboard not found. Plug in the 2.4 GHz dongle or a USB-C cable.".into()
        }
        State::HubRunning => "Aula Hub is running. Close it, and this app will connect.".into(),
        State::Silent => {
            "The keyboard is not answering. Press a key to wake it, and check that it is on.".into()
        }
        State::Failed(error) => format!("Cannot read the keyboard: {error}"),
    })
}

fn battery(snapshot: &Snapshot) -> String {
    match (snapshot.info.battery, snapshot.info.charging) {
        (Some(percent), true) => format!("{percent}%, charging"),
        (Some(percent), false) => format!("{percent}%"),
        (None, _) => "On cable power".into(),
    }
}

impl eframe::App for App {
    /// While a macro is recorded, its keys must not work the window too.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.keys.recording() {
            let typed = |event: &egui::Event| {
                matches!(
                    event,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Paste(_)
                )
            };
            input.events.retain(|event| !typed(event));
        }
    }

    /// Also runs while the window is minimized or hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.follow_tray(ctx);
        while let Ok(event) = self.events.try_recv() {
            self.receive(event);
        }
        if let State::Connected(saved) = &self.state {
            let colors = self.lighting.fixed_colors(saved);
            *self.fixed.lock().unwrap_or_else(PoisonError::into_inner) = colors;
        }
        self.switch_profile();
        if self.screen != Screen::Keys {
            self.keys.stop_recording();
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let snapshot = match &self.state {
            State::Connected(snapshot) => Some(snapshot.clone()),
            _ => None,
        };
        let snapshot = snapshot.as_deref();
        let bar = Frame::new()
            .fill(theme::BAR)
            .inner_margin(Margin::symmetric(SIDE, 0));
        Panel::top("top")
            .exact_size(BAR_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(bar)
            .show(ui, |ui| self.top_bar(ui, snapshot));
        let alert = connection_problem(&self.state).is_some()
            || snapshot.is_some_and(|s| s.needs_restore || !s.info.has_tested_firmware());
        if alert {
            let strip = Frame::new()
                .fill(theme::ALERT_FILL)
                .inner_margin(Margin::symmetric(SIDE, 8));
            Panel::top("alerts")
                .resizable(false)
                .show_separator_line(false)
                .frame(strip)
                .show(ui, |ui| self.alerts(ui, snapshot));
        }
        Panel::bottom("bottom")
            .min_size(BAR_HEIGHT)
            .default_size(BAR_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(bar)
            .show(ui, |ui| self.bottom_bar(ui, snapshot));
        let desk = Frame::new()
            .fill(theme::DESK)
            .inner_margin(Margin::symmetric(SIDE, 16));
        CentralPanel::default()
            .frame(desk)
            .show(ui, |ui| match self.screen {
                Screen::Keyboard => self.keyboard_screen(ui, snapshot),
                Screen::Lighting | Screen::Animation | Screen::Triggers | Screen::Keys => {
                    self.edit_screen(ui, snapshot);
                }
                Screen::Profiles => {
                    let ready = snapshot.is_some() && !self.busy;
                    let blocked = snapshot.is_some_and(|s| !s.info.has_tested_firmware());
                    if let Some(request) = self.profiles.show(ui, ready, blocked, &WRITABLE) {
                        self.ask(request);
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auto_profiles::{AutoProfiles, Light, Rule, Rules},
        draft::EffectColor,
        gif_import::Gif,
        keys_screen::Pressed,
        startup::{self, TestList},
        worker,
    };
    use device::{Backup, MockKeyboard, Transport};
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use protocol::{DeadZones, Macro, Request as Frame, SocdMode, led_color};
    use std::{
        io,
        path::Path,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread,
        time::Duration,
    };

    const NONE: usize = usize::MAX;
    /// Live effects other than GIFs, with their start buttons.
    const LIVE: [(&str, &str); 3] = [
        ("Dark Ripple", "Start Dark Ripple"),
        ("Music", "Start music sync"),
        ("Screen", "Start screen sync"),
    ];

    /// The one key held down in the ripple test.
    static DOWN: AtomicUsize = AtomicUsize::new(NONE);

    /// A mock that stays reachable from the test while the worker uses it.
    #[derive(Clone)]
    struct Shared(Arc<Mutex<MockKeyboard>>);

    impl Transport for Shared {
        fn link(&self) -> Link {
            self.0.lock().unwrap().link()
        }
        fn send(&mut self, request: &Frame) -> io::Result<()> {
            self.0.lock().unwrap().send(request)
        }
        fn receive(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            self.0.lock().unwrap().receive(timeout)
        }
        fn pause(&mut self, duration: Duration) {
            self.0.lock().unwrap().pause(duration);
        }
    }

    struct Window {
        harness: Harness<'static, App>,
        keyboard: Shared,
        backups: tempfile::TempDir,
        apps: Sender<String>,
        tray: Sender<TrayEvent>,
        startup: TestList,
    }

    /// The window wired to a worker as in `main`, with a mock holding the tables read
    /// from the real keyboard.
    fn window(plugged_in: bool, setup: impl FnOnce(&mut MockKeyboard)) -> Window {
        window_on(Link::Dongle, plugged_in, || false, setup)
    }

    fn window_on(
        link: Link,
        plugged_in: bool,
        hub_running: fn() -> bool,
        setup: impl FnOnce(&mut MockKeyboard),
    ) -> Window {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../protocol/tests/fixtures/full-backup.json");
        let real = Backup::load(&file).unwrap();
        let tables = Table::ALL.map(|table| (table, real.table(table).unwrap().to_vec()));
        let mut mock = MockKeyboard::new(link, &tables);
        setup(&mut mock);
        let keyboard = Shared(Arc::new(Mutex::new(mock)));

        let (request_tx, request_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (apps, app_rx) = mpsc::channel();
        let backups = tempfile::tempdir().unwrap();
        let startup = TestList::new(&backups.path().file_name().unwrap().to_string_lossy());
        let folders = Folders {
            backups: backups.path().to_owned(),
            profiles: backups.path().join("profiles"),
            gifs: backups.path().join("gifs"),
            sign_in: startup.0.clone(),
        };
        let fixed = FixedKeys::default();
        let config = worker::Config {
            fixed: fixed.clone(),
            backup_dir: folders.backups.clone(),
            profile_dir: folders.profiles.clone(),
            hub_running,
            writable: WRITABLE.to_vec(),
            live: true,
            pressed: || match DOWN.load(Ordering::Relaxed) {
                NONE => vec![],
                key => vec![key],
            },
            screen: || Ok(vec![[9, 8, 7]; 80]),
            listen: || {
                // Whole turns of a 50 Hz tone.
                let wave = |at: usize| (at as f32 * std::f32::consts::TAU / 960.0).sin() / 2.0;
                Ok(Box::new(move || Ok((0..960).map(wave).collect())))
            },
        };
        let connected = keyboard.clone();
        thread::spawn(move || {
            let connect = || Ok(plugged_in.then(|| connected.clone()));
            let available = || Ok(plugged_in.then(|| connected.link()));
            worker::run(connect, available, &config, &request_rx, |event| {
                let _ = event_tx.send(event);
            });
        });
        let (icon, tray) = Tray::for_test(true);
        let harness = Harness::builder()
            .with_size([1120.0, 760.0])
            .build_eframe(|cc| {
                theme::apply(&cc.egui_ctx);
                let mut app = App::new(request_tx, event_rx, app_rx, icon, fixed, folders);
                app.profiles.recycle = |files| {
                    let mut removed = files.iter().map(std::fs::remove_file);
                    removed
                        .try_for_each(|result| result)
                        .map_err(|error| error.to_string())
                };
                app
            });
        Window {
            harness,
            keyboard,
            backups,
            apps,
            tray,
            startup,
        }
    }

    impl Window {
        fn wait_until_gone(&mut self, text: &str) {
            for _ in 0..300 {
                self.harness.step();
                if self.harness.query_by_label_contains(text).is_none() {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("still shows {text:?}");
        }

        fn wait_for(&mut self, text: &str) {
            for _ in 0..300 {
                self.harness.step();
                if self.harness.query_by_label_contains(text).is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("never showed {text:?}");
        }

        fn click(&mut self, label: &str) {
            self.harness.get_by_label(label).click();
            self.harness.step();
            self.harness.step();
        }

        fn color(&self, index: usize) -> [u8; 3] {
            led_color(
                self.keyboard.0.lock().unwrap().table(Table::PerKeyRgb),
                index,
            )
            .unwrap()
        }

        /// Number of frames sent with this opcode.
        fn frames_sent(&self, opcode: u8) -> usize {
            let mock = self.keyboard.0.lock().unwrap();
            mock.sent.iter().filter(|frame| frame[1] == opcode).count()
        }

        fn choose_day(&mut self, day: &str) {
            let role = egui::Role::ComboBox;
            self.harness.get_by_role_and_label(role, "Day").click();
            self.harness.run_steps(3);
            self.click(day);
        }

        fn write_opcodes(&self) -> Vec<u8> {
            self.keyboard.0.lock().unwrap().write_opcodes()
        }

        /// Connected, on the Lighting screen.
        fn lighting(setup: impl FnOnce(&mut MockKeyboard)) -> Self {
            let mut window = window(true, setup);
            window.wait_for("Connected by 2.4 GHz dongle");
            window.click("Lighting");
            window
        }
    }

    #[test]
    fn shows_the_connected_keyboard() {
        let mut window = window(true, |_| {});
        window.wait_for("Connected by 2.4 GHz dongle");
        for text in [
            "99%",
            "1.55",
            "Custom per-key",
            "Right Shift",
            "PgDn",
            "Up arrow",
        ] {
            assert!(
                window.harness.query_by_label(text).is_some(),
                "{text} is missing"
            );
        }
    }

    #[test]
    fn backup_button_saves_a_full_backup_without_writing_to_the_keyboard() {
        let mut window = window(true, |_| {});
        window.wait_for("Connected by 2.4 GHz dongle");
        window.click("Back up keyboard");
        window.wait_for("Full backup saved to");
        let files: Vec<_> = window.backups.path().read_dir().unwrap().collect();
        assert_eq!(files.len(), 1);
        let saved = Backup::load(&files[0].as_ref().unwrap().path()).unwrap();
        assert!(saved.missing().is_empty());
        assert!(window.write_opcodes().is_empty());
    }

    #[test]
    fn warns_on_every_screen_only_when_the_firmware_is_not_the_tested_one() {
        const SCREENS: [&str; 5] = ["Lighting", "Triggers", "Keys", "Profiles", "Keyboard"];
        let mut window = window(true, |mock| mock.set_firmware(0x60, 1));
        window.wait_for("This keyboard has firmware 1.60, but this app was only checked on 1.55.");
        for screen in SCREENS {
            window.click(screen);
            let warning = window
                .harness
                .query_by_label_contains("only checked on 1.55");
            assert!(warning.is_some(), "missing on {screen}");
        }

        let mut window = Window::lighting(|_| {});
        for screen in SCREENS {
            window.click(screen);
            let warning = window.harness.query_by_label_contains("only checked on");
            assert!(warning.is_none(), "shown on {screen}");
        }
    }

    #[test]
    fn untested_firmware_turns_off_every_button_that_writes() {
        let mut window = window_on(Link::Usb, true, || false, |mock| mock.set_firmware(0x60, 1));
        window.wait_for("Changes are off");
        let off = |window: &Window, label: &str| {
            let button = window.harness.get_by_label(label);
            button.accesskit_node().is_disabled()
        };
        window.click("Triggers");
        window.click("Q");
        window.click("Rapid Trigger");
        window.wait_for("Not applied yet.");
        assert!(off(&window, "Apply to keyboard"));
        assert!(!off(&window, "Revert"));

        window.click("Lighting");
        window.wait_for("Off on this firmware.");
        for (source, start) in LIVE {
            window.click(source);
            assert!(off(&window, start), "{start}");
        }

        assert!(!off(&window, "Back up keyboard"));
        window.click("Back up keyboard");
        window.wait_for("Full backup saved");
        window.click("Profiles");
        window.click("Name");
        let name = window.harness.get_by_label("Name");
        name.type_text("Old");
        window.harness.step();
        window.click("Save profile");
        window.wait_for("Profile \"Old\" saved.");
        // Other settings on the same keyboard, so the profile has something to change.
        let info = window.table(Table::Info);
        *window.keyboard.0.lock().unwrap() = MockKeyboard::new(Link::Usb, &[(Table::Info, info)]);
        window.click("Old");
        window.wait_for("Would change:");
        assert!(off(&window, "Apply to keyboard"));
        assert!(window.write_opcodes().is_empty());
    }

    /// Everything with text or a function, with its place in the window.
    fn places(window: &Window) -> Vec<(String, Rect)> {
        let nodes = window.harness.query_all_by(|node| {
            use egui::Role::{Button, CheckBox, ColorWell, ComboBox, Label, Slider, TextInput};
            let wanted = [
                Button, CheckBox, ColorWell, ComboBox, Label, Slider, TextInput,
            ];
            wanted.contains(&node.role())
        });
        nodes
            .map(|node| {
                let access = node.accesskit_node();
                let name = access.label().or(access.value()).unwrap_or_default();
                (format!("{:?} {name}", access.role()), node.rect())
            })
            .filter(|(_, rect)| rect.is_positive())
            .collect()
    }

    /// Nothing may leave the window or cover something else.
    fn assert_tidy(window: &Window, size: egui::Vec2) {
        assert_places_tidy(&places(window), size);
    }

    fn assert_places_tidy(places: &[(String, Rect)], size: egui::Vec2) {
        let inside = Rect::from_min_size(egui::Pos2::ZERO, size).expand(0.5);
        for (index, (name, rect)) in places.iter().enumerate() {
            assert!(inside.contains_rect(*rect), "{name} {rect} leaves {size}");
            for (other, covered) in &places[index + 1..] {
                let nested = rect.contains_rect(*covered) || covered.contains_rect(*rect);
                let common = rect.intersect(*covered);
                let touching = common.width() < 1.0 || common.height() < 1.0;
                assert!(
                    nested || touching,
                    "{name} {rect} covers {other} {covered} at {size}"
                );
            }
        }
    }

    const SIZES: [egui::Vec2; 3] = [
        vec2(1080.0, 640.0),
        vec2(1120.0, 760.0),
        vec2(1920.0, 1040.0),
    ];

    #[test]
    fn the_lighting_screen_fits_every_window_size_when_it_is_fullest() {
        for firmware in [0x55, 0x60] {
            let mut window = window_on(
                Link::Usb,
                true,
                || false,
                |mock| {
                    mock.set_firmware(firmware, 1);
                },
            );
            window.wait_for("Connected by USB-C");
            window.click("Lighting");
            let State::Connected(saved) = &window.harness.state().state else {
                panic!("connected");
            };
            let saved = saved.clone();
            let gif = Gif {
                name: "a file with quite a long name.gif".into(),
                frames: vec![vec![[1, 2, 3]; 80]; 110],
                delays: vec![Duration::from_millis(100); 110],
            };
            let lighting = &mut window.harness.state_mut().lighting;
            lighting.open_gif(&saved, gif);
            (0..9).for_each(|red| lighting.used([red, 0, 0]));
            window.click("Back up keyboard");
            window.wait_for("Full backup saved");
            for source in ["GIF", "Dark Ripple", "Music", "Screen"] {
                window.click(source);
                if source == "Dark Ripple" {
                    window.click("One color");
                }
                for size in SIZES {
                    window.harness.set_size(size);
                    window.harness.run_steps(4);
                    assert_tidy(&window, size);
                }
            }
            window.click("Fixed keys");
            window.click("Invert");
            for size in SIZES {
                window.harness.set_size(size);
                window.harness.run_steps(4);
                window.harness.get_by_label("80 fixed keys.");
                assert_tidy(&window, size);
            }
            let mut effect = saved.lighting.clone();
            effect.mode = 1;
            let draft = &mut window.harness.state_mut().lighting.draft;
            draft.set_lighting(&saved.lighting, &effect);
            draft.effect_color = Some(EffectColor::One([1, 2, 3]));
            for size in SIZES {
                window.harness.set_size(size);
                window.harness.run_steps(4);
                window.harness.get_by_label("Pick");
                assert_tidy(&window, size);
            }
        }
    }

    #[test]
    fn the_keyboard_never_moves_between_screens() {
        let mut window = window(true, |_| {});
        window.wait_for("Connected by 2.4 GHz dongle");
        for size in SIZES {
            window.harness.set_size(size);
            let mut corners = vec![];
            for screen in ["Keyboard", "Lighting", "Animation", "Triggers", "Keys"] {
                window.click(screen);
                window.harness.run_steps(2);
                let place = |key| window.harness.get_by_label(key).rect();
                corners.push((place("Esc"), place("Right arrow")));
            }
            assert!(
                corners.iter().all(|c| *c == corners[0]),
                "{size}: {corners:?}"
            );
        }
    }

    #[test]
    fn the_other_screens_fit_every_window_size_when_they_are_fullest() {
        for firmware in [0x55, 0x60] {
            let mut window = window(true, |mock| mock.set_firmware(firmware, 1));
            window.wait_for("Connected by 2.4 GHz dongle");
            let check = |window: &mut Window| {
                for size in SIZES {
                    window.harness.set_size(size);
                    window.harness.run_steps(4);
                    assert_tidy(window, size);
                }
            };
            check(&mut window);

            window.click("Animation");
            window.click("G");
            (0..12).for_each(|_| window.click("Copy frame"));
            (0..9).for_each(|red| window.harness.state_mut().lighting.used([red, 0, 0]));
            window.click("Back up keyboard");
            window.wait_for("Full backup saved");
            window.harness.get_by_label("Not saved");
            check(&mut window);
            window.click("Play preview");
            check(&mut window);
            window.click("Motion");
            check(&mut window);
            window.click("Color");

            window.click("Triggers");
            check(&mut window);
            window.click("Q");
            window.click("Rapid Trigger");
            window.click("W");
            window.wait_for("Selected keys differ.");
            let saved = window.saved();
            let triggers = &mut window.harness.state_mut().triggers;
            // The switch with the longest name.
            triggers.edit_selected(&saved, |key| key.axis = 2);
            check(&mut window);
            window.click("Performance");
            window.click("Stability Mode");
            check(&mut window);

            window.click("Keys");
            check(&mut window);
            let keys = &mut window.harness.state_mut().keys;
            keys.pair(&saved, 49, 51, SocdMode::Last);
            window.click("D");
            window.wait_for("When both are held");
            check(&mut window);
            window.click("While holding Fn");
            check(&mut window);
            window.click("Base");
            window.click("E");
            window.click("Macro");
            check(&mut window);
            window.harness.state_mut().keys.pressed = Pressed(Vec::new);
            window.click("Record");
            check(&mut window);
            window.click("Stop recording");
            (0..4).for_each(|_| window.click("Use"));
            check(&mut window);
            window.click("Reset key");
            for kind in ["Hold/Tap", "Toggle", "DKS"] {
                window.click(kind);
                check(&mut window);
                window.click(&format!("Use {kind} on E"));
                check(&mut window);
                window.click("Reset key");
            }

            window.click("Profiles");
            check(&mut window);
            let profiles = &mut window.harness.state_mut().profiles;
            profiles.select_for_test("a profile with a name of forty letters..", &Table::ALL);
            check(&mut window);
            window.click("Delete");
            check(&mut window);
            window.click("Keep");
            let long = "n".repeat(40);
            let folder = window.backups.path().join("profiles");
            std::fs::create_dir_all(&folder).unwrap();
            let text = "{\"created\": \"2027-09-30T23:59:59+00:00\"}";
            std::fs::write(folder.join(format!("{long}.json")), text).unwrap();
            window.harness.state_mut().profiles.refresh();
            check(&mut window);

            // Opening the backups ends the choice of a profile behind them.
            window.click("Full backups");
            window.click("Close");
            for size in SIZES {
                window.harness.set_size(size);
                window.harness.run_steps(4);
                let behind = places(&window);
                window.click("Full backups");
                let check = |window: &mut Window| {
                    window.harness.run_steps(4);
                    let mut shown = places(window);
                    for place in &behind {
                        if let Some(at) = shown.iter().position(|other| other == place) {
                            shown.remove(at);
                        }
                    }
                    assert!(shown.len() > 5, "the window shows");
                    assert_places_tidy(&shown, size);
                };
                check(&mut window);
                window.click("Delete all of this day");
                check(&mut window);
                window.click("Close");
            }
        }
    }

    #[test]
    fn explains_a_missing_and_a_sleeping_keyboard() {
        window(false, |_| {}).wait_for("Keyboard not found");
        window(true, |mock| mock.silent = Some(Table::Info))
            .wait_for("The keyboard is not answering");
    }

    #[test]
    fn follows_the_cable_within_seconds_and_keeps_the_draft() {
        let mut window = Window::lighting(|_| {});
        window.click("Q");
        window.keyboard.0.lock().unwrap().link = Link::Usb;
        window.wait_for("Connected by USB-C");
        window.wait_for("You changed 1 key. Not applied yet.");
        window.keyboard.0.lock().unwrap().link = Link::Dongle;
        window.wait_for("Connected by 2.4 GHz dongle");
    }

    #[test]
    fn stays_off_the_keyboard_while_aula_hub_runs() {
        use std::sync::atomic::AtomicBool;
        static HUB: AtomicBool = AtomicBool::new(true);
        let mut window = window_on(Link::Dongle, true, || HUB.load(Ordering::Relaxed), |_| {});
        window.wait_for("Aula Hub is running. Close it");
        assert!(window.keyboard.0.lock().unwrap().sent.is_empty());
        HUB.store(false, Ordering::Relaxed);
        window.wait_for("Connected by 2.4 GHz dongle");
        HUB.store(true, Ordering::Relaxed);
        window.keyboard.0.lock().unwrap().sent.clear();
        window.click("Reload");
        window.wait_for("Aula Hub is running. Close it");
        assert!(window.keyboard.0.lock().unwrap().sent.is_empty());
    }

    #[test]
    fn painting_stays_a_draft_until_apply() {
        let mut window = Window::lighting(|_| {});
        let before = window.color(33);
        window.click("Q");
        window.wait_for("You changed 1 key. Not applied yet.");
        assert!(window.harness.query_by_label("Q, changed").is_some());
        assert!(window.write_opcodes().is_empty());

        window.click("Revert");
        window.wait_for("No changes to apply.");
        assert!(window.harness.query_by_label("Q, changed").is_none());

        window.click("Q");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        window.wait_for("No changes to apply.");
        assert_eq!(
            (before, window.color(33)),
            ([0x69, 0x11, 0xF9], [255, 255, 255])
        );
        assert_eq!(window.write_opcodes(), [0x24], "the effect was not touched");
        assert!(window.backups.path().join("writes.jsonl").exists());
    }

    #[test]
    fn trigger_edits_change_only_the_selected_keys() {
        let mut window = Window::lighting(|_| {});
        window.click("Triggers");
        let before = window
            .keyboard
            .0
            .lock()
            .unwrap()
            .table(Table::Actuation)
            .to_vec();
        window.click("Select WASD");
        window.click("W, selected");
        window.click("Q");
        window.wait_for("4 keys selected.");
        window.click("Rapid Trigger");
        window.wait_for("You changed 4 keys. Not applied yet.");
        let State::Connected(saved) = window.harness.state().state.clone() else {
            panic!()
        };
        window
            .harness
            .state_mut()
            .triggers
            .edit_selected(&saved, |key| key.trigger = 100);
        assert!(window.write_opcodes().is_empty());
        window.click("Apply to keyboard");
        window.wait_for("Applied.");

        let mut expected = before;
        for index in [33, 49, 50, 51] {
            expected[index * 8..index * 8 + 8].copy_from_slice(&[6, 0, 100, 0, 30, 0, 30, 0]);
        }
        assert_eq!(
            window.keyboard.0.lock().unwrap().table(Table::Actuation),
            expected
        );
        assert_eq!(window.write_opcodes(), [0x27]);

        window.click("Rapid Trigger");
        window.wait_for("You changed 4 keys.");
        window.click("Revert");
        window.wait_for("No changes to apply.");
    }

    /// Clicks a slider at a share of its width.
    fn drag_slider(window: &mut Window, label: &str, share: f32) {
        let rect = window
            .harness
            .get_by_role_and_label(egui::Role::Slider, label)
            .rect();
        let to = egui::pos2(rect.left() + share * rect.width(), rect.center().y);
        window.harness.drag_at(to);
        window.harness.step();
        window.harness.drop_at(to);
        window.harness.run_steps(3);
    }

    #[test]
    fn press_and_release_move_together_only_when_asked() {
        let mut window = Window::lighting(|_| {});
        window.click("Triggers");
        window.click("Q");
        window.click("W");
        window.click("Rapid Trigger");
        let saved = window.saved();
        let keys = |window: &Window| {
            let draft = &window.harness.state().triggers.draft;
            [33, 34].map(|index| {
                let key = draft.key(&saved.actuation, index);
                (key.press, key.release)
            })
        };
        assert_eq!(keys(&window), [(30, 30); 2]);
        drag_slider(&mut window, "Press", 0.5);
        let [(press, release), other] = keys(&window);
        assert!(press > 100 && release == 30, "{press} {release}");
        assert_eq!(other, (press, release));

        window.click("Same press and release");
        window.harness.run_steps(2);
        assert_eq!(keys(&window), [(press, press); 2]);
        drag_slider(&mut window, "Release", 0.2);
        let [(press, release), other] = keys(&window);
        assert!(press == release && press < 100, "{press} {release}");
        assert_eq!(other, (press, release));
        assert!(window.write_opcodes().is_empty());
    }

    #[test]
    fn a_color_from_the_screen_paints_and_is_offered_again() {
        let mut window = Window::lighting(|_| {});
        window.harness.state_mut().lighting.color_at_mouse = || Some([1, 2, 3]);
        let saved = window.saved();
        let q = |window: &Window| {
            let lighting = &window.harness.state().lighting;
            lighting.colors_on_screen(&saved)[q()]
        };
        // A click on the button alone picks nothing.
        window.click("Pick");
        window.click("Q");
        window.harness.run_steps(2);
        assert_eq!(q(&window), [255; 3]);

        let from = window.harness.get_by_label("Pick").rect().center();
        window.harness.drag_at(from);
        window.harness.step();
        window.harness.hover_at(egui::pos2(-500.0, 40.0));
        window.harness.run_steps(2);
        window.harness.drop_at(egui::pos2(-500.0, 40.0));
        window.harness.run_steps(2);
        window.click("Q, changed");
        window.harness.run_steps(2);
        assert_eq!(q(&window), [1, 2, 3]);

        window.click("Recent color #FFFFFF");
        window.click("Q, changed");
        window.harness.run_steps(2);
        assert_eq!(q(&window), [255; 3]);
        window.harness.get_by_label("Recent color #010203");
        assert!(window.write_opcodes().is_empty());
    }

    #[test]
    fn the_switch_picker_changes_only_the_switch_of_selected_keys() {
        let mut window = Window::lighting(|_| {});
        window.click("Triggers");
        let mut expected = window.table(Table::Actuation);
        assert!(window.harness.query_by_label("Fitted switch").is_none());
        window.click("Q");
        let combo = egui::Role::ComboBox;
        window
            .harness
            .get_by_role_and_label(combo, "Fitted switch")
            .click();
        window.wait_for("Dragon King Magnetic");
        window.click("Dragon King Magnetic");
        window.wait_for("You changed 1 key. Not applied yet.");
        assert!(window.write_opcodes().is_empty());
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        expected[33 * 8] = 1;
        assert_eq!(window.table(Table::Actuation), expected);
        assert_eq!(window.write_opcodes(), [0x27]);

        // The first selected key is already Black King, and Q must still follow.
        window.click("Select all");
        window
            .harness
            .get_by_role_and_label(combo, "Fitted switch")
            .click();
        window.harness.step();
        window.harness.step();
        let choices = window.harness.get_all_by_label("Black King Magnetic");
        choices.last().unwrap().click();
        window.wait_for("You changed 1 key. Not applied yet.");
    }

    #[test]
    fn dead_zones_are_written_alone_and_bad_values_never_are() {
        let mut window = Window::lighting(|_| {});
        window.click("Triggers");
        let State::Connected(saved) = window.harness.state().state.clone() else {
            panic!()
        };
        let try_zones = |window: &mut Window, top, bottom| {
            let draft = &mut window.harness.state_mut().triggers.draft;
            draft.set_dead_zones(saved.dead_zones, DeadZones { top, bottom });
            window.harness.step();
            window.click("Apply to keyboard");
        };
        try_zones(&mut window, 51, 30);
        window.wait_for("Not applied: the top dead zone is out of range");
        assert!(window.write_opcodes().is_empty());
        try_zones(&mut window, 10, 30);
        window.wait_for("Applied.");
        assert_eq!(window.write_opcodes(), [0x21]);
        let mock = window.keyboard.0.lock().unwrap();
        assert_eq!(
            mock.table(Table::GameMode)[5..15],
            [6, 0, 0, 10, 30, 0, 1, 0, 0, 1]
        );
    }

    #[test]
    fn performance_changes_only_its_own_bytes() {
        let mut window = Window::lighting(|_| {});
        window.click("Triggers");
        let before = window.table(Table::GameMode);
        window.click("Performance");
        window.click("Stability Mode");
        window.wait_for("You changed the performance. Not applied yet.");
        window
            .harness
            .get_by_role_and_label(egui::Role::ComboBox, "Polling rate")
            .click();
        window.harness.run_steps(3);
        window.click("1 kHz");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        assert_eq!(window.write_opcodes(), [0x21]);
        let mut expected = before;
        // As Aula Hub stored 1 kHz and Stability Mode off.
        (expected[5], expected[11]) = (3, 0);
        assert_eq!(window.table(Table::GameMode), expected);

        let wrong = Performance {
            rate: 7,
            stability: true,
        };
        let saved = window.saved();
        let draft = &mut window.harness.state_mut().triggers.draft;
        draft.set_performance(saved.performance, wrong);
        window.harness.step();
        window.click("Apply to keyboard");
        window.wait_for("Not applied: the polling rate is out of range");
        assert_eq!(window.table(Table::GameMode), expected);
    }

    #[test]
    fn changing_an_effect_sends_the_chosen_color_not_the_reported_one() {
        let mut window = Window::lighting(|_| {});
        let State::Connected(saved) = window.harness.state().state.clone() else {
            panic!()
        };
        let wanted = Lighting {
            mode: 1,
            ..saved.lighting.clone()
        };
        window
            .harness
            .state_mut()
            .lighting
            .draft
            .set_lighting(&saved.lighting, &wanted);
        window.harness.step();
        window.click("One color");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        let last_write = |window: &Window| {
            let mock = window.keyboard.0.lock().unwrap();
            mock.sent.iter().rfind(|frame| frame[1] == 0x23).unwrap()[8..20].to_vec()
        };
        assert_eq!(
            last_write(&window),
            [1, 255, 0, 0, 255, 0, 0, 0, 0, 5, 4, 0]
        );

        // A later change to something else must keep the red.
        let State::Connected(saved) = window.harness.state().state.clone() else {
            panic!()
        };
        let dimmer = Lighting {
            brightness: 2,
            ..saved.lighting.clone()
        };
        window
            .harness
            .state_mut()
            .lighting
            .draft
            .set_lighting(&saved.lighting, &dimmer);
        window.harness.step();
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        assert_eq!(
            last_write(&window),
            [1, 255, 0, 0, 255, 0, 0, 0, 0, 2, 4, 0]
        );
    }

    #[test]
    fn an_open_gif_plays_on_screen_until_paused_and_apply_stores_the_frame_on_screen() {
        let mut window = Window::lighting(|_| {});
        let saved = window.saved();
        let gif = Gif {
            name: "test.gif".into(),
            frames: [10, 20, 30].map(|red| vec![[red, 0, 0]; 80]).to_vec(),
            delays: vec![Duration::from_millis(100); 3],
        };
        window.harness.state_mut().lighting.open_gif(&saved, gif);
        let on_screen = |window: &Window| {
            let lighting = &window.harness.state().lighting;
            lighting.colors_on_screen(&saved)[0][0]
        };
        let mut seen = vec![];
        for _ in 0..40 {
            window.harness.step();
            seen.push(on_screen(&window));
        }
        seen.dedup();
        assert!(
            seen.windows(4).any(|part| part == [10, 20, 30, 10]),
            "{seen:?}"
        );
        let draft = &window.harness.state().lighting.draft;
        assert!(draft.summary().is_none(), "a moving GIF changes nothing");

        window.click("Pause preview");
        let paused = on_screen(&window);
        window.harness.run_steps(20);
        assert_eq!(on_screen(&window), paused);
        window.click("Play preview");
        window.harness.run_steps(3);
        window.click("Pause preview");
        let shown = on_screen(&window);
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        assert_eq!(window.color(0), [shown, 0, 0]);
    }

    fn moving_gif() -> Gif {
        Gif {
            name: "test.gif".into(),
            frames: [10, 20, 30].map(|red| vec![[red, 0, 0]; 80]).to_vec(),
            delays: vec![Duration::from_millis(70); 3],
        }
    }

    #[test]
    fn a_gif_goes_on_after_a_save_and_stop_brings_the_own_colors_back() {
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Lighting");
        let saved = window.saved();
        let lighting = &mut window.harness.state_mut().lighting;
        lighting.open_gif(&saved, moving_gif());
        window.harness.step();
        // A paused frame is a change, until it plays again.
        window.click("Pause preview");
        window.wait_for("Not applied yet.");
        let stored = window.table(Table::PerKeyRgb);
        window.click("Play on keyboard");
        window.wait_for("Playing on the keyboard.");
        window.wait_for("No changes to apply.");
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..200 {
            window.harness.step();
            thread::sleep(Duration::from_millis(3));
            let mock = window.keyboard.0.lock().unwrap();
            seen.extend(mock.live.as_ref().and_then(|live| led_color(live, 0)));
        }
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(window.harness.state().lighting.draft.summary().is_none());

        // Other settings interrupt it only for a moment.
        let moves_again = |window: &mut Window| {
            window.wait_for("Playing on the keyboard.");
            let live = |window: &Window| {
                let mock = window.keyboard.0.lock().unwrap();
                mock.live.as_ref().and_then(|live| led_color(live, 0))
            };
            let mut seen = std::collections::BTreeSet::new();
            for _ in 0..200 {
                window.harness.step();
                thread::sleep(Duration::from_millis(3));
                seen.extend(live(window));
            }
            assert_eq!(seen.len(), 3, "{seen:?}");
            assert!(window.harness.state().lighting.playing);
        };
        let speed = window.table(Table::Lighting)[10];
        let saved = window.saved();
        let mut faster = saved.lighting.clone();
        faster.speed = (speed + 1) % 6;
        let draft = &mut window.harness.state_mut().lighting.draft;
        draft.set_lighting(&saved.lighting, &faster);
        window.harness.step();
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        moves_again(&mut window);
        assert_eq!(window.table(Table::Lighting)[10], faster.speed);
        window.click("Back up keyboard");
        window.wait_for("Full backup saved");
        moves_again(&mut window);
        window.click("Reload");
        window.harness.run_steps(2);
        moves_again(&mut window);

        // A built-in effect ends it without an error.
        let saved = window.saved();
        let mut off = saved.lighting.clone();
        off.mode = 1;
        let draft = &mut window.harness.state_mut().lighting.draft;
        draft.set_lighting(&saved.lighting, &off);
        window.harness.step();
        window.click("Apply to keyboard");
        window.wait_for("No changes to apply.");
        window.harness.run_steps(50);
        thread::sleep(Duration::from_millis(100));
        window.harness.run_steps(5);
        assert!(!window.harness.state().lighting.playing);
        assert!(window.harness.query_by_label_contains("stopped").is_none());
        let saved = window.saved();
        let mut custom = saved.lighting.clone();
        custom.mode = Lighting::CUSTOM;
        let draft = &mut window.harness.state_mut().lighting.draft;
        draft.set_lighting(&saved.lighting, &custom);
        window.harness.step();
        window.click("Apply to keyboard");
        window.wait_for("No changes to apply.");
        window.wait_for("Play on keyboard");
        window.click("Play on keyboard");
        moves_again(&mut window);

        window.click("Stop");
        window.wait_for("Play on keyboard");
        window.wait_for("Play preview");
        assert_eq!(window.keyboard.0.lock().unwrap().live, None);
        assert_eq!(window.table(Table::PerKeyRgb), stored);
        assert!(!window.write_opcodes().contains(&0x24));
        let lighting = &window.harness.state().lighting;
        assert_eq!(lighting.colors_on_screen(&saved), saved.colors);
        assert!(lighting.draft.summary().is_none());
    }

    #[test]
    fn a_gif_frame_fills_the_draft_and_applies() {
        let mut window = Window::lighting(|_| {});
        let State::Connected(saved) = window.harness.state().state.clone() else {
            panic!()
        };
        let gif = Gif {
            name: "test.gif".into(),
            frames: vec![vec![[1, 2, 3]; 80]; 4],
            delays: vec![Duration::from_millis(70); 4],
        };
        window.harness.state_mut().lighting.open_gif(&saved, gif);
        window.harness.step();
        window.click("Pause preview");
        window.wait_for("You changed 80 keys. Not applied yet.");
        assert!(
            window
                .harness
                .query_by_role_and_label(egui::Role::Slider, "Frame of test.gif")
                .is_some()
        );
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        assert_eq!((window.color(0), window.color(108)), ([1, 2, 3], [1, 2, 3]));
        assert_eq!(
            window.color(13),
            [0, 0, 0],
            "records without a key are untouched"
        );
    }

    #[test]
    fn a_bad_readback_blocks_apply_and_offers_a_restore() {
        let mut window = Window::lighting(|mock| mock.corrupt = Some((Table::PerKeyRgb, 200)));
        window.click("Q");
        window.click("Apply to keyboard");
        window.wait_for("did not read back as written");
        window.wait_for("Apply is off until you restore");
        window.wait_for("You changed 1 key");
        let writes = window.keyboard.0.lock().unwrap().sent.len();
        window.click("Apply to keyboard");
        assert_eq!(window.keyboard.0.lock().unwrap().sent.len(), writes);

        window.keyboard.0.lock().unwrap().corrupt = None;
        window.click("Restore the backup");
        window.wait_for("Done. The keyboard matches");
        assert_eq!(window.color(33), [0x69, 0x11, 0xF9]);
        // The new state follows just after the result.
        window.wait_until_gone("Apply is off");
    }

    #[test]
    fn a_connection_lost_during_a_write_still_needs_a_restore_afterwards() {
        let mut window = Window::lighting(|mock| mock.writes_left = Some(5));
        window.click("Q");
        window.click("Apply to keyboard");
        window.wait_for("Not applied: the keyboard did not answer");
        window.keyboard.0.lock().unwrap().writes_left = None;
        window.wait_for("Apply is off until you restore");
        window.click("Restore the backup");
        window.wait_for("Done. The keyboard matches");
    }

    impl Window {
        fn saved(&self) -> Snapshot {
            match &self.harness.state().state {
                State::Connected(saved) => (**saved).clone(),
                other => panic!("{other:?}"),
            }
        }

        fn table(&self, table: Table) -> Vec<u8> {
            self.keyboard.0.lock().unwrap().table(table).to_vec()
        }
    }

    #[test]
    fn keys_are_remapped_on_their_own_layer_only() {
        let mut window = Window::lighting(|_| {});
        window.click("Keys");
        window.wait_for("Experimental");
        let (mut base, mut fn_layer) = (window.table(Table::Keymap), window.table(Table::FnKeymap));
        let saved = window.saved();
        window.click("Caps Lock");
        window.wait_for("Caps Lock acts as");
        let keys = &mut window.harness.state_mut().keys;
        keys.remap(&saved, 48, KeyAction::Key(0x45));
        keys.remap(&saved, 85, KeyAction::Key(0x45));
        window.wait_for("You changed 1 key. Not applied yet.");
        assert!(window.write_opcodes().is_empty());
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        base[48 * 4..48 * 4 + 4].copy_from_slice(&[2, 0, 0x45, 0]);
        assert_eq!(window.table(Table::Keymap), base, "the Fn key stays");
        assert_eq!(window.write_opcodes(), [0x22]);

        window.click("While holding Fn");
        let saved = window.saved();
        let keys = &mut window.harness.state_mut().keys;
        keys.remap(&saved, 42, KeyAction::Media(0xE2));
        keys.remap(&saved, 0, KeyAction::Key(0x45));
        window.wait_for("You changed 1 key. Not applied yet.");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        fn_layer[42 * 4..42 * 4 + 4].copy_from_slice(&[3, 0xE2, 0, 0]);
        assert_eq!(
            window.table(Table::FnKeymap),
            fn_layer,
            "built-in functions stay"
        );
        assert_eq!(window.table(Table::Keymap), base);
    }

    #[test]
    fn a_socd_pair_is_made_and_ended_on_both_keys() {
        let mut window = Window::lighting(|_| {});
        window.click("Keys");
        let original = window.table(Table::Keymap);
        let saved = window.saved();
        let keys = &mut window.harness.state_mut().keys;
        keys.pair(&saved, 49, 51, SocdMode::Last);
        keys.pair(&saved, 49, 50, SocdMode::Last);
        keys.pair(&saved, 1, 50, SocdMode::Last);
        window.wait_for("You changed 2 keys. Not applied yet.");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        let mut paired = original.clone();
        for index in [49, 51] {
            paired[index * 4..index * 4 + 4].copy_from_slice(&[11, 3, 4, 7]);
        }
        assert_eq!(window.table(Table::Keymap), paired);

        window.click("D");
        window.wait_for("When both are held");
        assert!(window.harness.query_by_label("A, selected").is_some());
        let saved = window.saved();
        let keys = &mut window.harness.state_mut().keys;
        keys.remap(&saved, 51, KeyAction::Key(0x45));
        keys.unpair(&saved, 51);
        window.wait_for("You changed 2 keys. Not applied yet.");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        assert_eq!(window.table(Table::Keymap), original);
    }

    /// Picks `choice` in the list with this name.
    fn choose(window: &mut Window, list: &str, choice: &str) {
        let combo = egui::Role::ComboBox;
        let list = window.harness.get_by_role_and_label(combo, list);
        list.click();
        window.harness.run_steps(3);
        let row = window.harness.get_all_by_label(choice).last().unwrap();
        // Works for rows that are scrolled out of view, too.
        row.click_accesskit();
        window.harness.run_steps(3);
    }

    #[test]
    fn advanced_keys_are_stored_as_aula_hub_stores_them() {
        let mut window = Window::lighting(|_| {});
        window.click("Keys");
        let (original, records) = (window.table(Table::Keymap), window.table(Table::Dks));
        window.click("Z");
        window.click("Hold/Tap");
        window.click("Use Hold/Tap on Z");
        window.click("X");
        window.click("Toggle");
        window.click("Use Toggle on X");

        window.click("C");
        window.click("DKS");
        window.click("Use DKS on C");
        choose(&mut window, "DKS key 1", "5");
        window.click("DKS key 1, Reset: Off");
        choose(&mut window, "DKS key 2", "6");
        window.click("DKS key 2, Press: Off");
        window.click("DKS key 2, Reset: Off");
        choose(&mut window, "DKS key 3", "7");
        window.click("DKS key 3, Bottom: Off");
        window.click("DKS key 3, Bottom: Tap");
        window.wait_for("You changed 3 keys. Not applied yet.");
        assert!(window.write_opcodes().is_empty());
        window.click("Apply to keyboard");
        window.wait_for("Applied.");

        let mut keymap = original.clone();
        for (index, record) in [
            (65, [0x09, 0xE1, 0x1D, 0x28]),
            (66, [0x0A, 0x1B, 0, 0]),
            (67, [0x08, 0, 0, 0]),
        ] {
            keymap[index * 4..index * 4 + 4].copy_from_slice(&record);
        }
        assert_eq!(window.table(Table::Keymap), keymap);
        let mut wanted = records;
        wanted[..16].copy_from_slice(&[
            0x10, 0x1E, 0x1E, 0x10, 0, 0x22, 0, 0x23, 0, 0x24, 0, 0, 0x12, 0x50, 0x10, 0x03,
        ]);
        assert_eq!(window.table(Table::Dks), wanted);
        assert_eq!(
            window.write_opcodes(),
            [0x28, 0x22],
            "the record comes first"
        );

        // Only the record changes, and it still counts as a change of that key.
        window.keyboard.0.lock().unwrap().sent.clear();
        window.wait_for("DKS key 2, Press: Tap");
        window.click("DKS key 2, Press: Tap");
        window.wait_for("You changed 1 key. Not applied yet.");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        wanted[12] = 0x30;
        assert_eq!(window.table(Table::Dks), wanted);
        assert_eq!(window.write_opcodes(), [0x28]);

        // A second DKS key gets a record of its own.
        window.click("V");
        window.click("Use DKS on V");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        assert_eq!(window.table(Table::Keymap)[68 * 4..][..4], [8, 1, 0, 0]);
        assert_eq!(window.table(Table::Dks)[..16], wanted[..16]);

        window.wait_for("DKS key 1, Press: Hold");
        for key in ["Z", "X", "C", "V"] {
            window.click(key);
            window.click("Reset key");
            window.harness.run_steps(2);
        }
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        assert_eq!(window.table(Table::Keymap), original);
    }

    #[test]
    fn rapid_shift_is_stored_on_both_keys() {
        let mut window = Window::lighting(|_| {});
        window.click("Keys");
        window.click("N");
        choose(&mut window, "Pair with", "M");
        choose(
            &mut window,
            "When both are held",
            "Deeper key wins (Rapid Shift)",
        );
        window.wait_for("You changed 2 keys. Not applied yet.");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        let keymap = window.table(Table::Keymap);
        for index in [70, 71] {
            assert_eq!(keymap[index * 4..][..4], [0x0C, 0, 0x11, 0x10]);
        }
    }

    #[test]
    fn a_profile_brings_back_saved_settings() {
        let mut window = Window::lighting(|_| {});
        window.click("Profiles");
        window
            .harness
            .get_by_role_and_label(egui::Role::TextInput, "Name")
            .click();
        window.harness.step();
        window
            .harness
            .get_by_role_and_label(egui::Role::TextInput, "Name")
            .type_text("Game 1");
        window.harness.step();
        window.click("Save profile");
        window.wait_for("Profile \"Game 1\" saved.");
        assert!(window.write_opcodes().is_empty());

        window.click("Lighting");
        window.click("Q");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        window.keyboard.0.lock().unwrap().sent.clear();

        window.click("Profiles");
        window.click("Game 1");
        window.wait_for("Would change: key colors.");
        assert!(window.write_opcodes().is_empty());
        window.click("Apply to keyboard");
        window.wait_for("Done. The keyboard matches");
        assert_eq!(window.color(33), [0x69, 0x11, 0xF9]);
        assert_eq!(window.write_opcodes(), [0x24]);
        window.click("Game 1");
        window.wait_for("The keyboard already matches it.");
    }

    /// Record number of Q.
    fn q() -> usize {
        protocol::keys().find(|key| key.label == "Q").unwrap().index
    }

    #[test]
    fn an_automatic_switch_keeps_the_polling_rate_and_stability_mode() {
        let mut window = window_with_rules(Link::Usb);
        let mut table = window.table(Table::GameMode);
        let top = table[8];
        (table[5], table[8], table[11]) = (3, top + 1, 0);
        let mut mock = window.keyboard.0.lock().unwrap();
        mock.set_table(Table::GameMode, &table);
        drop(mock);
        window.apps.send("game.exe".into()).unwrap();
        window.wait_for("Switched to the triggers and keys of \"Game\".");
        table[8] = top;
        assert_eq!(window.table(Table::GameMode), table);
    }

    /// A window with profiles "Typing", the settings it starts with, and "Game", where Q
    /// types X and G is red. Auto profiles go from one to the other.
    fn window_with_rules(link: Link) -> Window {
        let mut window = window_on(link, true, || false, |_| {});
        window.wait_for("Connected by");
        window.click("Profiles");
        window.harness.get_by_label("Name").focus();
        window.harness.step();
        window.harness.get_by_label("Name").type_text("Typing");
        window.harness.step();
        window.click("Save profile");
        window.wait_for("Profile \"Typing\" saved.");
        let folder = window.backups.path().join("profiles");
        let mut text = std::fs::read_to_string(folder.join("Typing.json")).unwrap();
        for (field, index, record) in [
            ("keymap", q(), "02001b00".to_owned()),
            ("per_key", 53, format!("{:02x}ff0000", 53)),
        ] {
            let start = text.find(&format!("\"{field}\"")).unwrap() + field.len() + 2;
            let start = start + text[start..].find('"').unwrap() + 1 + 8 * index;
            text.replace_range(start..start + 8, &record);
        }
        std::fs::write(folder.join("Game.json"), text).unwrap();
        window.harness.state_mut().profiles.refresh();
        let rules = Rules {
            on: true,
            others: Some("Typing".into()),
            others_light: None,
            apps: vec![Rule {
                app: "game.exe".into(),
                profile: Some("Game".into()),
                light: None,
            }],
        };
        let auto = &mut window.harness.state_mut().profiles.auto;
        auto.change(rules).unwrap();
        window
    }

    #[test]
    fn deleting_a_profile_asks_first_and_takes_it_out_of_the_rules() {
        let mut window = window_with_rules(Link::Dongle);
        let file = window.backups.path().join("profiles/Game.json");
        window.click("Details");
        window.click("Game");
        window.wait_for("Would change:");
        window.click("Delete");
        window.wait_for("Delete the profile \"Game\"? Auto profiles use it.");
        window.click("Keep");
        assert!(file.exists());
        window.click("Delete");
        window.click("Move to Recycle Bin");
        window.wait_for("The profile \"Game\" is in the Recycle Bin.");
        assert!(!file.exists());
        assert!(window.harness.query_by_label("Game").is_none());
        let rules = &window.harness.state().profiles.auto.rules;
        assert!(rules.on);
        assert_eq!(rules.others.as_deref(), Some("Typing"));
        assert_eq!(rules.apps[0].profile, None);
        assert!(window.write_opcodes().is_empty());
    }

    #[test]
    fn a_profile_that_cannot_be_deleted_stays_in_the_list_and_the_rules() {
        let mut window = window_with_rules(Link::Dongle);
        window.harness.state_mut().profiles.recycle = |_| Err("in use".into());
        window.click("Details");
        window.click("Game");
        window.wait_for("Would change:");
        window.click("Delete");
        window.click("Move to Recycle Bin");
        window.wait_for("Not everything was deleted: in use.");
        window.harness.get_by_label("Game");
        let rules = &window.harness.state().profiles.auto.rules;
        assert_eq!(rules.apps[0].profile.as_deref(), Some("Game"));
    }

    #[test]
    fn backups_are_listed_by_day_and_unchanged_ones_are_deleted_together() {
        let mut window = Window::lighting(|_| {});
        let folder = window.backups.path().to_owned();
        let real = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../protocol/tests/fixtures/full-backup.json");
        for name in ["20200101-100000", "20200101-110000", "20200102-120000"] {
            let to = folder.join(format!("f75he-backup-{name}-000.json"));
            std::fs::copy(&real, to).unwrap();
        }
        let left = || {
            let files = std::fs::read_dir(&folder).unwrap().flatten();
            let names = files.map(|file| file.file_name().to_string_lossy().into_owned());
            let mut names: Vec<_> = names.filter(|name| name.contains("-2020")).collect();
            names.sort();
            names
        };
        window.harness.state_mut().profiles.refresh();
        window.click("Profiles");
        assert!(window.harness.query_by_label_contains(":00:00,").is_none());
        window.click("Full backups");
        window.choose_day("Thursday 2 January 2020 (1)");
        window.harness.get_by_label("12:00:00, No changes");
        assert!(
            window
                .harness
                .query_by_label_contains("10:00:00,")
                .is_none()
        );
        window.choose_day("Wednesday 1 January 2020 (2)");
        window.harness.get_by_label("10:00:00, First backup");
        window
            .harness
            .get_by_label("2 backups, 10:00:00 to 11:00:00.");
        window.click("Delete unchanged ones");
        window.wait_for("Delete 1 backup?");
        window.click("Move to Recycle Bin");
        window.wait_for("1 backup is in the Recycle Bin.");
        let kept = [
            "f75he-backup-20200101-100000-000.json",
            "f75he-backup-20200102-120000-000.json",
        ];
        assert_eq!(left(), kept);
        window.click("10:00:00, First backup");
        window.wait_for("The keyboard already matches it.");
        window.click("Delete");
        window.click("Move to Recycle Bin");
        window.wait_for("1 backup is in the Recycle Bin.");
        assert_eq!(left(), kept[1..]);
        window.click("Close");
        assert!(window.harness.query_by_label("Day").is_none());
    }

    #[test]
    fn opening_a_chosen_app_switches_triggers_and_keys_but_never_colors() {
        let mut window = window_with_rules(Link::Dongle);
        let action = |window: &Window| window.table(Table::Keymap)[4 * q() + 2];
        let (typing, colors) = (action(&window), window.table(Table::PerKeyRgb));
        window.apps.send("game.exe".into()).unwrap();
        window.wait_for("Switched to the triggers and keys of \"Game\".");
        assert_eq!(action(&window), 0x1B);
        window.apps.send("mail.exe".into()).unwrap();
        window.wait_for("Switched to the triggers and keys of \"Typing\".");
        assert_eq!(action(&window), typing);
        // Another app with the same profile writes nothing.
        let writes = window.frames_sent(0x22);
        window.apps.send("chat.exe".into()).unwrap();
        window.harness.run_steps(5);
        thread::sleep(Duration::from_millis(100));
        window.harness.run_steps(5);
        assert_eq!(window.frames_sent(0x22), writes);
        assert_eq!(window.write_opcodes(), [0x22], "no other table");
        assert_eq!(window.table(Table::PerKeyRgb), colors);
    }

    #[test]
    fn a_failed_switch_turns_auto_profiles_off() {
        let mut window = window_with_rules(Link::Dongle);
        std::fs::remove_file(window.backups.path().join("profiles/Game.json")).unwrap();
        window.apps.send("game.exe".into()).unwrap();
        window.wait_for("Auto profiles are now off. Cannot use \"Game\"");
        assert!(!window.harness.state().profiles.auto.rules.on);
        assert!(window.write_opcodes().is_empty());
    }

    #[test]
    fn music_goes_on_after_an_automatic_switch() {
        let mut window = window_with_rules(Link::Usb);
        window.harness.state_mut().ask(Request::Screen);
        window.click("Lighting");
        window.wait_for("Playing on the keyboard.");
        window.apps.send("game.exe".into()).unwrap();
        window.wait_for("Switched to the triggers and keys");
        window.wait_for("Playing on the keyboard.");
        assert_eq!(window.table(Table::Keymap)[4 * q() + 2], 0x1B);
        let before = window.frames_sent(0x32);
        let goes_on = (0..400).any(|_| {
            thread::sleep(Duration::from_millis(5));
            window.frames_sent(0x32) > before
        });
        assert!(goes_on);
    }

    /// Adds rules for lighting only: Screen for game.exe, `others` for all without a rule.
    fn window_with_lights(link: Link, others: Option<Light>) -> Window {
        let mut window = window_on(link, true, || false, |_| {});
        window.wait_for("Connected by");
        window.click("Lighting");
        let rule = |app: &str, light| Rule {
            app: app.into(),
            profile: None,
            light,
        };
        let rules = Rules {
            on: true,
            others: None,
            others_light: others,
            apps: vec![
                rule("game.exe", Some(Light::Screen)),
                rule("lost.exe", Some(Light::Gif("gone.gif".into()))),
            ],
        };
        let auto = &mut window.harness.state_mut().profiles.auto;
        auto.change(rules).unwrap();
        window.harness.run_steps(3);
        window
    }

    const H: usize = 54;

    fn settle_in(window: &mut Window, app: &str) {
        window.apps.send(app.into()).unwrap();
        window.harness.run_steps(2);
    }

    #[test]
    fn an_app_brings_its_lighting_and_leaving_ends_it_without_storing_anything() {
        let mut window = window_with_lights(Link::Usb, None);
        let stored = window.table(Table::PerKeyRgb);
        settle_in(&mut window, "mail.exe");
        assert!(!window.harness.state().busy, "nothing to change");
        settle_in(&mut window, "game.exe");
        assert!(shows_live(&mut window, H, [9, 8, 7]));
        window.wait_for("Playing on the keyboard.");
        settle_in(&mut window, "mail.exe");
        window.wait_for("Stop brings your colors back.");
        assert_eq!(window.keyboard.0.lock().unwrap().live, None);
        assert_eq!(window.table(Table::PerKeyRgb), stored);
        assert_eq!(window.write_opcodes(), [0x32, 0x36]);
    }

    #[test]
    fn the_own_live_effect_comes_back_after_the_app() {
        let red = Request::Ripple(EffectColor::One([255, 0, 0]));
        let mut window = window_with_lights(Link::Usb, None);
        window.harness.state_mut().ask(red.clone());
        assert!(shows_live(&mut window, H, [255, 0, 0]));
        settle_in(&mut window, "game.exe");
        assert!(shows_live(&mut window, H, [9, 8, 7]));
        settle_in(&mut window, "mail.exe");
        assert!(shows_live(&mut window, H, [255, 0, 0]));

        // "No live effect" stops the own one, and it stays away after Stop by hand.
        window.click("Stop");
        window.wait_for("Stop brings your colors back.");
        let rules = Rules {
            others_light: Some(Light::Off),
            ..window.harness.state().profiles.auto.rules.clone()
        };
        let auto = &mut window.harness.state_mut().profiles.auto;
        auto.change(rules).unwrap();
        window.harness.state_mut().ask(red);
        assert!(shows_live(&mut window, H, [255, 0, 0]));
        settle_in(&mut window, "mail.exe");
        window.wait_for("Stop brings your colors back.");
    }

    #[test]
    fn stop_by_hand_wins_until_the_next_app_and_switching_off_ends_the_lighting() {
        let mut window = window_with_lights(Link::Usb, None);
        settle_in(&mut window, "game.exe");
        window.wait_for("Playing on the keyboard.");
        window.click("Stop");
        window.wait_for("Stop brings your colors back.");
        settle_in(&mut window, "mail.exe");
        assert!(!window.harness.state().busy);
        settle_in(&mut window, "game.exe");
        window.wait_for("Playing on the keyboard.");
        window.harness.state_mut().profiles.auto.failed().unwrap();
        window.wait_for("Stop brings your colors back.");
    }

    #[test]
    fn a_missing_gif_is_reported_and_the_app_goes_on() {
        let mut window = window_with_lights(Link::Usb, None);
        settle_in(&mut window, "lost.exe");
        window.wait_for("Playing stopped:");
        settle_in(&mut window, "game.exe");
        window.wait_for("Playing on the keyboard.");
    }

    #[test]
    fn lighting_for_apps_stays_off_over_the_dongle() {
        let mut window = window_with_lights(Link::Dongle, None);
        settle_in(&mut window, "game.exe");
        window.harness.run_steps(5);
        thread::sleep(Duration::from_millis(50));
        window.harness.run_steps(5);
        assert!(!window.harness.state().busy);
        assert!(window.write_opcodes().is_empty());
    }

    #[test]
    fn a_rule_switches_keys_and_lighting_together() {
        let mut window = window_with_rules(Link::Usb);
        let mut rules = window.harness.state().profiles.auto.rules.clone();
        rules.apps[0].light = Some(Light::Screen);
        let auto = &mut window.harness.state_mut().profiles.auto;
        auto.change(rules).unwrap();
        settle_in(&mut window, "game.exe");
        assert!(shows_live(&mut window, H, [9, 8, 7]));
        assert_eq!(window.table(Table::Keymap)[4 * q() + 2], 0x1B);
        settle_in(&mut window, "mail.exe");
        window.wait_for("Switched to the triggers and keys of \"Typing\".");
        window.click("Lighting");
        window.wait_for("Stop brings your colors back.");
        assert_eq!(window.keyboard.0.lock().unwrap().live, None);
    }

    #[test]
    fn auto_profiles_are_set_up_on_the_profiles_screen() {
        let mut window = window_with_rules(Link::Dongle);
        let auto = &mut window.harness.state_mut().profiles.auto;
        auto.change(Rules::default()).unwrap();
        window.apps.send("shooter.exe".into()).unwrap();
        window.click("Auto profiles");
        window.click("Add an app");
        window.click("shooter.exe");
        window.click("Profile for shooter.exe");
        window
            .harness
            .get_all_by_label("Game")
            .last()
            .unwrap()
            .click();
        window.harness.run_steps(3);
        window.click("Lighting for shooter.exe");
        window.click("Dark Ripple");
        window.harness.run_steps(3);
        window.click("One color");
        window.click("Switch profiles automatically");
        window.harness.run_steps(2);
        let wanted = Rules {
            on: true,
            others: None,
            others_light: None,
            apps: vec![Rule {
                app: "shooter.exe".into(),
                profile: Some("Game".into()),
                light: Some(Light::Ripple(EffectColor::One([255, 0, 0]))),
            }],
        };
        assert_eq!(window.harness.state().profiles.auto.rules, wanted);
        let saved = AutoProfiles::load(window.backups.path().join("profiles"));
        assert_eq!(saved.rules, wanted);
        for size in SIZES {
            window.harness.set_size(size);
            window.harness.run_steps(4);
            assert_tidy(&window, size);
        }
        window.click("Remove");
        window.harness.run_steps(2);
        assert!(window.harness.state().profiles.auto.rules.apps.is_empty());

        // Long names stay in their column.
        let long = Rule {
            app: "a program with a very long name.exe".into(),
            profile: Some("a profile with quite a long name too".into()),
            light: Some(Light::Gif("a file with quite a long name.gif".into())),
        };
        let rules = Rules {
            apps: vec![long],
            ..wanted
        };
        let auto = &mut window.harness.state_mut().profiles.auto;
        auto.change(rules).unwrap();
        for size in SIZES {
            window.harness.set_size(size);
            window.harness.run_steps(4);
            assert_tidy(&window, size);
            let places = places(&window);
            let right = |end: &str| {
                let found = places.iter().filter(|(name, _)| name.ends_with(end));
                found.map(|(_, rect)| rect.right()).fold(0.0, f32::max)
            };
            let inside = size.x - f32::from(SIDE) - 2.0 * theme::GRID;
            assert!(right("Remove") <= inside, "{size}");
        }
    }

    fn test_gif() -> Gif {
        Gif {
            name: "test.gif".into(),
            frames: vec![vec![[1, 2, 3]; 80], vec![[4, 5, 6]; 80]],
            delays: vec![Duration::from_millis(70); 2],
        }
    }

    #[test]
    fn a_gif_plays_over_usb_and_stores_nothing() {
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Lighting");
        let stored = window.table(Table::PerKeyRgb);
        let saved = window.saved();
        window
            .harness
            .state_mut()
            .lighting
            .open_gif(&saved, test_gif());
        window.harness.step();
        window.click("Play on keyboard");
        window.wait_for("Playing on the keyboard.");
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..60 {
            thread::sleep(Duration::from_millis(10));
            let mock = window.keyboard.0.lock().unwrap();
            seen.extend(mock.live.as_ref().and_then(|live| led_color(live, 33)));
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [[1, 2, 3], [4, 5, 6]]);
        window.click("Stop");
        window.wait_for("Play on keyboard");
        assert_eq!(window.keyboard.0.lock().unwrap().live, None);
        assert_eq!(window.table(Table::PerKeyRgb), stored);
        assert_eq!(window.write_opcodes(), [0x32, 0x36]);
    }

    #[test]
    fn dark_ripple_runs_over_usb_in_one_color_and_stores_nothing() {
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Lighting");
        let stored = window.table(Table::PerKeyRgb);
        window.click("Dark Ripple");
        window.click("One color");
        window.click("Start Dark Ripple");
        window.wait_for("Playing on the keyboard.");
        let g = |window: &Window| {
            let mock = window.keyboard.0.lock().unwrap();
            mock.live.as_ref().and_then(|live| led_color(live, 53))
        };
        let shows = |window: &Window, wanted: fn([u8; 3]) -> bool| {
            (0..200).any(|_| {
                thread::sleep(Duration::from_millis(5));
                g(window).is_some_and(wanted)
            })
        };
        assert!(shows(&window, |color| color == [255, 0, 0]));
        DOWN.store(53, Ordering::Relaxed);
        assert!(shows(&window, |color| color[0] < 200 && color[1..] == [0, 0]));
        assert!(
            shows(&window, |color| color == [255, 0, 0]),
            "light returns"
        );
        DOWN.store(NONE, Ordering::Relaxed);

        window.click("Stop");
        window.wait_for("Start Dark Ripple");
        assert_eq!(window.keyboard.0.lock().unwrap().live, None);
        assert_eq!(window.table(Table::PerKeyRgb), stored);
        assert_eq!(window.write_opcodes(), [0x32, 0x36]);
    }

    #[test]
    fn music_and_screen_sync_run_over_usb_go_on_after_a_save_and_store_nothing() {
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Lighting");
        let stored = window.table(Table::PerKeyRgb);
        let shows = |window: &Window, index: usize, wanted: fn([u8; 3]) -> bool| {
            (0..400).any(|_| {
                thread::sleep(Duration::from_millis(5));
                let mock = window.keyboard.0.lock().unwrap();
                let color = mock.live.as_ref().and_then(|live| led_color(live, index));
                color.is_some_and(wanted)
            })
        };
        for (source, start) in &LIVE[1..] {
            window.click(source);
            window.click(start);
            window.wait_for("Playing on the keyboard.");
            let (index, wanted): (usize, fn([u8; 3]) -> bool) = match *source {
                // The bass tone lights the left side in red.
                "Music" => (0, |color| color[0] > 200),
                _ => (53, |color| color == [9, 8, 7]),
            };
            assert!(shows(&window, index, wanted), "{source}");
            window.click("Back up keyboard");
            window.wait_for("Full backup saved");
            window.wait_for("Playing on the keyboard.");
            assert!(shows(&window, index, wanted), "{source} goes on");
            window.click("Stop");
            window.wait_for(start);
            assert_eq!(window.keyboard.0.lock().unwrap().live, None);
        }
        assert_eq!(window.table(Table::PerKeyRgb), stored);
        let opcodes = window.write_opcodes();
        assert!(opcodes.iter().all(|op| [0x32, 0x36].contains(op)));
    }

    #[test]
    fn a_saved_gif_opens_from_the_library_and_can_be_removed() {
        let mut window = Window::lighting(|_| {});
        let folder = window.backups.path().join("gifs");
        std::fs::create_dir_all(&folder).unwrap();
        let file = window.backups.path().join("dot.gif");
        let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255]));
        image.save(&file).unwrap();
        crate::gif_library::add(&folder, &file).unwrap();
        window.harness.state_mut().lighting = LightingScreen::new(folder.clone());
        window.harness.step();

        window.click("Saved GIFs");
        window.click("dot.gif");
        window.wait_for("You changed 80 keys.");
        assert!(window.harness.query_by_label("Pause preview").is_none());
        window.click("Remove");
        window.wait_for("No changes to apply.");
        assert!(crate::gif_library::list(&folder).is_empty());
        assert!(folder.join("removed/dot.gif").exists());
        assert!(window.write_opcodes().is_empty());
    }

    /// Waits until the keyboard shows `color` on a key in a live frame.
    fn shows_live(window: &mut Window, index: usize, color: [u8; 3]) -> bool {
        (0..300).any(|_| {
            thread::sleep(Duration::from_millis(5));
            window.harness.step();
            let mock = window.keyboard.0.lock().unwrap();
            let live = mock.live.as_ref();
            live.and_then(|live| led_color(live, index)) == Some(color)
        })
    }

    #[test]
    fn fixed_keys_keep_their_color_during_a_live_effect_and_nothing_is_stored() {
        const G: usize = 53;
        const H: usize = 54;
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Lighting");
        let stored = window.table(Table::PerKeyRgb);
        let own = window.color(G);
        window.click("Fixed keys");
        window.click("G");
        window.harness.get_by_label("1 fixed key.");
        window.harness.get_by_label("G, selected");
        window.click("Screen");
        window.click("Start screen sync");
        window.wait_for("Playing on the keyboard.");
        assert!(shows_live(&mut window, H, [9, 8, 7]), "others move");
        assert!(shows_live(&mut window, G, own), "G keeps its color");

        // Painted and chosen anew while the effect goes on.
        window.harness.state_mut().lighting.brush = [1, 2, 3];
        window.click("Paint");
        window.click("G");
        assert!(shows_live(&mut window, G, [1, 2, 3]));
        window.click("Fixed keys");
        window.click("H");
        assert!(shows_live(&mut window, H, window_color(&stored, H)));
        window.click("Clear");
        assert!(shows_live(&mut window, G, [9, 8, 7]), "moves again");
        assert!(window.harness.state().lighting.playing);

        window.click("Stop");
        window.wait_for("Start screen sync");
        assert_eq!(window.table(Table::PerKeyRgb), stored);
        let opcodes = window.write_opcodes();
        assert!(opcodes.iter().all(|op| [0x32, 0x36].contains(op)));
    }

    fn window_color(table: &[u8], index: usize) -> [u8; 3] {
        led_color(table, index).unwrap()
    }

    #[test]
    fn a_gif_moves_around_fixed_keys_and_a_pause_leaves_them_alone() {
        const G: usize = 53;
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Lighting");
        let saved = window.saved();
        let own = window.color(G);
        window.click("Fixed keys");
        window.click("G");
        let lighting = &mut window.harness.state_mut().lighting;
        lighting.open_gif(&saved, moving_gif());
        assert_eq!(lighting.colors_on_screen(&saved)[G], own);
        assert_ne!(lighting.colors_on_screen(&saved)[G + 1], own);
        window.harness.step();
        window.click("Play on keyboard");
        window.wait_for("Playing on the keyboard.");
        assert!(shows_live(&mut window, G, own));

        window.harness.state_mut().lighting.brush = [1, 2, 3];
        window.click("Paint");
        window.click("G");
        window.click("H");
        assert!(shows_live(&mut window, G, [1, 2, 3]));
        window.harness.get_by_label_contains("You changed 1 key.");
        window.click("Stop");
        window.wait_for("Play on keyboard");
        window.click("Play preview");
        window.click("Pause preview");
        window.harness.get_by_label_contains("You changed 80 keys.");
        let lighting = &window.harness.state().lighting;
        assert_eq!(lighting.colors_on_screen(&saved)[G], [1, 2, 3]);
        window.click("Play preview");
        window.harness.get_by_label_contains("You changed 1 key.");
    }

    #[test]
    fn an_animation_is_painted_played_and_stored_only_as_a_file() {
        const G: usize = 53;
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Animation");
        window.harness.state_mut().lighting.brush = [255, 0, 0];
        window.click("G");
        window.click("Add frame");
        window.harness.state_mut().lighting.brush = [0, 0, 255];
        window.click("G");
        window.harness.get_by_label("Frame 2 of 2");
        window.click("Play on keyboard");
        window.wait_for("Playing on the keyboard.");
        assert!(shows_live(&mut window, G, [255, 0, 0]));
        assert!(shows_live(&mut window, G, [0, 0, 255]));
        window.click("Stop");
        window.wait_for("Play on keyboard");
        let opcodes = window.write_opcodes();
        assert_eq!(opcodes, [0x32, 0x36], "nothing stored");

        let save = |window: &mut Window| {
            window.click("Save");
            window.wait_for("Saved as Blink.gif.");
        };
        let field = egui::Role::TextInput;
        window.harness.get_by_role(field).focus();
        window.harness.step();
        window.harness.get_by_role(field).type_text("Blink");
        window.harness.run_steps(3);
        save(&mut window);
        assert!(window.harness.query_by_label("Not saved").is_none());

        // A change, saved to the same file, and the file opened again.
        window.click("Frame 1 of 2");
        window.click("Copy frame");
        window.harness.get_by_label("Not saved");
        save(&mut window);
        window.click("New");
        window.harness.get_by_label("Frame 1 of 1");
        window.click("Open");
        window.click("Blink.gif");
        window.wait_for("Frame 3 of 3");
        window.click("Undo");
        window.harness.get_by_label("Frame 1 of 1");
        window.click("Lighting");
        window.click("Saved GIFs");
        window.harness.get_by_label("Blink.gif");
    }

    #[test]
    fn a_motion_fills_the_timeline_and_can_be_undone() {
        let mut window = window_on(Link::Usb, true, || false, |_| {});
        window.wait_for("Connected by USB-C");
        window.click("Animation");
        window.click("G");
        window.click("Motion");
        window.click("Pattern");
        window.click("Wave");
        window.click("Direction");
        window.click("Down");
        window.click("Create");
        // The preview may already have moved on.
        window.wait_for("Frame 20 of 20");
        window.click("Play on keyboard");
        window.wait_for("Stop");
        window.click("Stop");
        window.wait_for("Play on keyboard");
        assert_eq!(window.write_opcodes(), [0x32, 0x36], "nothing stored");
        window.click("Undo");
        window.harness.get_by_label("Frame 1 of 1");
    }

    #[test]
    fn a_long_timeline_is_reached_by_clicks_alone() {
        let mut window = window(false, |_| {});
        window.click("Animation");
        (0..29).for_each(|_| window.click("Add frame"));
        window.harness.get_by_label("Frame 30 of 30");
        for number in (1..30).rev() {
            window.click(&format!("Frame {number} of 30"));
        }
        for number in 2..=30 {
            window.click(&format!("Frame {number} of 30"));
        }
        // The keyboard is not needed for painting, only for playing.
        window.click("G");
        window.harness.get_by_label("Not saved");
        window.click("Play on keyboard");
        assert!(!window.harness.state().busy);
    }

    #[test]
    fn a_shortcut_is_stored_the_way_aula_hub_does_and_can_be_removed() {
        let mut window = window(true, |_| {});
        window.wait_for("Connected by 2.4 GHz dongle");
        window.click("Keys");
        window.click("F8");
        window.click("Macro");
        window.click("Use");
        window.wait_for("You changed 1 key");
        window.harness.get_by_label("1. Ctrl down");
        window.harness.get_by_label("4. Ctrl up");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        // The macro first, so that the key never plays an empty one.
        assert_eq!(window.write_opcodes(), [0x25, 0x22]);
        let keyboard = window.keyboard.0.lock().unwrap();
        assert_eq!(keyboard.table(Table::Keymap)[32..36], [6, 0, 0, 1]);
        let macros = keyboard.table(Table::Macros).to_vec();
        drop(keyboard);
        assert_eq!(macros[..8], [0x90, 1, 0, 0, 0, 0, 0, 0]);
        let expected = [
            8, 0, 0, 0, 10, 0, 0xE0, 0xB0, 10, 0, 6, 0xB0, 10, 0, 6, 0x30, 10, 0, 0xE0, 0x30, 0,
        ];
        assert_eq!(macros[400..421], expected);

        window.wait_for("4 of 27 steps");
        window.click("Remove step 2");
        window.wait_for("2 of 27 steps");
        window.harness.get_by_label("2. Ctrl up");
        window.click("Reset key");
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        let keyboard = window.keyboard.0.lock().unwrap();
        assert_eq!(keyboard.table(Table::Keymap)[32..36], [0; 4]);
    }

    #[test]
    fn a_macro_is_recorded_until_the_button_or_another_key() {
        static HELD: AtomicUsize = AtomicUsize::new(NONE);
        let mut window = window(true, |_| {});
        window.wait_for("Connected by 2.4 GHz dongle");
        window.harness.state_mut().keys.pressed = Pressed(|| match HELD.load(Ordering::Relaxed) {
            NONE => vec![],
            key => vec![key],
        });
        window.click("Keys");
        window.click("F8");
        window.click("Macro");
        window.click("Record");
        // H and J, as they come from the keyboard, also reach the window.
        for index in [54, 55] {
            HELD.store(index, Ordering::Relaxed);
            window.harness.key_press(egui::Key::Tab);
            window.harness.step();
            HELD.store(NONE, Ordering::Relaxed);
            window.harness.step();
        }
        window.harness.get_by_label("4 of 27 steps");
        window.click("Stop recording");
        window.wait_for("1. H down");
        window.harness.get_by_label("4. J up");

        window.click("Record");
        window.click("F9");
        assert!(!window.harness.state().keys.recording());
        window.click("F8, changed");
        window.wait_for("1. H down");
        window.click("Record");
        window.click("Lighting");
        assert!(!window.harness.state().keys.recording());
    }

    #[test]
    fn macros_share_the_space_and_unused_ones_make_room() {
        let mut window = window(true, |mock| {
            // 20 steps that no key plays.
            let mut macros = vec![Macro::default(); 100];
            macros[5] = Macro::shortcut(&[4; 10], 10);
            let table = Macro::build_table(&macros).unwrap();
            mock.set_table(Table::Macros, &table);
        });
        window.wait_for("Connected by 2.4 GHz dongle");
        window.click("Keys");
        let saved = window.saved();
        let draft = &mut window.harness.state_mut().keys.draft;
        let long = Macro::shortcut(&[4, 5, 6, 7, 8, 9], 10);
        draft.set_macro(&saved, 8, 0, long.clone());
        assert_eq!(draft.macros()[&5], Macro::default(), "made room");
        assert_eq!(draft.free_slot(&saved), Some(1));
        assert_eq!(draft.macro_room(&saved, 1), 14);
        draft.set_macro(&saved, 9, 1, Macro::shortcut(&[4; 8], 10));
        assert!(!draft.macros().contains_key(&1), "does not fit");
        window.harness.step();
        window.click("Apply to keyboard");
        window.wait_for("Applied.");
        let stored = window.keyboard.0.lock().unwrap();
        let macros = Macro::parse_table(stored.table(Table::Macros)).unwrap();
        assert_eq!(macros[0], long);
        assert!(macros[1..].iter().all(|one| one.steps.is_empty()));
    }

    /// Presses the X of the window and returns what the app asks Windows to do.
    fn press_x(window: &mut Window) -> Vec<ViewportCommand> {
        let root = egui::ViewportId::ROOT;
        let info = window.harness.input_mut().viewports.entry(root);
        info.or_default().events.push(egui::ViewportEvent::Close);
        window.harness.step();
        commands(window)
    }

    fn commands(window: &Window) -> Vec<ViewportCommand> {
        let output = window.harness.output();
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone()
    }

    #[test]
    fn closing_the_window_hides_it_and_only_exit_ends_the_app() {
        use ViewportCommand::{CancelClose, Close, Focus, Minimized, Visible};
        let mut window = window(true, |_| {});
        window.wait_for("Connected by 2.4 GHz dongle");
        assert_eq!(press_x(&mut window), [CancelClose, Visible(false)]);
        let info = window.harness.input_mut().viewports.values_mut();
        info.for_each(|info| info.events.clear());

        window.tray.send(TrayEvent::Open).unwrap();
        window.harness.step();
        assert_eq!(commands(&window), [Visible(true), Minimized(false), Focus]);

        window.tray.send(TrayEvent::Exit).unwrap();
        window.harness.step();
        assert_eq!(commands(&window), [Close]);
        assert_eq!(press_x(&mut window), [], "closes");
    }

    #[test]
    fn opened_by_windows_it_hides_once_if_it_has_an_icon() {
        use ViewportCommand::{Focus, Minimized, Visible};
        for (icon, expected) in [(true, vec![Visible(false)]), (false, vec![])] {
            let mut window = window(true, |_| {});
            let (tray, sender) = Tray::for_test(icon);
            window.harness.state_mut().tray = tray;
            window.harness.state_mut().start_hidden = true;
            window.harness.step();
            assert_eq!(commands(&window), expected);
            sender.send(TrayEvent::Open).unwrap();
            window.harness.step();
            assert_eq!(commands(&window), [Visible(true), Minimized(false), Focus]);
        }
    }

    #[test]
    fn starting_with_windows_is_off_until_ticked() {
        let mut window = window(false, |_| {});
        let list = window.startup.0.clone();
        window.click("Profiles");
        window.click("Auto profiles");
        assert!(!startup::is_on(&list));
        window.click("Start with Windows");
        assert!(startup::is_on(&list));
        window.click("Start with Windows");
        assert!(!startup::is_on(&list));
    }

    #[test]
    fn the_window_really_closes_when_there_is_no_icon() {
        let mut window = window(true, |_| {});
        window.harness.state_mut().tray = Tray::for_test(false).0;
        assert_eq!(press_x(&mut window), []);
    }

    #[test]
    fn a_gif_cannot_play_over_the_dongle() {
        let mut window = Window::lighting(|_| {});
        let saved = window.saved();
        window
            .harness
            .state_mut()
            .lighting
            .open_gif(&saved, test_gif());
        window.harness.step();
        window.click("Play on keyboard");
        for (source, start) in LIVE {
            window.click(source);
            window.click(start);
            assert!(!window.harness.state().busy, "{start} is off");
        }
        window.harness.state_mut().ask(Request::Play(test_gif()));
        window.wait_for("Playing stopped: playing a GIF on the keyboard needs the USB-C cable");
        assert!(window.write_opcodes().is_empty());
    }
}
