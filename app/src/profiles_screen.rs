//! Saved profiles and full backups, and putting them back on the keyboard.

use crate::{
    auto_profiles::{AutoProfiles, Light, Rule},
    draft::EffectColor,
    gif_library,
    lighting_screen::color_choice,
    startup, theme,
    worker::Request,
};
use eframe::egui::{
    Align, Button, ComboBox, Layout, Role, ScrollArea, TextEdit, Ui, WidgetInfo, vec2,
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
const ROW_HEIGHT: f32 = 28.0;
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
    profiles: Vec<PathBuf>,
    backups: Vec<PathBuf>,
    selected: Option<PathBuf>,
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
        Table::GameMode => "dead zones and game mode",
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

fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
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
            backups: Vec::new(),
            selected: None,
            differs: None,
        };
        screen.refresh();
        screen
    }

    /// Lists the files again. Call after one was saved.
    pub fn refresh(&mut self) {
        self.profiles = json_files(&self.folders.profiles);
        self.backups = json_files(&self.folders.backups);
        self.backups.reverse();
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
            } else {
                theme::empty(
                    ui,
                    "Choose a profile or backup to see what it would change.",
                );
            }
        });
        request
    }

    fn files(&mut self, ui: &mut Ui, ready: bool) -> Option<Request> {
        let mut request = None;
        theme::title(ui, "Save a profile", |_| {});
        ui.horizontal(|ui| {
            let label = theme::field_label(ui, "Name");
            let field = TextEdit::singleline(&mut self.name).desired_width(200.0);
            theme::text_field(ui, field).labelled_by(label);
            let name = self.name.trim().to_owned();
            let ok = ready && name_problem(&name).is_none();
            if ui.add_enabled(ok, Button::new("Save profile")).clicked() {
                request = Some(Request::SaveProfile(name));
            }
        });
        let text = match name_problem(self.name.trim()) {
            Some(problem) if !self.name.is_empty() => problem,
            _ => "Saves the keyboard's lighting, triggers and keys, without unapplied edits.",
        };
        theme::note(ui, text);
        ui.add_space(theme::GRID);

        let mut chosen = None;
        // Profiles take up to half of the space, and backups all that is left.
        let half = ui.available_height() / 2.0 - 4.0 * theme::GRID;
        for (title, files, label, height) in [
            (
                "Profiles",
                &self.profiles,
                stem as fn(&Path) -> String,
                half,
            ),
            ("Full backups", &self.backups, backup_label, f32::INFINITY),
        ] {
            theme::title(ui, title, |ui| {
                if !files.is_empty() {
                    theme::note(ui, files.len().to_string());
                }
            });
            ScrollArea::vertical()
                .id_salt(title)
                .max_height(height.min(ui.available_height()))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if files.is_empty() {
                        theme::note(ui, "None yet.");
                    }
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.spacing_mut().interact_size.y = ROW_HEIGHT;
                    ui.spacing_mut().button_padding.y = 2.0;
                    // Rows over the whole width are easy to hit and to follow.
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        for path in files {
                            let selected = self.selected.as_ref() == Some(path);
                            if ui.selectable_label(selected, label(path)).clicked() && ready {
                                chosen = Some(path.clone());
                            }
                        }
                    });
                });
        }
        if let Some(path) = chosen {
            self.selected = Some(path.clone());
            self.differs = None;
            self.show_auto = false;
            request = Some(Request::Compare(path));
        }
        request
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
        let names: Vec<String> = self.profiles.iter().map(|path| stem(path)).collect();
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

    fn details(
        &self,
        ui: &mut Ui,
        path: &Path,
        ready: bool,
        writable: &[Table],
    ) -> Option<Request> {
        theme::heading(ui, &backup_label(path));
        let Some(differs) = &self.differs else {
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
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            ui.add_enabled(enabled, button).clicked()
        })
        .inner
        .then(|| Request::RestoreFile(path.to_owned()))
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
