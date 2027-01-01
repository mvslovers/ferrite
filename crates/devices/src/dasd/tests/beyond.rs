//! The CE and SA tracks beyond the image (D219): seeks to every cylinder
//! of p. 4-6's chart on full-size images, with bit 5 and with feature
//! 3005's authorization '10'; a track never written; the tracks file,
//! written at the program's end and read by the next drive; shadow
//! layers; a read-only drive; the home address flags of a chart track in
//! the sidecar; and the checks of the power-on reset.

use super::*;

const UC: u8 = unit::UNIT_CHECK;

/// A compressed image of `cylinders` for `g`, empty tracks taking no
/// space: a drive at address 0.
fn drive(g: Geometry, cylinders: u32) -> Drive {
    let (heads, track_size) = match g.image_type {
        0x40 => (12, 8704),
        0x50 => (30, 19456),
        0x75 => (12, 35840),
        _ => (15, 47616),
    };
    let header = Header {
        heads,
        track_size,
        device_type: g.image_type,
        serial: *b"000000000219",
    };
    let image = CkdImage::create_compressed(
        Cursor::new(Vec::new()),
        header,
        cylinders,
        ferrite_media::ckd::Format::Compressed,
        ferrite_media::ckd::Compression::None,
    )
    .unwrap();
    Dasd::new(image, g, 0).unwrap()
}

fn model(id: &str) -> &'static Model {
    MODELS_3380.iter().find(|m| m.id == id).unwrap()
}

fn attached(id: &str, attachment: Attachment3380) -> Geometry {
    on_3880_3380(model(id), attachment).unwrap()
}

/// Set File Mask `mask`, Seek to `c`, `h`, then `ccws`, with the mask at
/// X'1000', the seek argument at X'1008' and `data` after.
fn masked(
    d: &mut Drive,
    mask: u8,
    (c, h): (u16, u16),
    ccws: &[[u8; 8]],
    data: &[(u64, &[u8])],
) -> (Start, MainStorage) {
    let flags = if ccws.is_empty() { 0 } else { CC };
    let mut program = vec![ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, flags, 6)];
    program.extend_from_slice(ccws);
    let seek = seek_arg(c, h);
    let mask = [mask];
    let mut all: Vec<(u64, &[u8])> = vec![(0x1000, &mask), (0x1008, &seek)];
    all.extend_from_slice(data);
    run(d, &program, &all)
}

/// Whether a Seek to `c` with file mask `mask` ends normally.
fn seeks(d: &mut Drive, mask: u8, c: u16) -> bool {
    let (s, _) = masked(d, mask, (c, 0), &[], &[]);
    csw(s).1 & UC == 0
}

/// Read Home Address and Read R0 of the track at `c`, `h`: the home
/// address's five bytes, R0's count and data.
fn home_and_r0(d: &mut Drive, mask: u8, (c, h): (u16, u16)) -> (Vec<u8>, Vec<u8>) {
    let (s, mem) = masked(
        d,
        mask,
        (c, h),
        &[ccw(0x1A, 0x2000, CC, 5), ccw(0x16, 0x2100, 0, 16)],
        &[],
    );
    assert_eq!(csw(s), (0x120, END, 0), "{c} {h}");
    (bytes(&mem, 0x2000, 5), bytes(&mem, 0x2100, 16))
}

/// The count of a record and its data.
fn record(c: u16, h: u16, r: u8, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(c.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.push(r);
    b.push(0);
    b.extend((data.len() as u16).to_be_bytes());
    b.extend_from_slice(data);
    b
}

/// The home address's cylinder and head, a Search Home Address Equal's
/// argument.
fn home(c: u16, h: u16) -> Vec<u8> {
    [c.to_be_bytes(), h.to_be_bytes()].concat()
}

/// Writes R0 and R1 "PRESERVED" on the track at `c`, `h` (Search Home
/// Address Equal, Write R0, Write Count, Key and Data) with file mask
/// `mask`, which permits them (X'C0'): the program's ending.
fn write_r0_r1(d: &mut Drive, mask: u8, (c, h): (u16, u16)) -> (u32, u8, u8) {
    let r0 = record(c, h, 0, &[0; 8]);
    let r1 = record(c, h, 1, b"PRESERVED");
    let (s, _) = masked(
        d,
        mask,
        (c, h),
        &[
            ccw(0x39, 0x1010, CC, 4),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x15, 0x1100, CC, 16),
            ccw(0x1D, 0x1200, 0, r1.len() as u16),
        ],
        &[(0x1010, &home(c, h)), (0x1100, &r0), (0x1200, &r1)],
    );
    csw(s)
}

/// Read Count, Key and Data of R1 on the track at `c`, `h`, after its R0.
fn read_r1(d: &mut Drive, mask: u8, (c, h): (u16, u16)) -> ((u32, u8, u8), Vec<u8>) {
    let (s, mem) = masked(
        d,
        mask,
        (c, h),
        &[ccw(0x16, 0x2000, CC, 16), ccw(0x1E, 0x2100, SLI, 100)],
        &[],
    );
    (csw(s), bytes(&mem, 0x2100, 17))
}

/// A scratch directory of its own for test `name`.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ferrite-d219-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The tracks of the file at `path`.
fn read_file(path: &std::path::Path) -> chart::Images {
    chart::parse(&std::fs::read(path).unwrap()).unwrap()
}

/// Every drive of Q1 on a full-size image but the 3380 J and K, which
/// attach with feature 3005 alone (below): with bit 5 a Seek reaches each
/// CE and SA cylinder of the chart, without it a seek beyond normal
/// access is rejected (command reject, message 4), as is one beyond the
/// image off the chart with it ([3880] p. 4-6, Fig. 4-2; D204, D219).
#[test]
fn bit_5_reaches_every_chart_cylinder_beyond_a_full_size_image() {
    for (name, g, cylinders, chart, off) in [
        (
            "3340-35",
            on_3880(IBM_3340_35),
            349,
            &[349, 350][..],
            &[351][..],
        ),
        (
            "3340-70",
            on_3880(IBM_3340_70),
            698,
            &[698, 699, 700],
            &[701],
        ),
        (
            "3340-70F",
            on_3880(IBM_3340_70F),
            698,
            &[698, 699, 700],
            &[701],
        ),
        (
            "3344",
            on_3880(IBM_3344),
            698,
            &[2800, 2801, 2802, 2803, 2804, 2805],
            &[698, 2799, 2806],
        ),
        (
            "3350",
            on_3880(IBM_3350),
            560,
            &[1024, 1025],
            &[560, 1023, 1026],
        ),
        ("3375", IBM_3375, 960, &[960, 961], &[962]),
        (
            "3380 A",
            attached("A", Attachment3380::Base),
            885,
            &[886, 0xFFFD],
            &[885, 887, 0xFFFC, 0xFFFE],
        ),
        (
            "3380 D",
            attached("D", Attachment3380::Extended),
            885,
            &[886, 0xFFFD],
            &[885, 887],
        ),
        (
            "3380 E",
            attached("E", Attachment3380::Extended),
            1770,
            &[1771, 1780, 1781],
            &[1770, 1772, 1779, 1782],
        ),
    ] {
        let mut d = drive(g, cylinders);
        for &c in chart {
            assert!(seeks(&mut d, 0x04, c), "{name} {c}");
            assert!(!seeks(&mut d, 0x00, c), "{name} {c} without bit 5");
            let b = sense(&mut d);
            assert_eq!((b[0], b[7]), (COMMAND_REJECT, message::INVALID_ARGUMENT));
        }
        for &c in off {
            assert!(!seeks(&mut d, 0x04, c), "{name} {c}");
            let b = sense(&mut d);
            assert_eq!(
                (b[0], b[7]),
                (COMMAND_REJECT, message::INVALID_ARGUMENT),
                "{name} {c}"
            );
        }
        // Every head of the cylinder.
        let last = g.heads - 1;
        let (s, _) = masked(&mut d, 0x04, (chart[0], last), &[], &[]);
        assert_eq!(csw(s).1, END, "{name}");
        let (s, _) = masked(&mut d, 0x04, (chart[0], last + 1), &[], &[]);
        assert_eq!(csw(s).1, END | UC, "{name}");
    }
    // The 3330 has none beyond its image, the 3340 on the 3830 model 2
    // none at all (D132), the 3380 on the 3990 none (D144).
    let mut d = drive(IBM_3340_35, 349);
    assert!(!seeks(&mut d, 0x04, 349));
}

/// Feature 3005's authorization '10' reaches the diagnostic cylinders the
/// image lacks: the CE and SA cylinders of the D and E, the CE cylinder
/// alone of the J and K (D203, D219); '00' none of them.
#[test]
fn authorization_10_reaches_the_diagnostic_cylinders_beyond_the_image() {
    for (name, id, cylinders, reached, refused) in [
        ("D", "D", 885, &[886, 0xFFFD][..], &[887, 5][..]),
        ("E", "E", 1770, &[1771, 1780, 1781], &[1772]),
        ("J", "J", 885, &[886], &[0xFFFD]),
        ("K", "K", 2655, &[2658], &[2667, 2669]),
    ] {
        let mut d = drive(attached(id, Attachment3380::Feature3005), cylinders);
        for &c in reached {
            assert!(seeks(&mut d, 0x04, c), "{name} {c}");
            assert!(!seeks(&mut d, 0x00, c), "{name} {c} normal");
        }
        for &c in refused {
            assert!(!seeks(&mut d, 0x04, c), "{name} {c}");
        }
        // A track never written there reads as one `dasd init` formats.
        let (ha, r0) = home_and_r0(&mut d, 0x04, (reached[0], 13));
        let [c0, c1] = reached[0].to_be_bytes();
        assert_eq!(ha, [0, c0, c1, 0, 13], "{name}");
        assert_eq!(r0[..8], [c0, c1, 0, 13, 0, 0, 0, 8], "{name}");
    }
}

/// A track never written reads as `ferrite dasd init` formats one: the
/// home address with flag '00' and a standard R0, nothing after (D219
/// Q2). X'FFFD' keeps its cylinder in R0's count (N125).
#[test]
fn a_track_never_written_has_a_home_address_and_a_standard_r0() {
    for (g, cylinders, c, h) in [
        (attached("A", Attachment3380::Base), 885, 886, 13),
        (attached("A", Attachment3380::Base), 885, 0xFFFD, 11),
        (on_3880(IBM_3350), 560, 1025, 29),
        (IBM_3375, 960, 961, 0),
    ] {
        let mut d = drive(g, cylinders);
        let (ha, r0) = home_and_r0(&mut d, 0x04, (c, h));
        let [c0, c1] = c.to_be_bytes();
        let [h0, h1] = h.to_be_bytes();
        assert_eq!(ha, [0, c0, c1, h0, h1], "{c}");
        assert_eq!(
            r0,
            [c0, c1, h0, h1, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0],
            "{c}"
        );
        // No R1: no record found.
        let ((_, status, _), _) = read_r1(&mut d, 0x04, (c, h));
        assert_eq!(status, END | UC, "{c}");
        assert_eq!(sense(&mut d)[1], NO_RECORD_FOUND, "{c}");
        assert!(!d.chart().changed());
    }
}

/// Write R0 and Write CKD on the SA track X'FFFD' of the 3380 A, as
/// ICKDSF's PRESERVE writes its backup track: the tracks file takes them
/// at the program's end, the image does not change, and a new drive on
/// the image with the file reads them back (D219 Q3 (a)).
#[test]
fn the_tracks_file_keeps_what_a_program_wrote() {
    let dir = scratch("keeps");
    let path = chart::tracks_of(&dir.join("3380.cckd"));
    let g = attached("A", Attachment3380::Base);
    let store = chart::Store {
        path: path.clone(),
        fsync: true,
    };
    let mut d = drive(g, 885)
        .with_chart(chart::Chart::new(Vec::new(), None, Some(store.clone())))
        .unwrap();
    assert_eq!(write_r0_r1(&mut d, 0xC4, (0xFFFD, 11)), (0x130, END, 0));
    assert!(!d.chart().changed());
    let images = read_file(&path);
    assert_eq!(images.keys().collect::<Vec<_>>(), [&(0xFFFD, 11)]);
    assert!(!dir.join("3380.cckd.ferrite.tracks.new").exists());
    // The image has no track more.
    assert_eq!(d.image.cylinders(), 885);
    // Read back on the same drive: X'FFFD' in R1's count.
    let ((_, status, _), r1) = read_r1(&mut d, 0x04, (0xFFFD, 11));
    assert_eq!(status, END);
    assert_eq!(r1, record(0xFFFD, 11, 1, b"PRESERVED"));
    // A new drive, as the next power-on reset makes it.
    let mut again = drive(g, 885)
        .with_chart(chart::Chart::new(
            Vec::new(),
            Some((path.clone(), read_file(&path))),
            Some(store),
        ))
        .unwrap();
    let ((_, status, _), r1) = read_r1(&mut again, 0x04, (0xFFFD, 11));
    assert_eq!(status, END);
    assert_eq!(r1, record(0xFFFD, 11, 1, b"PRESERVED"));
    // The CE cylinder's track 13 is still one never written.
    let (_, r0) = home_and_r0(&mut again, 0x04, (886, 13));
    assert_eq!(r0[..8], [0x03, 0x76, 0, 13, 0, 0, 0, 8]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A tracks file that cannot be written: unit check and equipment check
/// at the program's end, as for the image; the tracks are kept and
/// written at the next write-back.
#[test]
fn a_tracks_file_that_cannot_be_written_is_an_equipment_check() {
    let dir = scratch("fails");
    let path = chart::tracks_of(&dir.join("gone").join("3350.cckd"));
    let mut d = drive(on_3880(IBM_3350), 560)
        .with_chart(chart::Chart::new(
            Vec::new(),
            None,
            Some(chart::Store {
                path: path.clone(),
                fsync: false,
            }),
        ))
        .unwrap();
    assert_eq!(write_r0_r1(&mut d, 0xC4, (1024, 3)), (0x130, END | UC, 0));
    assert_eq!(sense(&mut d)[0], EQUIPMENT_CHECK);
    assert!(d.chart().changed());
    std::fs::create_dir_all(dir.join("gone")).unwrap();
    let _ = Device::flush(&mut d, None);
    assert!(!d.chart().changed());
    assert_eq!(read_file(&path).keys().collect::<Vec<_>>(), [&(1024, 3)]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Shadow files: a read takes a track from the highest layer that has
/// it, a write goes to the file of the layer written, and the files below
/// are untouched (D219 Q3 (a), D133).
#[test]
fn a_write_goes_to_the_layer_written() {
    let dir = scratch("layers");
    let g = on_3880(IBM_3350);
    let base_file = chart::tracks_of(&dir.join("3350.cckd"));
    // The base's tracks file: R1 "PRESERVED" on 1024, 3, written by a
    // drive on the base.
    let mut base = drive(g, 560)
        .with_chart(chart::Chart::new(
            Vec::new(),
            None,
            Some(chart::Store {
                path: base_file.clone(),
                fsync: false,
            }),
        ))
        .unwrap();
    assert_eq!(write_r0_r1(&mut base, 0xC4, (1024, 3)), (0x130, END, 0));
    let before = std::fs::read(&base_file).unwrap();
    // A drive on a shadow file: the base's track is read.
    let shadow_file = chart::tracks_of(&dir.join("3350.cckd.1"));
    let mut d = drive(g, 560)
        .with_chart(chart::Chart::new(
            vec![(base_file.clone(), read_file(&base_file))],
            None,
            Some(chart::Store {
                path: shadow_file.clone(),
                fsync: false,
            }),
        ))
        .unwrap();
    let ((_, status, _), r1) = read_r1(&mut d, 0x04, (1024, 3));
    assert_eq!(status, END);
    assert_eq!(r1, record(1024, 3, 1, b"PRESERVED"));
    // Written over: the shadow's file has it, the base's is as it was.
    let (s, _) = masked(
        &mut d,
        0xC4,
        (1024, 3),
        &[
            ccw(0x39, 0x1010, CC, 4),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x15, 0x1100, 0, 16),
        ],
        &[
            (0x1010, &home(1024, 3)),
            (0x1100, &record(1024, 3, 0, &[0; 8])),
        ],
    );
    assert_eq!(csw(s), (0x128, END, 0));
    assert_eq!(std::fs::read(&base_file).unwrap(), before);
    assert_eq!(
        read_file(&shadow_file).keys().collect::<Vec<_>>(),
        [&(1024, 3)]
    );
    let ((_, status, _), _) = read_r1(&mut d, 0x04, (1024, 3));
    assert_eq!(status, END | UC);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A read-only drive (D141) reads the tracks as they are, and refuses a
/// write there as anywhere.
#[test]
fn a_read_only_drive_reads_them_and_writes_none() {
    let dir = scratch("readonly");
    let path = chart::tracks_of(&dir.join("3375.cckd"));
    let mut d = drive(IBM_3375, 960)
        .with_chart(chart::Chart::new(
            Vec::new(),
            None,
            Some(chart::Store {
                path: path.clone(),
                fsync: false,
            }),
        ))
        .unwrap();
    assert_eq!(write_r0_r1(&mut d, 0xC4, (961, 2)), (0x130, END, 0));
    let mut d = drive(IBM_3375, 960)
        .with_chart(chart::Chart::new(
            vec![(path.clone(), read_file(&path))],
            None,
            None,
        ))
        .unwrap()
        .with_read_only();
    let ((_, status, _), r1) = read_r1(&mut d, 0x04, (961, 2));
    assert_eq!(status, END);
    assert_eq!(r1, record(961, 2, 1, b"PRESERVED"));
    let (_, status, _) = write_r0_r1(&mut d, 0xC4, (961, 2));
    assert_eq!(status & UC, UC);
    assert!(!d.chart().changed());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The power-on reset refuses a tracks file with a track that is not a CE
/// or SA track of the device type beyond the image, naming the file and
/// the track; a sidecar may flag a chart track beyond the image (D219),
/// and Write Home Address there writes its flags.
#[test]
fn the_checks_of_the_power_on_reset() {
    let g = attached("A", Attachment3380::Base);
    let track = |c: u16, h: u16| {
        let image = Track::empty(c, h).to_bytes(47616).unwrap();
        ((c, h), chart::trimmed(&image).to_vec())
    };
    let file = std::path::PathBuf::from("a.cckd.ferrite.tracks");
    for ((c, h), says) in [
        ((887, 0), "cylinder 887 head 0"),
        ((5, 0), "cylinder 5 head 0"),
        ((886, 15), "cylinder 886 head 15"),
    ] {
        let images: chart::Images = [track(886, 13), track(c, h)].into();
        let e = drive(g, 885)
            .with_chart(chart::Chart::new(
                Vec::new(),
                Some((file.clone(), images)),
                None,
            ))
            .unwrap_err();
        assert!(e.starts_with("a.cckd.ferrite.tracks: "), "{e}");
        assert!(e.contains(says), "{e}");
    }
    // A chart cylinder the image has is the image's, not the file's.
    let images: chart::Images = [track(886, 13)].into();
    assert!(
        drive(g, 887)
            .with_chart(chart::Chart::new(
                Vec::new(),
                Some((file.clone(), images.clone())),
                None
            ))
            .is_err()
    );
    assert!(
        drive(g, 885)
            .with_chart(chart::Chart::new(Vec::new(), Some((file, images)), None))
            .is_ok()
    );
    // The sidecar: a chart track beyond the image is valid, another track
    // beyond it is not.
    let mut flags = medium::Flags::default();
    flags.set_track(0xFFFD, 11, 2);
    assert!(
        drive(g, 885)
            .with_medium(medium::Medium::new(flags.clone(), None))
            .is_ok()
    );
    flags.set_track(887, 0, 2);
    let e = drive(g, 885)
        .with_medium(medium::Medium::new(flags, None))
        .unwrap_err();
    assert!(e.contains("cylinder 887 head 0"), "{e}");
    // Write Home Address on 886, 13 with flag '01', chained from a
    // satisfied Search HA Equal as the 3380 on the 3880 asks ([3880]
    // p. 4-71): the sidecar's flags take it, the track file the track.
    let mut d = drive(g, 885);
    let (s, _) = masked(
        &mut d,
        0xC4,
        (886, 13),
        &[
            ccw(0x39, 0x1010, CC, 4),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x19, 0x1100, 0, 5),
        ],
        &[
            (0x1010, &home(886, 13)),
            (0x1100, &[0x01, 0x03, 0x76, 0, 13]),
        ],
    );
    assert_eq!(csw(s), (0x128, END, 0));
    assert_eq!(d.medium().flags().track(886, 13), 1);
    assert!(d.chart().get(886, 13).is_some());
    // Write Home Address erases the rest of the track: the home address
    // reads back, R0 is gone.
    let (s, mem) = masked(&mut d, 0x04, (886, 13), &[ccw(0x1A, 0x2000, 0, 5)], &[]);
    assert_eq!(csw(s), (0x118, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 5), [0x01, 0x03, 0x76, 0, 13]);
    let (s, _) = masked(&mut d, 0x04, (886, 13), &[ccw(0x16, 0x2100, 0, 16)], &[]);
    assert_eq!(csw(s).1 & UC, UC);
}

/// Read Count multitrack over the cylinder at `c` with file mask `mask`,
/// from R0 of head 0, `reads` times: the ending and the counts read.
fn counts_over(d: &mut Drive, mask: u8, c: u16, reads: u32) -> ((u32, u8, u8), Vec<Vec<u8>>) {
    let mut ccws = vec![ccw(0x16, 0x2000, CC, 16)];
    for n in 0..reads {
        let flags = if n + 1 == reads { 0 } else { CC };
        ccws.push(ccw(0x92, 0x2100 + 8 * n, flags, 8));
    }
    let (s, mem) = masked(d, mask, (c, 0), &ccws, &[]);
    let counts = (0..reads)
        .map(|n| bytes(&mem, 0x2100 + 8 * u64::from(n), 8))
        .collect();
    (csw(s), counts)
}

/// A multitrack read or search on a CE or SA cylinder that a seek reaches
/// goes on to the next head, as on any cylinder, and ends with end of
/// cylinder after the last: what ICKDSF's drive test does on the CE
/// cylinder (GG22-9216-0 p. 12: "switch read/write heads as a result of
/// multi-track commands").
#[test]
fn a_multitrack_operation_switches_heads_on_every_chart_cylinder() {
    for (name, g, cylinders, mask, chart) in [
        ("3340-35", on_3880(IBM_3340_35), 349, 0x04, &[349, 350][..]),
        ("3340-70", on_3880(IBM_3340_70), 698, 0x04, &[698, 700]),
        ("3344", on_3880(IBM_3344), 698, 0x04, &[2800, 2805]),
        ("3350", on_3880(IBM_3350), 560, 0x04, &[1024, 1025]),
        // In the image, not beyond it.
        ("3350, 1,026 cylinders", IBM_3350, 1026, 0x04, &[1024]),
        ("3375", IBM_3375, 960, 0x04, &[960, 961]),
        (
            "3380 A",
            attached("A", Attachment3380::Base),
            885,
            0x04,
            &[886, 0xFFFD],
        ),
        (
            "3380 E",
            attached("E", Attachment3380::Extended),
            1770,
            0x04,
            &[1771, 1781],
        ),
        (
            "3380 D, feature 3005",
            attached("D", Attachment3380::Feature3005),
            885,
            0x04,
            &[886, 0xFFFD],
        ),
        (
            "3380 K, feature 3005",
            attached("K", Attachment3380::Feature3005),
            2655,
            0x04,
            &[2658],
        ),
    ] {
        let mut d = drive(g, cylinders);
        let last = g.heads - 1;
        for &c in chart {
            for h in [0, 1, last] {
                assert_eq!(
                    write_r0_r1(&mut d, 0xC0 | mask, (c, h)).1,
                    END,
                    "{name} {c}"
                );
            }
            // R1 of heads 0 and 1, over the tracks without one to the last
            // head's, and no further.
            let (ending, counts) = counts_over(&mut d, mask, c, 3);
            assert_eq!(ending, (0x130, END, 0), "{name} {c}");
            for (count, h) in counts.iter().zip([0, 1, last]) {
                assert_eq!(count[..], record(c, h, 1, b"PRESERVED")[..8], "{name} {c}");
            }
            let (ending, _) = counts_over(&mut d, mask, c, 4);
            assert_eq!((ending.0, ending.1), (0x138, END | UC), "{name} {c}");
            assert_eq!(sense(&mut d)[..2], [0, END_OF_CYLINDER], "{name} {c}");
            // Search ID Equal multitrack, from head 0 to R1 of head 1.
            let id = [&home(c, 1)[..], &[1]].concat();
            let (s, mem) = masked(
                &mut d,
                mask,
                (c, 0),
                &[
                    ccw(0xB1, 0x1010, CC, 5),
                    ccw(0x08, 0x110, 0, 0),
                    ccw(0x06, 0x2000, 0, 9),
                ],
                &[(0x1010, &id)],
            );
            assert_eq!(csw(s), (0x128, END, 0), "{name} {c}");
            assert_eq!(bytes(&mem, 0x2000, 9), b"PRESERVED", "{name} {c}");
        }
    }
}

/// Where the file mask does not open the CE cylinder, or inhibits head
/// switching, the head switch stays file protected.
#[test]
fn a_head_switch_the_mask_does_not_permit_is_file_protected() {
    let mut d = drive(on_3880(IBM_3350), 560);
    for h in [0, 1] {
        assert_eq!(write_r0_r1(&mut d, 0xC4, (1024, h)).1, END);
    }
    // Bits 3-4 '11' after the seek of the program before.
    for mask in [0x00, 0x1C] {
        assert!(seeks(&mut d, 0x04, 1024));
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x1F, 0x1000, CC, 1),
                ccw(0x16, 0x2000, CC, 16),
                ccw(0x92, 0x2100, CC, 8),
                ccw(0x92, 0x2108, 0, 8),
            ],
            &[(0x1000, &[mask])],
        );
        let (at, status, _) = csw(s);
        assert_eq!((at, status), (0x120, END | UC), "{mask:02X}");
        assert_eq!(sense(&mut d)[..2], [0, FILE_PROTECTED], "{mask:02X}");
    }
}

/// On the 3380 D with feature 3005 the diagnostic authorization restricts
/// the seeks only (D203): on a data cylinder sought before the mask, a
/// multitrack read still switches heads.
#[test]
fn authorization_10_leaves_a_cylinder_sought_before_alone() {
    let mut d = drive(attached("D", Attachment3380::Feature3005), 885);
    for h in [0, 1] {
        assert_eq!(write_r0_r1(&mut d, 0xC0, (5, h)).1, END);
    }
    assert!(seeks(&mut d, 0x00, 5));
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1008, CC, 6),
            ccw(0x1F, 0x1000, CC, 1),
            ccw(0x16, 0x2000, CC, 16),
            ccw(0x92, 0x2100, CC, 8),
            ccw(0x92, 0x2108, 0, 8),
        ],
        &[(0x1000, &[0x04]), (0x1008, &seek_arg(5, 0))],
    );
    assert_eq!(csw(s), (0x128, END, 0));
    assert_eq!(bytes(&mem, 0x2108, 5), [0, 5, 0, 1, 1]);
}

/// With feature 3005 the device support authorization ('01', and '11' as
/// it) reaches every cylinder of the image ([3880] Fig. 4-2; D203): on one
/// beyond normal access that is no CE or SA cylinder, a multitrack read
/// switches heads and ends with end of cylinder after the last. Normal
/// access does not reach it, by a seek or, sought before, by the switch.
#[test]
fn device_support_authorization_switches_heads_on_every_cylinder_of_the_image() {
    for (id, cylinders, c) in [("D", 890, 888), ("K", 2665, 2656)] {
        let g = attached(id, Attachment3380::Feature3005);
        let last = g.heads - 1;
        let mut d = drive(g, cylinders);
        assert!(!d.chart_cylinder(c), "{id}");
        for h in [0, 1, last] {
            assert_eq!(write_r0_r1(&mut d, 0xC2, (c, h)).1, END, "{id} {h}");
        }
        for mask in [0x02, 0x06] {
            let (ending, counts) = counts_over(&mut d, mask, c, 3);
            assert_eq!(ending, (0x130, END, 0), "{id} {mask:02X}");
            for (count, h) in counts.iter().zip([0, 1, last]) {
                assert_eq!(count[..], record(c, h, 1, b"PRESERVED")[..8], "{id}");
            }
            let (ending, _) = counts_over(&mut d, mask, c, 4);
            assert_eq!((ending.0, ending.1), (0x138, END | UC), "{id} {mask:02X}");
            assert_eq!(sense(&mut d)[..2], [0, END_OF_CYLINDER], "{id} {mask:02X}");
        }
        assert!(!seeks(&mut d, 0x00, c), "{id}");
        assert!(seeks(&mut d, 0x02, c), "{id}");
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x16, 0x2000, CC, 16),
                ccw(0x92, 0x2100, CC, 8),
                ccw(0x92, 0x2108, 0, 8),
            ],
            &[],
        );
        let (at, status, _) = csw(s);
        assert_eq!((at, status), (0x118, END | UC), "{id}");
        assert_eq!(sense(&mut d)[..2], [0, FILE_PROTECTED], "{id}");
    }
}
