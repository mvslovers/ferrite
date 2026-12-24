//! Define Extent, Locate Record, Locate Record Extended and their domain
//! on the 3990 (D144), and Define Extent and Locate Record on the 3880
//! with the speed matching buffer (D210). Each case compares the ending's
//! CSW (the address after the last CCW, unit and channel status), all 24
//! sense bytes and the data. The probes named are those run on Hercules
//! 4.9.1 with `cu=3990` on 2026-12-08; where Ferrite follows the manual
//! against them, the H number says so. Hercules has no speed matching
//! buffer, so the 3880's cases rest on the manual alone.

use super::*;

const UC: u8 = unit::UNIT_CHECK;
const CR: u8 = COMMAND_REJECT;
/// A command that started and moved fewer bytes than its count: the
/// channel's incorrect length (GA22-7000-10, p. 13-41).
const IL: u8 = channel::INCORRECT_LENGTH;

/// Parameters and data in storage: the Define Extent's, the Locate
/// Record's, a second Locate Record's, a seek and a search argument, a
/// file mask, the data to write and the buffer to read into.
const DX: u32 = 0x1000;
const LR: u32 = 0x1010;
const LR2: u32 = 0x1030;
const SEEK: u32 = 0x1040;
const SEARCH: u32 = 0x1048;
const MASK: u32 = 0x1050;
const OUT: u32 = 0x2000;
const IN: u32 = 0x3000;

/// A track to format: its address and its records, each as the record
/// number, the byte its data is filled with and the data length.
type Layout = ((u16, u16), &'static [(u8, u8, u16)]);

/// A record as stored: its number, its key length and its data.
type Content = (u8, usize, Vec<u8>);

/// A case of Locate Record's parameters: its name, the Define Extent's
/// mask, the parameters, the unit status, sense bytes 0 and 1, and the
/// message.
type Parameters = (&'static str, u8, Vec<u8>, u8, u8, u8, u8);

/// A read domain: the probe, the Locate Record, the reads as command and
/// count, and the data read.
type Reads = (&'static str, Vec<u8>, Vec<(u8, u16)>, Vec<u8>);

/// A write domain: the probe, the Define Extent's mask, the Locate
/// Record, the writes as command and data, and track 0/1 after them.
type Writes = (&'static str, u8, Vec<u8>, Vec<(u8, Vec<u8>)>, Vec<Content>);

/// A 3380 or 3390 behind the 3990, or a 3375 or 3380 behind the 3880, at
/// drive 1, three cylinders, with the probes' tracks: 0/0 with R1 (24
/// bytes X'E1'), 0/1 with R1, R2 and R3 (16 bytes X'A5', X'B5', X'C5'),
/// 0/2 with R1 (16 bytes X'D5'), and 1/0 with R1 and R2 of 4,096 bytes
/// (X'F1', X'F2'), all without keys.
fn drive(g: Geometry) -> Drive {
    let track = match g.image_type {
        0x90 => 56_832,
        0x75 => 35_840,
        _ => 47_616,
    };
    let header = Header {
        heads: u32::from(g.heads),
        track_size: track,
        device_type: g.image_type,
        serial: *b"000000000001",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let mut d = Dasd::new(image, g, 1).unwrap();
    let tracks: [Layout; 4] = [
        ((0, 0), &[(1, 0xE1, 24)]),
        ((0, 1), &[(1, 0xA5, 16), (2, 0xB5, 16), (3, 0xC5, 16)]),
        ((0, 2), &[(1, 0xD5, 16)]),
        ((1, 0), &[(1, 0xF1, 4096), (2, 0xF2, 4096)]),
    ];
    for ((c, h), records) in tracks {
        let [c0, c1] = c.to_be_bytes();
        let [h0, h1] = h.to_be_bytes();
        let mut ccws = vec![
            ccw(0x07, SEEK, CC, 6),
            ccw(0x31, SEARCH, CC, 5),
            ccw(0x08, 0x108, 0, 0),
        ];
        let mut data = Vec::new();
        let mut at = OUT;
        for (i, &(r, fill, length)) in records.iter().enumerate() {
            let flags = if i + 1 < records.len() { CC } else { 0 };
            ccws.push(ccw(0x1D, at, flags, 8 + length));
            let [l0, l1] = length.to_be_bytes();
            let mut record = vec![c0, c1, h0, h1, r, 0, l0, l1];
            record.extend(std::iter::repeat_n(fill, usize::from(length)));
            data.push((u64::from(at), record));
            at += 0x2000;
        }
        data.push((u64::from(SEEK), seek_arg(c, h)));
        data.push((u64::from(SEARCH), vec![c0, c1, h0, h1, 0]));
        let data: Vec<(u64, &[u8])> = data.iter().map(|(a, b)| (*a, &b[..])).collect();
        let (s, _) = run(&mut d, &ccws, &data);
        assert_eq!(csw(s).1, END, "formatting {c}/{h}");
    }
    // The heads back at cylinder 0, head 0, as on a drive just mounted.
    let (s, _) = run(
        &mut d,
        &[ccw(0x07, SEEK, 0, 6)],
        &[(u64::from(SEEK), &seek_arg(0, 0))],
    );
    assert_eq!(csw(s).1 & UC, 0);
    d
}

/// Define Extent's parameters: the mask, the global attributes, the
/// blocksize, the extent's first and last track.
pub(super) fn dx(
    mask: u8,
    attributes: u8,
    blocksize: u16,
    begin: (u16, u16),
    end: (u16, u16),
) -> Vec<u8> {
    let mut p = vec![mask, attributes];
    p.extend(blocksize.to_be_bytes());
    p.extend([0; 4]);
    for (c, h) in [begin, end] {
        p.extend(c.to_be_bytes());
        p.extend(h.to_be_bytes());
    }
    p
}

/// Locate Record's parameters: the operation byte, the auxiliary byte,
/// the count, the seek address, the search argument's record on that
/// track, the sector and the transfer length factor.
pub(super) fn lr(
    op: u8,
    aux: u8,
    count: u8,
    (c, h): (u16, u16),
    r: u8,
    sector: u8,
    tlf: u16,
) -> Vec<u8> {
    let mut p = vec![op, aux, 0, count];
    for _ in 0..2 {
        p.extend(c.to_be_bytes());
        p.extend(h.to_be_bytes());
    }
    p.truncate(12);
    p.push(r);
    p.push(sector);
    p.extend(tlf.to_be_bytes());
    p
}

/// The extent of the probes: cylinder 0 head 0 to cylinder 1 head 14.
fn wide() -> Vec<u8> {
    dx(0x00, 0xC0, 0, (0, 0), (1, 14))
}

/// The first 24 sense bytes of drive 1 of `g` (unit address 1, SSID 0) at
/// `(c, h)` with bytes 0 and 1 and the format 0 message (D190): the device
/// address in byte 4 (the 3390's X'01', the 3380 A's X'81'), the serial
/// number's first byte in byte 15, the controller ID in byte 20. Without a
/// unit check, all zero.
fn sense_at(g: Geometry, byte0: u8, byte1: u8, message: u8, (c, h): (u16, u16)) -> Vec<u8> {
    let mut s = vec![0u8; 24];
    if (byte0, byte1, message) == (0, 0, 0) {
        return s;
    }
    let is_3390 = g.image_type == 0x90;
    s[0] = byte0;
    s[1] = byte1;
    s[4] = if is_3390 { 0x01 } else { 0x81 };
    s[5] = c as u8;
    s[6] = (((c >> 8) & 0x0F) << 4) as u8 | (h & 0x0F) as u8;
    s[7] = message;
    s[15] = 0x04;
    s[20] = if is_3390 { 0xFF } else { 0 };
    s
}

/// The outcome of a channel program: the CSW's address, unit and channel
/// status, the sense bytes after it, and storage.
struct Ending {
    address: u32,
    unit: u8,
    channel: u8,
    sense: Vec<u8>,
    mem: MainStorage,
}

/// Runs `ccws` with `params` in storage.
fn go(d: &mut Drive, ccws: &[[u8; 8]], params: &[(u32, Vec<u8>)]) -> Ending {
    let data: Vec<(u64, &[u8])> = params
        .iter()
        .map(|(a, b)| (u64::from(*a), &b[..]))
        .collect();
    let (s, mem) = run(d, ccws, &data);
    let (address, unit, channel) = csw(s);
    Ending {
        address,
        unit,
        channel,
        sense: sense(d),
        mem,
    }
}

/// The address after CCW `n` (from 0) of a program at X'100'.
fn after(n: u32) -> u32 {
    0x108 + 8 * n
}

/// The records of track `(c, h)`, as count, key length and data.
fn records(d: &mut Drive, (c, h): (u16, u16)) -> Vec<Content> {
    d.move_to(c, h);
    d.track()
        .unwrap()
        .records
        .iter()
        .map(|r| (r.record, r.key.len(), r.data.clone()))
        .collect()
}

fn filled(byte: u8, n: usize) -> Vec<u8> {
    vec![byte; n]
}

/// Define Extent (4.6.1): the parameters in the order of Table 20, byte
/// 1 bits 0-1 first, message 4; fewer than 16 bytes, message 3; after a
/// Define Extent or Set File Mask, and on the 3390 after Read IPL,
/// message 2 in initial status.
#[test]
fn define_extent_checks_its_parameters() {
    let g = IBM_3390;
    let with = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut p = wide();
        f(&mut p);
        p
    };
    let cases: Vec<(&str, Vec<u8>, u8)> = vec![
        ("valid", wide(), 0),
        ("byte 1 bits 0-1 not '11'", with(&|p| p[1] = 0x80), 4),
        (
            "byte 1 bit 6, cache fast write (H172)",
            with(&|p| p[1] = 0xC2),
            4,
        ),
        ("byte 1 bits 3-5 and 7 ignored", with(&|p| p[1] = 0xDD), 0),
        ("byte 0 bit 2", with(&|p| p[0] = 0x20), 4),
        (
            "blocksize 57,334 (8 + RDC bytes 44-45)",
            with(&|p| p[2..4].copy_from_slice(&57_334u16.to_be_bytes())),
            0,
        ),
        (
            "blocksize 57,335",
            with(&|p| p[2..4].copy_from_slice(&57_335u16.to_be_bytes())),
            4,
        ),
        ("byte 4, the cache fast write ID", with(&|p| p[4] = 1), 4),
        ("byte 5", with(&|p| p[5] = 1), 4),
        ("byte 6", with(&|p| p[6] = 1), 4),
        ("byte 7 reserved", with(&|p| p[7] = 0xFF), 0),
        ("begin head 15", with(&|p| p[11] = 15), 4),
        ("end cylinder 3, beyond the image", with(&|p| p[13] = 3), 4),
        ("end before begin", dx(0, 0xC0, 0, (1, 0), (0, 14)), 4),
        ("one track", dx(0, 0xC0, 0, (0, 1), (0, 1)), 0),
        (
            "diagnostic authorization on the 3390 (N68)",
            with(&|p| p[0] = 0x04),
            4,
        ),
        ("device support authorization", with(&|p| p[0] = 0x02), 0),
    ];
    for (name, p, message) in cases {
        let mut d = drive(g);
        let e = go(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, p)]);
        if message == 0 {
            assert_eq!((e.address, e.unit, e.channel), (after(0), END, 0), "{name}");
        } else {
            assert_eq!(
                (e.address, e.unit, e.channel),
                (after(0), END | UC, 0),
                "{name}"
            );
            assert_eq!(e.sense, sense_at(g, CR, 0, message, (0, 0)), "{name}");
        }
    }
    // Fewer than 16 bytes: message 3.
    let mut d = drive(g);
    let e = go(&mut d, &[ccw(0x63, DX, SLI, 15)], &[(DX, wide())]);
    assert_eq!((e.address, e.unit, e.channel), (after(0), END | UC, 0));
    assert_eq!(e.sense, sense_at(g, CR, 0, 3, (0, 0)));
    // A second Define Extent (H172), Set File Mask before or after it:
    // message 2 in initial status.
    for (name, ccws) in [
        (
            "Define Extent twice",
            [ccw(0x63, DX, CC, 16), ccw(0x63, DX, 0, 16)],
        ),
        (
            "Set File Mask, Define Extent",
            [ccw(0x1F, MASK, CC, 1), ccw(0x63, DX, 0, 16)],
        ),
        (
            "Define Extent, Set File Mask",
            [ccw(0x63, DX, CC, 16), ccw(0x1F, MASK, 0, 1)],
        ),
    ] {
        let mut d = drive(g);
        let e = go(&mut d, &ccws, &[(DX, wide()), (MASK, vec![0])]);
        assert_eq!((e.address, e.unit), (after(1), UC), "{name}");
        assert_eq!(e.sense, sense_at(g, CR, 0, 2, (0, 0)), "{name}");
    }
    // Read IPL, then Define Extent: message 2 on the 3390; the 3380
    // takes it (4.6.1, "If the addressed device is a 3390"; H173).
    for (g, unit) in [(IBM_3390, UC), (on_3990(IBM_3380), END)] {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[ccw(0x02, IN, CC | SLI, 4), ccw(0x63, DX, 0, 16)],
            &[(DX, wide())],
        );
        assert_eq!((e.address, e.unit), (after(1), unit), "{}", g.name);
        if unit == UC {
            assert_eq!(e.sense, sense_at(g, CR, 0, 2, (0, 0)));
        }
    }
    // Diagnostic authorization on a 3380 A: any valid track (4.6.1.8).
    let mut d = drive(on_3990(IBM_3380));
    let mut p = wide();
    p[0] = 0x04;
    let e = go(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, p)]);
    assert_eq!((e.address, e.unit), (after(0), END));
}

/// The Define Extent's extent and mask outside a domain: a seek outside
/// the extent, file protected; the mask as Set File Mask's (D143).
#[test]
fn define_extent_bounds_seeks() {
    let mut d = drive(IBM_3390);
    let one = dx(0x00, 0xC0, 0, (0, 1), (0, 2));
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x07, SEEK, 0, 6)],
        &[(DX, one.clone()), (SEEK, seek_arg(0, 3))],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_at(IBM_3390, 0, FILE_PROTECTED, 0, (0, 0)));
    // A multitrack search off the extent's last track.
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x07, SEEK, CC, 6),
            ccw(0xB1, SEARCH, CC, 5),
            ccw(0x08, after(1), 0, 0),
        ],
        &[
            (DX, one),
            (SEEK, seek_arg(0, 2)),
            (SEARCH, vec![0, 0, 0, 9, 1]),
        ],
    );
    assert_eq!((e.address, e.unit), (after(2), END | UC));
    assert_eq!(e.sense, sense_at(IBM_3390, 0, FILE_PROTECTED, 0, (0, 2)));
    // Write Data under mask '01' outside a domain: message 2 (D143).
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x07, SEEK, CC, 6),
            ccw(0x31, SEARCH, CC, 5),
            ccw(0x05, OUT, 0, 16),
        ],
        &[
            (DX, dx(0x40, 0xC0, 0, (0, 0), (1, 14))),
            (SEEK, seek_arg(0, 1)),
            (SEARCH, vec![0, 0, 0, 1, 1]),
            (OUT, filled(0x5A, 16)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(3), UC));
    assert_eq!(e.sense, sense_at(IBM_3390, CR, 0, 2, (0, 1)));
}

/// Locate Record (4.6.2): message 2 without a Define Extent; message 3
/// for fewer than 16 bytes; byte 0 first, then the file mask (N62), then
/// the parameters in table order, message 4; a seek address outside the
/// extent, file protected.
#[test]
fn locate_record_checks_its_parameters() {
    let g = IBM_3390;
    let read = || lr(0x06, 0x00, 1, (0, 1), 1, 0xFF, 0);
    let with = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut p = read();
        f(&mut p);
        p
    };
    let wd = |mask: u8| (mask, lr(0x01, 0x80, 1, (0, 1), 1, 0xFF, 16));
    // (name, Define Extent mask, parameters, unit, sense byte 0, byte 1,
    // message)
    let cases: Vec<Parameters> = vec![
        ("valid", 0, read(), END, 0, 0, 0),
        (
            "operation X'02'",
            0,
            with(&|p| p[0] = 0x02),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "operation X'3F' (H178: LRE's)",
            0,
            with(&|p| p[0] = 0x3F),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "home address orientation with Write Data",
            0,
            lr(0x41, 0x80, 1, (0, 1), 1, 0xFF, 16),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "data orientation with Read Tracks",
            0,
            lr(0x8C, 0, 1, (0, 1), 1, 0xFF, 0),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "index orientation with Read Data",
            0,
            with(&|p| p[0] = 0xC6),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "Write Data under mask '01' (H174)",
            0x40,
            wd(0x40).1,
            END | UC,
            CR,
            0,
            2,
        ),
        ("Write Data under mask '10'", 0x80, wd(0x80).1, END, 0, 0, 0),
        (
            "Format Write under mask '10' (H174)",
            0x80,
            lr(0x03, 0, 1, (0, 1), 0, 0xFF, 0),
            END | UC,
            CR,
            0,
            2,
        ),
        (
            "Format Write with HA orientation under mask '00'",
            0x00,
            lr(0x43, 0, 1, (0, 1), 0, 0xFF, 0),
            END | UC,
            CR,
            0,
            2,
        ),
        (
            "Format Write with index orientation without device support",
            0xC0,
            lr(0xC3, 0, 1, (0, 1), 0, 0xFF, 0),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "Format Write with index orientation and device support",
            0xC2,
            lr(0xC3, 0, 1, (0, 1), 0, 0xFF, 0),
            END,
            0,
            0,
            0,
        ),
        (
            "Write Track under mask '01'",
            0x40,
            lr(0x0B, 0, 1, (0, 1), 0, 0xFF, 0),
            END | UC,
            CR,
            0,
            2,
        ),
        (
            "mask before the parameters (N62)",
            0x40,
            with(&|p| {
                p[0] = 0x01;
                p[2] = 1
            }),
            END | UC,
            CR,
            0,
            2,
        ),
        (
            "aux bits 1-6",
            0,
            with(&|p| p[1] = 0x40),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "suffix with Read Data",
            0,
            with(&|p| {
                p[1] = 0x01;
                p[3] = 2
            }),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "suffix with Read and HA orientation",
            0,
            lr(0x56, 0x01, 2, (0, 1), 0, 0xFF, 0),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "suffix with Read, count 1",
            0,
            lr(0x16, 0x01, 1, (0, 1), 1, 0xFF, 0),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "suffix with Read, count 2",
            0,
            lr(0x16, 0x01, 2, (0, 1), 1, 0xFF, 0),
            END,
            0,
            0,
            0,
        ),
        ("byte 2", 0, with(&|p| p[2] = 1), END | UC, CR, 0, 4),
        ("count 0", 0, with(&|p| p[3] = 0), END | UC, CR, 0, 4),
        (
            "Orient with count 1",
            0,
            with(&|p| p[0] = 0x00),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "Orient with count 0",
            0,
            with(&|p| {
                p[0] = 0x00;
                p[3] = 0
            }),
            END,
            0,
            0,
            0,
        ),
        ("seek head 15", 0, with(&|p| p[7] = 15), END | UC, CR, 0, 4),
        (
            "seek cylinder 3",
            0,
            with(&|p| p[5] = 3),
            END | UC,
            CR,
            0,
            4,
        ),
        ("sector 224", 0, with(&|p| p[13] = 224), END | UC, CR, 0, 4),
        ("sector 0", 0, with(&|p| p[13] = 0), END, 0, 0, 0),
        (
            "factor without aux bit 0",
            0,
            with(&|p| p[15] = 16),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "aux bit 0 with factor 0",
            0,
            with(&|p| p[1] = 0x80),
            END | UC,
            CR,
            0,
            4,
        ),
        (
            "factor above the blocksize",
            0,
            with(&|p| {
                p[1] = 0x80;
                p[14..16].copy_from_slice(&57_335u16.to_be_bytes())
            }),
            END | UC,
            CR,
            0,
            4,
        ),
    ];
    for (name, mask, p, unit, byte0, byte1, message) in cases {
        let mut d = drive(g);
        let mut extent = wide();
        extent[0] = mask;
        let e = go(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, 0, 16)],
            &[(DX, extent), (LR, p)],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(1), unit, 0),
            "{name}"
        );
        let at = if unit == END { (0, 1) } else { (0, 0) };
        assert_eq!(e.sense, sense_at(g, byte0, byte1, message, at), "{name}");
    }
    // Without a Define Extent or Read IPL: message 2 in initial status.
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[ccw(0x07, SEEK, CC, 6), ccw(0x47, LR, 0, 16)],
        &[(SEEK, seek_arg(0, 1)), (LR, read())],
    );
    assert_eq!((e.address, e.unit), (after(1), UC));
    assert_eq!(e.sense, sense_at(g, CR, 0, 2, (0, 1)));
    // Fewer than 16 bytes: message 3.
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, SLI, 15)],
        &[(DX, wide()), (LR, read())],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_at(g, CR, 0, 3, (0, 1)));
    // A seek address outside the extent: file protected.
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, 0, 16)],
        &[(DX, dx(0, 0xC0, 0, (0, 2), (0, 2))), (LR, read())],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_at(g, 0, FILE_PROTECTED, 0, (0, 1)));
    // Write Data with CKD conversion mode: count orientation and one
    // record, or two with the suffix.
    for (p, unit) in [
        (lr(0x01, 0x80, 1, (0, 1), 1, 0xFF, 16), END),
        (lr(0x01, 0x80, 2, (0, 1), 1, 0xFF, 16), END | UC),
        (lr(0x01, 0x81, 2, (0, 1), 1, 0xFF, 16), END),
        (lr(0x81, 0x80, 1, (0, 1), 1, 0xFF, 16), END | UC),
    ] {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, 0, 16)],
            &[(DX, dx(0, 0xE0, 0, (0, 0), (1, 14))), (LR, p.clone())],
        );
        assert_eq!((e.address, e.unit), (after(1), unit), "{p:02X?}");
    }
}

/// The reads of a domain, as the probes show them.
#[test]
fn domain_reads() {
    for g in [IBM_3390, on_3990(IBM_3380)] {
        // (probe, Locate Record, the reads, the data read)
        let cases: Vec<Reads> = vec![
            // Read Data, count orientation on R1: R1's data.
            (
                "lrread",
                lr(0x06, 0, 1, (0, 1), 1, 0xFF, 0),
                vec![(0x06, 16)],
                filled(0xA5, 16),
            ),
            // Two single-track Read Data from R3: on round the track to
            // R1 (lrst2).
            (
                "lrst2",
                lr(0x06, 0, 2, (0, 1), 3, 0xFF, 0),
                vec![(0x06, 16), (0x06, 16)],
                [filled(0xC5, 16), filled(0xA5, 16)].concat(),
            ),
            // A multitrack Read Data after the last record: R1 of the next
            // track (lrmtnext).
            (
                "lrmtnext",
                lr(0x06, 0, 2, (0, 1), 3, 0xFF, 0),
                vec![(0x06, 16), (0x86, 16)],
                [filled(0xC5, 16), filled(0xD5, 16)].concat(),
            ),
            // Read Count and Read Data are one record, Read CKD the
            // second (lrrcd2; N64).
            (
                "lrrcd2",
                lr(0x06, 0, 2, (0, 1), 1, 0xFF, 0),
                vec![(0x12, 8), (0x06, 16), (0x1E, 24)],
                [
                    vec![0, 0, 0, 1, 2, 0, 0, 16],
                    filled(0xB5, 16),
                    vec![0, 0, 0, 1, 3, 0, 0, 16],
                    filled(0xC5, 16),
                ]
                .concat(),
            ),
            // Read, data orientation on R1: R2's data (lrr16d).
            (
                "lrr16d",
                lr(0x96, 0, 1, (0, 1), 1, 0xFF, 0),
                vec![(0x86, 16)],
                filled(0xB5, 16),
            ),
            // Read, count orientation on R1: R1's data (lrr16c).
            (
                "lrr16c",
                lr(0x16, 0, 1, (0, 1), 1, 0xFF, 0),
                vec![(0x86, 16)],
                filled(0xA5, 16),
            ),
            // Read Data with home address orientation: Read HA is one
            // record (lrrdha; N64).
            (
                "lrrdha",
                lr(0x46, 0, 1, (0, 1), 0, 0xFF, 0),
                vec![(0x1A, 5)],
                vec![0, 0, 0, 0, 1],
            ),
            // Read with home address orientation: Read R0, then R1.
            (
                "lrr16ha",
                lr(0x56, 0, 2, (0, 1), 0, 0xFF, 0),
                vec![(0x96, 16), (0x9E, 24)],
                [
                    vec![0, 0, 0, 1, 0, 0, 0, 8],
                    filled(0, 8),
                    vec![0, 0, 0, 1, 1, 0, 0, 16],
                    filled(0xA5, 16),
                ]
                .concat(),
            ),
            // Read with index orientation: Read HA, Read R0.
            (
                "lrixr",
                lr(0xD6, 0, 2, (0, 1), 0, 0xFF, 0),
                vec![(0x1A, 5), (0x16, 16)],
                [
                    vec![0, 0, 0, 0, 1],
                    vec![0, 0, 0, 1, 0, 0, 0, 8],
                    filled(0, 8),
                ]
                .concat(),
            ),
            // Read with the Read Count suffix: R1's data, R2's count.
            (
                "lrrcsfx",
                lr(0x16, 0x01, 2, (0, 1), 1, 0xFF, 0),
                vec![(0x86, 16), (0x92, 8)],
                [filled(0xA5, 16), vec![0, 0, 0, 1, 2, 0, 0, 16]].concat(),
            ),
            // Read Tracks from home address orientation, two tracks, each
            // ending with the pseudo count (lrrtrk2).
            (
                "lrrtrk2",
                lr(0x4C, 0, 2, (0, 1), 0, 0xFF, 0),
                vec![(0xDE, 96), (0xDE, 48)],
                [
                    vec![0, 0, 0, 1, 0, 0, 0, 8],
                    filled(0, 8),
                    vec![0, 0, 0, 1, 1, 0, 0, 16],
                    filled(0xA5, 16),
                    vec![0, 0, 0, 1, 2, 0, 0, 16],
                    filled(0xB5, 16),
                    vec![0, 0, 0, 1, 3, 0, 0, 16],
                    filled(0xC5, 16),
                    filled(0xFF, 8),
                    vec![0, 0, 0, 2, 0, 0, 0, 8],
                    filled(0, 8),
                    vec![0, 0, 0, 2, 1, 0, 0, 16],
                    filled(0xD5, 16),
                    filled(0xFF, 8),
                ]
                .concat(),
            ),
            // Read Tracks from count orientation on R2: R3 on.
            (
                "lrrtrkc",
                lr(0x0C, 0, 1, (0, 1), 2, 0xFF, 0),
                vec![(0xDE, 32)],
                [
                    vec![0, 0, 0, 1, 3, 0, 0, 16],
                    filled(0xC5, 16),
                    filled(0xFF, 8),
                ]
                .concat(),
            ),
            // Sector 0: the search from the index point.
            (
                "lrsect0",
                lr(0x06, 0, 1, (0, 1), 1, 0, 0),
                vec![(0x06, 16)],
                filled(0xA5, 16),
            ),
        ];
        for (name, p, reads, expected) in cases {
            let mut d = drive(g);
            let mut ccws = vec![ccw(0x63, DX, CC, 16), ccw(0x47, LR, CC, 16)];
            let mut at = IN;
            for (i, &(command, count)) in reads.iter().enumerate() {
                let flags = if i + 1 < reads.len() { CC } else { 0 };
                ccws.push(ccw(command, at, flags, count));
                at += u32::from(count);
            }
            let e = go(&mut d, &ccws, &[(DX, wide()), (LR, p)]);
            let n = ccws.len() as u32 - 1;
            assert_eq!(
                (e.address, e.unit, e.channel),
                (after(n), END, 0),
                "{name} {}",
                g.name
            );
            assert_eq!(
                bytes(&e.mem, u64::from(IN), expected.len()),
                expected,
                "{name} {}",
                g.name
            );
        }
    }
}

/// The writes of a domain, as the probes show them.
#[test]
fn domain_writes() {
    let g = IBM_3390;
    let (r1, r2, r3) = (
        (1, 0, filled(0xA5, 16)),
        (2, 0, filled(0xB5, 16)),
        (3, 0, filled(0xC5, 16)),
    );
    let r0 = (0u8, 0usize, filled(0, 8));
    let count = |r: u8, dl: u16| {
        let [d0, d1] = dl.to_be_bytes();
        vec![0, 0, 0, 1, r, 0, d0, d1]
    };
    // (probe, mask, Locate Record, the writes and their data, track 0/1
    // after)
    let cases: Vec<Writes> = vec![
        // Write Data with the transfer length factor (lrwrite).
        (
            "lrwrite",
            0,
            lr(0x01, 0x80, 1, (0, 1), 1, 0xFF, 16),
            vec![(0x05, filled(0x5A, 16))],
            vec![r0.clone(), (1, 0, filled(0x5A, 16)), r2.clone(), r3.clone()],
        ),
        // Two Write Update Data (lrwupd2).
        (
            "lrwupd2",
            0,
            lr(0x01, 0x80, 2, (0, 1), 1, 0xFF, 16),
            vec![(0x85, filled(0x5A, 16)), (0x85, filled(0x6A, 16))],
            vec![
                r0.clone(),
                (1, 0, filled(0x5A, 16)),
                (2, 0, filled(0x6A, 16)),
                r3.clone(),
            ],
        ),
        // Data orientation on R1: R2 and R3.
        (
            "lrwdata",
            0,
            lr(0x81, 0x80, 2, (0, 1), 1, 0xFF, 16),
            vec![(0x85, filled(0x5A, 16)), (0x85, filled(0x6A, 16))],
            vec![
                r0.clone(),
                r1.clone(),
                (2, 0, filled(0x5A, 16)),
                (3, 0, filled(0x6A, 16)),
            ],
        ),
        // Write Data with the Read Count suffix: R1, then R2's count.
        (
            "lrwsfx",
            0,
            lr(0x01, 0x81, 2, (0, 1), 1, 0xFF, 16),
            vec![(0x05, filled(0x5A, 16)), (0x92, count(2, 16))],
            vec![r0.clone(), (1, 0, filled(0x5A, 16)), r2.clone(), r3.clone()],
        ),
        // Format Write, count orientation on R0: R1 written, the rest
        // erased (lrfmtnt).
        (
            "lrfmtnt",
            0,
            lr(0x03, 0, 1, (0, 1), 0, 0xFF, 0),
            vec![(0x1D, [count(1, 16), filled(0x5A, 16)].concat())],
            vec![r0.clone(), (1, 0, filled(0x5A, 16))],
        ),
        // Format Write, home address orientation: Write HA, Write R0
        // (lrwha; N64).
        (
            "lrwha",
            0xC0,
            lr(0x43, 0x80, 2, (0, 1), 0, 0xFF, 16),
            vec![
                (0x19, vec![0, 0, 0, 0, 1]),
                (0x15, [count(0, 8), filled(0, 8)].concat()),
            ],
            vec![r0.clone()],
        ),
        // Write Track: R0's data, then R1, the rest erased (lrwtrk).
        (
            "lrwtrk",
            0,
            lr(0x0B, 0x80, 2, (0, 1), 0, 0xFF, 24),
            vec![
                (0x05, filled(0x11, 8)),
                (0x1D, [count(1, 16), filled(0x5A, 16)].concat()),
            ],
            vec![(0, 0, filled(0x11, 8)), (1, 0, filled(0x5A, 16))],
        ),
        // Write Track with Erase for the last Write CKD.
        (
            "lrwtrke",
            0,
            lr(0x0B, 0, 2, (0, 1), 0, 0xFF, 0),
            vec![(0x05, filled(0x11, 8)), (0x11, count(1, 16))],
            vec![(0, 0, filled(0x11, 8))],
        ),
        // Write Track of R0 alone: the rest erased.
        (
            "Write Track of R0",
            0,
            lr(0x0B, 0, 1, (0, 1), 0, 0xFF, 0),
            vec![(0x05, filled(0x11, 8))],
            vec![(0, 0, filled(0x11, 8))],
        ),
    ];
    for (name, mask, p, writes, after_track) in cases {
        let mut d = drive(g);
        let mut extent = wide();
        extent[0] = mask;
        let mut ccws = vec![ccw(0x63, DX, CC, 16), ccw(0x47, LR, CC, 16)];
        let mut params = vec![(DX, extent), (LR, p)];
        let mut at = OUT;
        for (i, (command, data)) in writes.iter().enumerate() {
            let flags = if i + 1 < writes.len() { CC } else { 0 };
            ccws.push(ccw(*command, at, flags, data.len() as u16));
            params.push((at, data.clone()));
            at += 0x100;
        }
        let e = go(&mut d, &ccws, &params);
        let n = ccws.len() as u32 - 1;
        assert_eq!((e.address, e.unit, e.channel), (after(n), END, 0), "{name}");
        assert_eq!(records(&mut d, (0, 1)), after_track, "{name}");
    }
    // Format Write with Write CKD Next Track: R1 after R0 of 0/2.
    let mut d = drive(g);
    let next = [0, 0, 0, 2, 1, 0, 0, 16];
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x1D, OUT, CC, 24),
            ccw(0x9D, OUT + 0x100, 0, 24),
        ],
        &[
            (DX, wide()),
            (LR, lr(0x03, 0, 2, (0, 1), 0, 0xFF, 0)),
            (OUT, [count(1, 16), filled(0x5A, 16)].concat()),
            (OUT + 0x100, [next.to_vec(), filled(0x6A, 16)].concat()),
        ],
    );
    assert_eq!((e.address, e.unit), (after(3), END));
    assert_eq!(
        records(&mut d, (0, 1)),
        vec![r0.clone(), (1, 0, filled(0x5A, 16))]
    );
    assert_eq!(
        records(&mut d, (0, 2)),
        vec![r0.clone(), (1, 0, filled(0x6A, 16))]
    );
    // A record whose length is not the blocksize: the bytes taken,
    // invalid track format, the record unchanged (lrwlen).
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x05, OUT, 0, 8),
        ],
        &[
            (DX, dx(0, 0xC0, 8, (0, 0), (1, 14))),
            (LR, lr(0x01, 0, 1, (0, 1), 1, 0xFF, 0)),
            (OUT, filled(0x5A, 8)),
        ],
    );
    assert_eq!((e.address, e.unit, e.channel), (after(2), END | UC, 0));
    assert_eq!(e.sense, sense_at(g, 0, INVALID_TRACK_FORMAT, 0, (0, 1)));
    assert_eq!(records(&mut d, (0, 1))[1], r1);
    // The same with CKD conversion mode: written.
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x05, OUT, 0, 16),
        ],
        &[
            (DX, dx(0, 0xE0, 8, (0, 0), (1, 14))),
            (LR, lr(0x01, 0, 1, (0, 1), 1, 0xFF, 0)),
            (OUT, filled(0x5A, 16)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(2), END));
    assert_eq!(records(&mut d, (0, 1))[1], (1, 0, filled(0x5A, 16)));
}

/// Update writes of a keyed record: Write Data takes the data alone
/// and leaves the key, Write Key and Data takes both.
#[test]
fn update_writes_of_a_keyed_record() {
    let mut d = drive(IBM_3390);
    // R1 of 0/2 formatted anew, with the key "KEY1".
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x1D, OUT, 0, 28),
        ],
        &[
            (DX, wide()),
            (LR, lr(0x03, 0, 1, (0, 2), 0, 0xFF, 0)),
            (
                OUT,
                [&[0, 0, 0, 2, 1, 4, 0, 16][..], b"KEY1", &[0xD5; 16]].concat(),
            ),
        ],
    );
    assert_eq!(e.unit, END);
    let key = |d: &mut Drive| {
        let _ = records(d, (0, 2));
        d.track.as_ref().unwrap().records[1].key.clone()
    };
    for (command, length, data, after_key, after_data) in [
        (0x05, 16, filled(0x5A, 16), b"KEY1", filled(0x5A, 16)),
        (
            0x0D,
            20,
            [&b"KEY2"[..], &[0x6A; 16]].concat(),
            b"KEY2",
            filled(0x6A, 16),
        ),
    ] {
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(command, OUT, 0, data.len() as u16),
            ],
            &[
                (DX, wide()),
                (LR, lr(0x01, 0x80, 1, (0, 2), 1, 0xFF, length)),
                (OUT, data),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END), "{command:02X}");
        assert_eq!(
            records(&mut d, (0, 2))[1],
            (1, 4, after_data),
            "{command:02X}"
        );
        assert_eq!(key(&mut d), after_key, "{command:02X}");
    }
}

/// Read Tracks leaves the last record it read processed, for a Read
/// Sector after it.
#[test]
fn read_tracks_leaves_the_last_record_processed() {
    let mut d = drive(IBM_3390);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0xDE, IN, 0, 32),
        ],
        &[(DX, wide()), (LR, lr(0x0C, 0, 1, (0, 1), 2, 0xFF, 0))],
    );
    assert_eq!((e.address, e.unit, e.channel), (after(2), END, 0));
    assert_eq!(d.processed, Some(3));
}

/// The search of a Locate Record runs with the next command and fails in
/// its ending status (4.6.2.10; H175: Hercules ends the Locate Record);
/// an Orient's search only with a search or read; a domain left short is
/// not reported on a synchronous 3990 (H176).
#[test]
fn the_search_ends_the_next_command() {
    let g = IBM_3390;
    // Read Data of a record not on the track (lrnrf).
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x06, IN, 0, 16),
        ],
        &[(DX, wide()), (LR, lr(0x06, 0, 1, (0, 1), 9, 0xFF, 0))],
    );
    assert_eq!((e.address, e.unit, e.channel), (after(2), END | UC, IL));
    assert_eq!(e.sense, sense_at(g, 0, NO_RECORD_FOUND, 0, (0, 1)));
    assert_eq!(bytes(&e.mem, u64::from(IN), 16), filled(0, 16));
    // Write Data of one (lrnrfw): nothing written.
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x05, OUT, 0, 16),
        ],
        &[
            (DX, wide()),
            (LR, lr(0x01, 0x80, 1, (0, 1), 9, 0xFF, 16)),
            (OUT, filled(0x5A, 16)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(2), END | UC));
    assert_eq!(e.sense, sense_at(g, 0, NO_RECORD_FOUND, 0, (0, 1)));
    assert_eq!(records(&mut d, (0, 1))[1], (1, 0, filled(0xA5, 16)));
    // Home address orientation on another track's address.
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x16, IN, 0, 16),
        ],
        &[
            (DX, wide()),
            (LR, {
                let mut p = lr(0x56, 0, 1, (0, 1), 0, 0xFF, 0);
                p[11] = 2;
                p
            }),
        ],
    );
    assert_eq!((e.address, e.unit), (after(2), END | UC));
    assert_eq!(e.sense, sense_at(g, 0, NO_RECORD_FOUND, 0, (0, 1)));
    // Orient on a record not on the track: the Locate Record ends well
    // (lrornr), the Read Data after it with no record found.
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x06, IN, 0, 16),
        ],
        &[(DX, wide()), (LR, lr(0x00, 0, 0, (0, 1), 9, 0xFF, 0))],
    );
    assert_eq!((e.address, e.unit), (after(2), END | UC));
    assert_eq!(e.sense, sense_at(g, 0, NO_RECORD_FOUND, 0, (0, 1)));
    // Orient on R2, then Read Data outside the domain: R2's data.
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x06, IN, 0, 16),
        ],
        &[(DX, wide()), (LR, lr(0x00, 0, 0, (0, 1), 2, 0xFF, 0))],
    );
    assert_eq!((e.address, e.unit), (after(2), END));
    assert_eq!(bytes(&e.mem, u64::from(IN), 16), filled(0xB5, 16));
    // Orient on a missing record, then a Locate Record: no search, and
    // the second domain reads R1 (lrorkd).
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x47, LR2, CC, 16),
            ccw(0x06, IN, 0, 16),
        ],
        &[
            (DX, wide()),
            (LR, lr(0x00, 0, 0, (0, 1), 9, 0xFF, 0)),
            (LR2, lr(0x06, 0, 1, (0, 1), 1, 0xFF, 0)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(3), END));
    assert_eq!(bytes(&e.mem, u64::from(IN), 16), filled(0xA5, 16));
    // A domain of two left after one: ends well (lrinc, H176).
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x06, IN, 0, 16),
        ],
        &[(DX, wide()), (LR, lr(0x06, 0, 2, (0, 1), 1, 0xFF, 0))],
    );
    assert_eq!((e.address, e.unit, e.channel), (after(2), END, 0));
    assert_eq!(e.sense, sense_at(g, 0, 0, 0, (0, 1)));
}

/// The sequence of a domain: any other command is rejected with message
/// 2 in initial status (4.6.2.10), and the commands of a domain outside
/// one too (N65).
#[test]
fn domain_sequences() {
    let g = IBM_3390;
    let read = lr(0x06, 0, 1, (0, 1), 1, 0xFF, 0);
    let two = lr(0x01, 0x80, 2, (0, 1), 1, 0xFF, 16);
    // (name, Locate Record, the command rejected)
    let cases: Vec<(&str, Vec<u8>, [u8; 8])> = vec![
        (
            "Read Device Characteristics",
            read.clone(),
            ccw(0x64, IN, 0, 64),
        ),
        ("Sense ID", read.clone(), ccw(0xE4, IN, 0, 7)),
        ("Sense", read.clone(), ccw(0x04, IN, 0, 24)),
        ("No-op", read.clone(), ccw(0x03, 0, 0, 1)),
        ("Seek", read.clone(), ccw(0x07, SEEK, 0, 6)),
        ("Search ID Equal", read.clone(), ccw(0x31, SEARCH, 0, 5)),
        ("Set File Mask", read.clone(), ccw(0x1F, MASK, 0, 1)),
        ("Read Sector (N66)", read.clone(), ccw(0x22, IN, 0, 1)),
        ("Read Multiple CKD", read.clone(), ccw(0x5E, IN, 0, 100)),
        ("Read IPL", read.clone(), ccw(0x02, IN, 0, 16)),
        ("Read Track", read.clone(), ccw(0xDE, IN, 0, 100)),
        ("Define Extent", read.clone(), ccw(0x63, DX, 0, 16)),
        ("Locate Record", read.clone(), ccw(0x47, LR, 0, 16)),
        ("Locate Record Extended", read.clone(), ccw(0x4B, LR, 0, 20)),
        ("Device Reserve", read.clone(), ccw(0xB4, IN, 0, 24)),
        ("a write in Read Data", read.clone(), ccw(0x05, OUT, 0, 16)),
        (
            "Write Data first of two",
            two.clone(),
            ccw(0x05, OUT, 0, 16),
        ),
        (
            "a single-track read in Read",
            lr(0x16, 0, 1, (0, 1), 1, 0xFF, 0),
            ccw(0x06, IN, 0, 16),
        ),
        (
            "Read Count after count orientation in Read (H177)",
            lr(0x16, 0, 1, (0, 1), 1, 0xFF, 0),
            ccw(0x92, IN, 0, 8),
        ),
        (
            "Read Data after home address orientation in Read",
            lr(0x56, 0, 1, (0, 1), 0, 0xFF, 0),
            ccw(0x86, IN, 0, 16),
        ),
        (
            "Write CKD after home address orientation",
            lr(0x43, 0, 1, (0, 1), 0, 0xFF, 0),
            ccw(0x1D, OUT, 0, 24),
        ),
        (
            "Write R0 after count orientation",
            lr(0x03, 0, 1, (0, 1), 0, 0xFF, 0),
            ccw(0x15, OUT, 0, 16),
        ),
        (
            "Write CKD first in Write Track",
            lr(0x0B, 0, 1, (0, 1), 0, 0xFF, 0),
            ccw(0x1D, OUT, 0, 24),
        ),
    ];
    for (name, p, rejected) in cases {
        let mut d = drive(g);
        let mut extent = wide();
        extent[0] = 0xC0;
        let mut r = rejected;
        r[4] |= SLI;
        let e = go(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, CC, 16), r],
            &[(DX, extent), (LR, p)],
        );
        assert_eq!((e.address, e.unit, e.channel), (after(2), UC, 0), "{name}");
        assert_eq!(e.sense, sense_at(g, CR, 0, 2, (0, 1)), "{name}");
    }
    // Write Update Data then Write Update Key and Data (H177).
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x85, OUT, CC, 16),
            ccw(0x8D, OUT, 0, 16),
        ],
        &[(DX, wide()), (LR, two), (OUT, filled(0x5A, 16))],
    );
    assert_eq!((e.address, e.unit), (after(3), UC));
    assert_eq!(e.sense, sense_at(g, CR, 0, 2, (0, 1)));
    // The commands of a domain outside one (N65).
    for command in [0xDE, 0x85, 0x8D, 0x9D] {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[
                ccw(0x07, SEEK, CC, 6),
                ccw(0x31, SEARCH, CC, 5),
                ccw(command, OUT, SLI, 24),
            ],
            &[(SEEK, seek_arg(0, 1)), (SEARCH, vec![0, 0, 0, 1, 1])],
        );
        assert_eq!((e.address, e.unit), (after(2), UC), "{command:02X}");
        assert_eq!(e.sense, sense_at(g, CR, 0, 2, (0, 1)), "{command:02X}");
    }
    // After its last record the domain is over: a Seek is taken.
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x06, IN, CC, 16),
            ccw(0x07, SEEK, 0, 6),
        ],
        &[
            (DX, wide()),
            (LR, lr(0x06, 0, 1, (0, 1), 1, 0xFF, 0)),
            (SEEK, seek_arg(0, 2)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(3), END));
}

/// Locate Record after Read IPL, without a Define Extent: the volume as
/// the extent, the maximum blocksize (N61; H173: Hercules rejects it).
#[test]
fn locate_record_after_read_ipl() {
    for g in [IBM_3390, on_3990(IBM_3380)] {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[
                ccw(0x02, IN, CC, 24),
                ccw(0x47, LR, CC, 16),
                ccw(0x06, IN + 0x100, 0, 16),
            ],
            &[(LR, lr(0x06, 0, 1, (0, 2), 1, 0xFF, 0))],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "{}",
            g.name
        );
        assert_eq!(bytes(&e.mem, u64::from(IN), 24), filled(0xE1, 24));
        assert_eq!(bytes(&e.mem, u64::from(IN + 0x100), 16), filled(0xD5, 16));
    }
}

/// Locate Record Extended (4.6.3): 20 bytes; the operations 01, 03, 0B,
/// 0C and 16; X'3F' needs a nonsynchronous channel, message 4; bytes 16
/// to 19 zero (H178: Hercules rejects the command).
#[test]
fn locate_record_extended() {
    let g = IBM_3390;
    let lre = |op: u8| {
        let mut p = lr(op, 0, 1, (0, 1), 1, 0xFF, 0);
        p.extend([0; 4]);
        p
    };
    let with = |op: u8, at: usize, value: u8| {
        let mut p = lre(op);
        p[at] = value;
        p
    };
    // (name, parameters, count, unit, message)
    let cases: Vec<(&str, Vec<u8>, u16, u8, u8)> = vec![
        ("Read with Read Data", lre(0x16), 20, END, 0),
        ("Read Data, not Extended's", lre(0x06), 20, END | UC, 4),
        ("Orient, not Extended's", with(0x00, 3, 0), 20, END | UC, 4),
        (
            "the extended operation",
            with(0x3F, 17, 0x09),
            20,
            END | UC,
            4,
        ),
        ("byte 17 without it", with(0x16, 17, 0x09), 20, END | UC, 4),
        ("byte 16", with(0x16, 16, 1), 20, END | UC, 4),
        ("byte 18", with(0x16, 18, 1), 20, END | UC, 4),
        ("byte 19", with(0x16, 19, 1), 20, END | UC, 4),
        ("19 bytes", lre(0x16), 19, END | UC, 3),
    ];
    for (name, p, count, unit, message) in cases {
        let mut d = drive(g);
        let mut ccws = vec![ccw(0x63, DX, CC, 16), ccw(0x4B, LR, SLI, count)];
        if unit == END {
            ccws[1][4] |= CC;
            ccws.push(ccw(0x86, IN, 0, 16));
        }
        let e = go(&mut d, &ccws, &[(DX, wide()), (LR, p)]);
        let n = ccws.len() as u32 - 1;
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(n), unit, 0),
            "{name}"
        );
        if unit == END {
            assert_eq!(bytes(&e.mem, u64::from(IN), 16), filled(0xA5, 16), "{name}");
        } else {
            assert_eq!(e.sense, sense_at(g, CR, 0, message, (0, 0)), "{name}");
        }
    }
    // Without a Define Extent: message 2.
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[ccw(0x07, SEEK, CC, 6), ccw(0x4B, LR, 0, 20)],
        &[(SEEK, seek_arg(0, 0)), (LR, lre(0x16))],
    );
    assert_eq!((e.address, e.unit), (after(1), UC));
    assert_eq!(e.sense, sense_at(g, CR, 0, 2, (0, 0)));
}

/// The channel programs VM/ESA 370's CP builds for its DASD behind a
/// 3990 that answers Sense ID byte 3 X'C2' (from the CP sources): Define
/// Extent with byte 1 X'C0', Locate Record of one record, sector X'FF'.
/// CP builds them for the 3380 (and DMKCCD's second form for the types
/// above OLDDASD, the 9345); no VM CP of the survey owns a 3390. Each
/// runs here on the 3380 and on the 3390, as the 3990 takes them for
/// both.
#[test]
fn the_vm_cp_channel_programs() {
    for g in [on_3990(IBM_3380), IBM_3390] {
        let page = |byte: u8| filled(byte, 4096);
        // DMKPAG, paging: Define Extent mask X'00', blocksize 4096; Write
        // Data, then Read Data, of a 4,096-byte slot.
        let mut d = drive(g);
        let extent = dx(0x00, 0xC0, 4096, (1, 0), (1, 0));
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, 0, 4096),
            ],
            &[
                (DX, extent.clone()),
                (LR, lr(0x01, 0, 1, (1, 0), 2, 0xFF, 0)),
                (OUT, page(0x5A)),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "DMKPAG write {}",
            g.name
        );
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x06, IN, 0, 4096),
            ],
            &[
                (DX, extent.clone()),
                (LR, lr(0x06, 0, 1, (1, 0), 2, 0xFF, 0)),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "DMKPAG read {}",
            g.name
        );
        assert_eq!(
            bytes(&e.mem, u64::from(IN), 4096),
            page(0x5A),
            "DMKPAG {}",
            g.name
        );
        // HPO 4.2's DMKPAG: mask X'C0'.
        let mut hpo = extent.clone();
        hpo[0] = 0xC0;
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x06, IN, 0, 4096),
            ],
            &[(DX, hpo), (LR, lr(0x06, 0, 1, (1, 0), 1, 0xFF, 0))],
        );
        assert_eq!(
            (e.address, e.unit),
            (after(2), END),
            "HPO DMKPAG {}",
            g.name
        );
        assert_eq!(bytes(&e.mem, u64::from(IN), 4096), page(0xF1));
        // DMKCKN, checkpoint: Write Data, aux X'00'.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, 0, 4096),
            ],
            &[
                (DX, extent.clone()),
                (LR, lr(0x01, 0, 1, (1, 0), 1, 0xFF, 0)),
                (OUT, page(0x6A)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END), "DMKCKN {}", g.name);
        // DMKDMP, dump: Write Data, aux X'80' with the transfer length
        // factor.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, 0, 4096),
            ],
            &[
                (DX, extent.clone()),
                (LR, lr(0x01, 0x80, 1, (1, 0), 2, 0xFF, 4096)),
                (OUT, page(0x7A)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END), "DMKDMP {}", g.name);
        let slots = records(&mut d, (1, 0));
        assert_eq!(slots[1], (1, 0, page(0x6A)), "DMKCKN {}", g.name);
        assert_eq!(slots[2], (2, 0, page(0x7A)), "DMKDMP {}", g.name);
        // DMKCCD, the guest's Read IPL rewritten: a Define Extent with only
        // byte 1 X'C0' over the minidisk's cylinders. The 3380's form, Read
        // Data of R1, aux X'80', runs on the 3380; the form for the types
        // above OLDDASD, X'96' (data orientation on R0) and a multitrack
        // Read Data, runs on the 3390.
        let minidisk = dx(0x00, 0xC0, 0, (0, 0), (0, 14));
        let (p, read) = if g.image_type == 0x80 {
            (lr(0x06, 0x80, 1, (0, 0), 1, 0xFF, 24), ccw(0x06, IN, 0, 24))
        } else {
            (lr(0x96, 0, 1, (0, 0), 0, 0xFF, 0), ccw(0x86, IN, 0, 24))
        };
        let e = go(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, CC, 16), read],
            &[(DX, minidisk), (LR, p)],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "DMKCCD {}",
            g.name
        );
        assert_eq!(
            bytes(&e.mem, u64::from(IN), 24),
            filled(0xE1, 24),
            "DMKCCD {}",
            g.name
        );
    }
}

/// Multitrack operations in a domain go on to the next cylinder within
/// the extent; with CKD conversion mode not past the cylinder's end
/// (4.6.2.10, Read Data).
#[test]
fn multitrack_in_a_domain() {
    let g = IBM_3390;
    // R1 and R2 on track 1/0 after the last record of 0/14: format 0/14
    // with R1 first.
    for (attributes, unit, byte1) in [(0xC0, END, 0), (0xE0, END | UC, END_OF_CYLINDER)] {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[
                ccw(0x07, SEEK, CC, 6),
                ccw(0x31, SEARCH, CC, 5),
                ccw(0x08, after(0), 0, 0),
                ccw(0x1D, OUT, 0, 24),
            ],
            &[
                (SEEK, seek_arg(0, 14)),
                (SEARCH, vec![0, 0, 0, 14, 0]),
                (
                    OUT,
                    [vec![0, 0, 0, 14, 1, 0, 0, 16], filled(0x9A, 16)].concat(),
                ),
            ],
        );
        assert_eq!(e.unit, END);
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x86, IN, CC, 16),
                ccw(0x86, IN + 16, 0, 4096),
            ],
            &[
                (DX, dx(0, attributes, 0, (0, 0), (1, 14))),
                (LR, lr(0x06, 0, 2, (0, 14), 1, 0xFF, 0)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(3), unit), "{attributes:02X}");
        assert_eq!(bytes(&e.mem, u64::from(IN), 16), filled(0x9A, 16));
        if unit == END {
            assert_eq!(bytes(&e.mem, u64::from(IN + 16), 4096), filled(0xF1, 4096));
        } else {
            assert_eq!(e.sense, sense_at(g, 0, byte1, 0, (0, 14)));
        }
    }
    // Past the extent: file protected.
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x86, IN, CC, 16),
            ccw(0x86, IN + 16, 0, 16),
        ],
        &[
            (DX, dx(0, 0xC0, 0, (0, 1), (0, 1))),
            (LR, lr(0x06, 0, 2, (0, 1), 3, 0xFF, 0)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(3), END | UC));
    assert_eq!(e.sense, sense_at(g, 0, FILE_PROTECTED, 0, (0, 1)));
}

// ----------------------------------------------------------------------
// The 3880 with the speed matching buffer (D210)
// ----------------------------------------------------------------------

/// The 3380 A and the 3375 on a 3880 with the speed matching buffer.
fn buffered() -> [Geometry; 2] {
    [
        with_speed_matching_buffer(IBM_3380),
        with_speed_matching_buffer(IBM_3375),
    ]
}

/// The 24 sense bytes of drive 1 of `g` on the 3880 at `(c, h)` ([3880]
/// chapters 11 and 12): bytes 0 to 2 (`head`), the drive in byte 4 (on
/// the 3380 A, D and E the dynamic path selection bit, the D and E's bit
/// 1 and actuator 1, on the J and K actuator 1, D212 Q8; the 3375's
/// actuator 1), the cylinder and head in bytes 5
/// and 6, the format 0 message in byte 7. Without a unit check, all zero.
fn sense_3880(g: Geometry, head: [u8; 3], message: u8, (c, h): (u16, u16)) -> Vec<u8> {
    let mut s = vec![0u8; 24];
    if head == [0; 3] && message == 0 {
        return s;
    }
    s[..3].copy_from_slice(&head);
    if g.image_type == 0x75 {
        s[4] = 0x01;
        s[6] = (((c >> 8) & 3) << 6) as u8 | (h & 0x0F) as u8;
    } else {
        s[4] = match g.characteristics.map(|c| (c[5], c[6] & 0x80 != 0)) {
            Some((_, true)) => 0x01,
            Some((0x06 | 0x0A, false)) => 0xC1,
            _ => 0x81,
        };
        s[6] = (((c >> 8) & 7) << 4) as u8 | (h & 0x0F) as u8;
    }
    s[5] = c as u8;
    s[7] = message;
    s
}

/// The extent of the probes on `g`: cylinder 0 head 0 to the last head of
/// cylinder 1.
fn both(g: Geometry) -> Vec<u8> {
    dx(0x00, 0xC0, 0, (0, 0), (1, g.heads - 1))
}

/// Intent violation: invalid track format in byte 1 (model choice) and
/// byte 2 bit 4 ([3880] pp. 11-5, 12-5).
const INTENT: [u8; 3] = [0, INVALID_TRACK_FORMAT, INTENT_VIOLATION];

/// Sense ID byte 3 X'C3' and X'C1' with the buffer ([3880] Fig. 4-3, notes
/// 2 and 3); Read Device Characteristics of the 3380 A by Fig. 4-4's
/// column A04/AA4/B04 "With SMB" (model choice, D210 Q5), of the 3375
/// command reject (Fig. 4-4 has no 3375).
#[test]
fn the_buffer_in_sense_id_and_read_device_characteristics() {
    let [a, b] = buffered();
    for (g, id) in [
        (a, [0xFF, 0x38, 0x80, 0xC3, 0x33, 0x80, 0x02]),
        (b, [0xFF, 0x38, 0x80, 0xC1, 0x33, 0x75, 0x00]),
    ] {
        let mut d = drive(g);
        let e = go(&mut d, &[ccw(0xE4, IN, 0, 7)], &[]);
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(0), END, 0),
            "{}",
            g.name
        );
        assert_eq!(bytes(&e.mem, u64::from(IN), 7), id, "{}", g.name);
    }
    // Fig. 4-4, the column A04/AA4/B04 with the buffer, as read from the
    // page images: byte 2 X'C3', the rest as without it.
    let mut fig = vec![0u8; 64];
    fig[..7].copy_from_slice(&[0x38, 0x80, 0xC3, 0x33, 0x80, 0x02, 0x00]);
    fig[10..42].copy_from_slice(&[
        0x20, 0x0E, 0x03, 0x75, 0x00, 0x0F, 0xDE, 0x00, 0xBB, 0x60, 0x04, 0x40, 0x01, 0x20, 0x01,
        0xEC, 0x00, 0xEC, 0x03, 0x75, 0x00, 0x0F, 0x03, 0x76, 0x00, 0x0F, 0xFF, 0xFD, 0x00, 0x0F,
        0x14, 0x0E,
    ]);
    let mut d = drive(a);
    let e = go(&mut d, &[ccw(0x64, IN, 0, 64)], &[]);
    assert_eq!((e.address, e.unit, e.channel), (after(0), END, 0));
    assert_eq!(bytes(&e.mem, u64::from(IN), 64), fig);
    let mut d = drive(b);
    let e = go(&mut d, &[ccw(0x03, 0, CC, 1), ccw(0x64, IN, 0, 64)], &[]);
    assert_eq!((e.address, e.unit), (after(1), UC));
    assert_eq!(e.sense, sense_3880(b, [CR, 0, 0], 1, (0, 0)));
}

/// Without the buffer, with feature 3005 too, the 3880 has no Define
/// Extent, Locate Record, Write Update Data, Write Update Key and Data or
/// Write CKD Next Track ([3880] pp. 4-23, 4-26, 4-85 to 4-87; D210 Q6);
/// with it, Locate Record Extended and Read Track are not the 3880's
/// either (Fig. 4-1): invalid command.
#[test]
fn the_3880_commands_without_the_buffer() {
    let d4 = MODELS_3380.iter().find(|m| m.id == "D").unwrap();
    let with_3005 = on_3880_3380(d4, Attachment3380::Feature3005).unwrap();
    let [a, b] = buffered();
    let cases = [
        (IBM_3380, &[0x63, 0x47, 0x85, 0x8D, 0x9D, 0x4B, 0xDE][..]),
        (IBM_3375, &[0x63, 0x47, 0x85, 0x8D, 0x9D][..]),
        (with_3005, &[0x63, 0x47, 0x85, 0x8D, 0x9D][..]),
        (a, &[0x4B, 0xDE][..]),
        (b, &[0x4B, 0xDE][..]),
    ];
    for (g, commands) in cases {
        for &command in commands {
            let mut d = drive(g);
            let e = go(
                &mut d,
                &[ccw(0x03, 0, CC, 1), ccw(command, OUT, SLI, 20)],
                &[(OUT, wide())],
            );
            let name = format!("{} {command:02X}", g.name);
            assert_eq!((e.address, e.unit), (after(1), UC), "{name}");
            assert_eq!(e.sense, sense_3880(g, [CR, 0, 0], 1, (0, 0)), "{name}");
        }
    }
    // With the buffer, the update writes outside a domain: message 2, as
    // on the 3990.
    let mut d = drive(a);
    let e = go(
        &mut d,
        &[ccw(0x03, 0, CC, 1), ccw(0x85, OUT, 0, 16)],
        &[(OUT, filled(0x5A, 16))],
    );
    assert_eq!((e.address, e.unit), (after(1), UC));
    assert_eq!(e.sense, sense_3880(a, [CR, 0, 0], 2, (0, 0)));
}

/// Define Extent on the 3880 ([3880] pp. 4-23 to 4-25, 4-109; D210):
/// byte 0 bits 2 and 6 zero, bit 5 for an extent with a CE or SA
/// cylinder; byte 1 X'C0'; no limit of the blocksize; bytes 4-7 zero; the
/// 3380's X'FFFD' in the end only. Message 4 after the parameters;
/// message 3 for fewer than 16 bytes; message 2 in initial status after a
/// Define Extent, Set File Mask or Space Count.
#[test]
fn define_extent_on_the_3880() {
    let [a, b] = buffered();
    let with = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut p = wide();
        f(&mut p);
        p
    };
    let to = |end: u16, mask: u8| dx(mask, 0xC0, 0, (0, 0), (end, 0));
    let cases: Vec<(Geometry, &str, Vec<u8>, u8)> = vec![
        (a, "valid", wide(), 0),
        (a, "byte 1 X'80'", with(&|p| p[1] = 0x80), 4),
        (
            a,
            "byte 1 X'E0', the 3990's CKD conversion",
            with(&|p| p[1] = 0xE0),
            4,
        ),
        (a, "byte 1 X'C1'", with(&|p| p[1] = 0xC1), 4),
        (a, "byte 0 bit 2", with(&|p| p[0] = 0x20), 4),
        (a, "byte 0 bit 6", with(&|p| p[0] = 0x02), 4),
        (a, "byte 0 bit 5", with(&|p| p[0] = 0x04), 0),
        (a, "byte 0 bit 7, PCI fetch", with(&|p| p[0] = 0x01), 0),
        (
            a,
            "blocksize 65,535: no limit stated",
            with(&|p| p[2..4].copy_from_slice(&[0xFF, 0xFF])),
            0,
        ),
        (a, "byte 4", with(&|p| p[4] = 1), 4),
        (
            a,
            "byte 7, the 3990's reserved byte",
            with(&|p| p[7] = 1),
            4,
        ),
        (a, "begin head 15", with(&|p| p[11] = 15), 4),
        (a, "end cylinder 3, beyond the volume", to(3, 0), 4),
        (a, "end before begin", dx(0, 0xC0, 0, (1, 0), (0, 14)), 4),
        (a, "the CE cylinder 886 without bit 5", to(886, 0x00), 4),
        (a, "the CE cylinder 886 with bit 5", to(886, 0x04), 0),
        (a, "cylinder 887", to(887, 0x04), 4),
        (
            a,
            "the SA cylinder X'FFFD' without bit 5",
            to(0xFFFD, 0x00),
            4,
        ),
        (a, "the SA cylinder X'FFFD' with bit 5", to(0xFFFD, 0x04), 0),
        (
            a,
            "X'FFFD' in the beginning",
            dx(0x04, 0xC0, 0, (0xFFFD, 0), (0xFFFD, 1)),
            4,
        ),
        (b, "valid", both(b), 0),
        (b, "the CE cylinder 960 without bit 5", to(960, 0x00), 4),
        (b, "the SA cylinder 961 with bit 5", to(961, 0x04), 0),
        (
            b,
            "the CE and SA cylinders with bit 5",
            dx(0x04, 0xC0, 0, (960, 0), (961, 11)),
            0,
        ),
        (b, "X'FFFD', not the 3375's", to(0xFFFD, 0x04), 4),
        (b, "begin head 12", dx(0, 0xC0, 0, (0, 12), (1, 11)), 4),
    ];
    for (g, name, p, message) in cases {
        let mut d = drive(g);
        let e = go(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, p)]);
        let name = format!("{}: {name}", g.name);
        if message == 0 {
            assert_eq!((e.address, e.unit, e.channel), (after(0), END, 0), "{name}");
        } else {
            assert_eq!(
                (e.address, e.unit, e.channel),
                (after(0), END | UC, 0),
                "{name}"
            );
            assert_eq!(
                e.sense,
                sense_3880(g, [CR, 0, 0], message, (0, 0)),
                "{name}"
            );
        }
    }
    // Fewer than 16 bytes: message 3.
    let mut d = drive(a);
    let e = go(&mut d, &[ccw(0x63, DX, SLI, 15)], &[(DX, both(a))]);
    assert_eq!((e.address, e.unit), (after(0), END | UC));
    assert_eq!(e.sense, sense_3880(a, [CR, 0, 0], 3, (0, 0)));
    // "must not be preceded by another Define Extent, Set File Mask, or
    // Space Count command in the same chain"; Set File Mask and Read IPL
    // must not follow it (pp. 4-13, 4-56): message 2 in initial status.
    for (name, ccws) in [
        (
            "Define Extent twice",
            [ccw(0x63, DX, CC, 16), ccw(0x63, DX, 0, 16)],
        ),
        (
            "Set File Mask, Define Extent",
            [ccw(0x1F, MASK, CC, 1), ccw(0x63, DX, 0, 16)],
        ),
        (
            "Space Count, Define Extent",
            [ccw(0x0F, SEARCH, CC, 3), ccw(0x63, DX, 0, 16)],
        ),
        (
            "Define Extent, Set File Mask",
            [ccw(0x63, DX, CC, 16), ccw(0x1F, MASK, 0, 1)],
        ),
        (
            "Define Extent, Read IPL",
            [ccw(0x63, DX, CC, 16), ccw(0x02, IN, SLI, 4)],
        ),
    ] {
        let mut d = drive(a);
        let e = go(
            &mut d,
            &ccws,
            &[(DX, both(a)), (MASK, vec![0]), (SEARCH, vec![0, 0, 16])],
        );
        assert_eq!((e.address, e.unit), (after(1), UC), "{name}");
        assert_eq!(e.sense, sense_3880(a, [CR, 0, 0], 2, (0, 0)), "{name}");
    }
    // Read IPL, then Define Extent: the 3880 names no rule against it.
    let mut d = drive(a);
    let e = go(
        &mut d,
        &[ccw(0x02, IN, CC | SLI, 4), ccw(0x63, DX, 0, 16)],
        &[(DX, both(a))],
    );
    assert_eq!((e.address, e.unit), (after(1), END));
}

/// The extent outside a domain on the 3880: a Seek or a Recalibrate to a
/// track outside it is file protected ([3880] pp. 4-4, 4-6, 4-25).
#[test]
fn the_3880_extent_bounds_seeks() {
    let [a, _] = buffered();
    let mut d = drive(a);
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x07, SEEK, 0, 6)],
        &[(DX, dx(0, 0xC0, 0, (0, 1), (0, 2))), (SEEK, seek_arg(0, 3))],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_3880(a, [0, FILE_PROTECTED, 0], 0, (0, 0)));
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x13, 0, 0, 1)],
        &[(DX, dx(0, 0xC0, 0, (0, 1), (0, 2)))],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_3880(a, [0, FILE_PROTECTED, 0], 0, (0, 0)));
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x07, SEEK, 0, 6)],
        &[(DX, dx(0, 0xC0, 0, (0, 1), (0, 2))), (SEEK, seek_arg(0, 2))],
    );
    assert_eq!((e.address, e.unit), (after(1), END));
}

/// Locate Record on the 3880 ([3880] pp. 4-26 to 4-32; D210): the
/// operations 00, 01, 03, 06 and 0B; the modifiers "previous" (Orient and
/// Read Data) and "search on home address" (Orient, Format Write and Read
/// Data), not both; byte 1 bit 0 only; byte 2 zero; byte 3 zero for
/// Orient only; the transfer length factor with bit 0 only, nonzero, with
/// no upper limit; an Orient's bytes 14-15 zero; the sector, but not for
/// Write Track. Message 4 after the parameters.
#[test]
fn locate_record_on_the_3880() {
    let [g, _] = buffered();
    let read = || lr(0x06, 0x00, 1, (0, 1), 1, 0xFF, 0);
    let cases: Vec<(&str, Vec<u8>, u8)> = vec![
        ("Read Data", read(), 0),
        ("Orient", lr(0x00, 0, 0, (0, 1), 1, 0xFF, 0), 0),
        ("Write Data", lr(0x01, 0, 1, (0, 1), 1, 0xFF, 0), 0),
        ("Format Write", lr(0x03, 0, 1, (0, 1), 1, 0xFF, 0), 0),
        ("Write Track", lr(0x0B, 0, 1, (0, 1), 0, 0xFF, 0), 0),
        (
            "Read Tracks, the 3990's",
            lr(0x0C, 0, 1, (0, 1), 1, 0xFF, 0),
            4,
        ),
        ("Read, the 3990's", lr(0x16, 0, 1, (0, 1), 1, 0xFF, 0), 4),
        ("byte 0 bit 2", lr(0x26, 0, 1, (0, 1), 1, 0xFF, 0), 4),
        ("previous, Read Data", lr(0x86, 0, 1, (0, 1), 1, 0xFF, 0), 0),
        ("previous, Orient", lr(0x80, 0, 0, (0, 1), 1, 0xFF, 0), 0),
        (
            "previous, Write Data",
            lr(0x81, 0, 1, (0, 1), 1, 0xFF, 0),
            4,
        ),
        (
            "previous, Format Write",
            lr(0x83, 0, 1, (0, 1), 1, 0xFF, 0),
            4,
        ),
        (
            "search on HA, Read Data",
            lr(0x46, 0, 1, (0, 1), 0, 0xFF, 0),
            0,
        ),
        (
            "search on HA, Format Write",
            lr(0x43, 0, 1, (0, 1), 0, 0xFF, 0),
            0,
        ),
        (
            "search on HA, Write Data",
            lr(0x41, 0, 1, (0, 1), 0, 0xFF, 0),
            4,
        ),
        (
            "search on HA, Write Track",
            lr(0x4B, 0, 1, (0, 1), 0, 0xFF, 0),
            4,
        ),
        ("both modifiers", lr(0xC6, 0, 1, (0, 1), 1, 0xFF, 0), 4),
        (
            "byte 1 bit 7, the 3990's Read Count suffix",
            lr(0x06, 0x01, 2, (0, 1), 1, 0xFF, 0),
            4,
        ),
        ("byte 1 bit 1", lr(0x06, 0x40, 1, (0, 1), 1, 0xFF, 0), 4),
        ("TLF with bit 0", lr(0x06, 0x80, 1, (0, 1), 1, 0xFF, 16), 0),
        (
            "TLF 65,535: no upper limit",
            lr(0x06, 0x80, 1, (0, 1), 1, 0xFF, 0xFFFF),
            0,
        ),
        (
            "bit 0 without a TLF",
            lr(0x06, 0x80, 1, (0, 1), 1, 0xFF, 0),
            4,
        ),
        (
            "a TLF without bit 0",
            lr(0x06, 0, 1, (0, 1), 1, 0xFF, 16),
            4,
        ),
        (
            "byte 2",
            [vec![0x06, 0, 1], read()[3..].to_vec()].concat(),
            4,
        ),
        ("Read Data, count 0", lr(0x06, 0, 0, (0, 1), 1, 0xFF, 0), 4),
        ("Orient, count 1", lr(0x00, 0, 1, (0, 1), 1, 0xFF, 0), 4),
        (
            "Orient with a TLF",
            lr(0x00, 0x80, 0, (0, 1), 1, 0xFF, 16),
            4,
        ),
        ("seek head 15", lr(0x06, 0, 1, (0, 15), 1, 0xFF, 0), 4),
        ("seek cylinder 3", lr(0x06, 0, 1, (3, 0), 1, 0xFF, 0), 4),
        ("sector 221", lr(0x06, 0, 1, (0, 1), 1, 221, 0), 0),
        ("sector 222", lr(0x06, 0, 1, (0, 1), 1, 222, 0), 4),
        (
            "Write Track ignores the sector",
            lr(0x0B, 0, 1, (0, 1), 0, 222, 0),
            0,
        ),
    ];
    for (name, p, message) in cases {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, 0, 16)],
            &[(DX, dx(0xC0, 0xC0, 0, (0, 0), (1, g.heads - 1))), (LR, p)],
        );
        if message == 0 {
            assert_eq!((e.address, e.unit, e.channel), (after(1), END, 0), "{name}");
        } else {
            assert_eq!(
                (e.address, e.unit, e.channel),
                (after(1), END | UC, 0),
                "{name}"
            );
            assert_eq!(
                e.sense,
                sense_3880(g, [CR, 0, 0], message, (0, 0)),
                "{name}"
            );
        }
    }
    // "must be preceded by a Read IPL or Define Extent command in the same
    // chain": message 2 in initial status.
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[ccw(0x03, 0, CC, 1), ccw(0x47, LR, 0, 16)],
        &[(LR, read())],
    );
    assert_eq!((e.address, e.unit), (after(1), UC));
    assert_eq!(e.sense, sense_3880(g, [CR, 0, 0], 2, (0, 0)));
    // Fewer than 16 bytes: message 3.
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, SLI, 15)],
        &[(DX, both(g)), (LR, read())],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_3880(g, [CR, 0, 0], 3, (0, 0)));
    // The seek address outside the extent: file protected.
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, 0, 16)],
        &[
            (DX, dx(0, 0xC0, 0, (0, 0), (0, 1))),
            (LR, lr(0x06, 0, 1, (0, 2), 1, 0xFF, 0)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_3880(g, [0, FILE_PROTECTED, 0], 0, (0, 0)));
    // Write Data that the file mask inhibits ('01'): command reject, as on
    // the 3990 (D210 Q4).
    let e = go(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, 0, 16)],
        &[
            (DX, dx(0x40, 0xC0, 0, (0, 0), (1, g.heads - 1))),
            (LR, lr(0x01, 0, 1, (0, 1), 1, 0xFF, 0)),
        ],
    );
    assert_eq!((e.address, e.unit), (after(1), END | UC));
    assert_eq!(e.sense, sense_3880(g, [CR, 0, 0], 2, (0, 0)));
}

/// Reads in a domain on the 3880: "previous" leaves the record found for
/// the next one, "search on home address" orients after the home address.
#[test]
fn the_3880_modifiers_in_a_domain() {
    for g in buffered() {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x06, IN, 0, 16),
            ],
            &[(DX, both(g)), (LR, lr(0x86, 0, 1, (0, 1), 1, 0xFF, 0))],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "{}",
            g.name
        );
        assert_eq!(
            bytes(&e.mem, u64::from(IN), 16),
            filled(0xB5, 16),
            "{}",
            g.name
        );
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x16, IN, 0, 16),
            ],
            &[(DX, both(g)), (LR, lr(0x46, 0, 1, (0, 1), 0, 0xFF, 0))],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "{}",
            g.name
        );
        assert_eq!(
            bytes(&e.mem, u64::from(IN), 16),
            [vec![0, 0, 0, 1, 0, 0, 0, 8], vec![0; 8]].concat(),
            "{}",
            g.name
        );
    }
}

/// Update writes on the 3880 (pp. 4-28, 4-32): the blocksize as given,
/// zero included, or the transfer length factor, which a later Locate
/// Record without one takes over; a record of another length is an intent
/// violation, and so is Write Track's R0 whose data is not 8 bytes.
#[test]
fn the_3880_update_writes() {
    for g in buffered() {
        // The transfer length factor, retained for the next Locate Record.
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, CC, 16),
                ccw(0x47, LR2, CC, 16),
                ccw(0x05, OUT + 16, 0, 16),
            ],
            &[
                (DX, both(g)),
                (LR, lr(0x01, 0x80, 1, (0, 1), 1, 0xFF, 16)),
                (LR2, lr(0x01, 0, 1, (0, 1), 2, 0xFF, 0)),
                (OUT, [filled(0x5A, 16), filled(0x6A, 16)].concat()),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(4), END, 0),
            "{}",
            g.name
        );
        let track = records(&mut d, (0, 1));
        assert_eq!(track[1], (1, 0, filled(0x5A, 16)), "{}", g.name);
        assert_eq!(track[2], (2, 0, filled(0x6A, 16)), "{}", g.name);
        // Blocksize 0, no transfer length factor: intent violation, the
        // record kept.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, 0, 16),
            ],
            &[
                (DX, both(g)),
                (LR, lr(0x01, 0, 1, (0, 1), 3, 0xFF, 0)),
                (OUT, filled(0x7A, 16)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END | UC), "{}", g.name);
        assert_eq!(e.sense, sense_3880(g, INTENT, 0, (0, 1)), "{}", g.name);
        assert_eq!(records(&mut d, (0, 1))[3], (3, 0, filled(0xC5, 16)));
        // Write Track: R0's data, then a record.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, CC, 8),
                ccw(0x1D, OUT + 8, 0, 24),
            ],
            &[
                (DX, both(g)),
                (LR, lr(0x0B, 0, 2, (0, 2), 0, 0, 0)),
                (
                    OUT,
                    [
                        filled(0x11, 8),
                        vec![0, 0, 0, 2, 1, 0, 0, 16],
                        filled(0x22, 16),
                    ]
                    .concat(),
                ),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(3), END, 0),
            "{}",
            g.name
        );
        assert_eq!(
            records(&mut d, (0, 2)),
            vec![(0, 0, filled(0x11, 8)), (1, 0, filled(0x22, 16))],
            "{}",
            g.name
        );
        // R0 of 16 bytes, written in a Format Write domain on its home
        // address; then Write Track: intent violation.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x15, OUT, 0, 24),
            ],
            &[
                (DX, dx(0xC0, 0xC0, 0, (0, 0), (1, g.heads - 1))),
                (LR, lr(0x43, 0, 1, (0, 2), 0, 0xFF, 0)),
                (
                    OUT,
                    [vec![0, 0, 0, 2, 0, 0, 0, 16], filled(0x33, 16)].concat(),
                ),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "{}",
            g.name
        );
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, 0, 8),
            ],
            &[
                (DX, both(g)),
                (LR, lr(0x0B, 0, 1, (0, 2), 0, 0, 0)),
                (OUT, filled(0x44, 8)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END | UC), "{}", g.name);
        assert_eq!(e.sense, sense_3880(g, INTENT, 0, (0, 2)), "{}", g.name);
    }
}

/// The access moves of the usage counts on the 3880 with the buffer (D195
/// Q1, N113): Locate Record's seek to another cylinder is one, and a read
/// domain that goes on to the next cylinder makes one more; the 3380 adds
/// them at the program's end.
#[test]
fn the_3880s_access_moves_in_a_domain() {
    for g in buffered() {
        let mut d = drive(g);
        // R1 of 16 bytes X'E5' on the last track of cylinder 0.
        let last = g.heads - 1;
        let [h0, h1] = last.to_be_bytes();
        let mut record = vec![0, 0, h0, h1, 1, 0, 0, 16];
        record.extend([0xE5; 16]);
        let e = go(
            &mut d,
            &[
                ccw(0x07, SEEK, CC, 6),
                ccw(0x31, SEARCH, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, OUT, 0, 24),
            ],
            &[
                (SEEK, seek_arg(0, last)),
                (SEARCH, vec![0, 0, h0, h1, 0]),
                (OUT, record),
            ],
        );
        assert_eq!(e.unit, END, "{}", g.name);
        // Read and Reset Buffered Log: the bytes read in bytes 8-11, the
        // access moves in bytes 16-17.
        let log = |d: &mut Drive| {
            let e = go(d, &[ccw(0xA4, IN, 0, 24)], &[]);
            let b = bytes(&e.mem, u64::from(IN), 24);
            (
                u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                u16::from_be_bytes([b[16], b[17]]),
            )
        };
        log(&mut d);
        // Orient on cylinder 1: one move, nothing read.
        let e = go(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x47, LR, 0, 16)],
            &[(DX, both(g)), (LR, lr(0x00, 0, 0, (1, 0), 1, 0xFF, 0))],
        );
        // Channel end; device end when the access mechanism is there.
        assert_eq!(e.unit & UC, 0, "{}", g.name);
        assert_eq!(log(&mut d), (0, 1), "{}", g.name);
        // Two records from the last track of cylinder 0, the second read
        // multitrack: back to cylinder 0, then on to cylinder 1 in the
        // domain.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x06, IN, CC, 16),
                ccw(0x86, IN + 0x100, 0, 4096),
            ],
            &[(DX, both(g)), (LR, lr(0x06, 0, 2, (0, last), 1, 0xFF, 0))],
        );
        assert_eq!((e.address, e.unit), (after(3), END), "{}", g.name);
        assert_eq!(bytes(&e.mem, u64::from(IN), 16), [0xE5; 16], "{}", g.name);
        assert_eq!(log(&mut d), (16 + 4096, 2), "{}", g.name);
    }
}

/// Write Update Data and Write CKD Next Track on the 3880: the head
/// switch to a track with no record after its home address is an intent
/// violation ([3880] pp. 11-5, 12-5); past the extent's end, file
/// protected (model choice, D210 Q3).
#[test]
fn the_3880_head_switch_to_an_empty_track() {
    for g in buffered() {
        let mut d = drive(g);
        // Track 0/3 without R0: Write Home Address alone in a Format
        // Write domain.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x19, OUT, 0, 5),
            ],
            &[
                (DX, dx(0xC0, 0xC0, 0, (0, 0), (1, g.heads - 1))),
                (LR, lr(0x43, 0, 1, (0, 3), 0, 0xFF, 0)),
                (OUT, vec![0, 0, 0, 0, 3]),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "{} {:02X?}",
            g.name,
            e.sense
        );
        assert_eq!(records(&mut d, (0, 3)), vec![], "{}", g.name);
        let blocks = dx(0, 0xC0, 16, (0, 0), (1, g.heads - 1));
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x85, OUT, CC, 16),
                ccw(0x85, OUT, 0, 16),
            ],
            &[
                (DX, blocks.clone()),
                (LR, lr(0x01, 0, 2, (0, 2), 1, 0xFF, 0)),
                (OUT, filled(0x5A, 16)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(3), END | UC), "85 {}", g.name);
        assert_eq!(e.sense, sense_3880(g, INTENT, 0, (0, 3)), "85 {}", g.name);
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x1D, OUT, CC, 24),
                ccw(0x9D, OUT + 24, 0, 24),
            ],
            &[
                (DX, blocks.clone()),
                (LR, lr(0x03, 0, 2, (0, 2), 1, 0xFF, 0)),
                (
                    OUT,
                    [
                        vec![0, 0, 0, 2, 2, 0, 0, 16],
                        filled(0x6A, 16),
                        vec![0, 0, 0, 3, 1, 0, 0, 16],
                        filled(0x7A, 16),
                    ]
                    .concat(),
                ),
            ],
        );
        assert_eq!((e.address, e.unit), (after(3), END | UC), "9D {}", g.name);
        assert_eq!(e.sense, sense_3880(g, INTENT, 0, (0, 3)), "9D {}", g.name);
        // Write CKD Next Track at the extent's end.
        let e = go(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(0x1D, OUT, CC, 24),
                ccw(0x9D, OUT + 24, 0, 24),
            ],
            &[
                (DX, dx(0, 0xC0, 16, (0, 0), (0, 2))),
                (LR, lr(0x03, 0, 2, (0, 2), 2, 0xFF, 0)),
                (
                    OUT,
                    [
                        vec![0, 0, 0, 2, 3, 0, 0, 16],
                        filled(0x6A, 16),
                        vec![0, 0, 0, 3, 1, 0, 0, 16],
                        filled(0x7A, 16),
                    ]
                    .concat(),
                ),
            ],
        );
        assert_eq!((e.address, e.unit), (after(3), END | UC), "{}", g.name);
        assert_eq!(
            e.sense,
            sense_3880(g, [0, FILE_PROTECTED, 0], 0, (0, 2)),
            "{}",
            g.name
        );
    }
}

/// An Orient's search on the 3880 is made by the next command unless it
/// is a control command other than Space Count, a sense command, Read
/// Sector or Read IPL ([3880] p. 4-27): a write after it writes the record
/// found; Read Sector makes no search; Space Count does.
#[test]
fn the_3880_orient() {
    let [g, _] = buffered();
    let mut d = drive(g);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x05, OUT, 0, 16),
        ],
        &[
            (DX, both(g)),
            (LR, lr(0x00, 0, 0, (0, 1), 2, 0xFF, 0)),
            (OUT, filled(0x5A, 16)),
        ],
    );
    assert_eq!((e.address, e.unit, e.channel), (after(2), END, 0));
    assert_eq!(records(&mut d, (0, 1))[2], (2, 0, filled(0x5A, 16)));
    let missing = lr(0x00, 0, 0, (0, 1), 9, 0xFF, 0);
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x22, IN, 0, 1),
        ],
        &[(DX, both(g)), (LR, missing.clone())],
    );
    assert_eq!(
        (e.address, e.unit),
        (after(2), END),
        "Read Sector {:02X?}",
        e.sense
    );
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x0F, SEARCH, 0, 3),
        ],
        &[(DX, both(g)), (LR, missing), (SEARCH, vec![0, 0, 16])],
    );
    assert_eq!((e.address, e.unit), (after(2), END | UC), "Space Count");
    assert_eq!(e.sense, sense_3880(g, [0, NO_RECORD_FOUND, 0], 0, (0, 1)));
}

/// Read IPL with the buffer "is executed as though it was preceded by a
/// Define Extent command with a mask byte of X'00', a global attributes
/// byte of X'C0', a block size of X'00', and an extent that includes the
/// entire volume" ([3880] p. 4-56): an update write needs a transfer
/// length factor, which the chain then retains.
#[test]
fn the_3880_locate_record_after_read_ipl() {
    for g in buffered() {
        let mut d = drive(g);
        let e = go(
            &mut d,
            &[
                ccw(0x02, IN, CC, 24),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, CC, 16),
                ccw(0x47, LR2, CC, 16),
                ccw(0x05, OUT, 0, 16),
            ],
            &[
                (LR, lr(0x01, 0x80, 1, (0, 1), 1, 0xFF, 16)),
                (LR2, lr(0x01, 0, 1, (0, 1), 2, 0xFF, 0)),
                (OUT, filled(0x5A, 16)),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(4), END, 0),
            "{}",
            g.name
        );
        assert_eq!(bytes(&e.mem, u64::from(IN), 24), filled(0xE1, 24));
        let e = go(
            &mut d,
            &[
                ccw(0x02, IN, CC, 24),
                ccw(0x47, LR, CC, 16),
                ccw(0x05, OUT, 0, 16),
            ],
            &[
                (LR, lr(0x01, 0, 1, (0, 1), 3, 0xFF, 0)),
                (OUT, filled(0x6A, 16)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END | UC), "{}", g.name);
        assert_eq!(e.sense, sense_3880(g, INTENT, 0, (0, 1)), "{}", g.name);
    }
}

/// The channel programs of VM's CP (as in [`the_vm_cp_channel_programs`])
/// on a 3880 with the buffer, whose Sense ID byte 3 X'C3' or X'C1' CP
/// copies into RDEVMDL (from the CP sources): DMKPAG's paging, DMKCKN's
/// checkpoint, DMKDMP's dump with the transfer length factor, and
/// DMKCCD's rewritten Read IPL in the 3380's form.
#[test]
fn the_vm_cp_channel_programs_on_the_3880() {
    for g in buffered() {
        let page = |byte: u8| filled(byte, 4096);
        let mut d = drive(g);
        let extent = dx(0x00, 0xC0, 4096, (1, 0), (1, 0));
        let dx_lr = |command: u8, at: u32, count: u16| {
            [
                ccw(0x63, DX, CC, 16),
                ccw(0x47, LR, CC, 16),
                ccw(command, at, 0, count),
            ]
        };
        // DMKPAG: Write Data, then Read Data, of a 4,096-byte slot.
        let e = go(
            &mut d,
            &dx_lr(0x05, OUT, 4096),
            &[
                (DX, extent.clone()),
                (LR, lr(0x01, 0, 1, (1, 0), 2, 0xFF, 0)),
                (OUT, page(0x5A)),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "DMKPAG {}",
            g.name
        );
        let e = go(
            &mut d,
            &dx_lr(0x06, IN, 4096),
            &[
                (DX, extent.clone()),
                (LR, lr(0x06, 0, 1, (1, 0), 2, 0xFF, 0)),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "DMKPAG {}",
            g.name
        );
        assert_eq!(
            bytes(&e.mem, u64::from(IN), 4096),
            page(0x5A),
            "DMKPAG {}",
            g.name
        );
        // HPO 4.2's DMKPAG: mask X'C0'.
        let mut hpo = extent.clone();
        hpo[0] = 0xC0;
        let e = go(
            &mut d,
            &dx_lr(0x06, IN, 4096),
            &[(DX, hpo), (LR, lr(0x06, 0, 1, (1, 0), 1, 0xFF, 0))],
        );
        assert_eq!(
            (e.address, e.unit),
            (after(2), END),
            "HPO DMKPAG {}",
            g.name
        );
        assert_eq!(bytes(&e.mem, u64::from(IN), 4096), page(0xF1));
        // DMKCKN: Write Data, aux X'00'.
        let e = go(
            &mut d,
            &dx_lr(0x05, OUT, 4096),
            &[
                (DX, extent.clone()),
                (LR, lr(0x01, 0, 1, (1, 0), 1, 0xFF, 0)),
                (OUT, page(0x6A)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END), "DMKCKN {}", g.name);
        // DMKDMP: Write Data, aux X'80' with the transfer length factor.
        let e = go(
            &mut d,
            &dx_lr(0x05, OUT, 4096),
            &[
                (DX, extent.clone()),
                (LR, lr(0x01, 0x80, 1, (1, 0), 2, 0xFF, 4096)),
                (OUT, page(0x7A)),
            ],
        );
        assert_eq!((e.address, e.unit), (after(2), END), "DMKDMP {}", g.name);
        let slots = records(&mut d, (1, 0));
        assert_eq!(slots[1], (1, 0, page(0x6A)), "DMKCKN {}", g.name);
        assert_eq!(slots[2], (2, 0, page(0x7A)), "DMKDMP {}", g.name);
        // DMKCCD: Define Extent with only byte 1 X'C0' over the minidisk,
        // Read Data of R1 with aux X'80'.
        let e = go(
            &mut d,
            &dx_lr(0x06, IN, 24),
            &[
                (DX, dx(0x00, 0xC0, 0, (0, 0), (0, 11))),
                (LR, lr(0x06, 0x80, 1, (0, 0), 1, 0xFF, 24)),
            ],
        );
        assert_eq!(
            (e.address, e.unit, e.channel),
            (after(2), END, 0),
            "DMKCCD {}",
            g.name
        );
        assert_eq!(
            bytes(&e.mem, u64::from(IN), 24),
            filled(0xE1, 24),
            "DMKCCD {}",
            g.name
        );
    }
}

/// N59 as amended by D194 Q4: a write in a domain on a read-only 3380
/// with the speed matching buffer, every path of whose storage director
/// is in the inhibit-write state, ends with channel end, device end and
/// unit check, equipment check and write inhibited, format 2, message 8;
/// the record is kept. On the 3990, unit check in initial status, format
/// 0, message 0, as before.
#[test]
fn read_only_write_in_a_domain() {
    let g = with_speed_matching_buffer(IBM_3380);
    let mut d = drive(g).with_read_only();
    let before = records(&mut d, (0, 1))[1].clone();
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x05, OUT, 0, 16),
        ],
        &[
            (DX, both(g)),
            (LR, lr(0x01, 0x80, 1, (0, 1), 1, 0xFF, 16)),
            (OUT, filled(0x5A, 16)),
        ],
    );
    assert_eq!(
        (e.address, e.unit, e.channel),
        (after(2), END | UC, channel::INCORRECT_LENGTH)
    );
    assert_eq!(
        e.sense,
        sense_3880(g, [EQUIPMENT_CHECK, WRITE_INHIBITED, 0], 0x28, (0, 1))
    );
    assert_eq!(records(&mut d, (0, 1))[1], before);
    let g = IBM_3390;
    let mut d = drive(g).with_read_only();
    let e = go(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x47, LR, CC, 16),
            ccw(0x05, OUT, 0, 16),
        ],
        &[
            (DX, wide()),
            (LR, lr(0x01, 0, 1, (0, 1), 1, 0xFF, 0)),
            (OUT, filled(0x5A, 16)),
        ],
    );
    assert_eq!((e.address, e.unit, e.channel), (after(2), UC, 0));
    assert_eq!(
        e.sense,
        sense_at(g, EQUIPMENT_CHECK, WRITE_INHIBITED, 0, (0, 1))
    );
}
