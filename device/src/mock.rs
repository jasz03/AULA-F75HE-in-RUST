use crate::Transport;
use protocol::{Link, Request, Table};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    time::Duration,
};

/// A simulated F75 HE with optional faults.
///
/// Device info, lighting and per-key RGB can be loaded with real captured data. The
/// acknowledgement format for multi-chunk writes is assumed, not captured.
pub struct MockKeyboard {
    pub link: Link,
    tables: BTreeMap<Table, Vec<u8>>,
    /// The live frame on show, which hides the stored colors.
    pub live: Option<Vec<u8>>,
    replies: VecDeque<Vec<u8>>,
    /// Every frame received, in order.
    pub sent: Vec<Vec<u8>>,
    /// Total time the session asked to wait.
    pub paused: Duration,
    /// Ignore this many of the next requests.
    pub drop_requests: usize,
    /// Never answer for this table.
    pub silent: Option<Table>,
    /// Stop answering writes once this many more have been stored.
    pub writes_left: Option<usize>,
    /// Store this byte of the table wrongly on every write.
    pub corrupt: Option<(Table, usize)>,
    /// Send unrelated frames before each reply.
    pub noisy: bool,
}

impl MockKeyboard {
    /// Tables not given in `tables` are filled with a repeating test pattern.
    pub fn new(link: Link, tables: &[(Table, Vec<u8>)]) -> Self {
        let mut all: BTreeMap<_, _> = Table::ALL
            .into_iter()
            .map(|table| (table, (0..table.size()).map(|i| (i % 251) as u8).collect()))
            .collect();
        all.extend(tables.iter().cloned());
        Self {
            link,
            tables: all,
            live: None,
            replies: VecDeque::new(),
            sent: Vec::new(),
            paused: Duration::ZERO,
            drop_requests: 0,
            silent: None,
            writes_left: None,
            corrupt: None,
            noisy: false,
        }
    }

    pub fn table(&self, table: Table) -> &[u8] {
        &self.tables[&table]
    }

    /// Puts data on the keyboard as if another program had stored it.
    pub fn set_table(&mut self, table: Table, data: &[u8]) {
        assert_eq!(data.len(), table.size());
        self.tables.insert(table, data.to_vec());
    }

    /// Pretends to run another firmware. The bytes are as in the info table: 0x60, 1 is 1.60.
    pub fn set_firmware(&mut self, minor: u8, major: u8) {
        let info = self
            .tables
            .get_mut(&Table::Info)
            .expect("every table exists");
        info[8..10].copy_from_slice(&[minor, major]);
    }

    /// Opcodes of the write frames received, without consecutive repeats.
    pub fn write_opcodes(&self) -> Vec<u8> {
        let mut opcodes: Vec<u8> = self
            .sent
            .iter()
            .map(|frame| frame[1])
            .filter(|op| *op >= 0x20)
            .collect();
        opcodes.dedup();
        opcodes
    }

    fn store(&mut self, table: Table, offset: usize, payload: &[u8]) {
        let data = self.tables.get_mut(&table).expect("every table exists");
        data[offset..offset + payload.len()].copy_from_slice(payload);
        if let Some((corrupt, at)) = self.corrupt
            && corrupt == table
            && (offset..offset + payload.len()).contains(&at)
        {
            data[at] ^= 0xFF;
        }
        if table == Table::Lighting {
            // The real keyboard reports these values whatever was written.
            for (at, value) in [
                (1, 0xFF),
                (2, 0xFF),
                (3, 0xFF),
                (4, 0),
                (8, 1),
                (14, 0),
                (15, 0),
            ] {
                data[at] = value;
            }
        }
    }
}

impl Transport for MockKeyboard {
    fn link(&self) -> Link {
        self.link
    }

    fn send(&mut self, request: &Request) -> io::Result<()> {
        let frame = request.bytes().to_vec();
        self.sent.push(frame.clone());
        if self.drop_requests > 0 {
            self.drop_requests -= 1;
            return Ok(());
        }
        let (opcode, count) = (frame[1], frame[2] as usize);
        let offset = u16::from_le_bytes([frame[3], frame[4]]) as usize;
        if matches!(opcode, 0x32 | 0x36) {
            match &mut self.writes_left {
                Some(0) => return Ok(()),
                Some(left) => *left -= 1,
                None => {}
            }
            if opcode == 0x32 {
                let live = self.live.get_or_insert_with(|| vec![0; 504]);
                live[offset..offset + count].copy_from_slice(&frame[8..8 + count]);
            } else {
                self.live = None;
            }
            let mut reply = frame;
            reply[0] = 0x55;
            self.replies.push_back(reply);
            return Ok(());
        }
        let Some(table) = Table::ALL
            .into_iter()
            .find(|t| t.read_opcode() == opcode || t.write_opcode() == Some(opcode))
        else {
            return Ok(());
        };
        if self.silent == Some(table) {
            return Ok(());
        }
        let mut reply = vec![0; self.link.frame_len()];
        reply[..5].copy_from_slice(&[0x55, opcode, frame[2], frame[3], frame[4]]);
        if opcode == table.read_opcode() {
            reply[8..8 + count].copy_from_slice(&self.tables[&table][offset..offset + count]);
        } else {
            match &mut self.writes_left {
                Some(0) => return Ok(()),
                Some(left) => *left -= 1,
                None => {}
            }
            self.store(table, offset, &frame[8..8 + count]);
        }
        if self.noisy {
            self.replies.push_back(vec![0xFA; self.link.frame_len()]);
            let mut stale = reply.clone();
            stale[3] ^= 1;
            self.replies.push_back(stale);
        }
        self.replies.push_back(reply);
        Ok(())
    }

    /// Returns at once: an empty queue means the reply will never come.
    fn receive(&mut self, _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        Ok(self.replies.pop_front())
    }

    fn pause(&mut self, duration: Duration) {
        self.paused += duration;
    }
}
