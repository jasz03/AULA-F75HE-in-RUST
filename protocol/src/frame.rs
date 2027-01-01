use crate::Table;
use std::fmt;

const HEADER: usize = 8;
const HOST_MARK: u8 = 0xAA;
const REPLY_MARK: u8 = 0x55;

/// How the keyboard is connected. Both use HID usage 0x61 and report ID 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Dongle,
    Usb,
}

impl Link {
    /// Frame length in bytes, without the HID report ID.
    pub fn frame_len(self) -> usize {
        match self {
            Link::Dongle => 32,
            Link::Usb => 64,
        }
    }

    /// Payload bytes carried by one frame.
    pub fn chunk_len(self) -> usize {
        self.frame_len() - HEADER
    }
}

/// The only opcodes that may ever reach the keyboard.
pub fn opcode_allowed(link: Link, opcode: u8) -> bool {
    match opcode {
        0x10..=0x18 | 0x21..=0x28 => true,
        // The dongle acknowledges live RGB and then drops it.
        0x32 | 0x36 => link == Link::Usb,
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    ForbiddenOpcode(u8),
    ReadOnly(Table),
    WrongSize {
        table: Table,
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::ForbiddenOpcode(op) => write!(f, "command 0x{op:02X} is not allowed"),
            FrameError::ReadOnly(table) => write!(f, "{table:?} is read-only"),
            FrameError::WrongSize {
                table,
                expected,
                actual,
            } => {
                write!(f, "{table:?} needs {expected} bytes, got {actual}")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// One checked frame, ready to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    bytes: Vec<u8>,
    is_read: bool,
}

impl Request {
    fn new(
        link: Link,
        opcode: u8,
        offset: usize,
        count: usize,
        last: bool,
        payload: Option<&[u8]>,
    ) -> Result<Self, FrameError> {
        if !opcode_allowed(link, opcode) {
            return Err(FrameError::ForbiddenOpcode(opcode));
        }
        let [low, high] = (offset as u16).to_le_bytes();
        let mut bytes = vec![0; link.frame_len()];
        bytes[..HEADER].copy_from_slice(&[
            HOST_MARK,
            opcode,
            count as u8,
            low,
            high,
            0,
            last as u8,
            0,
        ]);
        if let Some(payload) = payload {
            bytes[HEADER..HEADER + count].copy_from_slice(payload);
        }
        Ok(Self {
            bytes,
            is_read: payload.is_none(),
        })
    }

    /// Frame bytes, without the HID report ID.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the payload if `reply` answers this request, or `None` if it is
    /// unrelated traffic. The payload of a write acknowledgement is empty.
    pub fn accept<'a>(&self, reply: &'a [u8]) -> Option<&'a [u8]> {
        let count = self.bytes[2];
        // The high bit of the echoed command is ignored, as in effect_f75he.py.
        let matches = reply.len() >= HEADER
            && reply[0] == REPLY_MARK
            && reply[1] & 0x7F == self.bytes[1]
            && reply[3..5] == self.bytes[3..5];
        if !matches {
            return None;
        }
        if !self.is_read {
            return Some(&[]);
        }
        if reply[2] < count {
            return None;
        }
        reply.get(HEADER..HEADER + count as usize)
    }
}

fn chunks(link: Link, size: usize) -> impl Iterator<Item = (usize, usize, bool)> {
    let step = link.chunk_len();
    (0..size).step_by(step).map(move |offset| {
        let count = step.min(size - offset);
        (offset, count, offset + count == size)
    })
}

/// Requests that read a whole table, in order.
pub fn read_requests(link: Link, table: Table) -> Result<Vec<Request>, FrameError> {
    chunks(link, table.size())
        .map(|(offset, count, last)| {
            Request::new(link, table.read_opcode(), offset, count, last, None)
        })
        .collect()
}

/// Requests that write a whole table, in order.
pub fn write_requests(link: Link, table: Table, data: &[u8]) -> Result<Vec<Request>, FrameError> {
    let opcode = table.write_opcode().ok_or(FrameError::ReadOnly(table))?;
    if data.len() != table.size() {
        return Err(FrameError::WrongSize {
            table,
            expected: table.size(),
            actual: data.len(),
        });
    }
    chunks(link, data.len())
        .map(|(offset, count, last)| {
            let payload = &data[offset..offset + count];
            Request::new(link, opcode, offset, count, last, Some(payload))
        })
        .collect()
}

/// Requests that show one live frame without storing it. `colors` has the layout of
/// [`Table::PerKeyRgb`]. Refused on the dongle, which would drop it.
pub fn live_frame_requests(link: Link, colors: &[u8]) -> Result<Vec<Request>, FrameError> {
    let table = Table::PerKeyRgb;
    if colors.len() != table.size() {
        return Err(FrameError::WrongSize {
            table,
            expected: table.size(),
            actual: colors.len(),
        });
    }
    chunks(link, colors.len())
        .map(|(offset, count, last)| {
            let payload = &colors[offset..offset + count];
            Request::new(link, 0x32, offset, count, last, Some(payload))
        })
        .collect()
}

/// Ends live frames. Carries 24 zero bytes, as other projects report.
pub fn live_clear_request(link: Link) -> Result<Request, FrameError> {
    Request::new(link, 0x36, 0, 24, true, Some(&[0; 24]))
}
