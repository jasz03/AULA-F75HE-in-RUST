use std::{fmt, ops::RangeInclusive};

pub type Rgb = [u8; 3];

/// Decoded device info (table 0x10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub vid: u16,
    pub pid: u16,
    /// Firmware version times 100: 155 means 1.55.
    pub firmware: u16,
    /// Percent. `None` unless the keyboard reports wireless mode.
    pub battery: Option<u8>,
    pub charging: bool,
}

impl DeviceInfo {
    const WIRELESS: u8 = 0x02;
    /// The only firmware the table formats were checked on.
    pub const TESTED_FIRMWARE: u16 = 155;

    pub fn parse(data: &[u8; 56]) -> Self {
        let [minor, major] = [data[8], data[9]];
        Self {
            vid: u16::from_le_bytes([data[4], data[5]]),
            pid: u16::from_le_bytes([data[6], data[7]]),
            firmware: major as u16 * 100 + (minor >> 4) as u16 * 10 + (minor & 0x0F) as u16,
            battery: (data[16] == Self::WIRELESS).then_some(data[17]),
            charging: matches!(data[18], 1 | 2),
        }
    }

    pub fn has_tested_firmware(&self) -> bool {
        self.firmware == Self::TESTED_FIRMWARE
    }

    /// The dongle also reports the wired USB IDs here.
    pub fn is_f75_he(&self) -> bool {
        (self.vid, self.pid) == (0x38A6, 0x2729)
    }
}

/// Decoded lighting block (table 0x13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lighting {
    /// 0 is off, 1 static, 2-19 effects, 20 custom per-key.
    pub mode: u8,
    /// Always reads as white, whatever was written.
    pub color: Rgb,
    pub color2: Rgb,
    /// 0 shows `color`, 1 ignores it. Always reads as 1, whatever was written.
    pub color_mode: u8,
    pub brightness: u8,
    pub speed: u8,
    pub direction: u8,
}

/// Names the setting that is out of range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutOfRange(pub &'static str);

impl fmt::Display for OutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the {} is out of range", self.0)
    }
}

impl std::error::Error for OutOfRange {}

impl Lighting {
    pub const CUSTOM: u8 = 20;

    pub fn parse(data: &[u8; 16]) -> Self {
        Self {
            mode: data[0],
            color: [data[1], data[2], data[3]],
            color2: [data[5], data[6], data[7]],
            color_mode: data[8],
            brightness: data[9],
            speed: data[10],
            direction: data[11],
        }
    }

    /// Writes the fields into a block read from the keyboard and leaves every
    /// other byte alone. Nothing changes if a field is out of range.
    pub fn store(&self, data: &mut [u8; 16]) -> Result<(), OutOfRange> {
        for (name, value, max) in [
            ("mode", self.mode, Self::CUSTOM),
            ("color mode", self.color_mode, 1),
            ("brightness", self.brightness, 5),
            ("speed", self.speed, 5),
            ("direction", self.direction, 7),
        ] {
            if value > max {
                return Err(OutOfRange(name));
            }
        }
        data[0] = self.mode;
        data[1..4].copy_from_slice(&self.color);
        data[5..8].copy_from_slice(&self.color2);
        data[8..12].copy_from_slice(&[
            self.color_mode,
            self.brightness,
            self.speed,
            self.direction,
        ]);
        Ok(())
    }
}

/// Color of one `[led, r, g, b]` record in the per-key RGB table.
pub fn led_color(table: &[u8], index: usize) -> Option<Rgb> {
    let record = table.as_chunks::<4>().0.get(index)?;
    Some([record[1], record[2], record[3]])
}

/// Recolors one record and keeps its LED number. Returns false if `index` is out
/// of range.
pub fn set_led_color(table: &mut [u8], index: usize, color: Rgb) -> bool {
    match table.as_chunks_mut::<4>().0.get_mut(index) {
        Some(record) => {
            record[1..4].copy_from_slice(&color);
            true
        }
        None => false,
    }
}

/// One 8-byte actuation record (table 0x17). Distances are in 0.01 mm.
///
/// Checked against values set in Aula Hub: with Rapid Trigger on, the Hub stored the
/// press and release distances and left the flags at 0. With it off, both are 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actuation {
    /// Switch type, one of [`Actuation::SWITCHES`]. It must match the fitted switch.
    pub axis: u8,
    /// Meaning not confirmed. Never changed by this app.
    pub flags: u8,
    pub trigger: u16,
    pub press: u16,
    pub release: u16,
}

impl Actuation {
    /// Limits shown by Aula Hub for this keyboard: 0.1 to 3.4 mm.
    pub const RANGE: RangeInclusive<u16> = 10..=340;

    /// Switch numbers and names, as stored by Aula Hub.
    pub const SWITCHES: [(u8, &str); 5] = [
        (1, "Dragon King Magnetic"),
        (2, "Graywood/Meteor/Wing Chun Magnetic"),
        (6, "Black King Magnetic"),
        (4, "Spiritcloud Magnetic"),
        (5, "Mistcloud Magnetic"),
    ];

    pub fn parse(record: &[u8; 8]) -> Self {
        let word = |at: usize| u16::from_le_bytes([record[at], record[at + 1]]);
        Self {
            axis: record[0],
            flags: record[1],
            trigger: word(2),
            press: word(4),
            release: word(6),
        }
    }

    pub fn rapid_trigger(self) -> bool {
        self.press != 0 || self.release != 0
    }

    /// Writes the switch type and distances into a record read from the keyboard and
    /// leaves the flags alone. Nothing changes if a value is out of range.
    pub fn store(self, record: &mut [u8; 8]) -> Result<(), OutOfRange> {
        let known = Self::SWITCHES.iter().any(|(axis, _)| *axis == self.axis);
        if self.axis != record[0] && !known {
            return Err(OutOfRange("switch type"));
        }
        if !Self::RANGE.contains(&self.trigger) {
            return Err(OutOfRange("actuation point"));
        }
        if self.rapid_trigger() {
            for (name, distance) in [
                ("Rapid Trigger press", self.press),
                ("Rapid Trigger release", self.release),
            ] {
                if !Self::RANGE.contains(&distance) {
                    return Err(OutOfRange(name));
                }
            }
        }
        record[0] = self.axis;
        record[2..4].copy_from_slice(&self.trigger.to_le_bytes());
        record[4..6].copy_from_slice(&self.press.to_le_bytes());
        record[6..8].copy_from_slice(&self.release.to_le_bytes());
        Ok(())
    }
}

/// Settings on Aula Hub's Performance page (bytes 5 and 11 of table 0x11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Performance {
    /// Place in [`Self::RATES`]. Aula Hub stored 1 kHz and 8 kHz this way and
    /// read 4 kHz back. The others follow from the order of its list.
    pub rate: u8,
    pub stability: bool,
}

impl Performance {
    /// Where the two settings are in the table.
    pub const BYTES: [usize; 2] = [5, 11];
    pub const RATES: [&str; 7] = [
        "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz",
    ];

    pub fn parse(table: &[u8; 64]) -> Self {
        Self {
            rate: table[5],
            stability: table[11] != 0,
        }
    }

    /// Changes only what differs, or nothing if the rate does not exist.
    pub fn store(self, table: &mut [u8; 64]) -> Result<(), OutOfRange> {
        let now = Self::parse(table);
        if self.rate != now.rate && usize::from(self.rate) >= Self::RATES.len() {
            return Err(OutOfRange("polling rate"));
        }
        table[5] = self.rate;
        if self.stability != now.stability {
            table[11] = self.stability.into();
        }
        Ok(())
    }
}

/// Dead zones for the whole keyboard, in 0.01 mm (bytes 8 and 9 of table 0x11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeadZones {
    pub top: u8,
    pub bottom: u8,
}

impl DeadZones {
    /// 0.5 mm, the end of Aula Hub's slider.
    pub const MAX: u8 = 50;

    pub fn parse(table: &[u8; 64]) -> Self {
        Self {
            top: table[8],
            bottom: table[9],
        }
    }

    /// Changes two bytes of the table, or none if a value is out of range.
    pub fn store(self, table: &mut [u8; 64]) -> Result<(), OutOfRange> {
        if self.top > Self::MAX {
            return Err(OutOfRange("top dead zone"));
        }
        if self.bottom > Self::MAX {
            return Err(OutOfRange("bottom dead zone"));
        }
        table[8..10].copy_from_slice(&[self.top, self.bottom]);
        Ok(())
    }
}
