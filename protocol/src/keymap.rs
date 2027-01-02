//! Key records of tables 0x12 (base layer) and 0x16 (Fn layer), 4 bytes per key.

use crate::{Key, macros::MACRO_SLOTS};

/// Records in table 0x18.
pub(crate) const DKS_RECORDS: u8 = 64;

/// Usage that switches to the Fn layer while held.
const FN: u8 = 0xAF;

/// Which key wins while both keys of a pair are held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocdMode {
    /// The key pressed deeper. Aula Hub calls it Rapid Shift and stores it as another type.
    Deeper = 0,
    First = 1,
    Second = 2,
    Last = 3,
    Neither = 4,
}

impl SocdMode {
    pub const ALL: [SocdMode; 5] = [
        SocdMode::Last,
        SocdMode::First,
        SocdMode::Second,
        SocdMode::Neither,
        SocdMode::Deeper,
    ];
}

/// What a key does. Key numbers are USB HID keyboard usages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// An empty record, as F1 to F12 have from the factory.
    Unset,
    Key(u8),
    Media(u16),
    /// One bit for each mouse button. All five were tested on the keyboard.
    Mouse(u8),
    /// Plays this macro of table 0x15 once.
    Macro(u8),
    /// Stored on both keys of the pair.
    Socd {
        mode: SocdMode,
        first: u8,
        second: u8,
    },
    /// Sends `hold` if kept down longer than `delay` times 10 ms, and `tap` if not.
    HoldTap {
        hold: u8,
        tap: u8,
        delay: u8,
    },
    /// Each press turns the repeating of a key on or off.
    Toggle(u8),
    /// Uses this record of table 0x18.
    Dks(u8),
    /// Anything this app only keeps, such as the keyboard's own Fn functions.
    Other([u8; 4]),
}

impl KeyAction {
    pub fn parse(record: &[u8; 4]) -> Self {
        let mode = SocdMode::ALL
            .into_iter()
            .find(|mode| *mode as u8 == record[1]);
        match (*record, mode) {
            ([0, 0, 0, 0], _) => Self::Unset,
            ([2, 0, usage, 0], _) if usage != 0 => Self::Key(usage),
            ([1, 1, 1 | 2 | 4 | 8 | 16, 0], _) => Self::Mouse(record[2]),
            ([6, slot, 0, 1], _) if usize::from(slot) < MACRO_SLOTS => Self::Macro(slot),
            ([3, low, high, 0], _) => Self::Media(u16::from_le_bytes([low, high])),
            ([11, 1..=4, first, second], Some(mode)) | ([12, 0, first, second], Some(mode)) => {
                Self::Socd {
                    mode,
                    first,
                    second,
                }
            }
            ([8, record, 0, 0], _) if record < DKS_RECORDS => Self::Dks(record),
            ([9, hold, tap, delay], _) => Self::HoldTap { hold, tap, delay },
            ([10, usage, 0, 0], _) => Self::Toggle(usage),
            (other, _) => Self::Other(other),
        }
    }

    pub fn to_bytes(self) -> [u8; 4] {
        match self {
            Self::Unset => [0; 4],
            Self::Key(usage) => [2, 0, usage, 0],
            Self::Media(usage) => {
                let [low, high] = usage.to_le_bytes();
                [3, low, high, 0]
            }
            Self::Mouse(button) => [1, 1, button, 0],
            Self::Macro(slot) => [6, slot, 0, 1],
            Self::Dks(record) => [8, record, 0, 0],
            Self::HoldTap { hold, tap, delay } => [9, hold, tap, delay],
            Self::Toggle(usage) => [10, usage, 0, 0],
            Self::Socd {
                mode: SocdMode::Deeper,
                first,
                second,
            } => [12, 0, first, second],
            Self::Socd {
                mode,
                first,
                second,
            } => [11, mode as u8, first, second],
            Self::Other(record) => record,
        }
    }

    /// What `key` does on the base layer from the factory.
    pub fn factory(key: &Key) -> Self {
        match Self::printed(key) {
            Some(0x3A..=0x45) => Self::Unset,
            Some(usage) => Self::Key(usage),
            None => Self::Key(FN),
        }
    }

    /// Usage of what is printed on `key`. `None` for Fn.
    pub fn printed(key: &Key) -> Option<u8> {
        let found = KEYS.iter().find(|(_, name)| *name == key.label);
        found.map(|(usage, _)| *usage)
    }

    /// True for the Fn key and the keyboard's own functions. Changing those could lock
    /// the user out of the Fn layer or of a function that only the backup can bring back.
    pub fn locked(self) -> bool {
        matches!(self, Self::Other(_) | Self::Key(FN))
    }

    /// Short name, or `None` if this app has no name for it.
    pub fn name(self) -> Option<&'static str> {
        match self {
            Self::Key(FN) => Some("Fn"),
            Self::Key(usage) => KEYS
                .iter()
                .find(|(u, _)| *u == usage)
                .map(|(_, name)| *name),
            Self::Media(usage) => MEDIA
                .iter()
                .find(|(u, _)| *u == usage)
                .map(|(_, name)| *name),
            Self::Mouse(button) => MOUSE
                .iter()
                .find(|(b, _)| *b == button)
                .map(|(_, name)| *name),
            _ => None,
        }
    }

    /// The keyboard keys, without media keys and Fn.
    pub fn plain_keys() -> impl Iterator<Item = u8> {
        KEYS.iter().map(|(usage, _)| *usage)
    }

    /// Every action that can be given to a key.
    pub fn choices() -> impl Iterator<Item = KeyAction> {
        let keys = KEYS.iter().map(|(usage, _)| Self::Key(*usage));
        keys.chain(MOUSE.iter().map(|(button, _)| Self::Mouse(*button)))
            .chain(MEDIA.iter().map(|(usage, _)| Self::Media(*usage)))
    }
}

/// Keyboard usages. Names match the labels in `layout.rs`.
#[rustfmt::skip]
const KEYS: &[(u8, &str)] = &[
    (0x04, "A"), (0x05, "B"), (0x06, "C"), (0x07, "D"), (0x08, "E"), (0x09, "F"), (0x0A, "G"),
    (0x0B, "H"), (0x0C, "I"), (0x0D, "J"), (0x0E, "K"), (0x0F, "L"), (0x10, "M"), (0x11, "N"),
    (0x12, "O"), (0x13, "P"), (0x14, "Q"), (0x15, "R"), (0x16, "S"), (0x17, "T"), (0x18, "U"),
    (0x19, "V"), (0x1A, "W"), (0x1B, "X"), (0x1C, "Y"), (0x1D, "Z"),
    (0x1E, "1"), (0x1F, "2"), (0x20, "3"), (0x21, "4"), (0x22, "5"), (0x23, "6"), (0x24, "7"),
    (0x25, "8"), (0x26, "9"), (0x27, "0"),
    (0x28, "Enter"), (0x29, "Esc"), (0x2A, "Backspace"), (0x2B, "Tab"), (0x2C, "Space"),
    (0x2D, "-"), (0x2E, "="), (0x2F, "["), (0x30, "]"), (0x31, "\\"), (0x33, ";"), (0x34, "'"),
    (0x35, "`"), (0x36, ","), (0x37, "."), (0x38, "/"), (0x39, "Caps"),
    (0x3A, "F1"), (0x3B, "F2"), (0x3C, "F3"), (0x3D, "F4"), (0x3E, "F5"), (0x3F, "F6"),
    (0x40, "F7"), (0x41, "F8"), (0x42, "F9"), (0x43, "F10"), (0x44, "F11"), (0x45, "F12"),
    (0x46, "PrtSc"), (0x47, "ScrLk"), (0x48, "Pause"), (0x49, "Insert"), (0x4A, "Home"),
    (0x4B, "PgUp"), (0x4C, "Del"), (0x4D, "End"), (0x4E, "PgDn"),
    (0x4F, "Right"), (0x50, "Left"), (0x51, "Down"), (0x52, "Up"),
    (0x53, "NumLock"), (0x54, "Num /"), (0x55, "Num *"), (0x56, "Num -"), (0x57, "Num +"),
    (0x58, "Num Enter"), (0x59, "Num 1"), (0x5A, "Num 2"), (0x5B, "Num 3"), (0x5C, "Num 4"),
    (0x5D, "Num 5"), (0x5E, "Num 6"), (0x5F, "Num 7"), (0x60, "Num 8"), (0x61, "Num 9"),
    (0x62, "Num 0"), (0x63, "Num ."), (0x64, "ISO \\"), (0x65, "Menu"),
    (0xE0, "Ctrl"), (0xE1, "Shift"), (0xE2, "Alt"), (0xE3, "Win"),
    (0xE4, "Right Ctrl"), (0xE5, "Right Shift"), (0xE6, "Right Alt"), (0xE7, "Right Win"),
];

/// USB HID consumer usages.
#[rustfmt::skip]
const MEDIA: &[(u16, &str)] = &[
    (0xE2, "Mute"), (0xE9, "Volume up"), (0xEA, "Volume down"), (0xCD, "Play/Pause"),
    (0xB5, "Next track"), (0xB6, "Previous track"), (0x192, "Calculator"),
    (0x194, "My computer"), (0x18A, "Mail"), (0x224, "Browser back"), (0x225, "Browser forward"),
    (0x223, "Browser home"), (0x227, "Browser refresh"), (0x221, "Browser search"),
    (0x22A, "Browser favorites"),
];

const MOUSE: &[(u8, &str)] = &[
    (1, "Left click"),
    (2, "Right click"),
    (4, "Middle click"),
    (8, "Mouse back"),
    (16, "Mouse forward"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advanced_keys_match_what_aula_hub_stored() {
        let pair = KeyAction::Socd {
            mode: SocdMode::Deeper,
            first: 0x11,
            second: 0x10,
        };
        let hold_tap = KeyAction::HoldTap {
            hold: 0xE1,
            tap: 0x1D,
            delay: 40,
        };
        for (record, action) in [
            ([0x09, 0xE1, 0x1D, 0x28], hold_tap),
            ([0x0A, 0x1B, 0, 0], KeyAction::Toggle(0x1B)),
            ([0x08, 1, 0, 0], KeyAction::Dks(1)),
            ([0x0C, 0, 0x11, 0x10], pair),
            ([6, 2, 0, 1], KeyAction::Macro(2)),
            ([1, 1, 8, 0], KeyAction::Mouse(8)),
            ([3, 0x24, 2, 0], KeyAction::Media(0x224)),
        ] {
            assert_eq!(KeyAction::parse(&record), action);
            assert_eq!(action.to_bytes(), record);
        }
    }

    #[test]
    fn unknown_records_are_kept_as_they_are() {
        for record in [
            [11, 0, 4, 7],
            [12, 1, 4, 7],
            [8, 64, 0, 0],
            [8, 1, 1, 0],
            [10, 4, 1, 0],
            [6, 100, 0, 1],
            [6, 0, 0, 2],
            [1, 1, 3, 0],
            [2, 1, 6, 0],
        ] {
            assert_eq!(KeyAction::parse(&record), KeyAction::Other(record));
        }
    }
}
