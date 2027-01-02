//! Macros of table 0x15: 100 offsets of 4 bytes, then the macros one after another.
//!
//! Learned from three macros recorded in Aula Hub. Each starts with twice the number of
//! its steps. A step is a time in milliseconds, a keyboard usage, and whether the key goes
//! down or up. The time passes after the step.

/// Macros that the table can point to.
pub const MACRO_SLOTS: usize = 100;
const START: usize = MACRO_SLOTS * 4;
const SIZE: usize = 512;
/// Bytes left for the macros themselves.
pub const MACRO_SPACE: usize = SIZE - START;

const DOWN: u8 = 0xB0;
const UP: u8 = 0x30;

/// One step. A kind this app does not know stays as it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacroStep([u8; 4]);

impl MacroStep {
    pub fn new(usage: u8, down: bool, delay: u16) -> Self {
        let [low, high] = delay.to_le_bytes();
        Self([low, high, usage, if down { DOWN } else { UP }])
    }

    /// The key and whether it goes down. `None` for a kind this app does not know.
    pub fn key(self) -> Option<(u8, bool)> {
        match self.0 {
            [_, _, usage, DOWN] => Some((usage, true)),
            [_, _, usage, UP] => Some((usage, false)),
            _ => None,
        }
    }

    /// Milliseconds until the next step.
    pub fn delay(self) -> u16 {
        u16::from_le_bytes([self.0[0], self.0[1]])
    }

    pub fn set_delay(&mut self, delay: u16) {
        self.0[..2].copy_from_slice(&delay.to_le_bytes());
    }
}

/// Without steps, the slot is free.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Macro {
    pub steps: Vec<MacroStep>,
}

impl Macro {
    /// Presses the keys in order and lets go of them in reverse.
    pub fn shortcut(usages: &[u8], delay: u16) -> Self {
        let down = usages.iter().map(|usage| (*usage, true));
        let up = usages.iter().rev().map(|usage| (*usage, false));
        let steps = down.chain(up);
        Self {
            steps: steps
                .map(|(usage, down)| MacroStep::new(usage, down, delay))
                .collect(),
        }
    }

    /// Removes a step together with the other half of the key press, so that no key stays
    /// down after the macro.
    pub fn remove(&mut self, number: usize) {
        let other = self.steps[number].key().and_then(|(usage, down)| {
            let half = |step: &MacroStep| step.key() == Some((usage, !down));
            if down {
                let after = self.steps[number..].iter().position(half);
                after.map(|at| number + at)
            } else {
                self.steps[..number].iter().rposition(half)
            }
        });
        let mut at = 0;
        self.steps.retain(|_| {
            at += 1;
            at - 1 != number && Some(at - 1) != other
        });
    }

    /// Bytes it takes in the table.
    pub fn size(&self) -> usize {
        match self.steps.len() {
            0 => 0,
            steps => 4 + 4 * steps,
        }
    }

    /// All slots of the table, or `None` if it is not built the way this app knows.
    pub fn parse_table(table: &[u8]) -> Option<Vec<Self>> {
        if table.len() != SIZE {
            return None;
        }
        let number = |at: usize| {
            let bytes = table.get(at..at.checked_add(4)?)?;
            usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
        };
        (0..MACRO_SLOTS)
            .map(|slot| {
                let at = number(slot * 4)?;
                if at == 0 {
                    return Some(Self::default());
                }
                let count = number(at)?;
                if at < START || count == 0 || count % 2 != 0 {
                    return None;
                }
                let end = count.checked_mul(2)?.checked_add(at + 4)?;
                let steps = table.get(at + 4..end)?.as_chunks().0;
                Some(Self {
                    steps: steps.iter().copied().map(MacroStep).collect(),
                })
            })
            .collect()
    }

    /// Builds the whole table, or `None` if the macros do not fit.
    pub fn build_table(macros: &[Self]) -> Option<Vec<u8>> {
        let mut table = vec![0; SIZE];
        let mut at = START;
        for (slot, one) in macros.iter().enumerate() {
            if one.steps.is_empty() {
                continue;
            }
            let mut data = (2 * one.steps.len() as u32).to_le_bytes().to_vec();
            data.extend(one.steps.iter().flat_map(|step| step.0));
            table.get_mut(at..at + data.len())?.copy_from_slice(&data);
            table
                .get_mut(slot * 4..slot * 4 + 4)?
                .copy_from_slice(&(at as u32).to_le_bytes());
            at += data.len();
        }
        Some(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ctrl+C, Shift+S and a b c, as Aula Hub stored them.
    fn hub() -> Vec<u8> {
        let mut table = vec![0; SIZE];
        table[..12].copy_from_slice(&[0x90, 1, 0, 0, 0xA4, 1, 0, 0, 0xB8, 1, 0, 0]);
        #[rustfmt::skip]
        let data = [
            0x08, 0, 0, 0, 0xE3, 1, 0xE0, 0xB0, 0x8E, 1, 0x06, 0xB0,
            0x3F, 2, 0x06, 0x30, 0x0A, 0, 0xE0, 0x30,
            0x08, 0, 0, 0, 0x61, 1, 0xE1, 0xB0, 0x7D, 1, 0x16, 0xB0,
            0x3E, 1, 0x16, 0x30, 0x0A, 0, 0xE1, 0x30,
            0x0C, 0, 0, 0, 0xA5, 0, 0x04, 0xB0, 0xEB, 0, 0x04, 0x30, 0x9A, 0, 0x05, 0xB0,
            0xD6, 0, 0x05, 0x30, 0x7A, 0, 0x06, 0xB0, 0x0A, 0, 0x06, 0x30,
        ];
        table[START..START + data.len()].copy_from_slice(&data);
        table
    }

    #[test]
    fn reads_and_rebuilds_what_aula_hub_stored() {
        let macros = Macro::parse_table(&hub()).unwrap();
        let steps = |slot: usize| -> Vec<_> {
            let steps = macros[slot].steps.iter();
            steps.map(|s| (s.key().unwrap(), s.delay())).collect()
        };
        assert_eq!(
            steps(0),
            [
                ((0xE0, true), 483),
                ((0x06, true), 398),
                ((0x06, false), 575),
                ((0xE0, false), 10)
            ]
        );
        assert_eq!(steps(2).len(), 6);
        assert!(macros[3..].iter().all(|one| one.steps.is_empty()));
        assert_eq!(Macro::build_table(&macros).unwrap(), hub());
    }

    #[test]
    fn a_shortcut_lets_go_in_reverse() {
        let keys = Macro::shortcut(&[0xE0, 0xE1, 0x16], 10).steps;
        let keys: Vec<_> = keys.iter().map(|step| step.key().unwrap()).collect();
        let expected = [
            (0xE0, true),
            (0xE1, true),
            (0x16, true),
            (0x16, false),
            (0xE1, false),
            (0xE0, false),
        ];
        assert_eq!(keys, expected);
    }

    #[test]
    fn removing_a_step_removes_the_whole_key_press() {
        let all = Macro::shortcut(&[0xE0, 0x06], 10);
        for (number, left) in [(0, 0x06), (3, 0x06), (1, 0xE0), (2, 0xE0)] {
            let mut one = all.clone();
            one.remove(number);
            assert_eq!(one, Macro::shortcut(&[left], 10), "step {number}");
        }
    }

    #[test]
    fn full_and_broken_tables_are_refused() {
        let mut macros = vec![Macro::default(); MACRO_SLOTS];
        macros[99].steps = vec![MacroStep::new(4, true, 10); 27];
        assert_eq!(macros[99].size(), MACRO_SPACE);
        let table = Macro::build_table(&macros).unwrap();
        assert_eq!(Macro::parse_table(&table).unwrap(), macros);
        macros[0].steps = vec![MacroStep::new(4, true, 10)];
        assert_eq!(Macro::build_table(&macros), None);

        for (at, value) in [(0, 1), (1, 0xFF), (START, 0xFF), (START, 7), (START, 0)] {
            let mut table = hub();
            table[at] = value;
            assert_eq!(Macro::parse_table(&table), None, "byte {at} = {value}");
        }
        assert_eq!(Macro::parse_table(&[0; 64]), None);
    }
}
