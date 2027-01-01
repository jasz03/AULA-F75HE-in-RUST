use protocol::{
    FrameError, Link, Table, live_clear_request, live_frame_requests, opcode_allowed,
    read_requests, write_requests,
};

const LINKS: [Link; 2] = [Link::Dongle, Link::Usb];

#[test]
fn only_listed_opcodes_are_allowed() {
    let allowed = |link| {
        (0..=255)
            .filter(|&op| opcode_allowed(link, op))
            .collect::<Vec<u8>>()
    };
    let tables = [
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, //
        0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28,
    ];
    assert_eq!(allowed(Link::Dongle), tables);
    assert_eq!(allowed(Link::Usb), [&tables[..], &[0x32, 0x36]].concat());
}

#[test]
fn tables_use_the_documented_opcodes_and_sizes() {
    let documented = [
        (Table::Info, 0x10, None, 56),
        (Table::GameMode, 0x11, Some(0x21), 64),
        (Table::Keymap, 0x12, Some(0x22), 504),
        (Table::Lighting, 0x13, Some(0x23), 16),
        (Table::PerKeyRgb, 0x14, Some(0x24), 504),
        (Table::Macros, 0x15, Some(0x25), 512),
        (Table::FnKeymap, 0x16, Some(0x26), 504),
        (Table::Actuation, 0x17, Some(0x27), 1008),
        (Table::Dks, 0x18, Some(0x28), 1024),
    ];
    let actual = Table::ALL.map(|t| (t, t.read_opcode(), t.write_opcode(), t.size()));
    assert_eq!(actual, documented);
}

#[test]
fn dongle_read_of_device_info_is_three_chunks() {
    let headers: Vec<_> = read_requests(Link::Dongle, Table::Info)
        .unwrap()
        .iter()
        .map(|r| {
            assert_eq!(r.bytes().len(), 32);
            assert!(r.bytes()[8..].iter().all(|&b| b == 0));
            r.bytes()[..8].to_vec()
        })
        .collect();
    assert_eq!(
        headers,
        [
            [0xAA, 0x10, 24, 0, 0, 0, 0, 0],
            [0xAA, 0x10, 24, 24, 0, 0, 0, 0],
            [0xAA, 0x10, 8, 48, 0, 0, 1, 0],
        ]
    );
}

#[test]
fn offsets_above_255_are_little_endian() {
    let requests = read_requests(Link::Usb, Table::Actuation).unwrap();
    assert_eq!(requests.len(), 18);
    assert_eq!(
        requests[17].bytes()[..8],
        [0xAA, 0x17, 56, 0xB8, 0x03, 0, 1, 0]
    );
}

#[test]
fn lighting_write_matches_the_frame_tested_on_hardware() {
    // Layout sent by effect_f75he.py: mode 3, ff8000, brightness 5, speed 2.
    let block = [3, 0xFF, 0x80, 0, 255, 0, 0, 0, 0, 5, 2, 0, 0, 0, 0xAA, 0x55];
    let requests = write_requests(Link::Dongle, Table::Lighting, &block).unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].bytes(),
        [
            0xAA, 0x23, 16, 0, 0, 0, 1, 0, //
            3, 0xFF, 0x80, 0, 255, 0, 0, 0, 0, 5, 2, 0, 0, 0, 0xAA, 0x55, //
            0, 0, 0, 0, 0, 0, 0, 0,
        ]
    );
}

#[test]
fn write_chunks_carry_the_whole_table_in_order() {
    for link in LINKS {
        for table in Table::ALL.into_iter().filter(|t| *t != Table::Info) {
            let data: Vec<u8> = (0..table.size()).map(|i| (i % 251) as u8).collect();
            let requests = write_requests(link, table, &data).unwrap();
            let sent: Vec<u8> = requests
                .iter()
                .flat_map(|r| r.bytes()[8..8 + r.bytes()[2] as usize].to_vec())
                .collect();
            assert_eq!(sent, data, "{link:?} {table:?}");
            let last: Vec<u8> = requests.iter().map(|r| r.bytes()[6]).collect();
            assert_eq!(last.iter().filter(|&&flag| flag == 1).count(), 1);
            assert_eq!(last.last(), Some(&1));
        }
    }
}

#[test]
fn bad_writes_are_refused() {
    assert_eq!(
        write_requests(Link::Usb, Table::Info, &[0; 56]),
        Err(FrameError::ReadOnly(Table::Info))
    );
    assert_eq!(
        write_requests(Link::Dongle, Table::Lighting, &[0; 15]),
        Err(FrameError::WrongSize {
            table: Table::Lighting,
            expected: 16,
            actual: 15
        })
    );
}

#[test]
fn replies_are_matched_by_command_offset_and_length() {
    let request = &read_requests(Link::Dongle, Table::PerKeyRgb).unwrap()[1];
    let mut reply = [7u8; 32];
    reply[..8].copy_from_slice(&[0x55, 0x14, 24, 24, 0, 0, 0, 0]);
    assert_eq!(request.accept(&reply), Some(&[7u8; 24][..]));

    for (at, value) in [(0, 0xAA), (0, 0xFA), (1, 0x13), (2, 23), (3, 0), (4, 1)] {
        let mut other = reply;
        other[at] = value;
        assert_eq!(request.accept(&other), None, "byte {at} = {value:#x}");
    }
    assert_eq!(request.accept(&reply[..31]), None, "truncated");
    assert_eq!(request.accept(&[]), None);
}

#[test]
fn write_acknowledgement_has_no_payload() {
    let request = &write_requests(Link::Dongle, Table::Lighting, &[0; 16]).unwrap()[0];
    let mut ack = [0u8; 32];
    ack[..2].copy_from_slice(&[0x55, 0x23]);
    assert_eq!(request.accept(&ack), Some(&[][..]));
    ack[1] = 0x24;
    assert_eq!(request.accept(&ack), None);
}

#[test]
fn live_frames_are_nine_usb_packets_and_refused_on_the_dongle() {
    let colors: Vec<u8> = (0..504).map(|i| (i % 251) as u8).collect();
    let frames = live_frame_requests(Link::Usb, &colors).unwrap();
    assert_eq!(frames.len(), 9);
    assert_eq!(frames[0].bytes()[..9], [0xAA, 0x32, 56, 0, 0, 0, 0, 0, 0]);
    assert_eq!(frames[8].bytes()[..8], [0xAA, 0x32, 56, 0xC0, 1, 0, 1, 0]);
    let sent: Vec<u8> = frames
        .iter()
        .flat_map(|f| f.bytes()[8..].to_vec())
        .collect();
    assert_eq!(sent, colors);

    let clear = live_clear_request(Link::Usb).unwrap();
    assert_eq!(clear.bytes()[..8], [0xAA, 0x36, 0x18, 0, 0, 0, 1, 0]);
    assert!(clear.bytes()[8..].iter().all(|byte| *byte == 0));

    let refused = |op| Err(FrameError::ForbiddenOpcode(op));
    assert_eq!(live_frame_requests(Link::Dongle, &colors), refused(0x32));
    assert_eq!(
        live_clear_request(Link::Dongle).map(|r| vec![r]),
        refused(0x36)
    );
    assert!(live_frame_requests(Link::Usb, &colors[1..]).is_err());
}
