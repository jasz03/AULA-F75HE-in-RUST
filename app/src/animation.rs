//! An animation that is being painted: frames, their times, and undo.

use crate::gif_import::{Gif, KeyColors, MAX_FRAMES, MIN_DELAY};
use protocol::{Rgb, keys};
use std::time::Duration;

/// Time of each frame of a ready-made motion.
const MOTION_DELAY: Duration = Duration::from_millis(100);
const FIRST_DELAY: Duration = Duration::from_millis(200);
/// Frames that a blend puts between two others.
pub const BLEND: usize = 4;
const MOST_UNDO: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub colors: KeyColors,
    pub delay: Duration,
}

impl Frame {
    fn dark() -> Self {
        Self {
            colors: vec![[0; 3]; keys().count()],
            delay: FIRST_DELAY,
        }
    }
}

/// Everything that undo brings back.
#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    /// Never empty.
    frames: Vec<Frame>,
    /// The frame on screen.
    at: usize,
    /// Without the ending.
    pub name: String,
    /// File in the GIF library that this was opened from or saved to.
    pub file: Option<String>,
    /// Differs from that file.
    pub unsaved: bool,
}

impl Default for Animation {
    fn default() -> Self {
        Self {
            frames: vec![Frame::dark()],
            at: 0,
            name: String::new(),
            file: None,
            unsaved: false,
        }
    }
}

impl Animation {
    pub fn open(gif: Gif) -> Self {
        let frames = gif.frames.into_iter().zip(gif.delays);
        let name = gif.name.strip_suffix(".gif").unwrap_or(&gif.name);
        Self {
            frames: frames
                .map(|(colors, delay)| Frame { colors, delay })
                .collect(),
            name: name.to_owned(),
            file: Some(gif.name),
            ..Self::default()
        }
    }

    /// A new animation without a name, so that it cannot replace a saved one.
    pub fn from_motion(frames: Vec<KeyColors>) -> Self {
        let delay = MOTION_DELAY;
        Self {
            frames: frames
                .into_iter()
                .map(|colors| Frame { colors, delay })
                .collect(),
            unsaved: true,
            ..Self::default()
        }
    }

    pub fn to_gif(&self) -> Gif {
        Gif {
            name: self.name.clone(),
            frames: self.frames.iter().map(|f| f.colors.clone()).collect(),
            delays: self.frames.iter().map(|f| f.delay).collect(),
        }
    }

    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn go_to(&mut self, at: usize) {
        self.at = at.min(self.frames.len() - 1);
    }

    pub fn now(&self) -> &Frame {
        &self.frames[self.at]
    }
}

/// An [`Animation`] with the steps back.
#[derive(Default)]
pub struct Editor {
    pub animation: Animation,
    undo: Vec<Animation>,
    /// Edits belong to one stroke of the mouse, which is undone as a whole.
    stroke: bool,
}

impl Editor {
    /// Call in every pass, before any edit.
    pub fn mouse(&mut self, down: bool) {
        self.stroke &= down;
    }

    /// Call before every edit. `down` is whether the mouse button is held.
    fn remember(&mut self, down: bool) {
        if !self.stroke {
            self.undo.push(self.animation.clone());
            let extra = self.undo.len().saturating_sub(MOST_UNDO);
            self.undo.drain(..extra);
        }
        self.stroke = down;
        self.animation.unsaved = true;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(before) = self.undo.pop() {
            self.animation = before;
        }
    }

    /// Replaces everything, which can be undone too.
    pub fn replace(&mut self, animation: Animation) {
        self.remember(false);
        self.animation = animation;
    }

    /// Call when the animation was saved to `file`.
    pub fn saved(&mut self, file: String) {
        for before in &mut self.undo {
            before.unsaved = true;
            // Saving again after an undo then writes to the same file.
            if before.name == self.animation.name {
                before.file = Some(file.clone());
            }
        }
        self.animation.file = Some(file);
        self.animation.unsaved = false;
    }

    /// Paints the key at `place` in the order of [`keys`].
    pub fn paint(&mut self, place: usize, color: Rgb, down: bool) {
        if self.animation.now().colors[place] != color {
            self.remember(down);
            let at = self.animation.at;
            self.animation.frames[at].colors[place] = color;
        }
    }

    pub fn fill(&mut self, color: Rgb) {
        self.remember(false);
        let at = self.animation.at;
        self.animation.frames[at].colors.fill(color);
    }

    pub fn set_delay(&mut self, delay: Duration, down: bool) {
        self.remember(down);
        let at = self.animation.at;
        self.animation.frames[at].delay = delay;
    }

    /// Gives every frame the time of this one.
    pub fn share_delay(&mut self) {
        self.remember(false);
        let delay = self.animation.now().delay;
        for frame in &mut self.animation.frames {
            frame.delay = delay;
        }
    }

    pub fn has_room(&self, more: usize) -> bool {
        self.animation.frames.len() + more <= MAX_FRAMES
    }

    /// Puts a dark frame, or a copy of this one, after this one and goes there.
    pub fn add(&mut self, copy: bool) {
        self.remember(false);
        let now = self.animation.now();
        let colors = if copy {
            now.colors.clone()
        } else {
            Frame::dark().colors
        };
        let delay = now.delay;
        self.animation.at += 1;
        let at = self.animation.at;
        self.animation.frames.insert(at, Frame { colors, delay });
    }

    /// Removes this frame. The only one left is made dark instead.
    pub fn delete(&mut self) {
        self.remember(false);
        let at = self.animation.at;
        if self.animation.frames.len() == 1 {
            self.animation.frames[0] = Frame::dark();
        } else {
            self.animation.frames.remove(at);
            self.animation.go_to(at);
        }
    }

    /// Swaps this frame with the one at `to` and follows it.
    pub fn move_to(&mut self, to: usize) {
        self.remember(false);
        self.animation.frames.swap(self.animation.at, to);
        self.animation.at = to;
    }

    /// Fades to the next frame, or from the last to the first, with [`BLEND`] new frames
    /// that share the time of this one.
    pub fn blend(&mut self) {
        self.remember(false);
        let (at, frames) = (self.animation.at, &mut self.animation.frames);
        let from = frames[at].colors.clone();
        let to = frames[(at + 1) % frames.len()].colors.clone();
        let steps = BLEND as u32 + 1;
        // GIF files count in steps of 10 ms.
        let share = frames[at].delay.as_millis() as u64 / u64::from(steps) / 10 * 10;
        let delay = Duration::from_millis(share).max(MIN_DELAY);
        frames[at].delay = delay;
        let between = (1..steps).map(|step| {
            let mix = |from: u8, to: u8| {
                let sum = u32::from(from) * (steps - step) + u32::from(to) * step;
                ((sum + steps / 2) / steps) as u8
            };
            let colors = from.iter().zip(&to);
            let colors = colors.map(|(from, to)| [0, 1, 2].map(|part| mix(from[part], to[part])));
            Frame {
                colors: colors.collect(),
                delay,
            }
        });
        frames.splice(at + 1..at + 1, between.collect::<Vec<_>>());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_keys(editor: &Editor) -> Vec<u8> {
        let frames = editor.animation.frames().iter();
        frames.map(|frame| frame.colors[0][0]).collect()
    }

    #[test]
    fn frames_are_added_copied_moved_and_removed() {
        let mut editor = Editor::default();
        editor.paint(0, [10, 0, 0], false);
        editor.add(true);
        editor.paint(0, [20, 0, 0], false);
        editor.add(false);
        assert_eq!(first_keys(&editor), [10, 20, 0]);
        assert_eq!(editor.animation.at(), 2);
        editor.move_to(1);
        assert_eq!(first_keys(&editor), [10, 0, 20]);
        assert_eq!(editor.animation.at(), 1);
        editor.delete();
        assert_eq!(first_keys(&editor), [10, 20]);
        editor.delete();
        assert_eq!(editor.animation.at(), 0);
        editor.delete();
        assert_eq!(first_keys(&editor), [0], "one frame always stays");
    }

    #[test]
    fn a_stroke_is_undone_as_a_whole() {
        let mut editor = Editor::default();
        editor.mouse(true);
        editor.paint(0, [1; 3], true);
        editor.mouse(true);
        editor.paint(1, [1; 3], true);
        editor.mouse(false);
        editor.paint(2, [1; 3], false);
        editor.undo();
        assert_eq!(editor.animation.now().colors[..3], [[1; 3], [1; 3], [0; 3]]);
        editor.undo();
        assert_eq!(editor.animation, Animation::default());
        assert!(!editor.can_undo());
    }

    #[test]
    fn a_blend_fades_evenly_in_the_same_time_and_wraps_around() {
        let mut editor = Editor::default();
        editor.set_delay(Duration::from_millis(500), false);
        editor.add(false);
        editor.paint(0, [100, 0, 0], false);
        editor.animation.go_to(0);
        editor.blend();
        assert_eq!(first_keys(&editor), [0, 20, 40, 60, 80, 100]);
        let total: Duration = editor.animation.frames()[..5].iter().map(|f| f.delay).sum();
        assert_eq!(total, Duration::from_millis(500));
        editor.animation.go_to(5);
        editor.blend();
        assert_eq!(first_keys(&editor)[5..], [100, 80, 60, 40, 20]);
    }

    #[test]
    fn saving_clears_the_mark_and_undo_sets_it_again() {
        let mut editor = Editor::default();
        editor.paint(0, [1; 3], false);
        editor.saved("a.gif".into());
        assert!(!editor.animation.unsaved);
        editor.undo();
        assert!(editor.animation.unsaved);
        assert_eq!(editor.animation.file.as_deref(), Some("a.gif"));
    }
}
