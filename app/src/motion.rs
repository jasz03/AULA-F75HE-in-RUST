//! Ready-made movement across the keyboard, as frames that loop without a jump.

use crate::{
    gif_import::KeyColors,
    ripple::{center, rainbow},
};
use protocol::{LAYOUT_SIZE, Rgb, keys};
use std::{f32::consts::TAU, ops::RangeInclusive};

pub const FRAMES: RangeInclusive<usize> = 4..=60;
/// Half the width of the sweeping bar, as a part of the way.
const BAR: f32 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pattern {
    /// A soft bar that crosses the keyboard.
    Sweep,
    /// Two crests side by side.
    Wave,
    /// One slow change from the first color to the second and back.
    Gradient,
    Rainbow,
}

impl Pattern {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Sweep, "Sweep"),
        (Self::Wave, "Wave"),
        (Self::Gradient, "Gradient"),
        (Self::Rainbow, "Rainbow"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    Right,
    Left,
    Down,
    Up,
}

impl Direction {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Right, "To the right"),
        (Self::Left, "To the left"),
        (Self::Down, "Down"),
        (Self::Up, "Up"),
    ];
}

#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub pattern: Pattern,
    pub direction: Direction,
    pub color: Rgb,
    pub background: Rgb,
    pub frames: usize,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            pattern: Pattern::Sweep,
            direction: Direction::Right,
            color: [255, 40, 0],
            background: [0; 3],
            frames: 20,
        }
    }
}

impl Motion {
    pub fn frames(&self) -> Vec<KeyColors> {
        let time = |frame: usize| frame as f32 / self.frames as f32;
        (0..self.frames)
            .map(|frame| {
                let color = |place| self.color_at(place, time(frame));
                self.places().into_iter().map(color).collect()
            })
            .collect()
    }

    /// How far along the way the middle of each key is, from 0 to 1.
    fn places(&self) -> Vec<f32> {
        keys()
            .map(|key| {
                let (x, y) = center(&key);
                let (across, down) = (x / LAYOUT_SIZE.0, y / LAYOUT_SIZE.1);
                match self.direction {
                    Direction::Right => across,
                    Direction::Left => 1.0 - across,
                    Direction::Down => down,
                    Direction::Up => 1.0 - down,
                }
            })
            .collect()
    }

    /// `time` runs from 0 to 1, where the loop starts again.
    fn color_at(&self, place: f32, time: f32) -> Rgb {
        let share = match self.pattern {
            Pattern::Sweep => {
                // Starts and ends just outside the keyboard.
                let bar = time * (1.0 + 2.0 * BAR) - BAR;
                1.0 - (place - bar).abs() / BAR
            }
            Pattern::Wave => 0.5 + 0.5 * ((2.0 * place - time) * TAU).cos(),
            Pattern::Gradient => {
                let at = (place / 2.0 - time).rem_euclid(1.0);
                (2.0 * at - 1.0).abs()
            }
            Pattern::Rainbow => return rainbow((place - time).rem_euclid(1.0)),
        };
        let share = share.clamp(0.0, 1.0);
        [0, 1, 2].map(|part| {
            let (color, background) = (self.color[part] as f32, self.background[part] as f32);
            (background + (color - background) * share).round() as u8
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Rgb = [255; 3];

    fn white(pattern: Pattern, direction: Direction) -> Vec<KeyColors> {
        let motion = Motion {
            pattern,
            direction,
            color: WHITE,
            ..Motion::default()
        };
        motion.frames()
    }

    fn key(label: &str) -> usize {
        keys().position(|key| key.label == label).unwrap()
    }

    /// The frame in which a key is brightest.
    fn peak(frames: &[KeyColors], label: &str) -> usize {
        let at = key(label);
        (0..frames.len())
            .max_by_key(|frame| frames[*frame][at][0])
            .unwrap()
    }

    #[test]
    fn a_sweep_moves_the_way_it_says() {
        let right = white(Pattern::Sweep, Direction::Right);
        assert!(peak(&right, "A") < peak(&right, "G"));
        assert!(peak(&right, "G") < peak(&right, "L"));
        let left = white(Pattern::Sweep, Direction::Left);
        assert!(peak(&left, "L") < peak(&left, "A"));
        let down = white(Pattern::Sweep, Direction::Down);
        assert!(peak(&down, "5") < peak(&down, "B"));
        let up = white(Pattern::Sweep, Direction::Up);
        assert!(peak(&up, "B") < peak(&up, "5"));
    }

    #[test]
    fn every_pattern_loops_without_a_jump() {
        for (pattern, name) in Pattern::ALL {
            for (direction, _) in Direction::ALL {
                let mut motion = Motion {
                    pattern,
                    direction,
                    color: WHITE,
                    ..Motion::default()
                };
                motion.frames = *FRAMES.end();
                let frames = motion.frames();
                assert_eq!(frames.len(), 60);
                let step = |from: &KeyColors, to: &KeyColors| {
                    let parts = from.iter().flatten().zip(to.iter().flatten());
                    parts.map(|(a, b)| a.abs_diff(*b)).max().unwrap()
                };
                let largest = frames.windows(2).map(|two| step(&two[0], &two[1])).max();
                let around = step(&frames[59], &frames[0]);
                assert!(around <= largest.unwrap() + 2, "{name}: {around}");
                assert!(around < 60, "{name}: {around}");
            }
        }
    }

    #[test]
    fn a_wave_uses_both_colors_fully() {
        let motion = Motion {
            pattern: Pattern::Wave,
            color: [200, 0, 0],
            background: [0, 0, 100],
            ..Motion::default()
        };
        let frames = motion.frames();
        let seen = |near: Rgb| {
            let close = |color: &Rgb| (0..3).all(|part| color[part].abs_diff(near[part]) < 10);
            frames.iter().flatten().any(close)
        };
        assert!(seen([200, 0, 0]) && seen([0, 0, 100]));
    }
}
