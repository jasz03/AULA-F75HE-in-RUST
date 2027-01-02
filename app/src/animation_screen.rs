//! Painting an animation frame by frame.

use crate::{
    animation::{Animation, BLEND, Editor, Frame},
    gif_import::{self, Gif, KeyColors, MIN_DELAY},
    gif_library,
    keyboard_view::{self, Look, Touch},
    lighting_screen::{LightingScreen, live_problem},
    motion::{self, Direction, Motion, Pattern},
    theme,
    worker::{Request, Snapshot},
};
use eframe::egui::{
    self, Align, Align2, Button, Color32, ComboBox, FontId, Layout, Rect, Role, Sense, Slider,
    SliderClamping, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use protocol::{LAYOUT_SIZE, RECORDS, Rgb, keys};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

/// Height of the timeline and, under each picture, of its number.
const STRIP: f32 = 64.0;
const NUMBER: f32 = 16.0;
const LONGEST_NAME: usize = 60;
const LONGEST_DELAY: u64 = 2000;

/// What the window has to do after a pass.
pub enum Outcome {
    Ask(Request),
    Say(Result<String, String>),
}

#[derive(Default)]
pub struct AnimationScreen {
    editor: Editor,
    folder: PathBuf,
    /// When the preview moves on, in egui time. `None` is paused.
    next_frame: Option<f64>,
    /// Number of the first picture in the timeline.
    first: usize,
    /// The frame that the timeline was last moved to.
    shown: Option<usize>,
    loading: Option<Receiver<Result<Gif, String>>>,
    /// The left panel shows the ready-made motions, not the paint color.
    show_motion: bool,
    motion: Motion,
}

fn name_problem(name: &str) -> Option<&'static str> {
    let bad = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    if name.is_empty() {
        Some("Type a name to save it.")
    } else if name.chars().count() > LONGEST_NAME || name.contains(bad) || name.ends_with('.') {
        Some("This name cannot be a file name.")
    } else {
        None
    }
}

fn choice<T: Copy + PartialEq>(ui: &mut Ui, name: &str, all: &[(T, &str)], chosen: &mut T) {
    let now = all.iter().find(|(value, _)| value == chosen);
    ComboBox::from_id_salt(name)
        .selected_text(now.map_or("", |(_, text)| text))
        .width(112.0)
        .show_ui(ui, |ui| {
            for (value, text) in all {
                ui.selectable_value(chosen, *value, *text);
            }
        })
        .response
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, name));
}

/// Colors by record number, as the keyboard picture wants them.
fn by_record(colors: &KeyColors) -> Vec<Rgb> {
    let mut records = vec![[0; 3]; RECORDS];
    for (key, color) in keys().zip(colors) {
        records[key.index] = *color;
    }
    records
}

impl AnimationScreen {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            ..Self::default()
        }
    }

    /// Draws the screen. `saved` is missing while no keyboard is connected. The brush and the
    /// recent colors are shared with the Lighting screen.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        saved: Option<&Snapshot>,
        lighting: &mut LightingScreen,
        keyboard_height: f32,
    ) -> Option<Outcome> {
        let mut outcome = self.finish_loading();
        let down = ui.input(|input| input.pointer.any_down());
        self.editor.mouse(down);
        self.run_preview(ui);

        ui.allocate_ui(vec2(ui.available_width(), keyboard_height), |ui| {
            let colors = by_record(&self.editor.animation.now().colors);
            let look = Look {
                colors: Some(&colors),
                touchable: true,
                ..Look::default()
            };
            match keyboard_view::show(ui, &look) {
                Some(Touch::Click(index) | Touch::Drag(index)) => {
                    self.next_frame = None;
                    if let Some(place) = keys().position(|key| key.index == index) {
                        self.editor.paint(place, lighting.brush, down);
                        lighting.used(lighting.brush);
                    }
                }
                Some(Touch::RightClick(index)) => lighting.brush = colors[index],
                None => {}
            }
        });
        ui.add_space(2.0 * theme::GRID);

        let problem = saved.map_or(Some("Connect the keyboard to play."), live_problem);
        theme::deck(ui, theme::DECK_HEIGHT, &[0.29, 0.71], |ui, panel| {
            if panel == 0 {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.show_motion, false, "Color");
                    ui.selectable_value(&mut self.show_motion, true, "Motion");
                });
                if self.show_motion {
                    self.motion_controls(ui);
                } else {
                    self.color_controls(ui, lighting, problem);
                }
                return;
            }
            let said = self.file_controls(ui);
            self.timeline(ui);
            self.frame_controls(ui);
            let asked = self.time_controls(ui, lighting, problem.is_none(), down);
            outcome = outcome.take().or(said).or(asked);
        });
        outcome
    }

    fn color_controls(
        &mut self,
        ui: &mut Ui,
        lighting: &mut LightingScreen,
        problem: Option<&str>,
    ) {
        ui.horizontal(|ui| {
            let label = theme::field_label(ui, "Paint color");
            ui.color_edit_button_srgb(&mut lighting.brush)
                .labelled_by(label);
            if ui.button("Fill").clicked() {
                self.next_frame = None;
                self.editor.fill(lighting.brush);
                lighting.used(lighting.brush);
            }
            if ui.button("Dark").clicked() {
                self.next_frame = None;
                self.editor.fill([0; 3]);
            }
        });
        let mut brush = lighting.brush;
        lighting.color_sources(ui, &mut brush);
        lighting.brush = brush;
        theme::note(
            ui,
            if lighting.playing {
                "Playing on the keyboard. Stop and play again to see later changes."
            } else {
                problem.unwrap_or(
                    "Click or drag to paint this frame. Right-click a key to copy its color.",
                )
            },
        );
    }

    /// Ready-made frames, to play as they are or to paint on.
    fn motion_controls(&mut self, ui: &mut Ui) {
        let motion = &mut self.motion;
        ui.horizontal(|ui| {
            choice(ui, "Pattern", &Pattern::ALL, &mut motion.pattern);
            choice(ui, "Direction", &Direction::ALL, &mut motion.direction);
        });
        let mut create = false;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(motion.pattern != Pattern::Rainbow, |ui| {
                let label = theme::field_label(ui, "Colors");
                let colors = [
                    (&mut motion.color, "Main color"),
                    (&mut motion.background, "Second color"),
                ];
                for (color, about) in colors {
                    ui.color_edit_button_srgb(color)
                        .labelled_by(label)
                        .on_hover_text(about);
                }
            });
            create = ui.button("Create").clicked();
        });
        ui.horizontal(|ui| {
            let label = theme::field_label(ui, "Frames");
            ui.spacing_mut().slider_width = 80.0;
            ui.add(Slider::new(&mut motion.frames, motion::FRAMES))
                .labelled_by(label);
        });
        theme::note(ui, "Replaces all frames. Undo brings them back.");
        if create {
            self.editor
                .replace(Animation::from_motion(self.motion.frames()));
            self.first = 0;
            self.next_frame = Some(0.0);
        }
    }

    /// Name, library, save and undo.
    fn file_controls(&mut self, ui: &mut Ui) -> Option<Outcome> {
        let mut outcome = None;
        ui.horizontal(|ui| {
            let label = theme::heading(ui, "Animation");
            let animation = &mut self.editor.animation;
            ui.add(
                TextEdit::singleline(&mut animation.name)
                    .hint_text("Name")
                    .desired_width(150.0),
            )
            .labelled_by(label);
            let name = animation.name.trim().to_owned();
            let problem = name_problem(&name);
            let save = ui.add_enabled(problem.is_none(), Button::new("Save"));
            let save = save.on_disabled_hover_text(problem.unwrap_or_default());
            if save.clicked() {
                outcome = Some(Outcome::Say(self.save(&name)));
            }
            self.open_list(ui);
            if ui.button("New").clicked() {
                self.next_frame = None;
                self.editor.replace(Animation::default());
            }
            let undo = ui.add_enabled(self.editor.can_undo(), Button::new("Undo"));
            if undo.clicked() {
                self.next_frame = None;
                self.editor.undo();
            }
            if self.editor.animation.unsaved {
                ui.colored_label(theme::CHANGED, "Not saved");
            }
        });
        outcome
    }

    fn save(&mut self, name: &str) -> Result<String, String> {
        let animation = &self.editor.animation;
        let wanted = format!("{name}.gif");
        // Only the animation's own file is replaced, never another one.
        let own = animation
            .file
            .as_ref()
            .filter(|file| file.eq_ignore_ascii_case(&wanted));
        let data = gif_import::encode(&animation.to_gif())?;
        let file = gif_library::save(&self.folder, &wanted, &data, own.is_some())
            .map_err(|error| format!("Animation not saved: {error}"))?;
        let stem = file.strip_suffix(".gif").unwrap_or(&file);
        self.editor.animation.name = stem.to_owned();
        self.editor.saved(file.clone());
        Ok(format!(
            "Saved as {file}. It is now in the GIF lists of Lighting and Auto profiles."
        ))
    }

    fn open_list(&mut self, ui: &mut Ui) {
        let idle = self.loading.is_none();
        let mut chosen = None;
        ui.add_enabled_ui(idle, |ui| {
            ComboBox::from_id_salt("open animation")
                .selected_text("Open")
                .width(80.0)
                .show_ui(ui, |ui| {
                    let files = gif_library::list(&self.folder);
                    if files.is_empty() {
                        theme::note(ui, "No saved GIFs yet.");
                    }
                    for path in files {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        if ui.selectable_label(false, name).clicked() {
                            chosen = Some(path.clone());
                        }
                    }
                })
                .response
                .widget_info(|| WidgetInfo::labeled(Role::ComboBox, idle, "Open"));
        });
        if let Some(path) = chosen {
            let (sender, receiver) = mpsc::channel();
            self.loading = Some(receiver);
            let ctx = ui.ctx().clone();
            thread::spawn(move || {
                let _ = sender.send(gif_import::load(&path));
                ctx.request_repaint();
            });
        }
    }

    fn finish_loading(&mut self) -> Option<Outcome> {
        let result = self.loading.as_ref()?.try_recv().ok()?;
        self.loading = None;
        match result {
            Ok(gif) => {
                self.next_frame = None;
                self.first = 0;
                self.editor.replace(Animation::open(gif));
                None
            }
            Err(error) => Some(Outcome::Say(Err(error))),
        }
    }

    /// Small pictures of the frames around the one on screen.
    fn timeline(&mut self, ui: &mut Ui) {
        let size = vec2(ui.available_width(), STRIP);
        let (strip, response) = ui.allocate_exact_size(size, Sense::hover());
        let picture = vec2(
            (STRIP - NUMBER) * LAYOUT_SIZE.0 / LAYOUT_SIZE.1,
            STRIP - NUMBER,
        );
        let step = picture.x + theme::GRID;
        let fit = (((strip.width() + theme::GRID) / step) as usize).max(1);
        let animation = &mut self.editor.animation;
        let (count, at) = (animation.frames().len(), animation.at());
        let last_first = count.saturating_sub(fit);
        let scrolled = ui.input(|input| {
            let wheel = input.smooth_scroll_delta();
            if wheel.y == 0.0 { wheel.x } else { wheel.y }
        });
        if response.contains_pointer() && scrolled != 0.0 {
            self.first = if scrolled < 0.0 {
                self.first + 1
            } else {
                self.first.saturating_sub(1)
            };
        } else if self.shown != Some(at) {
            // The neighbors stay in reach, so that clicks alone get to every frame.
            self.first = self
                .first
                .clamp((at + 2).saturating_sub(fit), at.saturating_sub(1));
        }
        self.first = self.first.min(last_first);
        self.shown = Some(at);

        for (slot, number) in (self.first..count).take(fit).enumerate() {
            let corner = strip.min + vec2(slot as f32 * step, 0.0);
            let cell = Rect::from_min_size(corner, vec2(picture.x, STRIP));
            let id = ui.scope_id().with(("frame", slot));
            let response = ui.interact(cell, id, Sense::click());
            let open = number == animation.at();
            response.widget_info(|| {
                let name = format!("Frame {} of {count}", number + 1);
                WidgetInfo::selected(Role::Button, true, open, name)
            });
            if response.clicked() {
                animation.go_to(number);
                self.next_frame = None;
            }
            let place = Rect::from_min_size(corner, picture);
            draw_small(ui, place, &animation.frames()[number]);
            if open || response.hovered() || response.has_focus() {
                let color = if open { theme::LEGEND } else { theme::CAP_EDGE };
                let outline = Stroke::new(2.0, color);
                ui.painter()
                    .rect_stroke(place, 4, outline, StrokeKind::Inside);
            }
            ui.painter().text(
                pos2(place.center().x, cell.bottom()),
                Align2::CENTER_BOTTOM,
                number + 1,
                FontId::new(12.0, theme::legend()),
                if open { theme::LEGEND } else { theme::MUTED },
            );
        }
    }

    fn frame_controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let editor = &mut self.editor;
            let (at, count) = (editor.animation.at(), editor.animation.frames().len());
            let room = editor.has_room(1);
            let mut edit = |ui: &mut Ui, on: bool, name: &str, about: &str| {
                let clicked = ui.add_enabled(on, Button::new(name)).on_hover_text(about);
                let clicked = clicked.clicked();
                if clicked {
                    self.next_frame = None;
                }
                clicked
            };
            if edit(ui, room, "Add frame", "A dark frame after this one.") {
                editor.add(false);
            }
            if edit(
                ui,
                room,
                "Copy frame",
                "The same frame again, to change a bit.",
            ) {
                editor.add(true);
            }
            let about = "Undo brings it back.";
            if edit(ui, true, "Delete frame", about) {
                editor.delete();
            }
            if edit(ui, at > 0, "Move left", "One place earlier.") {
                editor.move_to(at - 1);
            }
            if edit(ui, at + 1 < count, "Move right", "One place later.") {
                editor.move_to(at + 1);
            }
            let about = "Adds 4 frames that fade to the next one. The last one fades to the first.";
            let fits = count > 1 && editor.has_room(BLEND);
            if edit(ui, fits, "Blend", about) {
                editor.blend();
            }
        });
    }

    fn time_controls(
        &mut self,
        ui: &mut Ui,
        lighting: &LightingScreen,
        ready: bool,
        down: bool,
    ) -> Option<Outcome> {
        let mut request = None;
        ui.horizontal(|ui| {
            let label = theme::field_label(ui, "Frame time");
            let now = self.editor.animation.now().delay.as_millis() as u64;
            let mut time = now;
            ui.spacing_mut().slider_width = 96.0;
            let slider = Slider::new(&mut time, MIN_DELAY.as_millis() as u64..=LONGEST_DELAY)
                .step_by(10.0)
                .clamping(SliderClamping::Edits)
                .logarithmic(true)
                .suffix(" ms");
            ui.add(slider).labelled_by(label);
            if time != now {
                self.next_frame = None;
                self.editor.set_delay(Duration::from_millis(time), down);
            }
            let several = self.editor.animation.frames().len() > 1;
            let all = ui.add_enabled(several, Button::new("Use for all"));
            if all.clicked() {
                self.editor.share_delay();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if lighting.playing {
                    if ui.button("Stop").clicked() {
                        request = Some(Request::Stop);
                    }
                } else if ui
                    .add_enabled(ready, Button::new("Play on keyboard"))
                    .clicked()
                {
                    request = Some(Request::Play(self.editor.animation.to_gif()));
                    self.next_frame = several.then_some(0.0);
                }
                let running = self.next_frame.is_some();
                let name = if running {
                    "Pause preview"
                } else {
                    "Play preview"
                };
                if ui.add_enabled(several, Button::new(name)).clicked() {
                    self.next_frame = (!running).then_some(0.0);
                }
            });
        });
        request.map(Outcome::Ask)
    }

    /// Moves the preview on when its time has come.
    fn run_preview(&mut self, ui: &Ui) {
        let Some(due) = self.next_frame else { return };
        let animation = &mut self.editor.animation;
        let now = ui.input(|input| input.time);
        let mut next = due;
        if due == 0.0 || now >= due {
            if due != 0.0 {
                animation.go_to((animation.at() + 1) % animation.frames().len());
            }
            next = now + animation.now().delay.as_secs_f64();
        }
        self.next_frame = Some(next);
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64((next - now).max(0.0)));
    }
}

fn draw_small(ui: &Ui, place: Rect, frame: &Frame) {
    let painter = ui.painter();
    painter.rect_filled(place, 4, theme::CASE);
    let inside = place.shrink(3.0);
    let unit = inside.width() / LAYOUT_SIZE.0;
    let tall = inside.height() / LAYOUT_SIZE.1;
    for (key, [red, green, blue]) in keys().zip(&frame.colors) {
        let corner = inside.min + egui::vec2(key.x * unit, key.y * tall);
        let size = vec2(key.width * unit - 1.0, tall - 1.0);
        let color = match [*red, *green, *blue] {
            [0, 0, 0] => theme::CAP,
            [red, green, blue] => Color32::from_rgb(red, green, blue),
        };
        painter.rect_filled(Rect::from_min_size(corner, size), 1, color);
    }
}
