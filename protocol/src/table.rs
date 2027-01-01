/// A settings table stored on the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Table {
    Info,
    GameMode,
    Keymap,
    Lighting,
    PerKeyRgb,
    Macros,
    FnKeymap,
    Actuation,
    Dks,
}

/// Constant lighting bytes the keyboard expects in a write and reads back as 0.
const LIGHTING_FIXED: [(usize, u8); 3] = [(4, 0xFF), (14, 0xAA), (15, 0x55)];

/// Lighting bytes that never read back as written: the constants, plus the effect
/// color (1-3) and color mode (8). Tested on the keyboard: Static red lit up red but
/// read back as white with color mode 1.
const LIGHTING_NOT_REPORTED: [usize; 7] = [1, 2, 3, 4, 8, 14, 15];

impl Table {
    pub const ALL: [Table; 9] = [
        Table::Info,
        Table::GameMode,
        Table::Keymap,
        Table::Lighting,
        Table::PerKeyRgb,
        Table::Macros,
        Table::FnKeymap,
        Table::Actuation,
        Table::Dks,
    ];

    pub fn read_opcode(self) -> u8 {
        0x10 + self as u8
    }

    /// `None` for device info, which is read-only.
    pub fn write_opcode(self) -> Option<u8> {
        (self != Table::Info).then(|| 0x20 + self as u8)
    }

    /// Table size in bytes.
    pub fn size(self) -> usize {
        match self {
            Table::Info => 56,
            Table::GameMode => 64,
            Table::Keymap | Table::PerKeyRgb | Table::FnKeymap => 504,
            Table::Lighting => 16,
            Table::Macros => 512,
            Table::Actuation => 1008,
            Table::Dks => 1024,
        }
    }

    /// Fills in the constant bytes the keyboard expects in a write but does not
    /// return in a read.
    pub fn prepare_write(self, data: &mut [u8]) {
        if self == Table::Lighting {
            for (offset, value) in LIGHTING_FIXED {
                data[offset] = value;
            }
        }
    }

    /// Offsets where a readback differs from what was written, ignoring the
    /// lighting bytes the keyboard never reports truthfully.
    pub fn differences(self, expected: &[u8], actual: &[u8]) -> Vec<usize> {
        let ignored = |offset| self == Table::Lighting && LIGHTING_NOT_REPORTED.contains(&offset);
        (0..expected.len().max(actual.len()))
            .filter(|&offset| expected.get(offset) != actual.get(offset) && !ignored(offset))
            .collect()
    }
}
