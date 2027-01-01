//! Dark Ripple: every key is lit, and a dark ring spreads from each pressed key.

use crate::{draft::EffectColor, gif_import::KeyColors};
use protocol::{Key, LAYOUT_SIZE, Rgb, keys};
use std::time::{Duration, Instant};

/// Key widths per second.
const SPEED: f32 = 14.0;
/// Distance from the darkest part of the ring to full light, in key widths.
const FADE: f32 = 1.6;
/// Older rings are dropped first when typing fast.
const MOST_RINGS: usize = 12;

pub struct Ripple {
    color: EffectColor,
    held: Vec<usize>,
    rings: Vec<(Key, Instant)>,
}

pub fn center(key: &Key) -> (f32, f32) {
    (key.x + key.width / 2.0, key.y + 0.5)
}

/// Full-strength color for a position from 0 to 1 around the color wheel.
pub fn rainbow(position: f32) -> Rgb {
    [0.0, 2.0, 4.0].map(|shift| {
        let distance = ((position * 6.0 - shift + 3.0).rem_euclid(6.0) - 3.0).abs();
        ((2.0 - distance).clamp(0.0, 1.0) * 255.0) as u8
    })
}

impl Ripple {
    /// Keys in `held` are already down and start no ring.
    pub fn new(color: EffectColor, held: Vec<usize>) -> Self {
        Self {
            color,
            held,
            rings: Vec::new(),
        }
    }

    /// Starts a ring at every key that was not down the last time.
    pub fn press(&mut self, down: Vec<usize>, now: Instant) {
        let fresh = keys().filter(|k| down.contains(&k.index) && !self.held.contains(&k.index));
        self.rings.extend(fresh.map(|key| (key, now)));
        let extra = self.rings.len().saturating_sub(MOST_RINGS);
        self.rings.drain(..extra);
        self.held = down;
    }

    /// Colors of the 80 keys at this moment.
    pub fn frame(&mut self, now: Instant) -> KeyColors {
        let across = LAYOUT_SIZE.0.hypot(LAYOUT_SIZE.1) + FADE;
        let done = Duration::from_secs_f32(across / SPEED);
        self.rings
            .retain(|(_, start)| now.duration_since(*start) < done);
        keys().map(|key| self.color_of(&key, now)).collect()
    }

    fn color_of(&self, key: &Key, now: Instant) -> Rgb {
        let (x, y) = center(key);
        let light = self.rings.iter().fold(1.0f32, |light, (from, start)| {
            let (from_x, from_y) = center(from);
            let radius = now.duration_since(*start).as_secs_f32() * SPEED;
            let away = ((x - from_x).hypot(y - from_y) - radius).abs();
            light.min(away / FADE)
        });
        let full = match self.color {
            EffectColor::One(color) => color,
            // Stops short of a full circle so that both ends differ.
            EffectColor::Multicolor => rainbow(x / LAYOUT_SIZE.0 * 0.85),
        };
        full.map(|value| (f32::from(value) * light) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = [255, 0, 0];
    const G: usize = 53;

    fn at(frame: &KeyColors, index: usize) -> Rgb {
        frame[keys().position(|key| key.index == index).unwrap()]
    }

    #[test]
    fn a_dark_ring_leaves_the_pressed_key_and_the_light_returns() {
        let start = Instant::now();
        let after = |keys: f32| start + Duration::from_secs_f32(keys / SPEED);
        let mut ripple = Ripple::new(EffectColor::One(RED), vec![]);
        assert!(ripple.frame(start).iter().all(|color| *color == RED));

        ripple.press(vec![G], start);
        let frame = ripple.frame(start);
        assert_eq!((at(&frame, G), at(&frame, 57)), ([0; 3], RED));
        // K is three keys to the right of G.
        let frame = ripple.frame(after(3.0));
        assert!(at(&frame, 56)[0] < 5);
        assert_eq!((at(&frame, G), at(&frame, 0)), (RED, RED));
        assert!(ripple.frame(after(30.0)).iter().all(|color| *color == RED));
        assert!(ripple.rings.is_empty());
    }

    #[test]
    fn holding_a_key_makes_one_ring() {
        let now = Instant::now();
        let mut ripple = Ripple::new(EffectColor::Multicolor, vec![G]);
        ripple.press(vec![G], now);
        assert_eq!(ripple.rings.len(), 0, "was down before the start");
        ripple.press(vec![], now);
        ripple.press(vec![G], now);
        ripple.press(vec![G], now);
        assert_eq!(ripple.rings.len(), 1);
    }

    #[test]
    fn multicolor_is_a_rainbow_from_red() {
        assert_eq!(rainbow(0.0), RED);
        assert_eq!(rainbow(1.0 / 3.0), [0, 255, 0]);
        assert_eq!(rainbow(2.0 / 3.0), [0, 0, 255]);
        let frame = Ripple::new(EffectColor::Multicolor, vec![]).frame(Instant::now());
        assert!(frame.iter().all(|color| color.contains(&255)));
        assert_ne!(at(&frame, 0), at(&frame, 92));
    }
}
