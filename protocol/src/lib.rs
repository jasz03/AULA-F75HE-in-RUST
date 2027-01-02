//! AULA F75 HE wire format: framing and parsing only, no I/O.
//!
//! A [`Request`] is the only thing a transport can send, and its bytes cannot be
//! built by hand. Every opcode passes [`opcode_allowed`] first, so dangerous
//! commands (factory reset, flash entry, calibration, firmware update) have no
//! path to the keyboard.

mod dks;
mod frame;
mod keymap;
mod layout;
mod macros;
mod records;
mod table;

pub use dks::{DKS_KEYS, Dks, DksPoint, DksStep};
pub use frame::{
    FrameError, Link, Request, live_clear_request, live_frame_requests, opcode_allowed,
    read_requests, write_requests,
};
pub use keymap::{KeyAction, SocdMode};
pub use layout::{KNOB, Key, LAYOUT_SIZE, keys};
pub use macros::{MACRO_SPACE, Macro, MacroStep};
pub use records::{
    Actuation, DeadZones, DeviceInfo, Lighting, OutOfRange, Performance, Rgb, led_color,
    set_led_color,
};
pub use table::Table;

/// Number of records in every per-key table. The F75 HE uses 80 of them.
pub const RECORDS: usize = 126;
