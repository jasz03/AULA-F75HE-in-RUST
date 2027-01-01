//! Effects, per-key painting and GIF import.

use crate::{
    draft::{Draft, EffectColor},
    gif_import::{self, Gif},
    keyboard_view::{self, Look, Touch},
    theme,
    worker::{Request, Snapshot},
};
use eframe::egui::{self, Button, ComboBox, Slider, Ui};
use protocol::{Lighting, Link, RECORDS, Rgb, keys};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

pub struct LightingScreen {
    pub draft: Draft,
    /// A GIF or the ripple is running on the keyboard.
    pub playing: bool,
    brush: Rgb,
    /// Effect color this app last sent. The keyboard cannot tell us.
    sent_color: Option<EffectColor>,
    gif: Option<(Gif, usize)>,
    /// When the preview on screen moves to the next frame, in egui time. `None` is paused.
    next_frame: Option<f64>,
    /// A frame of the open GIF was applied. The preview then leaves the draft alone.
    stored: bool,
    ripple: EffectColor,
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

fn color_choice(ui: &mut Ui, color: &mut EffectColor, one: Rgb) {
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
fn live_problem(saved: &Snapshot) -> Option<&'static str> {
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
    pub fn new() -> Self {
        Self {
            draft: Draft::default(),
            playing: false,
            brush: [255, 255, 255],
            sent_color: None,
            gif: None,
            next_frame: None,
            stored: false,
            ripple: EffectColor::Multicolor,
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

    /// Call after the keyboard confirmed the draft from [`Self::to_apply`]. A moving GIF
    /// stays open.
    pub fn applied(&mut self) {
        self.sent_color = self.to_apply().effect_color.or(self.sent_color);
        self.draft = Draft::default();
        self.gif.take_if(|(gif, _)| gif.frames.len() < 2);
        self.stored = self.gif.is_some();
    }

    /// The GIF that stays open after Apply, and whether its preview is moving.
    pub fn open_animation(&self) -> Option<(&Gif, bool)> {
        let (gif, _) = self.gif.as_ref()?;
        Some((gif, self.next_frame.is_some()))
    }

    pub fn pause_preview(&mut self) {
        self.next_frame = None;
    }

    /// Call when the keyboard shows its stored colors again. `resumes` if only for a
    /// moment.
    pub fn stopped(&mut self, resumes: bool) {
        self.playing = false;
        if self.stored && !resumes {
            self.pause_preview();
        }
    }

    /// Call after a backup wrote the lighting, which always sets multicolor.
    pub fn restored(&mut self) {
        self.sent_color = Some(EffectColor::Multicolor);
    }

    /// Effect, brightness and speed.
    fn effect_controls(ui: &mut Ui, lighting: &mut Lighting) {
        let label = theme::heading(ui, "Effect");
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

    fn color_controls(&mut self, ui: &mut Ui, saved: &Snapshot, mode: u8) {
        theme::heading(ui, "Color");
        if mode == 0 {
            theme::note(ui, "The lighting is off.");
        } else if mode == Lighting::CUSTOM {
            ui.horizontal(|ui| {
                let label = theme::field_label(ui, "Paint color");
                ui.color_edit_button_srgb(&mut self.brush)
                    .labelled_by(label);
                if ui.button("Fill all keys").clicked() {
                    self.next_frame = None;
                    self.paint_all(saved, [self.brush; 80]);
                }
            });
            theme::note(
                ui,
                "Click or drag to paint. Right-click a key to copy its color.",
            );
        } else {
            self.choose_effect_color(ui);
        }
    }

    /// GIFs and Dark Ripple, which the app draws on the keyboard while it is open.
    fn live_controls(&mut self, ui: &mut Ui, saved: &Snapshot, custom: bool) -> Option<Request> {
        theme::heading(ui, "Live");
        let mut request = None;
        if self.playing {
            ui.horizontal(|ui| {
                if ui.button("Stop").clicked() {
                    request = Some(Request::Stop);
                }
                ui.label("Playing on the keyboard.");
            });
        }
        if !custom {
            if !self.playing {
                theme::note(ui, "GIFs and Dark Ripple need the Custom per-key effect.");
            }
            return request;
        }
        let problem = live_problem(saved);
        let ready = problem.is_none() && !self.playing;
        ui.horizontal(|ui| {
            let idle = self.loading.is_none();
            if ui.add_enabled(idle, Button::new("Import GIF")).clicked() {
                self.choose_gif(ui.ctx());
            }
            if let Some((gif, _)) = &self.gif
                && !self.playing
                && ui
                    .add_enabled(ready, Button::new("Play on keyboard"))
                    .clicked()
            {
                request = Some(Request::Play(gif.clone()));
            }
            if self
                .gif
                .as_ref()
                .is_some_and(|(gif, _)| gif.frames.len() > 1)
            {
                let running = self.next_frame.is_some();
                let name = if running {
                    "Pause preview"
                } else {
                    "Play preview"
                };
                if ui.button(name).clicked() {
                    self.next_frame = (!running).then_some(0.0);
                    self.stored &= running;
                }
            }
        });
        self.frame_slider(ui, saved);
        if self.playing {
            return request;
        }
        ui.horizontal(|ui| {
            let start = Button::new("Start Dark Ripple");
            if ui.add_enabled(ready, start).clicked() {
                request = Some(Request::Ripple(self.ripple));
            }
            color_choice(ui, &mut self.ripple, [255, 0, 0]);
        });
        theme::note(
            ui,
            problem.unwrap_or(
                "Nothing is stored on the keyboard. Dark Ripple runs while this app is open, \
                 and looks at pressed keys to place the rings.",
            ),
        );
        request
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
            self.next_frame = None;
            self.stored = false;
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
        // An applied GIF is no longer part of the draft.
        if !self.stored {
            self.gif = None;
            self.next_frame = None;
        }
    }

    fn paint_all(&mut self, saved: &Snapshot, colors: impl IntoIterator<Item = Rgb>) {
        for (key, color) in keys().zip(colors) {
            self.draft.set_color(&saved.colors, key.index, color);
        }
    }

    fn show_frame(&mut self, saved: &Snapshot) {
        if let Some((gif, frame)) = &self.gif {
            let colors = gif.frames[*frame].clone();
            self.paint_all(saved, colors);
        }
    }

    pub fn open_gif(&mut self, saved: &Snapshot, gif: Gif) {
        self.next_frame = (gif.frames.len() > 1).then_some(0.0);
        self.gif = Some((gif, 0));
        self.stored = false;
        self.show_frame(saved);
    }

    /// Moves the preview on when its time has come. Until a frame is applied, the draft
    /// holds the one on screen, so Apply stores exactly what the user sees.
    fn run_preview(&mut self, ui: &Ui, saved: &Snapshot) {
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
        if next != due && !self.stored {
            self.show_frame(saved);
        }
    }

    /// Takes the result of the file dialog. Returns a message if the file is no good.
    fn finish_loading(&mut self, saved: &Snapshot) -> Option<String> {
        let result = match self.loading.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
            Ok(result) => result,
        };
        self.loading = None;
        match result? {
            Ok(gif) => {
                self.open_gif(saved, gif);
                None
            }
            Err(error) => Some(error),
        }
    }

    fn choose_gif(&mut self, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        self.loading = Some(receiver);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let file = rfd::FileDialog::new()
                .add_filter("GIF", &["gif"])
                .pick_file();
            let _ = sender.send(file.map(|path| gif_import::load(&path)));
            ctx.request_repaint();
        });
    }

    /// Draws the screen. Returns a request for the keyboard, or a message if a chosen GIF
    /// could not be opened.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        saved: &Snapshot,
        keyboard_height: f32,
    ) -> Option<Result<Request, String>> {
        let problem = self.finish_loading(saved);
        self.run_preview(ui, saved);
        let mut lighting = self.draft.lighting(&saved.lighting);
        let custom = lighting.mode == Lighting::CUSTOM;

        ui.allocate_ui(egui::vec2(ui.available_width(), keyboard_height), |ui| {
            let mut colors: Vec<Rgb> = (0..RECORDS)
                .map(|index| self.draft.color(&saved.colors, index))
                .collect();
            if let (Some(_), Some((gif, frame))) = (self.next_frame, &self.gif) {
                for (key, color) in keys().zip(&gif.frames[*frame]) {
                    colors[key.index] = *color;
                }
            }
            let look = Look {
                colors: (custom && lighting.brightness > 0).then_some(&colors),
                // Marks on every key would hide the moving picture.
                changed: Some(&|index| {
                    self.next_frame.is_none() && self.draft.keys().contains_key(&index)
                }),
                touchable: custom,
                ..Look::default()
            };
            match keyboard_view::show(ui, &look) {
                Some(Touch::Click(index) | Touch::Drag(index)) => {
                    self.next_frame = None;
                    self.draft.set_color(&saved.colors, index, self.brush);
                }
                Some(Touch::RightClick(index)) => self.brush = colors[index],
                None => {}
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
        problem.map(Err).or(request.map(Ok))
    }
}
