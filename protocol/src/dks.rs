//! Dynamic Key Stroke records of table 0x18, 16 bytes each.
//!
//! Learned from two keys set in Aula Hub: four depths in 0.1 mm, four keys with a zero
//! byte before each, and one byte per point. There, the low half holds a bit for each
//! key that is tapped, and the high half one for each key that is held until the next
//! point.

use crate::KeyAction;

/// Keys that one record can send.
pub const DKS_KEYS: usize = 4;

/// Where a stroke can do something, in the order of a full press and release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DksPoint {
    Press,
    Bottom,
    Release,
    Reset,
}

impl DksPoint {
    pub const ALL: [DksPoint; 4] = [
        DksPoint::Press,
        DksPoint::Bottom,
        DksPoint::Release,
        DksPoint::Reset,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DksStep {
    Off,
    Tap,
    /// Down until the next point.
    Hold,
}

/// One record. Bytes this app does not know stay as they were read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dks([u8; 16]);

impl Dks {
    /// Limits of the depths in 0.1 mm, the same as for the actuation point.
    pub const DEPTH: std::ops::RangeInclusive<u8> = 1..=34;

    pub fn parse(record: &[u8; 16]) -> Self {
        Self(*record)
    }

    pub fn to_bytes(self) -> [u8; 16] {
        self.0
    }

    /// Acts like a normal `usage` key, at the depths that Aula Hub starts with.
    pub fn plain(usage: u8) -> Self {
        let mut record = Self([0; 16]);
        record.set_depths(16, 30);
        record.set_key(0, Some(usage));
        for point in [DksPoint::Press, DksPoint::Bottom, DksPoint::Release] {
            record.set_step(0, point, DksStep::Hold);
        }
        record
    }

    /// Depths of the press and bottom points in 0.1 mm.
    pub fn depths(self) -> (u8, u8) {
        (self.0[0], self.0[1])
    }

    /// The way up uses the same depths as the way down, as in Aula Hub.
    pub fn set_depths(&mut self, press: u8, bottom: u8) {
        self.0[..4].copy_from_slice(&[press, bottom, bottom, press]);
    }

    /// `Unset` if nothing is sent, `Other` if this app does not know the function.
    pub fn key(self, slot: usize) -> KeyAction {
        match [self.0[4 + 2 * slot], self.0[5 + 2 * slot]] {
            [0, 0] => KeyAction::Unset,
            [0, usage] => KeyAction::Key(usage),
            [kind, value] => KeyAction::Other([0, 0, kind, value]),
        }
    }

    pub fn set_key(&mut self, slot: usize, usage: Option<u8>) {
        self.0[4 + 2 * slot] = 0;
        self.0[5 + 2 * slot] = usage.unwrap_or(0);
    }

    pub fn step(self, slot: usize, point: DksPoint) -> DksStep {
        let steps = self.0[12 + point as usize];
        if steps & (0x10 << slot) != 0 {
            DksStep::Hold
        } else if steps & (1 << slot) != 0 {
            DksStep::Tap
        } else {
            DksStep::Off
        }
    }

    pub fn set_step(&mut self, slot: usize, point: DksPoint, step: DksStep) {
        let steps = &mut self.0[12 + point as usize];
        *steps &= !(0x11 << slot);
        *steps |= match step {
            DksStep::Off => 0,
            DksStep::Tap => 1 << slot,
            DksStep::Hold => 0x10 << slot,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DksPoint::*;
    use DksStep::*;

    /// Key C in Aula Hub: 1 to 4, each tapped at its own point.
    const TAPS: [u8; 16] = [
        0x10, 0x1E, 0x1E, 0x10, 0, 0x1E, 0, 0x1F, 0, 0x20, 0, 0x21, 1, 2, 4, 8,
    ];
    /// Key B: 5 held all the way and tapped at the end, 6 tapped at both ends, 7 held
    /// from bottom to release, and depths of 1.0 and 3.2 mm.
    const HOLDS: [u8; 16] = [
        0x0A, 0x20, 0x20, 0x0A, 0, 0x22, 0, 0x23, 0, 0x24, 0, 0, 0x12, 0x50, 0x10, 0x03,
    ];

    #[test]
    fn reads_what_aula_hub_stored() {
        let taps = Dks::parse(&TAPS);
        assert_eq!(taps.depths(), (16, 30));
        for (slot, at) in DksPoint::ALL.into_iter().enumerate() {
            assert_eq!(taps.key(slot), KeyAction::Key(0x1E + slot as u8));
            for point in DksPoint::ALL {
                let wanted = if point == at { Tap } else { Off };
                assert_eq!(taps.step(slot, point), wanted);
            }
        }
        let holds = Dks::parse(&HOLDS);
        let row = |slot| DksPoint::ALL.map(|point| holds.step(slot, point));
        assert_eq!(row(0), [Hold, Hold, Hold, Tap]);
        assert_eq!(row(1), [Tap, Off, Off, Tap]);
        assert_eq!(row(2), [Off, Hold, Off, Off]);
        assert_eq!(row(3), [Off; 4]);
        assert_eq!(holds.key(3), KeyAction::Unset);
    }

    #[test]
    fn builds_the_same_bytes_as_aula_hub() {
        let mut dks = Dks::plain(0x22);
        dks.set_depths(10, 32);
        dks.set_step(0, Reset, Tap);
        dks.set_key(1, Some(0x23));
        dks.set_step(1, Press, Tap);
        dks.set_step(1, Reset, Tap);
        dks.set_key(2, Some(0x24));
        dks.set_step(2, Bottom, Tap);
        dks.set_step(2, Bottom, Hold);
        assert_eq!(dks.to_bytes(), HOLDS);
    }
}
