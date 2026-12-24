use super::*;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn header(b: &[u8]) -> [u8; HEADER] {
    b[..HEADER].try_into().unwrap()
}

/// The hellos as Hercules sent them ([REC]): a first one from port 44000,
/// and a renewed one.
#[test]
fn hellos_as_recorded() {
    let first = hex("0000e0ab7f0000011000000501000000");
    let h = Hello::decode(&header(&first));
    assert_eq!(
        h,
        Hello {
            flags: FIRST,
            port: 44000,
            address: [127, 0, 0, 1],
            device: 0x500,
        }
    );
    assert!(h.first());
    assert_eq!(h.encode().to_vec(), first);
    let renewed = hex("0180e0ab7f0000011000000501000000");
    let h = Hello::decode(&header(&renewed));
    assert_eq!(h.flags, RENEWED);
    assert!(!h.first());
    assert_eq!(h.encode().to_vec(), renewed);
    // Other flags are not a first hello.
    assert!(!Hello::decode(&header(&hex("0080e0ab7f0000011000000501000000"))).first());
}

/// This side's events as Hercules sends them ([REC]), the header byte for
/// byte.
#[test]
fn frames_as_recorded() {
    let cases: [(Event, u8, &str); 10] = [
        (
            Event::Outstanding {
                command: 0x02,
                count: Some(8),
            },
            1,
            "02020800010000011000000501000000",
        ),
        (
            Event::Written {
                command: 0x01,
                data: b"HERCDATA".to_vec(),
            },
            3,
            "010308000300000118000005010000004845524344415441",
        ),
        (
            Event::Taken {
                command: 0x02,
                count: 8,
            },
            2,
            "02040800020000011000000501000000",
        ),
        (
            Event::Data(b"ABCDEFGH".to_vec()),
            2,
            "010408000200000118000005010000004142434445464748",
        ),
        (
            Event::Outstanding {
                command: 0x07,
                count: None,
            },
            2,
            "07010100020000011000000501000000",
        ),
        (Event::ControlCleared, 5, "14040100050000011000000501000000"),
        (Event::Extended(true), 4, "c3040100040000011000000501000000"),
        (
            Event::Extended(false),
            3,
            "43040100030000011000000501000000",
        ),
        (Event::EndOfFile, 3, "81040100030000011000000501000000"),
        (Event::Disconnect, 1, "00050000010000011000000501000000"),
    ];
    for (event, counter, bytes) in cases {
        assert_eq!(
            encode(&event, counter, 0x500),
            Some(hex(bytes)),
            "{event:?}"
        );
    }
    assert_eq!(
        encode(&Event::Reset, 7, 0x500),
        encode(&Event::Disconnect, 7, 0x500)
    );
    assert_eq!(encode(&Event::Ready, 1, 0x500), None);
    // A Write outstanding without its data (not sent over CTCE, whose
    // link takes data ahead): a waiting Write with none.
    assert_eq!(
        encode(
            &Event::Outstanding {
                command: 0x01,
                count: None
            },
            1,
            0x500
        ),
        Some(hex("01030000010000011000000501000000"))
    );
}

/// The length field has 16 bits: at most [`MAX_DATA`] bytes go; a count
/// over 65,535 is cut.
#[test]
fn the_limits_of_a_frame() {
    let f = encode(&Event::Data(vec![7; MAX_DATA + 10]), 1, 0x123).unwrap();
    assert_eq!(f.len(), usize::from(u16::MAX));
    assert_eq!(length(&header(&f)), usize::from(u16::MAX));
    assert_eq!(usize::from(u16::from_le_bytes([f[2], f[3]])), MAX_DATA);
    assert_eq!(&f[10..12], &[0x23, 0x01]);
    let f = encode(
        &Event::Taken {
            command: 0x02,
            count: 70_000,
        },
        1,
        0x500,
    )
    .unwrap();
    assert_eq!(&f[2..4], &[0xFF, 0xFF]);
    for n in [MAX_DATA, MAX_DATA + 1] {
        let f = encode(
            &Event::Written {
                command: 0x01,
                data: vec![1; n],
            },
            1,
            0x500,
        )
        .unwrap();
        assert_eq!(f.len(), usize::from(u16::MAX));
        assert_eq!(usize::from(u16::from_le_bytes([f[2], f[3]])), MAX_DATA);
    }
}

fn decoded(bytes: &str) -> Option<Event> {
    let b = hex(bytes);
    decode(&header(&b), b[HEADER..].to_vec())
}

/// Hercules' frames as recorded ([REC]) and the events they are.
#[test]
fn hercules_frames_as_events() {
    let cases: [(&str, Option<Event>); 15] = [
        (
            "02020800020000011000000501000000",
            Some(Event::Outstanding {
                command: 0x02,
                count: Some(8),
            }),
        ),
        (
            "0c020800020000011000000501000000",
            Some(Event::Outstanding {
                command: 0x0C,
                count: Some(8),
            }),
        ),
        (
            "07010100020000011000000501000000",
            Some(Event::Outstanding {
                command: 0x07,
                count: None,
            }),
        ),
        (
            "0103080001000001180000050100000046414b4544415441",
            Some(Event::Written {
                command: 0x01,
                data: b"FAKEDATA".to_vec(),
            }),
        ),
        (
            "010408000300000118000005010000004142434445464748",
            Some(Event::Data(b"ABCDEFGH".to_vec())),
        ),
        (
            "02040800020000011000000501000000",
            Some(Event::Taken {
                command: 0x02,
                count: 8,
            }),
        ),
        (
            "0c040400020000011000000501000000",
            Some(Event::Taken {
                command: 0x0C,
                count: 4,
            }),
        ),
        (
            "14040800030000011000000501000000",
            Some(Event::ControlCleared),
        ),
        // Write End-of-File in extended mode, no data; X'81' with data in
        // compatibility mode is a Write's.
        ("81040800030000011000000501000000", Some(Event::EndOfFile)),
        (
            "810408000200000118000005010000000000000000000000",
            Some(Event::Data(vec![0; 8])),
        ),
        (
            "0104010002000001110000050100000041",
            Some(Event::Data(b"A".to_vec())),
        ),
        (
            "c3040100020000011000000501000000",
            Some(Event::Extended(true)),
        ),
        (
            "43040100010000011000000501000000",
            Some(Event::Extended(false)),
        ),
        ("00050000010000011000000501000000", Some(Event::Disconnect)),
        // A No-op tells nothing.
        ("03040100010000011000000501000000", None),
    ];
    for (bytes, event) in cases {
        assert_eq!(decoded(bytes), event, "{bytes}");
    }
    // Nor does a state Hercules does not send, nor Sense ID.
    assert_eq!(decoded("02060800020000011000000501000000"), None);
    assert_eq!(decoded("02000800020000011000000501000000"), None);
    assert_eq!(
        decoded("e4040800020000011000000501000000"),
        Some(Event::ControlCleared)
    );
}

/// What this side sends, the other side reads as the same event (a reset
/// as a halt: Hercules sends one frame for both).
#[test]
fn round_trip() {
    for e in [
        Event::Outstanding {
            command: 0x02,
            count: Some(80),
        },
        Event::Outstanding {
            command: 0x17,
            count: None,
        },
        Event::Written {
            command: 0x01,
            data: b"DATA".to_vec(),
        },
        Event::Taken {
            command: 0x02,
            count: 9,
        },
        Event::Data(b"DATA".to_vec()),
        Event::ControlCleared,
        Event::EndOfFile,
        Event::Extended(true),
        Event::Extended(false),
        Event::Disconnect,
    ] {
        let f = encode(&e, 9, 0x500).unwrap();
        assert_eq!(length(&header(&f)), f.len());
        assert_eq!(
            decode(&header(&f), f[HEADER..].to_vec()),
            Some(e.clone()),
            "{e:?}"
        );
    }
    let f = encode(&Event::Reset, 1, 0x500).unwrap();
    assert_eq!(decode(&header(&f), Vec::new()), Some(Event::Disconnect));
}
