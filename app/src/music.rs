//! Music sync: one bar for each column of keys, bass on the left and treble on the right.

use crate::{
    draft::EffectColor,
    gif_import::KeyColors,
    ripple::{center, rainbow},
    sound::RATE,
};
use protocol::{LAYOUT_SIZE, keys};
use std::{f32::consts::PI, time::Instant};

/// Samples looked at for each frame, about 43 ms.
const WINDOW: usize = 2048;
const BARS: usize = 16;
/// Pitch range of the bars, in Hz.
const LOW: f32 = 50.0;
const HIGH: f32 = 12_000.0;
/// A sound this much quieter than the loudest recent one has an empty bar, in dB.
const RANGE: f32 = 40.0;
/// Anything below this counts as silence.
const QUIET: f32 = 0.002;
/// Whole bars per second.
const FALL: f32 = 2.5;
/// Part of its color that a key outside the bar keeps, so that the legends stay readable.
const GLOW: f32 = 0.08;

pub struct Music {
    color: EffectColor,
    recent: Vec<f32>,
    /// Sound arrived since the last frame.
    fresh: bool,
    bars: [f32; BARS],
    loudest: f32,
    last: Instant,
}

impl Music {
    pub fn new(color: EffectColor, now: Instant) -> Self {
        Self {
            color,
            recent: vec![0.0; WINDOW],
            fresh: false,
            bars: [0.0; BARS],
            loudest: QUIET,
            last: now,
        }
    }

    pub fn hear(&mut self, samples: &[f32]) {
        self.fresh |= !samples.is_empty();
        self.recent.extend(samples);
        self.recent.drain(..self.recent.len() - WINDOW);
    }

    /// Colors of the 80 keys at this moment.
    pub fn frame(&mut self, now: Instant) -> KeyColors {
        let time = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        // Windows sends nothing at all while nothing is playing.
        let strengths = if self.fresh {
            strengths(&self.recent)
        } else {
            [0.0; BARS]
        };
        self.fresh = false;
        let peak = strengths.iter().copied().fold(QUIET, f32::max);
        // Follows a change of volume within a few seconds.
        self.loudest = peak.max(self.loudest * (1.0 - 0.15 * time).max(0.0));
        for (bar, strength) in self.bars.iter_mut().zip(strengths) {
            let level = 1.0 + 20.0 * (strength / self.loudest).max(1e-6).log10() / RANGE;
            *bar = level.clamp(0.0, 1.0).max(*bar - FALL * time).max(0.0);
        }
        keys().map(|key| self.color_of(center(&key))).collect()
    }

    fn color_of(&self, (x, y): (f32, f32)) -> protocol::Rgb {
        let across = x / LAYOUT_SIZE.0;
        let bar = self.bars[((across * BARS as f32) as usize).min(BARS - 1)];
        let below = LAYOUT_SIZE.1 - y - 0.5;
        let light = (bar * LAYOUT_SIZE.1 - below).clamp(GLOW, 1.0);
        let full = match self.color {
            EffectColor::One(color) => color,
            EffectColor::Multicolor => rainbow(across * 0.85),
        };
        full.map(|value| (f32::from(value) * light) as u8)
    }
}

/// How strong each bar's pitch range is. Higher ranges are raised, because music has less
/// energy there.
fn strengths(samples: &[f32]) -> [f32; BARS] {
    let size = samples.len();
    let (mut re, mut im): (Vec<f32>, Vec<f32>) = samples
        .iter()
        .enumerate()
        .map(|(at, sample)| {
            let fade = 0.5 - 0.5 * (2.0 * PI * at as f32 / size as f32).cos();
            (sample * fade, 0.0)
        })
        .unzip();
    transform(&mut re, &mut im);
    let step = RATE as f32 / size as f32;
    let edge = |bar: usize| LOW * (HIGH / LOW).powf(bar as f32 / BARS as f32);
    std::array::from_fn(|bar| {
        let first = (edge(bar) / step).round() as usize;
        let end = ((edge(bar + 1) / step).round() as usize).max(first + 1);
        let strongest = (first..end)
            .map(|at| re[at].hypot(im[at]) * 4.0 / size as f32)
            .fold(0.0, f32::max);
        strongest * (edge(bar) / LOW).sqrt()
    })
}

/// Fourier transform in place. The length must be a power of two.
fn transform(re: &mut [f32], im: &mut [f32]) {
    let size = re.len();
    let bits = size.trailing_zeros();
    for at in 0..size {
        let other = at.reverse_bits() >> (usize::BITS - bits);
        if at < other {
            re.swap(at, other);
            im.swap(at, other);
        }
    }
    let mut half = 1;
    while half < size {
        for turn in 0..half {
            let (sin, cos) = (-PI * turn as f32 / half as f32).sin_cos();
            for a in (turn..size).step_by(2 * half) {
                let b = a + half;
                let (x, y) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                (re[a], im[a]) = (re[a] + x, im[a] + y);
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const WHITE: EffectColor = EffectColor::One([255, 255, 255]);
    const FRAME: Duration = Duration::from_millis(70);

    fn tone(pitch: f32, volume: f32) -> Vec<f32> {
        let angle = |at: usize| 2.0 * PI * pitch * at as f32 / RATE as f32;
        (0..WINDOW).map(|at| angle(at).sin() * volume).collect()
    }

    /// Brightness of a key after hearing `samples`.
    fn light(samples: &[f32], label: &str) -> u8 {
        let now = Instant::now();
        let mut music = Music::new(WHITE, now);
        music.hear(samples);
        let frame = music.frame(now + FRAME);
        frame[keys().position(|key| key.label == label).unwrap()][0]
    }

    #[test]
    fn bass_fills_the_left_and_treble_the_right() {
        let dim = (255.0 * GLOW) as u8;
        let (bass, treble) = (tone(50.0, 0.5), tone(10_000.0, 0.5));
        assert_eq!((light(&bass, "Esc"), light(&bass, "Right")), (255, dim));
        assert_eq!((light(&treble, "Esc"), light(&treble, "Right")), (dim, 255));
    }

    #[test]
    fn quiet_music_fills_the_bars_too_but_noise_does_not() {
        assert!(light(&tone(50.0, 0.02), "Esc") > 200);
        assert_eq!(light(&tone(50.0, 0.000_01), "Esc"), (255.0 * GLOW) as u8);
    }

    #[test]
    fn bars_fall_when_the_sound_stops() {
        let start = Instant::now();
        let mut music = Music::new(WHITE, start);
        music.hear(&tone(50.0, 0.5));
        let mut esc = vec![];
        for count in 1..=10 {
            esc.push(music.frame(start + FRAME * count)[0][0]);
        }
        assert_eq!(esc[0], 255);
        assert!(esc.is_sorted_by(|a, b| a >= b), "{esc:?}");
        assert_eq!(esc[9], (255.0 * GLOW) as u8);
    }
}
