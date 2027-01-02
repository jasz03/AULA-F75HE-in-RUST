//! Turns keys going down and up into the steps of a macro.

use protocol::{KeyAction, Macro, MacroStep, keys};
use std::time::Instant;

/// Time after the last step.
const LAST_DELAY: u16 = 10;
pub const LONGEST_DELAY: u16 = 10_000;

pub struct Recorder {
    /// Keys that are down, by record number.
    down: Vec<usize>,
    last: Instant,
    steps: Vec<MacroStep>,
    /// Most steps that fit on the keyboard.
    room: usize,
}

impl Recorder {
    /// Keys in `held` are already down and are left out.
    pub fn new(held: Vec<usize>, room: usize, now: Instant) -> Self {
        Self {
            down: held,
            last: now,
            steps: Vec::new(),
            room,
        }
    }

    pub fn steps(&self) -> usize {
        self.steps.len()
    }

    /// Call often with the keys that are down now. Returns whether there is room for more.
    pub fn update(&mut self, down: Vec<usize>, now: Instant) -> bool {
        let gone = self.down.iter().filter(|key| !down.contains(key));
        let fresh = down.iter().filter(|key| !self.down.contains(key));
        let changes: Vec<_> = gone
            .map(|key| (*key, false))
            .chain(fresh.map(|key| (*key, true)))
            .collect();
        self.down = down;
        for (key, down) in changes {
            self.add(key, down, now);
        }
        // Every key that is down still has to come up.
        self.steps.len() + self.open().len() + 2 <= self.room
    }

    fn add(&mut self, index: usize, down: bool, now: Instant) {
        let key = keys().find(|key| key.index == index);
        let Some(usage) = key.and_then(|key| KeyAction::printed(&key)) else {
            return;
        };
        let known = self.open().contains(&usage);
        let fits = self.steps.len() + self.open().len() + 2 <= self.room;
        if down == known || (down && !fits) {
            return;
        }
        let passed = now.duration_since(self.last).as_millis();
        if let Some(step) = self.steps.last_mut() {
            step.set_delay(passed.clamp(1, LONGEST_DELAY.into()) as u16);
        }
        self.last = now;
        self.steps.push(MacroStep::new(usage, down, LAST_DELAY));
    }

    /// Keys that went down and not up again.
    fn open(&self) -> Vec<u8> {
        let mut open = Vec::new();
        for (usage, down) in self.steps.iter().filter_map(|step| step.key()) {
            if down {
                open.push(usage);
            } else {
                open.retain(|other| *other != usage);
            }
        }
        open
    }

    /// Lets go of every key, so that none stays down after the macro.
    pub fn finish(mut self) -> Macro {
        for usage in self.open().into_iter().rev() {
            self.steps.push(MacroStep::new(usage, false, LAST_DELAY));
        }
        Macro { steps: self.steps }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn index(label: &str) -> usize {
        keys().find(|key| key.label == label).unwrap().index
    }

    #[test]
    fn records_order_and_times_and_never_leaves_a_key_down() {
        let (ctrl, c) = (index("Ctrl"), index("C"));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut recorder = Recorder::new(vec![index("A")], 27, start);
        recorder.update(vec![index("A"), ctrl], at(500));
        recorder.update(vec![ctrl], at(550));
        recorder.update(vec![ctrl, c], at(620));
        recorder.update(vec![ctrl], at(700));
        let steps = recorder.finish().steps;
        let steps: Vec<_> = steps
            .iter()
            .map(|step| (step.key().unwrap(), step.delay()))
            .collect();
        let expected = [
            ((0xE0, true), 120),
            ((0x06, true), 80),
            ((0x06, false), 10),
            ((0xE0, false), 10),
        ];
        assert_eq!(steps, expected);
    }

    #[test]
    fn stops_while_every_key_can_still_come_up() {
        let start = Instant::now();
        let mut recorder = Recorder::new(vec![], 5, start);
        assert!(recorder.update(vec![index("A")], start));
        assert!(!recorder.update(vec![index("A"), index("B")], start));
        recorder.update(vec![index("A"), index("B"), index("C")], start);
        let steps = recorder.finish().steps;
        assert_eq!(steps.len(), 4);
        let up = steps.iter().filter(|step| !step.key().unwrap().1).count();
        assert_eq!(up, 2);
    }
}
