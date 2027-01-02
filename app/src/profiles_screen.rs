//! Saved profiles and full backups, and putting them back on the keyboard.

use crate::{
    auto_profiles::{AutoProfiles, Light, Rule},
    draft::EffectColor,
    gif_library,
    lighting_screen::color_choice,
    saved_files::{self, Backups, Change, Day, stem},
    startup, theme,
    worker::Request,
};
use eframe::egui::{
    Align, Atom, Button, ComboBox, Layout, Response, RichText, Role, ScrollArea, TextEdit, Ui,
    UiBuilder, WidgetInfo, vec2,
};
use protocol::Table;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
};

const LONGEST_NAME: usize = 40;
/// One file in the lists.
const ROW_HEIGHT: f32 = 32.0;
/// Saving a profile, under the list.
const SAVE_HEIGHT: f32 = 88.0;
/// Most space the window with the backups takes.
const BACKUPS_WIDTH: f32 = 840.0;
const BACKUPS_HEIGHT: f32 = 560.0;
/// Columns of the auto profiles.
const APP_WIDTH: f32 = 116.0;
const CHOICE_WIDTH: f32 = 128.0;

/// Where the app keeps its files.
#[derive(Clone)]
pub struct Folders {
    pub backups: PathBuf,
    pub profiles: PathBuf,
    pub gifs: PathBuf,
    /// Registry key with the programs that Windows opens at sign-in.
    pub sign_in: String,
}

pub struct ProfilesScreen {
    folders: Folders,
    name: String,
    /// With the time each was saved.
    profiles: Vec<(PathBuf, Option<String>)>,
    days: Vec<Day>,
    read: Backups,
    /// The day whose backups are listed.
    open_day: Option<String>,
    /// The window with the backups is open.
    show_backups: bool,
    selected: Option<PathBuf>,
    /// Files to delete once the user confirms it.
    deleting: Option<Vec<PathBuf>>,
    /// What deleting did.
    said: Option<Result<String, String>>,
    /// Moves files to the Recycle Bin.
    pub recycle: fn(&[PathBuf]) -> Result<(), String>,
    /// Tables in the selected file that differ from the keyboard, once known.
    differs: Option<Vec<Table>>,
    pub auto: AutoProfiles,
    /// Windows opens the app at sign-in.
    at_sign_in: bool,
    /// The right panel shows auto profiles, not the details of a file.
    show_auto: bool,
    /// Why the auto profiles were not saved.
    auto_problem: Option<String>,
    /// A file dialog that is still open.
    browsing: Option<Receiver<Option<PathBuf>>>,
}

fn table_name(table: Table) -> &'static str {
    match table {
        Table::Info => "device info",
        Table::GameMode => "dead zones and performance",
        Table::Keymap => "base layer keys",
        Table::Lighting => "lighting effect",
        Table::PerKeyRgb => "key colors",
        Table::Macros => "macros",
        Table::FnKeymap => "Fn layer keys",
        Table::Actuation => "triggers",
        Table::Dks => "DKS",
    }
}

fn list(tables: impl Iterator<Item = Table>) -> String {
    tables.map(table_name).collect::<Vec<_>>().join(", ")
}

fn json_files(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    files
}

/// "2027-01-01 15:30:55" for an automatic backup, the file name for anything else.
fn backup_label(path: &Path) -> String {
    let name = stem(path);
    let digits = name.strip_prefix("f75he-backup-").unwrap_or_default();
    match digits.as_bytes() {
        [date @ .., b'-', _, _, _, _, _, _, b'-', _, _, _]
            if date.len() == 8 && digits.is_ascii() =>
        {
            let part = |from: usize, to: usize| &digits[from..to];
            format!(
                "{}-{}-{} {}:{}:{}",
                part(0, 4),
                part(4, 6),
                part(6, 8),
                part(9, 11),
                part(11, 13),
                part(13, 15)
            )
        }
        _ => name,
    }
}

/// Names become file names, so only plain characters are allowed.
fn name_problem(name: &str) -> Option<&'static str> {
    let plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_');
    if name.is_empty() {
        Some("Type a name for the profile.")
    } else if name.chars().count() > LONGEST_NAME || !name.chars().all(plain) {
        Some("Use up to 40 letters, numbers, spaces, - and _.")
    } else {
        None
    }
}

impl ProfilesScreen {
    pub fn new(folders: Folders) -> Self {
        let mut screen = Self {
            auto: AutoProfiles::load(folders.profiles.clone()),
            at_sign_in: startup::is_on(&folders.sign_in),
            show_auto: false,
            auto_problem: None,
            browsing: None,
            folders,
            name: String::new(),
            profiles: Vec::new(),
            days: Vec::new(),
            read: Backups::default(),
            open_day: None,
            show_backups: false,
            selected: None,
            deleting: None,
            said: None,
            recycle: saved_files::recycle,
            differs: None,
        };
        screen.refresh();
        screen
    }

    /// Lists the files again. Call after one was saved.
    pub fn refresh(&mut self) {
        let profiles = json_files(&self.folders.profiles).into_iter();
        self.profiles = profiles
            .map(|path| (path.clone(), saved_files::saved_on(&path)))
            .collect();
        self.days = self.read.by_day(&json_files(&self.folders.backups));
        let open = |day: &Day| Some(&day.name) == self.open_day.as_ref();
        if !self.days.iter().any(open) {
            self.open_day = self.days.first().map(|day| day.name.clone());
        }
    }

    pub fn saved(&mut self) {
        self.name.clear();
        self.refresh();
    }

    pub fn compared(&mut self, path: &Path, differs: Vec<Table>) {
        if self.selected.as_deref() == Some(path) {
            self.differs = Some(differs);
        }
    }

    /// Shows a file as if it had been chosen and compared.
    #[cfg(test)]
    pub fn select_for_test(&mut self, name: &str, differs: &[Table]) {
        self.selected = Some(name.into());
        self.differs = Some(differs.to_vec());
    }

    /// Forgets the comparison, because the keyboard changed.
    pub fn outdated(&mut self) {
        self.selected = None;
        self.differs = None;
        self.deleting = None;
    }

    /// `blocked` turns off only the button that writes to the keyboard.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        ready: bool,
        blocked: bool,
        writable: &[Table],
    ) -> Option<Request> {
        let mut request = None;
        let height = ui.available_height();
        // Without the panels behind it, whose cut off texts would only distract.
        if self.show_backups {
            return self.backup_window(ui, height, ready, blocked, writable);
        }
        theme::deck(ui, height, &[0.44, 0.56], |ui, panel| {
            if panel == 0 {
                request = self.files(ui, ready);
                return;
            }
            theme::title_row(ui, |ui| {
                let choices = [(false, "Details"), (true, "Auto profiles")];
                theme::segments(ui, &mut self.show_auto, &choices);
            });
            if self.show_auto {
                self.auto_controls(ui);
            } else if let Some(path) = self.selected.clone() {
                let apply = self.details(ui, &path, ready && !blocked, writable);
                request = request.take().or(apply);
            } else if let Some(said) = &self.said {
                show_said(ui, said);
            } else {
                theme::empty(ui, "Choose a profile to see what it would change.");
            }
        });
        // Just opened: egui measures it in this frame and shows it in the next.
        if self.show_backups {
            self.backup_window(ui, height, ready, blocked, writable);
        }
        request
    }

    /// The saved profiles, and saving a new one under them.
    fn files(&mut self, ui: &mut Ui, ready: bool) -> Option<Request> {
        let mut chosen = None;
        theme::title_row(ui, |ui| {
            theme::heading(ui, "Profiles");
            if !self.profiles.is_empty() {
                theme::note(ui, self.profiles.len().to_string());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = ui.button("Full backups");
                let about = "Copies of everything on the keyboard, made before each change.";
                if button.on_hover_text(about).clicked() {
                    self.outdated();
                    self.said = None;
                    self.open_day = self.days.first().map(|day| day.name.clone());
                    self.show_backups = true;
                }
            });
        });
        let size = vec2(ui.available_width(), ui.available_height() - SAVE_HEIGHT);
        let top = Layout::top_down(Align::Min);
        ui.allocate_ui_with_layout(size, top, |ui| {
            ui.set_min_size(size);
            if self.profiles.is_empty() {
                theme::empty(ui, "No profiles yet. Save the first one below.");
            }
            file_list(ui, "profiles", |ui| {
                for (path, saved) in &self.profiles {
                    let name = stem(path);
                    let saved = saved.as_deref().unwrap_or_default();
                    let selected = self.selected.as_ref() == Some(path);
                    if file_row(ui, selected, &name, saved, &name).clicked() && ready {
                        chosen = Some(path.clone());
                    }
                }
            });
        });
        let request = self.save_controls(ui, ready);
        match chosen {
            Some(path) => Some(self.choose(path)),
            None => request,
        }
    }

    fn save_controls(&mut self, ui: &mut Ui, ready: bool) -> Option<Request> {
        let mut request = None;
        ui.separator();
        ui.horizontal(|ui| {
            let label = ui.label("Name").id;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let name = self.name.trim().to_owned();
                let ok = ready && name_problem(&name).is_none();
                if ui.add_enabled(ok, Button::new("Save profile")).clicked() {
                    request = Some(Request::SaveProfile(name));
                }
                let width = ui.available_width();
                let field = TextEdit::singleline(&mut self.name).desired_width(width);
                theme::text_field(ui, field).labelled_by(label);
            });
        });
        let text = match name_problem(self.name.trim()) {
            Some(problem) if !self.name.is_empty() => problem,
            _ => "Saves the keyboard's lighting, triggers and keys, without unapplied edits.",
        };
        theme::note(ui, text);
        request
    }

    /// Shows what a file would change.
    fn choose(&mut self, path: PathBuf) -> Request {
        self.outdated();
        self.said = None;
        self.show_auto = false;
        self.selected = Some(path.clone());
        Request::Compare(path)
    }

    /// The backups, in a window over the screen.
    fn backup_window(
        &mut self,
        ui: &mut Ui,
        height: f32,
        ready: bool,
        blocked: bool,
        writable: &[Table],
    ) -> Option<Request> {
        let mut request = None;
        let mut close = false;
        let size = vec2(
            BACKUPS_WIDTH,
            height.min(BACKUPS_HEIGHT) - 4.0 * theme::GRID,
        );
        let shown = theme::dialog(ui.ctx(), "backups", |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            theme::title_row(ui, |ui| {
                theme::heading(ui, "Full backups");
                let count: usize = self.days.iter().map(|day| day.files.len()).sum();
                theme::note(ui, count.to_string());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                });
            });
            let Some(day) = self.day() else {
                theme::empty(
                    ui,
                    "No backups yet. The app makes one before it first changes the keyboard.",
                );
                return;
            };
            let area = ui.available_rect_before_wrap();
            let (left, right) = area.split_left_right_at_x(area.left() + 0.48 * area.width());
            let gap = 2.0 * theme::GRID;
            let left = UiBuilder::new().max_rect(left);
            let chosen = ui.scope_builder(left, |ui| self.day_list(ui, day)).inner;
            let right = UiBuilder::new().max_rect(right.with_min_x(right.left() + gap));
            ui.scope_builder(right, |ui| {
                if let Some(path) = self.selected.clone() {
                    request = self.details(ui, &path, ready && !blocked, writable);
                } else {
                    self.day_details(ui, day);
                }
            });
            if let Some(path) = chosen.filter(|_| ready) {
                request = Some(self.choose(path));
            }
        });
        // The result of writing shows in the bar under the window.
        let wrote = matches!(request, Some(Request::RestoreFile(_)));
        if close || wrote || shown.should_close() {
            self.show_backups = false;
            self.outdated();
            self.said = None;
        }
        request
    }

    /// Chooses a day, then lists its backups. Returns the one the user clicked.
    fn day_list(&mut self, ui: &mut Ui, day: usize) -> Option<PathBuf> {
        let mut wanted = day;
        let text = |day: &Day| format!("{} ({})", day.name, day.files.len());
        ComboBox::from_id_salt("day")
            .selected_text(text(&self.days[day]))
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                for (number, day) in self.days.iter().enumerate() {
                    ui.selectable_value(&mut wanted, number, text(day));
                }
            })
            .response
            .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, "Day"));
        let mut chosen = None;
        file_list(ui, "backups", |ui| {
            for file in &self.days[day].files {
                let selected = self.selected.as_ref() == Some(&file.path);
                let about = about_change(&file.change);
                let spoken = format!("{}, {about}", file.time);
                if file_row(ui, selected, &file.time, &about, &spoken).clicked() {
                    chosen = Some(file.path.clone());
                }
            }
        });
        if wanted != day {
            self.open_day = Some(self.days[wanted].name.clone());
            self.outdated();
            self.said = None;
            return None;
        }
        chosen
    }

    fn auto_controls(&mut self, ui: &mut Ui) {
        let mut rules = self.auto.rules.clone();
        ui.horizontal(|ui| {
            ui.checkbox(&mut rules.on, "Switch profiles automatically");
            ui.add_space(2.0 * theme::GRID);
            let sign_in = &self.folders.sign_in;
            let start = ui
                .checkbox(&mut self.at_sign_in, "Start with Windows")
                .on_hover_text("Opens hidden near the clock when you sign in.");
            if start.changed() {
                let changed = startup::set(sign_in, self.at_sign_in);
                self.auto_problem = changed
                    .err()
                    .map(|error| format!("Start with Windows not changed: {error}"));
                self.at_sign_in = startup::is_on(sign_in);
            }
        });
        theme::note(
            ui,
            "For the app in front for 3 seconds. Profiles change triggers and keys, never the \
             effect or colors. Lighting needs USB-C and the Custom per-key effect, and is not \
             stored. Works while this app runs, also with its window closed.",
        );
        let names: Vec<String> = self.profiles.iter().map(|(path, _)| stem(path)).collect();
        let gifs = &self.folders.gifs;
        ui.horizontal(|ui| {
            theme::label_cell(ui, "All other apps", APP_WIDTH);
            let app = "all other apps";
            choice_cell(ui, |ui| profile_choice(ui, app, &names, &mut rules.others));
            choice_cell(ui, |ui| {
                light_choice(ui, app, gifs, &mut rules.others_light)
            });
        });
        light_color(ui, "", &mut rules.others_light);
        ui.horizontal(|ui| {
            self.add_app(ui, &mut rules.apps);
        });
        ScrollArea::vertical().id_salt("apps").show(ui, |ui| {
            ui.set_width(ui.available_width());
            rules.apps.retain_mut(|rule| {
                let row = ui.horizontal(|ui| {
                    theme::label_cell(ui, &rule.app, APP_WIDTH);
                    let (app, profile, light) = (&rule.app, &mut rule.profile, &mut rule.light);
                    choice_cell(ui, |ui| profile_choice(ui, app, &names, profile));
                    choice_cell(ui, |ui| light_choice(ui, app, &self.folders.gifs, light));
                    !ui.button("Remove").clicked()
                });
                light_color(ui, &rule.app, &mut rule.light);
                row.inner
            });
        });
        if rules != self.auto.rules {
            let saved = self.auto.change(rules);
            self.auto_problem = saved.err().map(|error| format!("Not saved: {error}"));
        }
        if let Some(problem) = &self.auto_problem {
            ui.colored_label(theme::ALERT, problem);
        }
    }

    /// Offers the apps used lately, or any program file.
    fn add_app(&mut self, ui: &mut Ui, apps: &mut Vec<Rule>) {
        let mut chosen = None;
        ComboBox::from_id_salt("add app")
            .selected_text("Add an app")
            .width(APP_WIDTH)
            .show_ui(ui, |ui| {
                let fresh = |app: &&String| !self.auto.has_rule(app);
                let mut recent = self.auto.recent.iter().filter(fresh).peekable();
                if recent.peek().is_none() {
                    theme::note(
                        ui,
                        "Open the game or app for 3 seconds, then look here again.",
                    );
                }
                for app in recent {
                    if ui.selectable_label(false, app).clicked() {
                        chosen = Some(app.clone());
                    }
                }
            })
            .response
            .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, "Add an app"));
        let idle = self.browsing.is_none();
        if ui.add_enabled(idle, Button::new("Browse")).clicked() {
            let (sender, receiver) = mpsc::channel();
            self.browsing = Some(receiver);
            let ctx = ui.ctx().clone();
            thread::spawn(move || {
                let dialog = rfd::FileDialog::new().add_filter("Program", &["exe"]);
                let _ = sender.send(dialog.pick_file());
                ctx.request_repaint();
            });
        }
        if let Some(result) = self.browsing.as_ref().and_then(|file| file.try_recv().ok()) {
            self.browsing = None;
            let name = result.as_deref().and_then(Path::file_name);
            chosen = name.map(|name| name.to_string_lossy().into_owned());
        }
        if let Some(app) = chosen.filter(|app| !self.auto.has_rule(app)) {
            apps.push(Rule {
                app,
                profile: None,
                light: None,
            });
        }
    }

    /// The day whose backups are listed.
    fn day(&self) -> Option<usize> {
        let open = |day: &Day| Some(&day.name) == self.open_day.as_ref();
        self.days.iter().position(open)
    }

    fn day_details(&mut self, ui: &mut Ui, day: usize) {
        let day = &self.days[day];
        theme::heading(ui, &day.name);
        let times: Vec<&str> = day.files.iter().map(|file| file.time.as_str()).collect();
        if let [last, .., first] = times[..] {
            ui.label(format!("{}, {first} to {last}.", backups(times.len())));
        } else {
            ui.label(format!("{}, {}.", backups(times.len()), times.join("")));
        }
        let unchanged = day.unchanged();
        let all: Vec<PathBuf> = day.files.iter().map(|file| file.path.clone()).collect();
        if !unchanged.is_empty() {
            let text = format!(
                "{} the same as the one before, so deleting those loses nothing.",
                match unchanged.len() {
                    1 => "1 is".to_owned(),
                    count => format!("{count} are"),
                }
            );
            theme::note(ui, text);
        }
        if let Some(said) = &self.said {
            show_said(ui, said);
        }
        self.bottom_row(ui, |ui| {
            let mut wanted = None;
            if ui.button("Delete all of this day").clicked() {
                wanted = Some(all);
            }
            let some = !unchanged.is_empty();
            let button = Button::new("Delete unchanged ones");
            if ui.add_enabled(some, button).clicked() {
                wanted = Some(unchanged);
            }
            wanted
        });
    }

    /// The buttons of a file at the bottom of the panel, or the question before deleting.
    /// `buttons` returns the files that the user wants to delete.
    fn bottom_row(&mut self, ui: &mut Ui, buttons: impl FnOnce(&mut Ui) -> Option<Vec<PathBuf>>) {
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            let Some(files) = self.deleting.clone() else {
                let row = ui.with_layout(Layout::right_to_left(Align::Max), buttons);
                self.deleting = row.inner;
                return;
            };
            ui.with_layout(Layout::right_to_left(Align::Max), |ui| {
                if ui.button("Move to Recycle Bin").clicked() {
                    self.delete(&files);
                }
                if ui.button("Keep").clicked() {
                    self.deleting = None;
                }
            });
            ui.label(self.question(&files));
        });
    }

    fn question(&self, files: &[PathBuf]) -> String {
        let profile = |path: &PathBuf| self.profiles.iter().any(|(other, _)| other == path);
        match files {
            [one] if profile(one) && self.auto.uses(&stem(one)) => format!(
                "Delete the profile \"{}\"? Auto profiles use it. They will keep the keyboard \
                 as it is instead.",
                stem(one)
            ),
            [one] if profile(one) => format!("Delete the profile \"{}\"?", stem(one)),
            _ => format!("Delete {}?", backups(files.len())),
        }
    }

    fn delete(&mut self, files: &[PathBuf]) {
        let profiles: Vec<String> = files
            .iter()
            .filter(|path| self.profiles.iter().any(|(other, _)| other == *path))
            .map(|path| stem(path))
            .collect();
        let mut result = (self.recycle)(files);
        // Windows may have moved some of them before it failed.
        for path in files.iter().filter(|path| !path.exists()) {
            if profiles.contains(&stem(path)) {
                let saved = self.auto.forget(&stem(path));
                result = result.and(saved.map_err(|error| error.to_string()));
            }
        }
        let what = match &profiles[..] {
            [name] => format!("The profile \"{name}\" is"),
            _ if files.len() == 1 => "1 backup is".into(),
            _ => format!("{} are", backups(files.len())),
        };
        self.said = Some(match result {
            Ok(()) => Ok(format!("{what} in the Recycle Bin.")),
            Err(error) => Err(format!("Not everything was deleted: {error}.")),
        });
        self.outdated();
        self.refresh();
    }

    fn details(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        ready: bool,
        writable: &[Table],
    ) -> Option<Request> {
        theme::heading(ui, &backup_label(path));
        let Some(differs) = self.differs.clone() else {
            theme::note(ui, "Comparing with the keyboard.");
            return None;
        };
        let (write, keep): (Vec<Table>, Vec<Table>) =
            differs.iter().partition(|table| writable.contains(table));
        if write.is_empty() {
            ui.label("The keyboard already matches it.");
        } else {
            ui.label(format!("Would change: {}.", list(write.iter().copied())));
        }
        if !keep.is_empty() {
            let text = format!(
                "Also differs, but this app leaves it alone: {}.",
                list(keep.into_iter())
            );
            theme::note(ui, text);
        }
        if write.contains(&Table::Lighting) {
            let text = "Built-in effects come back as multicolor, because the keyboard never \
                        reports a chosen effect color.";
            theme::note(ui, text);
        }
        let enabled = ready && !write.is_empty();
        let button = theme::primary("Apply to keyboard", enabled);
        let mut apply = false;
        self.bottom_row(ui, |ui| {
            apply = ui.add_enabled(enabled, button).clicked();
            let delete = ui.button("Delete").clicked();
            delete.then(|| vec![path.to_owned()])
        });
        apply.then(|| Request::RestoreFile(path.to_owned()))
    }
}

/// "1 backup", "12 backups".
fn backups(count: usize) -> String {
    match count {
        1 => "1 backup".into(),
        count => format!("{count} backups"),
    }
}

fn about_change(change: &Change) -> String {
    match change {
        Change::First => "First backup".into(),
        Change::Same => "No changes".into(),
        Change::Tables(tables) => format!("Changed: {}", list(tables.iter().copied())),
        Change::Unreadable => "Cannot be read".into(),
    }
}

/// Rows over the whole width, which are easy to hit and to follow.
fn file_list(ui: &mut Ui, name: &str, rows: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().id_salt(name).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.spacing_mut().interact_size.y = ROW_HEIGHT;
        ui.spacing_mut().icon_spacing = 12.0;
        ui.spacing_mut().button_padding.y = 2.0;
        ui.with_layout(Layout::top_down_justified(Align::Min), rows);
    });
}

/// A row with a quieter text at its right end.
fn file_row(ui: &mut Ui, selected: bool, name: &str, about: &str, spoken: &str) -> Response {
    let quiet = if selected { theme::CASE } else { theme::MUTED };
    let about = RichText::new(about).small().color(quiet);
    let row = ui.add(Button::selectable(selected, (name, Atom::grow(), about)).truncate());
    row.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, spoken));
    row
}

fn show_said(ui: &mut Ui, said: &Result<String, String>) {
    match said {
        Ok(text) => theme::note(ui, text),
        Err(text) => {
            ui.colored_label(theme::ALERT, text);
        }
    }
}

/// Keeps a list as wide as its column, however long the name in it is.
fn choice_cell(ui: &mut Ui, show: impl FnOnce(&mut Ui)) {
    let size = vec2(CHOICE_WIDTH, theme::CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), show);
}

fn profile_choice(ui: &mut Ui, app: &str, profiles: &[String], chosen: &mut Option<String>) {
    let name = format!("Profile for {app}");
    let none = "Keep profile";
    ComboBox::from_id_salt(&name)
        .selected_text(chosen.clone().unwrap_or_else(|| none.into()))
        .width(CHOICE_WIDTH)
        .truncate()
        .show_ui(ui, |ui| {
            ui.selectable_value(chosen, None, none);
            for profile in profiles {
                ui.selectable_value(chosen, Some(profile.clone()), profile);
            }
        })
        .response
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, &name));
}

fn light_name(light: Option<&Light>) -> &str {
    match light {
        None => "My lighting",
        Some(Light::Off) => "No live effect",
        Some(Light::Ripple(_)) => "Dark Ripple",
        Some(Light::Music(_)) => "Music",
        Some(Light::Screen) => "Screen",
        Some(Light::Gif(name)) => name,
    }
}

fn light_choice(ui: &mut Ui, app: &str, gifs: &Path, chosen: &mut Option<Light>) {
    let name = format!("Lighting for {app}");
    ComboBox::from_id_salt(&name)
        .selected_text(light_name(chosen.as_ref()))
        .width(CHOICE_WIDTH)
        .truncate()
        .show_ui(ui, |ui| {
            let color = match chosen {
                Some(Light::Ripple(color) | Light::Music(color)) => *color,
                _ => EffectColor::Multicolor,
            };
            let lights = [
                None,
                Some(Light::Off),
                Some(Light::Ripple(color)),
                Some(Light::Music(color)),
                Some(Light::Screen),
            ];
            let files = gif_library::list(gifs).into_iter().filter_map(|path| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some(Some(Light::Gif(name)))
            });
            for light in lights.into_iter().chain(files) {
                let text = light_name(light.as_ref()).to_owned();
                ui.selectable_value(chosen, light, text);
            }
        })
        .response
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, &name));
}

/// A second row for the lighting that has a color.
fn light_color(ui: &mut Ui, app: &str, light: &mut Option<Light>) {
    if let Some(Light::Ripple(color) | Light::Music(color)) = light {
        ui.push_id(app, |ui| {
            ui.horizontal(|ui| {
                theme::label_cell(ui, "Effect color", APP_WIDTH);
                color_choice(ui, color, [255, 0, 0]);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_cannot_leave_the_folder() {
        for good in ["Game", "Work 2", "low_light-1", "ñandú"] {
            assert_eq!(name_problem(good), None, "{good}");
        }
        for bad in ["", "..", "a/b", "a\\b", "C:x", "a.json", &"x".repeat(41)] {
            assert!(name_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn automatic_backups_are_listed_by_time() {
        let label = |name: &str| backup_label(Path::new(name));
        assert_eq!(
            label("f75he-backup-20270101-153055-449.json"),
            "2027-01-01 15:30:55"
        );
        assert_eq!(label("mine.json"), "mine");
        assert_eq!(label("f75he-backup-é.json"), "f75he-backup-é");
    }
}
