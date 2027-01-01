//! Saved profiles and full backups, and putting them back on the keyboard.

use crate::{theme, worker::Request};
use eframe::egui::{Align, Button, Layout, ScrollArea, TextEdit, Ui};
use protocol::Table;
use std::{
    fs,
    path::{Path, PathBuf},
};

const LONGEST_NAME: usize = 40;

/// Where the app keeps its files.
#[derive(Clone)]
pub struct Folders {
    pub backups: PathBuf,
    pub profiles: PathBuf,
}

pub struct ProfilesScreen {
    folders: Folders,
    name: String,
    profiles: Vec<PathBuf>,
    backups: Vec<PathBuf>,
    selected: Option<PathBuf>,
    /// Tables in the selected file that differ from the keyboard, once known.
    differs: Option<Vec<Table>>,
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
        theme::deck(ui, height, &[1.0, 1.0], |ui, panel| {
            if panel == 0 {
                request = self.files(ui, ready);
            } else if let Some(path) = self.selected.clone() {
                let apply = self.details(ui, &path, ready && !blocked, writable);
                request = request.take().or(apply);
            } else {
                theme::heading(ui, "Details");
                theme::note(
                    ui,
                    "Choose a profile or backup to see what it would change.",
                );
            }
        });
        request
    }

    fn files(&mut self, ui: &mut Ui, ready: bool) -> Option<Request> {
        let mut request = None;
        theme::heading(ui, "Save a profile");
        ui.horizontal(|ui| {
            let label = theme::field_label(ui, "Name");
            ui.add(TextEdit::singleline(&mut self.name).desired_width(200.0))
                .labelled_by(label);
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
            theme::heading(ui, title);
            ScrollArea::vertical()
                .id_salt(title)
                .max_height(height.min(ui.available_height()))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if files.is_empty() {
                        theme::note(ui, "None yet.");
                    }
                    for path in files {
                        let selected = self.selected.as_ref() == Some(path);
                        if ui.selectable_label(selected, label(path)).clicked() && ready {
                            chosen = Some(path.clone());
                        }
                    }
                });
        }
        if let Some(path) = chosen {
            self.selected = Some(path.clone());
            self.differs = None;
            request = Some(Request::Compare(path));
        }
        request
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
        let button = theme::primary("Apply to keyboard");
        let enabled = ready && !write.is_empty();
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            ui.add_enabled(enabled, button).clicked()
        })
        .inner
        .then(|| Request::RestoreFile(path.to_owned()))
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
