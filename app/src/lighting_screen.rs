//! Effects, per-key painting and GIF import.

use crate::{
    draft::{Draft, EffectColor},
    gif_import::{self, Gif},
    gif_library,
    keyboard_view::{self, Look, Touch},
    screen_sync, theme,
    worker::{Request, Snapshot},
};
use eframe::egui::{
    self, Button, Color32, ComboBox, Role, Sense, Slider, Stroke, StrokeKind, Ui, WidgetInfo, vec2,
};
use protocol::{Lighting, Link, RECORDS, Rgb, keys};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

/// How many recent colors fit in one row.
const RECENT: usize = 5;

/// What the Live panel offers.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Gif,
    Ripple,
    Music,
    Screen,
}

pub struct LightingScreen {
    pub draft: Draft,
    /// A live effect is running on the keyboard.
    pub playing: bool,
    pub brush: Rgb,
    /// Colors used since the app started, newest first.
    recent: Vec<Rgb>,
    /// Reads the color under the mouse. Tests replace it.
    pub color_at_mouse: fn() -> Option<Rgb>,
    /// Effect color this app last sent. The keyboard cannot tell us.
    sent_color: Option<EffectColor>,
    gif: Option<(Gif, usize)>,
    /// When the preview on screen moves to the next frame, in egui time. `None` is paused.
    next_frame: Option<f64>,
    /// The draft holds a frame of the open GIF. A moving preview never touches the draft,
    /// so that Apply cannot store a GIF over the user's own colors by accident.
    framed: bool,
    /// Keys that keep their own color while a live effect moves on the others.
    fixed: BTreeSet<usize>,
    /// Clicks on the keyboard choose fixed keys instead of painting.
    choosing: bool,
    source: Source,
    /// Color of Dark Ripple and the music bars.
    live_color: EffectColor,
    gif_folder: PathBuf,
    saved_gifs: Vec<PathBuf>,
    /// A file dialog or GIF that is still loading.
    loading: Option<Receiver<Option<Result<Gif, String>>>>,
}

/// Effect names by mode number, as Aula Hub shows them.
const EFFECTS: [&str; 21] = [
    "Off",
    "Static",
    "Single Point On",
    "Single Point Off",
    "Starry Sky",
    "Snowfall",
    "Blooming",
    "Dynamic Breathing",
    "Spectrum Cycle",
    "Colorful Spring",
    "Colorful Cross",
    "Drifting",
    "Peak Return",
    "Instant Trigger",
    "Dual Action",
    "Ripple Spread",
    "Flowing Stream",
    "Mountain Layers",
    "Gentle Rain",
    "Shuttle",
    "Custom per-key",
];

pub fn effect_name(mode: u8) -> String {
    let name = EFFECTS.get(usize::from(mode));
    name.map_or_else(|| format!("Effect {mode}"), |name| (*name).into())
}

pub fn color_choice(ui: &mut Ui, color: &mut EffectColor, one: Rgb) {
    let multicolor = *color == EffectColor::Multicolor;
    if ui.selectable_label(multicolor, "Multicolor").clicked() {
        *color = EffectColor::Multicolor;
    }
    if ui.selectable_label(!multicolor, "One color").clicked() && multicolor {
        *color = EffectColor::One(one);
    }
    if let EffectColor::One(rgb) = color {
        ui.color_edit_button_srgb(rgb);
    }
}

/// Why live effects cannot run now, if they cannot.
pub fn live_problem(saved: &Snapshot) -> Option<&'static str> {
    if !saved.info.has_tested_firmware() {
        Some("Off on this firmware.")
    } else if saved.link != Link::Usb {
        Some("Playing needs the USB-C cable.")
    } else if saved.lighting.mode != Lighting::CUSTOM {
        Some("Apply Custom per-key first.")
    } else {
        None
    }
}

impl LightingScreen {
    pub fn new(gif_folder: PathBuf) -> Self {
        Self {
            draft: Draft::default(),
            playing: false,
            brush: [255, 255, 255],
            recent: Vec::new(),
            color_at_mouse: screen_sync::color_at_mouse,
            sent_color: None,
            gif: None,
            next_frame: None,
            framed: false,
            fixed: BTreeSet::new(),
            choosing: false,
            source: Source::Gif,
            live_color: EffectColor::Multicolor,
            saved_gifs: gif_library::list(&gif_folder),
            gif_folder,
            loading: None,
        }
    }

    fn effect_color(&self) -> EffectColor {
        self.draft
            .effect_color
            .or(self.sent_color)
            .unwrap_or(EffectColor::Multicolor)
    }

    /// The draft to send. Any effect change carries the color shown on screen,
    /// because the color read from the keyboard is not the real one.
    pub fn to_apply(&self) -> Draft {
        let mut draft = self.draft.clone();
        if draft.changes_effect() {
            draft.effect_color = Some(self.effect_color());
        }
        draft
    }

    /// Call after the keyboard confirmed the draft from [`Self::to_apply`].
    pub fn applied(&mut self) {
        if let Some(EffectColor::One(color)) = self.draft.effect_color {
            self.used(color);
        }
        self.sent_color = self.to_apply().effect_color.or(self.sent_color);
        self.draft = Draft::default();
        self.framed = false;
    }

    /// Call when the keyboard shows its stored colors again. The screen then shows them
    /// too, unless the animation `resumes` in a moment.
    pub fn stopped(&mut self, resumes: bool) {
        self.playing = false;
        if !resumes {
            self.next_frame = None;
        }
    }

    /// Call after a backup wrote the lighting, which always sets multicolor.
    pub fn restored(&mut self) {
        self.sent_color = Some(EffectColor::Multicolor);
    }

    /// Effect, brightness and speed.
    fn effect_controls(ui: &mut Ui, lighting: &mut Lighting) {
        let label = theme::title(ui, "Effect", |_| {});
        ComboBox::from_id_salt("effect")
            .selected_text(effect_name(lighting.mode))
            .width(ui.available_width())
            .height(320.0)
            .show_ui(ui, |ui| {
                for mode in (0..=1).chain([Lighting::CUSTOM]).chain(2..Lighting::CUSTOM) {
                    ui.selectable_value(&mut lighting.mode, mode, effect_name(mode));
                }
            })
            .response
            .labelled_by(label);
        for (name, value) in [
            ("Brightness", &mut lighting.brightness),
            ("Speed", &mut lighting.speed),
        ] {
            ui.horizontal(|ui| {
                let label = theme::field_label(ui, name);
                ui.spacing_mut().slider_width = ui.available_width() - 48.0;
                ui.add(Slider::new(value, 0..=5)).labelled_by(label);
            });
        }
    }

    pub fn used(&mut self, color: Rgb) {
        // A known color keeps its place, so that the buttons do not jump around.
        if !self.recent.contains(&color) {
            self.recent.insert(0, color);
            self.recent.truncate(RECENT);
        }
    }

    /// The screen picker and the recent colors. Both change `color`.
    pub fn color_sources(&self, ui: &mut Ui, color: &mut Rgb) {
        ui.horizontal(|ui| {
            let pick = ui
                .add(Button::new("Pick").sense(Sense::drag()))
                .on_hover_text(
                    "Hold the mouse button here, drag to any color on the screen, let go.",
                );
            // Windows keeps reporting the mouse outside the window while the button is down.
            if pick.dragged() {
                ui.ctx().request_repaint();
                let on_button = ui
                    .input(|input| input.pointer.latest_pos())
                    .is_some_and(|at| pick.rect.contains(at));
                if !on_button && let Some(found) = (self.color_at_mouse)() {
                    *color = found;
                }
            }
            for slot in 0..RECENT {
                let size = vec2(28.0, theme::CONTROL_HEIGHT);
                let Some(recent) = self.recent.get(slot) else {
                    let (place, _) = ui.allocate_exact_size(size, Sense::hover());
                    let outline = Stroke::new(1.0, theme::CONTROL_HOVER);
                    ui.painter()
                        .rect_stroke(place, 6, outline, StrokeKind::Inside);
                    continue;
                };
                let [red, green, blue] = *recent;
                let swatch = Button::new("")
                    .fill(Color32::from_rgb(red, green, blue))
                    .min_size(size);
                let swatch = ui.add(swatch);
                swatch.widget_info(|| {
                    let name = format!("Recent color #{red:02X}{green:02X}{blue:02X}");
                    WidgetInfo::labeled(Role::Button, true, name)
                });
                if swatch.clicked() {
                    *color = *recent;
                }
            }
        });
    }

    /// What the fixed keys show during a live effect, with edits that are not applied yet.
    pub fn fixed_colors(&self, saved: &Snapshot) -> BTreeMap<usize, Rgb> {
        let color = |&index: &usize| (index, self.draft.color(&saved.colors, index));
        self.fixed.iter().map(color).collect()
    }

    fn fixed_controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            theme::note(
                ui,
                match self.fixed.len() {
                    0 => "No fixed keys.".into(),
                    1 => "1 fixed key.".into(),
                    count => format!("{count} fixed keys."),
                },
            );
            let some = !self.fixed.is_empty();
            if ui.add_enabled(some, Button::new("Clear")).clicked() {
                self.fixed.clear();
            }
            if ui.button("Invert").clicked() {
                let all: BTreeSet<usize> = keys().map(|key| key.index).collect();
                self.fixed = &all - &self.fixed;
            }
        });
        theme::note(
            ui,
            "Click or drag to choose keys that keep their own color while a live effect moves on \
             the others. Right-click lets a key go.",
        );
    }

    fn color_controls(&mut self, ui: &mut Ui, saved: &Snapshot, mode: u8) {
        theme::title(ui, "Color", |ui| {
            if mode == Lighting::CUSTOM {
                let choices = [(false, "Paint"), (true, "Fixed keys")];
                theme::segments(ui, &mut self.choosing, &choices);
            }
        });
        if mode == Lighting::CUSTOM && self.choosing {
            self.fixed_controls(ui);
        } else if mode == 0 {
            theme::note(ui, "The lighting is off.");
        } else if mode == Lighting::CUSTOM {
            ui.horizontal(|ui| {
                let label = theme::field_label(ui, "Paint color");
                ui.color_edit_button_srgb(&mut self.brush)
                    .labelled_by(label);
                let hidden = self.playing && self.next_frame.is_some();
                let fill = ui.add_enabled(!hidden, Button::new("Fill all keys"));
                if fill.clicked() {
                    self.next_frame = None;
                    self.paint_all(saved, [self.brush; 80]);
                    self.used(self.brush);
                }
            });
            let mut brush = self.brush;
            self.color_sources(ui, &mut brush);
            self.brush = brush;
            theme::note(
                ui,
                "Click or drag to paint. Right-click a key to copy its color. Hold Pick and \
                 drag to copy one from the screen.",
            );
        } else {
            self.choose_effect_color(ui);
        }
    }

    /// Effects that the app draws on the keyboard while it is open.
    fn live_controls(
        &mut self,
        ui: &mut Ui,
        saved: &Snapshot,
        custom: bool,
    ) -> Option<Result<Request, String>> {
        theme::title(ui, "Live", |ui| {
            let choices = [
                (Source::Gif, "GIF"),
                (Source::Ripple, "Dark Ripple"),
                (Source::Music, "Music"),
                (Source::Screen, "Screen"),
            ];
            theme::segments(ui, &mut self.source, &choices);
        });
        if !custom && !self.playing {
            theme::note(ui, "Live effects need the Custom per-key effect.");
            return None;
        }
        let problem = live_problem(saved);
        let ready = problem.is_none();
        let (request, about) = match self.source {
            Source::Gif => (
                self.gif_controls(ui, saved, ready),
                "Stop brings your colors back. Pause to store one frame.",
            ),
            Source::Ripple => (
                self.start_controls(ui, ready, "Start Dark Ripple", Request::Ripple),
                "Nothing is stored on the keyboard. Dark Ripple runs while this app is open, \
                 and looks at pressed keys to place the rings.",
            ),
            Source::Music => (
                self.start_controls(ui, ready, "Start music sync", Request::Music),
                "Nothing is stored on the keyboard. Follows what this PC is playing, \
                 without recording it. Bass is on the left.",
            ),
            Source::Screen => (
                self.start_button(ui, ready, "Start screen sync", Request::Screen)
                    .map(Ok),
                "Nothing is stored on the keyboard. Follows the colors of the main screen, \
                 without saving them. Some full-screen games may stay dark.",
            ),
        };
        let about = if self.playing {
            "Playing on the keyboard."
        } else {
            problem.unwrap_or(about)
        };
        theme::note(ui, about);
        request
    }

    /// Starts `request`, or stops whatever is running.
    fn start_button(
        &self,
        ui: &mut Ui,
        ready: bool,
        name: &str,
        request: Request,
    ) -> Option<Request> {
        if self.playing {
            return ui.button("Stop").clicked().then_some(Request::Stop);
        }
        let button = ui.add_enabled(ready, Button::new(name));
        button.clicked().then_some(request)
    }

    fn start_controls(
        &mut self,
        ui: &mut Ui,
        ready: bool,
        name: &str,
        request: fn(EffectColor) -> Request,
    ) -> Option<Result<Request, String>> {
        ui.horizontal(|ui| {
            let started = self.start_button(ui, ready, name, request(self.live_color));
            ui.add_enabled_ui(!self.playing, |ui| {
                color_choice(ui, &mut self.live_color, [255, 0, 0]);
            });
            started.map(Ok)
        })
        .inner
    }

    fn gif_controls(
        &mut self,
        ui: &mut Ui,
        saved: &Snapshot,
        ready: bool,
    ) -> Option<Result<Request, String>> {
        let mut result = None;
        let mut chosen = None;
        let idle = self.loading.is_none();
        ui.horizontal(|ui| {
            let open = self.gif.as_ref().map(|(gif, _)| gif.name.as_str());
            ui.add_enabled_ui(idle, |ui| {
                ComboBox::from_id_salt("saved GIFs")
                    .selected_text(open.unwrap_or("Saved GIFs"))
                    .width(ui.available_width() - 104.0)
                    .truncate()
                    .show_ui(ui, |ui| {
                        if self.saved_gifs.is_empty() {
                            theme::note(ui, "None yet.");
                        }
                        for path in &self.saved_gifs {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            let selected = open == Some(&*name);
                            if ui.selectable_label(selected, name).clicked() {
                                chosen = Some(path.clone());
                            }
                        }
                    })
                    .response
                    .widget_info(|| WidgetInfo::labeled(Role::ComboBox, idle, "Saved GIFs"));
            });
            if ui.add_enabled(idle, Button::new("Import GIF")).clicked() {
                self.choose_gif(ui.ctx());
            }
        });
        if let Some(path) = chosen {
            self.load_gif(ui.ctx(), move || Some(path));
        }
        if self.gif.is_none() && !self.playing {
            return None;
        }
        ui.horizontal(|ui| {
            let Some((gif, _)) = &self.gif else {
                result = self.start_button(ui, ready, "", Request::Stop).map(Ok);
                return;
            };
            let (gif, moves) = (gif.clone(), gif.frames.len() > 1);
            let open = self.gif_folder.join(&gif.name);
            let request = self.start_button(ui, ready, "Play on keyboard", Request::Play(gif));
            if matches!(request, Some(Request::Play(_))) {
                self.play_preview(saved);
            }
            result = request.map(Ok);
            if moves {
                let running = self.next_frame.is_some();
                let name = if running {
                    "Pause preview"
                } else {
                    "Play preview"
                };
                let button = ui.add_enabled(!self.playing, Button::new(name));
                if button.clicked() && running {
                    self.show_frame(saved);
                } else if button.clicked() {
                    self.play_preview(saved);
                }
            }
            let listed = self.saved_gifs.contains(&open) && !self.playing;
            let remove = ui.add_enabled(listed, Button::new("Remove"));
            if remove.clicked() {
                match gif_library::remove(&self.gif_folder, &open) {
                    Ok(()) => self.close_gif(saved),
                    Err(error) => result = Some(Err(format!("GIF not removed: {error}"))),
                }
            }
        });
        ui.add_enabled_ui(!self.playing, |ui| self.frame_slider(ui, saved));
        result
    }

    /// Call when a GIF was saved somewhere else in the app.
    pub fn list_gifs(&mut self) {
        self.saved_gifs = gif_library::list(&self.gif_folder);
    }

    /// Where the library keeps the GIF called `name`.
    pub fn gif_file(&self, name: &str) -> PathBuf {
        self.gif_folder.join(name)
    }

    fn close_gif(&mut self, saved: &Snapshot) {
        self.clear_frame(saved);
        self.gif = None;
        self.next_frame = None;
        self.saved_gifs = gif_library::list(&self.gif_folder);
    }

    /// Takes the GIF frame out of the draft, which leaves the colors on the keyboard and
    /// those of the fixed keys.
    fn clear_frame(&mut self, saved: &Snapshot) {
        if self.framed {
            self.paint_moving(saved, |_, index| saved.colors[index]);
            self.framed = false;
        }
    }

    fn play_preview(&mut self, saved: &Snapshot) {
        self.clear_frame(saved);
        self.next_frame = Some(0.0);
    }

    fn frame_slider(&mut self, ui: &mut Ui, saved: &Snapshot) {
        let Some((gif, frame)) = &mut self.gif else {
            return;
        };
        let last = gif.frames.len();
        let mut number = *frame + 1;
        let mut moved = false;
        ui.horizontal(|ui| {
            let short: String = gif.name.chars().take(30).collect();
            let label = theme::label_cell(ui, format!("Frame of {short}"), 152.0);
            ui.spacing_mut().slider_width = ui.available_width() - 112.0;
            let slider = Slider::new(&mut number, 1..=last).suffix(format!(" of {last}"));
            moved = ui.add(slider).labelled_by(label).changed();
        });
        if moved {
            *frame = number - 1;
            self.show_frame(saved);
        }
    }

    fn choose_effect_color(&mut self, ui: &mut Ui) {
        let before = self.effect_color();
        let mut color = before;
        let one = if let EffectColor::One(rgb) = before {
            rgb
        } else {
            [255, 0, 0]
        };
        ui.label("Effect color");
        ui.horizontal(|ui| color_choice(ui, &mut color, one));
        if let EffectColor::One(rgb) = &mut color {
            self.color_sources(ui, rgb);
        }
        if color != before {
            self.draft.effect_color = (self.sent_color != Some(color)).then_some(color);
        }
        theme::note(
            ui,
            "The keyboard never reports this color, so the app shows what it last sent.",
        );
    }

    pub fn revert(&mut self) {
        self.draft = Draft::default();
        // A moving GIF is not part of the draft.
        if self.framed {
            self.gif = None;
            self.framed = false;
        }
    }

    fn paint_all(&mut self, saved: &Snapshot, colors: impl IntoIterator<Item = Rgb>) {
        for (key, color) in keys().zip(colors) {
            self.draft.set_color(&saved.colors, key.index, color);
        }
    }

    /// Paints all keys that are not fixed. `color` gets the place of a key in the layout
    /// and its record number.
    fn paint_moving(&mut self, saved: &Snapshot, color: impl Fn(usize, usize) -> Rgb) {
        for (place, key) in keys().enumerate() {
            if !self.fixed.contains(&key.index) {
                let color = color(place, key.index);
                self.draft.set_color(&saved.colors, key.index, color);
            }
        }
    }

    /// Stops the preview and puts its frame into the draft, ready to apply or paint over.
    fn show_frame(&mut self, saved: &Snapshot) {
        if let Some((gif, frame)) = &self.gif {
            let colors = gif.frames[*frame].clone();
            self.paint_moving(saved, |place, _| colors[place]);
            self.next_frame = None;
            self.framed = true;
        }
    }

    pub fn open_gif(&mut self, saved: &Snapshot, gif: Gif) {
        let moves = gif.frames.len() > 1;
        self.gif = Some((gif, 0));
        if moves {
            self.play_preview(saved);
        } else {
            self.show_frame(saved);
        }
    }

    /// Colors of all records as the picture of the keyboard shows them.
    pub fn colors_on_screen(&self, saved: &Snapshot) -> Vec<Rgb> {
        let mut colors: Vec<Rgb> = (0..RECORDS)
            .map(|index| self.draft.color(&saved.colors, index))
            .collect();
        if let (Some(_), Some((gif, frame))) = (self.next_frame, &self.gif) {
            for (key, color) in keys().zip(&gif.frames[*frame]) {
                if !self.fixed.contains(&key.index) {
                    colors[key.index] = *color;
                }
            }
        }
        colors
    }

    /// Moves the preview on when its time has come.
    fn run_preview(&mut self, ui: &Ui) {
        let (Some(due), Some((gif, frame))) = (self.next_frame, &mut self.gif) else {
            return;
        };
        let now = ui.input(|input| input.time);
        let mut next = due;
        if due == 0.0 {
            next = now + gif.delays[*frame].as_secs_f64();
        } else if now >= due {
            *frame = (*frame + 1) % gif.frames.len();
            // Skips no frames after a pause, for example while another tab was open.
            next = now + gif.delays[*frame].as_secs_f64();
        }
        self.next_frame = Some(next);
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64((next - now).max(0.0)));
    }

    /// Takes the result of the file dialog. Returns a message if the file is no good.
    fn finish_loading(&mut self, saved: &Snapshot) -> Option<String> {
        let result = match self.loading.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
            Ok(result) => result,
        };
        self.loading = None;
        self.saved_gifs = gif_library::list(&self.gif_folder);
        match result? {
            Ok(gif) => {
                self.open_gif(saved, gif);
                None
            }
            Err(error) => Some(error),
        }
    }

    fn choose_gif(&mut self, ctx: &egui::Context) {
        self.load_gif(ctx, || {
            rfd::FileDialog::new()
                .add_filter("GIF", &["gif"])
                .pick_file()
        });
    }

    /// Opens the GIF that `choose` returns, and keeps a copy in the library.
    fn load_gif(
        &mut self,
        ctx: &egui::Context,
        choose: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        self.loading = Some(receiver);
        let (ctx, folder) = (ctx.clone(), self.gif_folder.clone());
        thread::spawn(move || {
            let open = |path: PathBuf| {
                // Loaded first, so that the library never holds a broken file.
                let mut gif = gif_import::load(&path)?;
                let kept = gif_library::add(&folder, &path)
                    .map_err(|error| format!("Cannot save {}: {error}", gif.name))?;
                let name = kept.file_name().unwrap_or_default();
                gif.name = name.to_string_lossy().into_owned();
                Ok(gif)
            };
            let _ = sender.send(choose().map(open));
            ctx.request_repaint();
        });
    }

    /// Draws the screen. Returns a request for the keyboard, or a message if something went
    /// wrong with a GIF file.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        saved: &Snapshot,
        keyboard_height: f32,
    ) -> Option<Result<Request, String>> {
        let problem = self.finish_loading(saved);
        self.run_preview(ui);
        let mut lighting = self.draft.lighting(&saved.lighting);
        let custom = lighting.mode == Lighting::CUSTOM;

        ui.allocate_ui(egui::vec2(ui.available_width(), keyboard_height), |ui| {
            let colors = self.colors_on_screen(saved);
            let choosing = custom && self.choosing;
            // A GIF on the keyboard covers what is painted, except on fixed keys.
            let covered = self.playing && self.next_frame.is_some();
            let look = Look {
                selected: Some(&|index| choosing && self.fixed.contains(&index)),
                colors: (custom && lighting.brightness > 0).then_some(&colors),
                // Marks on every key would hide the moving picture.
                changed: Some(&|index| {
                    self.next_frame.is_none() && self.draft.keys().contains_key(&index)
                }),
                touchable: custom && (choosing || !covered || !self.fixed.is_empty()),
                ..Look::default()
            };
            match keyboard_view::show(ui, &look) {
                Some(Touch::Click(index)) if choosing => {
                    if !self.fixed.remove(&index) {
                        self.fixed.insert(index);
                    }
                }
                Some(Touch::Drag(index)) if choosing => {
                    self.fixed.insert(index);
                }
                Some(Touch::RightClick(index)) if choosing => {
                    self.fixed.remove(&index);
                }
                Some(Touch::Click(index) | Touch::Drag(index))
                    if !covered || self.fixed.contains(&index) =>
                {
                    if self.next_frame.is_some() && !self.fixed.contains(&index) {
                        self.show_frame(saved);
                    }
                    self.draft.set_color(&saved.colors, index, self.brush);
                    self.used(self.brush);
                }
                Some(Touch::RightClick(index)) => self.brush = colors[index],
                _ => {}
            }
        });
        ui.add_space(2.0 * theme::GRID);

        let mut request = None;
        theme::deck(
            ui,
            theme::DECK_HEIGHT,
            &[0.29, 0.29, 0.42],
            |ui, panel| match panel {
                0 => Self::effect_controls(ui, &mut lighting),
                1 => self.color_controls(ui, saved, lighting.mode),
                _ => request = self.live_controls(ui, saved, custom),
            },
        );
        self.draft.set_lighting(&saved.lighting, &lighting);
        problem.map(Err).or(request)
    }
}
