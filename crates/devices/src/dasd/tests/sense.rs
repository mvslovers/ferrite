//! The 3990's 32 sense bytes in the 24-byte compatibility format
//! (D190), one image per case: a unit check on the 3390 and on the
//! 3380, a Sense with no unit check before it, and the 3390's own
//! equipment check (N108).

use super::*;

const UC: u8 = unit::UNIT_CHECK;

/// Bytes from hexadecimal digits, blanks between them ignored.
fn hex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    digits
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

/// A drive of `g` with `cylinders` cylinders behind the 3990 at drive 3,
/// device 183 on a control unit whose lowest device number is 180: unit
/// address X'83', SSID X'0180'.
fn drive(g: Geometry, cylinders: u32) -> Drive {
    let header = Header {
        heads: 15,
        track_size: if g.image_type == 0x90 { 56_832 } else { 47_616 },
        device_type: g.image_type,
        serial: *b"000000000183",
    };
    let image = CkdImage::create_compressed(
        Cursor::new(Vec::new()),
        header,
        cylinders,
        ferrite_media::ckd::Format::Compressed,
        ferrite_media::ckd::Compression::None,
    )
    .unwrap();
    Dasd::new(image, g, 3)
        .unwrap()
        .with_identity(0x183, 0x83, 0x180)
}

/// Seeks to `(c, h)`: the program ends normally.
fn seek(d: &mut dyn Device, c: u16, h: u16) {
    let (s, _) = run(d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &seek_arg(c, h))]);
    assert_eq!(csw(s), (0x108, END, 0), "seek to {c}/{h}");
}

/// A Seek to `(c, h)` outside the volume: command reject, format 0,
/// message 4, the access mechanism where it was.
fn rejected_seek(d: &mut dyn Device, c: u16, h: u16) {
    let (s, _) = run(d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &seek_arg(c, h))]);
    assert_eq!(csw(s), (0x108, END | UC, 0), "seek to {c}/{h}");
}

/// The 32 bytes a Sense reads.
fn sense32(d: &mut dyn Device) -> Vec<u8> {
    let (s, mem) = run(d, &[ccw(0x04, 0x2000, 0, 32)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    bytes(&mem, 0x2000, 32)
}

/// A unit check on the 3390 model 9 beyond cylinder 4095 ([3990] 5.2,
/// Tables 74, 77-80, 82, 83): command reject, format 0, message 4; byte 4
/// the device address X'03' (Table 77); bytes 5 and 6 X'FF' (5.2.4,
/// 5.2.5); bytes 15-19 the serial number '000001', plant 0, sequence
/// number X'000180'; byte 20 X'FF', byte 21 the SSID's low byte; byte 27
/// the 24-byte format with bytes 4 and 29-31 valid; bytes 29-31 the
/// cylinder X'1234' (bits 2-3 of byte 29 its 8192 and 4096, GA32-0274-05
/// 4.2.1.12) and head 5.
#[test]
fn a_unit_check_on_the_3390() {
    let mut d = drive(IBM_3390_9, 5000);
    seek(&mut d, 0x1234, 5);
    rejected_seek(&mut d, 6000, 0);
    assert_eq!(
        sense32(&mut d),
        hex("80000000 03FFFF04 00000000 00000004 00000180 FF800000 000000E0 00123405")
    );
    // No record found on a 3390 model 2 at cylinder 1, head 2: a search
    // for R5, which the track does not have; format 0, message 0.
    let mut d = drive(IBM_3390_2, 3);
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x06, 0x2000, 0, 16),
        ],
        &[(0x1000, &seek_arg(1, 2)), (0x1008, &[0, 1, 0, 2, 5])],
    );
    assert_eq!(csw(s).1 & UC, UC);
    assert_eq!(
        sense32(&mut d),
        hex("00080000 03010200 00000000 00000004 00000180 FF800000 000000E0 00000102")
    );
}

/// A unit check on the 3380 A behind the 3990 (Table 75): byte 4 bit 0
/// one and the unit address's low four bits, the cylinder's bits 2048 to
/// 256 in byte 6 (Table 79), byte 20 the controller ID zero (Table 83).
#[test]
fn a_unit_check_on_the_3380() {
    let mut d = drive(on_3990(IBM_3380), 300);
    seek(&mut d, 0x105, 7);
    rejected_seek(&mut d, 400, 0);
    assert_eq!(
        sense32(&mut d),
        hex("80000000 83051704 00000000 00000004 00000180 00800000 000000E0 00010507")
    );
}

/// Byte 4 of each model (Tables 75-77): the 3380 A, D and E with bit 0
/// one and bit 1 for the D and E, the device in bits 4-7; the 3380 J and
/// K and the 3390 with controller 0, the string and the device in bits
/// 2-7.
#[test]
fn byte_4_by_the_model() {
    for (g, byte4) in [
        (on_3990(IBM_3380), 0x83),
        (IBM_3380_D, 0xC3),
        (IBM_3380_E, 0xC3),
        (IBM_3380_J, 0x03),
        (IBM_3380_K, 0x03),
        (IBM_3390, 0x03),
        (IBM_3390_2, 0x03),
        (IBM_3390_3, 0x03),
        (IBM_3390_9, 0x03),
    ] {
        let mut d = drive(g, 3);
        rejected_seek(&mut d, 4, 0);
        assert_eq!(sense32(&mut d)[4], byte4, "{}", g.name);
    }
    // A unit address of the second string: bit 2.
    let header = Header {
        heads: 15,
        track_size: 56_832,
        device_type: 0x90,
        serial: *b"000000000001",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 1).unwrap();
    let mut d = Dasd::new(image, IBM_3390, 5)
        .unwrap()
        .with_identity(0x1A5, 0xA5, 0x180);
    rejected_seek(&mut d, 4, 0);
    assert_eq!(sense32(&mut d)[4], 0x25);
}

/// A Sense with no unit check before it ([3990] 4.10.1): format 0, message
/// 0, "the remaining bytes contain zero, except for bytes 20-21 (the
/// subsystem identifier) and bytes 26-27 (configuration data)"; byte 27
/// the format alone. The same after a unit check's sense was read, and
/// in the bytes Device Reserve and Device Release read.
#[test]
fn a_sense_without_a_unit_check() {
    let none = hex("00000000 00000000 00000000 00000000 00000000 01800000 00000080 00000000");
    for g in [IBM_3390, on_3990(IBM_3380)] {
        let mut d = drive(g, 3);
        seek(&mut d, 2, 3);
        assert_eq!(sense32(&mut d), none, "{}", g.name);
        rejected_seek(&mut d, 4, 0);
        assert_eq!(sense32(&mut d)[0], COMMAND_REJECT, "{}", g.name);
        assert_eq!(sense32(&mut d), none, "{}", g.name);
        for command in [0xB4, 0x94] {
            let (s, mem) = run(&mut d, &[ccw(command, 0x2000, 0, 32)], &[]);
            assert_eq!(csw(s), (0x108, END, 0), "{} {command:02X}", g.name);
            assert_eq!(bytes(&mem, 0x2000, 32), none, "{} {command:02X}", g.name);
        }
    }
}

/// The image file's equipment check on a 3390 (N108): format 1, message 0,
/// in the 24-byte format as on the 3380, bytes 8-23 zero.
#[test]
fn the_image_files_equipment_check_on_a_3390() {
    use std::sync::atomic::Ordering;
    let header = Header {
        heads: 15,
        track_size: 56_832,
        device_type: 0x90,
        serial: *b"000000000001",
    };
    let disk = Disk::default();
    let image = CkdImage::create(disk.clone(), header, 3).unwrap();
    let mut d = Dasd::new(image, IBM_3390, 3)
        .unwrap()
        .with_identity(0x183, 0x83, 0x180);
    disk.fail.store(true, Ordering::Relaxed);
    // R1 after R0 on cylinder 2, head 3: the track cannot be written.
    let mut count_and_data = vec![0, 2, 0, 3, 1, 0, 0, 8];
    count_and_data.extend([0x5A; 8]);
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x1D, 0x1010, 0, 16),
        ],
        &[
            (0x1000, &seek_arg(2, 3)),
            (0x1008, &[0, 2, 0, 3, 0]),
            (0x1010, &count_and_data),
        ],
    );
    assert_eq!(csw(s).1 & UC, UC);
    assert_eq!(
        sense32(&mut d),
        hex("10000000 03020310 00000000 00000000 00000000 00000000 000000E0 00000203")
    );
}

/// Read Device Characteristics byte 9 as Tables 159 and 162 print it
/// (D190 Q6): bit 7, 32 sense bytes in the 24-byte format, one on the
/// 3380 and zero on the 3390.
#[test]
fn rdc_byte_9() {
    for (g, byte9) in [
        (on_3990(IBM_3380), 0x03),
        (IBM_3380_K, 0x03),
        (IBM_3390, 0x02),
        (IBM_3390_9, 0x02),
    ] {
        assert_eq!(g.characteristics.unwrap()[9], byte9, "{}", g.name);
    }
}
