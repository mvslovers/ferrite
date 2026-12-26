//! Disk images on a medium whose writes and synchronizations fail
//! at random, against a plain model of their tracks.

use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::cckd::Compression;
use crate::ckd::{CkdImage, Compactor, Format, Fsync, Header, Record, Track};
use crate::fba::{self, BLOCK, FbaImage, GROUP_BLOCKS};

/// A small generator (xorshift64*): the same numbers for a seed always.
#[derive(Clone)]
struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

/// A file as its host has it: `data` in the host's storage, `disk` what a
/// failure of the host leaves for certain, `since` the writes that such a
/// failure may leave or not.
#[derive(Clone)]
struct Medium {
    data: Vec<u8>,
    at: usize,
    disk: Vec<u8>,
    since: Vec<(usize, Vec<u8>)>,
    random: Random,
    /// One write or synchronization in this many fails; none if 0.
    fails: usize,
    /// A write makes the test fail.
    read_only: bool,
    /// A read from here fails.
    unreadable: Option<usize>,
    /// A write from here fails, and writes nothing.
    unwritable: Option<usize>,
}

fn put(to: &mut Vec<u8>, at: usize, b: &[u8]) {
    if to.len() < at + b.len() {
        to.resize(at + b.len(), 0);
    }
    to[at..at + b.len()].copy_from_slice(b);
}

impl Medium {
    fn new(data: Vec<u8>, random: Random) -> Self {
        Self {
            disk: data.clone(),
            data,
            at: 0,
            since: Vec::new(),
            random,
            fails: 0,
            read_only: false,
            unreadable: None,
            unwritable: None,
        }
    }

    fn failing(&mut self) -> bool {
        self.fails > 0 && self.random.one_in(self.fails)
    }

    fn write(&mut self, b: &[u8]) {
        assert!(!self.read_only, "a file below a shadow file is written");
        put(&mut self.data, self.at, b);
        self.since.push((self.at, b.to_vec()));
        self.at += b.len();
    }

    /// What a failure of the host now leaves: some of the writes since
    /// the last synchronization, in any choice.
    fn after_a_crash(&mut self) -> Vec<u8> {
        let mut disk = self.disk.clone();
        for i in 0..self.since.len() {
            if self.random.one_in(2) {
                let (at, b) = &self.since[i];
                put(&mut disk, *at, b);
            }
        }
        disk
    }
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Medium>>);

impl Read for Shared {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let mut m = self.0.lock().unwrap();
        if m.unreadable == Some(m.at) {
            return Err(io::Error::other("a read that fails"));
        }
        let mut c = Cursor::new(&m.data);
        c.set_position(m.at as u64);
        let n = c.read(b)?;
        m.at += n;
        Ok(n)
    }
}

impl Seek for Shared {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        let mut m = self.0.lock().unwrap();
        let mut c = Cursor::new(&m.data);
        c.set_position(m.at as u64);
        let at = c.seek(p)?;
        m.at = at as usize;
        Ok(at)
    }
}

impl Write for Shared {
    /// One that fails has written nothing, all, or the beginning; not of
    /// an entry or the compressed device header, which are in one sector.
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let mut m = self.0.lock().unwrap();
        if m.unwritable == Some(m.at) {
            return Err(io::Error::other("a write that fails"));
        }
        if !m.failing() {
            m.write(b);
            return Ok(b.len());
        }
        let n = match m.random.below(3) {
            0 => 0,
            1 if b.len() > 16 && m.at != 512 => m.random.below(b.len()),
            _ => b.len(),
        };
        if n > 0 {
            m.write(&b[..n]);
        }
        Err(io::Error::other("a write that fails"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Shared {
    fn new(medium: Medium) -> Self {
        Self(Arc::new(Mutex::new(medium)))
    }

    /// One that fails loses some of the writes: the host's system has
    /// them, but does not write them any more.
    fn sync(&self) -> io::Result<()> {
        let mut m = self.0.lock().unwrap();
        let fails = m.failing();
        for (at, b) in std::mem::take(&mut m.since) {
            if !fails || m.random.one_in(2) {
                put(&mut m.disk, at, &b);
            } else if m.disk.len() < at + b.len() {
                // The file's length is its own matter, and is kept.
                m.disk.resize(at + b.len(), 0);
            }
        }
        if fails {
            return Err(io::Error::other("a synchronization that fails"));
        }
        Ok(())
    }

    fn data(&self) -> Vec<u8> {
        self.0.lock().unwrap().data.clone()
    }
}

const SIZE: usize = 2048;

/// Tracks of three level 2 tables.
const TRACKS: [(u16, u16); 7] = [(0, 0), (0, 1), (0, 2), (17, 1), (17, 2), (17, 3), (35, 0)];

fn content(random: &mut Random, (cylinder, head): (u16, u16)) -> Vec<u8> {
    let mut t = Track::empty(cylinder, head);
    // Lengths near each other, so that a space fits with a few bytes left.
    let length = match random.below(6) {
        0 => None,
        1 => Some(random.below(1500)),
        2 | 3 => Some(300 + random.below(12)),
        _ => Some(900 + random.below(12)),
    };
    if let Some(length) = length {
        let first = random.below(256) as u8;
        let step = random.below(3) as u8 * 37;
        t.records.push(Record {
            overflow: false,
            cylinder,
            head,
            record: 1,
            key: Vec::new(),
            data: (0..length)
                .map(|i| first.wrapping_add((i as u8).wrapping_mul(step)))
                .collect(),
        });
    }
    t.to_bytes(SIZE).unwrap()
}

/// Where [`check`] looks at an image.
#[derive(Clone, Copy, PartialEq)]
enum After {
    /// What was written, also by a run that did not close the image.
    Writes,
    /// A close that worked.
    Close,
    /// A failure of the host.
    Crash(Fsync),
}

/// Opens the image `bytes` on the files `below` it, as a shadow file if
/// there are any: each track is one of those it may be, and in
/// an image that was closed every byte is in use or free, as its header
/// says.
fn check(below: &[Vec<u8>], bytes: Vec<u8>, may: &[Vec<Vec<u8>>], after: After, what: &str) {
    let length = bytes.len() as u64;
    let top = Cursor::new(bytes.clone());
    let mut files = below.iter().cloned().map(Cursor::new);
    let image = match files.next() {
        None => CkdImage::open(top),
        Some(base) => CkdImage::open_with_shadows(base, files.chain([top]).collect(), None),
    };
    let mut i = image.unwrap_or_else(|e| panic!("{what}: the image does not open: {e}"));
    for (&(c, h), may) in TRACKS.iter().zip(may) {
        // A track written since the last synchronization, which may have
        // lost its data or be an earlier one ([`Fsync::Within`]).
        if matches!(after, After::Crash(Fsync::Within(_))) && may.len() > 1 {
            continue;
        }
        // A track of an uncompressed image is written in its place: a
        // write that fails or is under way may leave some of each.
        if i.format() == Format::Plain && may.len() > 1 {
            continue;
        }
        let t = i
            .read_track(c, h)
            .unwrap_or_else(|e| panic!("{what}: {c} {h}: {e}"));
        assert!(
            may.contains(&t),
            "{what}: {c} {h} is none of the {} it may be",
            may.len()
        );
    }
    if after == After::Close && i.format() != Format::Plain {
        assert!(!i.not_closed(), "{what}: not closed");
        i.tables().agrees(&bytes[512..1024], length, what);
    }
}

/// A base and all but the last of `shadows` shadow files on it, each with
/// some tracks written; none for an image without them.
fn files_below(
    seed: u64,
    shadows: usize,
    format: Format,
    compression: Compression,
) -> Vec<Vec<u8>> {
    let mut random = Random::new(seed ^ 0xAAAA);
    let mut below: Vec<Vec<u8>> = Vec::new();
    for n in 0..shadows {
        let file = Shared::new(Medium::new(Vec::new(), random.clone()));
        let mut image = if n == 0 {
            CkdImage::create_compressed(file.clone(), HEADER, 40, format, compression).unwrap()
        } else {
            on(&below, None, Some(file.clone()))
        };
        for (c, h) in TRACKS {
            if random.one_in(2) {
                let t = content(&mut random, (c, h));
                image.write_track(c, h, &t).unwrap();
            }
        }
        image.flush().unwrap();
        drop(image);
        below.push(file.data());
    }
    below
}

/// Opens the shadow file `top` on the files `below` it, or `new`, an
/// empty file, as a new one. A write to one below makes the test fail.
fn on(below: &[Vec<u8>], top: Option<Shared>, new: Option<Shared>) -> CkdImage<Shared> {
    let mut files = below.iter().map(|b| {
        let mut m = Medium::new(b.clone(), Random::new(1));
        m.read_only = true;
        Shared::new(m)
    });
    let base = files.next().expect("a base");
    CkdImage::open_with_shadows(base, files.chain(top).collect(), new).unwrap()
}

const HEADER: Header = Header {
    heads: 15,
    track_size: SIZE as u32,
    device_type: 0x30,
    serial: *b"000000000001",
};

/// Who writes what an image hands over ([`CkdImage::write_through_later`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Served {
    /// Nobody: nothing is handed over.
    No,
    /// The run itself, some steps later.
    Later,
    /// A thread beside it, which packs as well, as in a system. What a
    /// seed does is then not the same each time.
    Beside,
}

/// An image's compactor and who serves it; the thread ends with it.
struct Service {
    compactor: Arc<Compactor<Shared>>,
    waiting: Arc<AtomicBool>,
    /// The thread, and what ends it.
    thread: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
}

impl Service {
    fn new(image: &mut CkdImage<Shared>, served: Served) -> Option<Self> {
        let compactor = Arc::new(image.compactor()?);
        let waiting = Arc::new(AtomicBool::new(false));
        let thread = (served == Served::Beside).then(|| {
            let end = Arc::new(AtomicBool::new(false));
            let (c, w, e) = (compactor.clone(), waiting.clone(), end.clone());
            let serve = move || {
                while !e.load(Ordering::Acquire) {
                    if w.swap(false, Ordering::AcqRel) {
                        c.write_through();
                    }
                    if !c.compact(None).paused {
                        std::thread::park_timeout(Duration::from_micros(200));
                    }
                }
            };
            (end, std::thread::spawn(serve))
        });
        let service = Self {
            compactor,
            waiting,
            thread,
        };
        service.serve(true);
        Some(service)
    }

    /// The image has somebody to hand its writes to, or has not.
    fn serve(&self, served: bool) {
        let thread = self.thread.as_ref().map(|(_, t)| t.thread().clone());
        let wake = move || {
            if let Some(t) = &thread {
                t.unpark();
            }
        };
        let service = served.then(|| (self.waiting.clone(), Arc::new(wake) as _));
        self.compactor.serve(service);
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some((end, thread)) = self.thread.take() {
            end.store(true, Ordering::Release);
            thread.thread().unpark();
            let ended = thread.join();
            assert!(ended.is_ok() || std::thread::panicking(), "the thread");
        }
    }
}

/// A run of random writes, writings through, closes and openings of an
/// image, or of the highest of `shadows` shadow files on one.
fn run(
    seed: u64,
    shadows: usize,
    format: Format,
    compression: Compression,
    fsync: Fsync,
    served: Served,
) {
    let mut random = Random::new(seed);
    let below = files_below(seed, shadows, format, compression);
    let mut medium = Shared::new(Medium::new(Vec::new(), Random::new(seed ^ 0x5555)));
    let sync = |image: &mut CkdImage<Shared>, medium: &Shared| {
        let m = medium.clone();
        image.set_fsync(fsync, Arc::new(move || m.sync()));
    };
    let mut image = if format == Format::Plain {
        CkdImage::create(medium.clone(), HEADER, 40).unwrap()
    } else if shadows == 0 {
        CkdImage::create_compressed(medium.clone(), HEADER, 40, format, compression).unwrap()
    } else {
        on(&below, None, Some(medium.clone()))
    };
    image.flush().unwrap();
    medium.sync().unwrap();
    sync(&mut image, &medium);
    let mut now: Vec<Vec<u8>> = TRACKS
        .iter()
        .map(|&(c, h)| image.read_track(c, h).unwrap())
        .collect();
    let mut may: Vec<Vec<Vec<u8>>> = now.iter().map(|t| vec![t.clone()]).collect();
    // Those a failure of the host may leave.
    let mut left = may.clone();
    // What packs on a thread of its own in a system, here in between.
    let mut compactor = None;
    let mut service = None;
    if served != Served::No {
        service = Service::new(&mut image, served);
    }
    // Of the write handed over: where in `may` each track of it is.
    let mut handed: Option<Vec<usize>> = None;
    let whose = format!(
        "seed {seed}, {format:?}, {compression:?}, {fsync:?}, {shadows} shadows, {served:?}"
    );
    for step in 0..60 {
        let what = format!("{whose}, {step}");
        // Good times and bad ones.
        if random.one_in(6) {
            let fails = [0, 0, 1, 2, 3, 6, 15][random.below(7)];
            medium.0.lock().unwrap().fails = fails;
        }
        match random.below(if served == Served::No { 13 } else { 20 }) {
            0..=6 => {
                let i = random.below(TRACKS.len());
                let t = content(&mut random, TRACKS[i]);
                let (c, h) = TRACKS[i];
                image.write_track(c, h, &t).unwrap();
                may[i].push(t.clone());
                left[i].push(t.clone());
                now[i] = t;
                continue;
            }
            n @ 7..=10 => {
                let (done, closed) = match n {
                    7 | 8 => (image.write_through(), false),
                    9 => (image.write_back(None), false),
                    // As a drive closes one that was not.
                    _ if image.not_closed() => (image.repair(), true),
                    _ => (image.flush(), true),
                };
                if done.is_ok() {
                    may = now.iter().map(|t| vec![t.clone()]).collect();
                    handed = handed.map(|h| vec![0; h.len()]);
                }
                let closed = closed && done.is_ok();
                if done.is_ok() && (closed || fsync == Fsync::Always) {
                    left = may.clone();
                }
                check(
                    &below,
                    medium.data(),
                    &may,
                    if closed { After::Close } else { After::Writes },
                    &format!("{what} ({n})"),
                );
                // A close synchronizes the file, however it is set.
                if closed {
                    let disk = medium.0.lock().unwrap().after_a_crash();
                    check(
                        &below,
                        disk,
                        &may,
                        After::Close,
                        &format!("{what} ({n}), closed, then the host failed"),
                    );
                }
            }
            11 if service.is_some() => {
                service.as_ref().unwrap().compactor.compact(None);
            }
            11 => {
                let c = compactor.take().or_else(|| image.compactor());
                if let Some(c) = c {
                    c.compact(None);
                    compactor = Some(c);
                }
                check(
                    &below,
                    medium.data(),
                    &may,
                    After::Writes,
                    &format!("{what}, packed"),
                );
            }
            // One write at a time is handed over, as a drive does it.
            13..=15 => {
                if handed.is_none() && image.write_through_later() {
                    handed = Some(may.iter().map(|m| m.len() - 1).collect());
                }
            }
            16 | 17 => {
                if let Some(s) = service.as_ref().filter(|_| served == Served::Later) {
                    s.waiting.store(false, Ordering::Release);
                    s.compactor.write_through();
                }
                check(
                    &below,
                    medium.data(),
                    &may,
                    After::Writes,
                    &format!("{what}, served"),
                );
            }
            // Once it is said to be written, no version before it is left.
            18 => {
                if let Some(written) = image.written_through()
                    && let Some(h) = handed.take()
                    && written.is_ok()
                {
                    for (i, before) in h.into_iter().enumerate() {
                        may[i].drain(..before);
                    }
                    left = may.clone();
                }
                check(
                    &below,
                    medium.data(),
                    &may,
                    After::Writes,
                    &format!("{what}, written through"),
                );
            }
            19 => {
                if let Some(s) = &service {
                    s.serve(random.one_in(2));
                }
            }
            // The run ends without a close, by itself or with its host,
            // and another opens the image as it is then.
            _ => {
                let mut m = medium.0.lock().unwrap().clone();
                if fsync == Fsync::Always && random.one_in(2) {
                    m.data = m.after_a_crash();
                }
                // Between two runs the host writes all it has to its disk.
                m.disk = m.data.clone();
                m.since.clear();
                let next = Shared::new(m);
                compactor = None;
                handed = None;
                service = None;
                image = if shadows == 0 {
                    CkdImage::open(next.clone()).unwrap()
                } else {
                    on(&below, Some(next.clone()), None)
                };
                sync(&mut image, &next);
                if served != Served::No {
                    service = Service::new(&mut image, served);
                }
                // The drop of the image before writes to its own medium.
                medium = next;
                for (i, &(c, h)) in TRACKS.iter().enumerate() {
                    now[i] = image.read_track(c, h).unwrap();
                    may[i] = vec![now[i].clone()];
                }
                left = may.clone();
            }
        }
        if fsync != Fsync::Never {
            let disk = medium.0.lock().unwrap().after_a_crash();
            check(
                &below,
                disk,
                &left,
                After::Crash(fsync),
                &format!("{what}, the host failed"),
            );
        }
        for (&(c, h), now) in TRACKS.iter().zip(&now) {
            assert!(image.read_track(c, h).unwrap() == *now, "{what}: {c} {h}");
        }
    }
    medium.0.lock().unwrap().fails = 0;
    let may: Vec<Vec<Vec<u8>>> = now.into_iter().map(|t| vec![t]).collect();
    if let Err(e) = image.repair() {
        // What a failed synchronization lost is not known then.
        assert!(fsync == Fsync::Never, "{whose}, the end: {e}");
        let what = format!("{whose}, the end");
        return check(&below, medium.data(), &may, After::Writes, &what);
    }
    check(
        &below,
        medium.data(),
        &may,
        After::Close,
        &format!("{whose}, the end"),
    );
}

/// Block groups of three level 2 tables, the last one short.
const GROUPS: [u32; 7] = [0, 1, 2, 256, 257, 258, 512];
const BLOCKS: u32 = 512 * GROUP_BLOCKS + 7;

const FBA: fba::Header = fba::Header {
    blocks: BLOCKS,
    device_type: 0x70,
    serial: *b"000000000001",
};

/// The CFBA image of `top`, or `new`, on the files `below` it, if any,
/// which may not be written.
fn fba_on(below: &[Vec<u8>], top: Option<Shared>, new: Option<Shared>) -> FbaImage<Shared> {
    let mut files = below.iter().map(|b| {
        let mut m = Medium::new(b.clone(), Random::new(1));
        m.read_only = true;
        Shared::new(m)
    });
    match (files.next(), top, new) {
        (Some(base), top, new) => {
            FbaImage::open_with_shadows(base, files.chain(top).collect(), new).unwrap()
        }
        (None, Some(top), _) => FbaImage::open(top, 0, None).unwrap(),
        (None, None, new) => {
            FbaImage::create_compressed(new.expect("a file"), FBA, Compression::Zlib).unwrap()
        }
    }
}

fn read_group(image: &mut FbaImage<Shared>, group: u32) -> io::Result<Vec<u8>> {
    let blocks = GROUP_BLOCKS.min(BLOCKS - group * GROUP_BLOCKS);
    let mut b = vec![0; blocks as usize * BLOCK];
    image.read(group * GROUP_BLOCKS, &mut b).map(|()| b)
}

/// As [`run`] for a CFBA image, which packs a group at once and has no
/// changes of its own in storage: a write that fails leaves its group as
/// before or as written.
fn run_fba(seed: u64, shadows: usize) {
    let mut random = Random::new(seed);
    // Some blocks of a group, or all of them, or all zeros: a null group.
    let change = |random: &mut Random, group: &mut Vec<u8>| -> (usize, usize) {
        let blocks = group.len() / BLOCK;
        let first = random.below(blocks);
        let (first, count) = match random.below(4) {
            0 => (0, blocks),
            _ => (first, 1 + random.below((blocks - first).min(4))),
        };
        let range = first * BLOCK..(first + count) * BLOCK;
        let (fill, step) = match random.below(4) {
            0 => (0, 0),
            _ => (random.below(256), random.below(3) * 37),
        };
        for (i, b) in group[range.clone()].iter_mut().enumerate() {
            *b = (fill + i * step) as u8;
        }
        (range.start, range.end)
    };
    let mut below: Vec<Vec<u8>> = Vec::new();
    for _ in 0..shadows {
        let file = Shared::new(Medium::new(Vec::new(), Random::new(1)));
        let mut image = fba_on(&below, None, Some(file.clone()));
        for g in GROUPS {
            if random.one_in(2) {
                let mut b = read_group(&mut image, g).unwrap();
                change(&mut random, &mut b);
                image.write(g * GROUP_BLOCKS, &b).unwrap();
            }
        }
        image.close().unwrap();
        below.push(file.data());
    }
    let mut medium = Shared::new(Medium::new(Vec::new(), Random::new(seed ^ 0x5555)));
    let sync = |image: &mut FbaImage<Shared>, medium: &Shared| {
        let m = medium.clone();
        image.set_sync(Arc::new(move || m.sync()));
    };
    let mut image = fba_on(&below, None, Some(medium.clone()));
    sync(&mut image, &medium);
    image.close().unwrap();
    let mut now: Vec<Vec<u8>> = GROUPS
        .iter()
        .map(|&g| read_group(&mut image, g).unwrap())
        .collect();
    let mut may: Vec<Vec<Vec<u8>>> = now.iter().map(|b| vec![b.clone()]).collect();
    for step in 0..60 {
        let what = format!("seed {seed}, FBA, {shadows} shadows, {step}");
        if random.one_in(6) {
            let fails = [0, 0, 1, 2, 3, 6, 15][random.below(7)];
            medium.0.lock().unwrap().fails = fails;
        }
        let mut closed = false;
        match random.below(10) {
            0..=6 => {
                let i = random.below(GROUPS.len());
                let mut b = now[i].clone();
                let (from, to) = change(&mut random, &mut b);
                let block = GROUPS[i] * GROUP_BLOCKS + (from / BLOCK) as u32;
                if image.write(block, &b[from..to]).is_ok() {
                    may[i] = vec![b.clone()];
                    now[i] = b;
                } else {
                    let after = read_group(&mut image, GROUPS[i]).unwrap();
                    assert!(after == b || after == now[i], "{what}: a failed write");
                    may[i].push(b);
                    now[i] = after;
                }
            }
            7 | 8 => {
                closed = image.close().is_ok();
                if closed {
                    may = now.iter().map(|b| vec![b.clone()]).collect();
                }
            }
            _ => {
                let mut m = medium.0.lock().unwrap().clone();
                // Between two runs the host writes all it has to its disk.
                m.disk = m.data.clone();
                m.since.clear();
                let next = Shared::new(m);
                image = fba_on(&below, Some(next.clone()), None);
                sync(&mut image, &next);
                medium = next;
                for (i, &g) in GROUPS.iter().enumerate() {
                    now[i] = read_group(&mut image, g).unwrap();
                    may[i] = vec![now[i].clone()];
                }
            }
        }
        for (i, &g) in GROUPS.iter().enumerate() {
            let read = read_group(&mut image, g).unwrap();
            assert!(read == now[i], "{what}: {g}");
        }
        // The file, as another run finds it now; after a close also if the
        // host failed.
        let mut files = vec![medium.data()];
        if closed {
            files.push(medium.0.lock().unwrap().after_a_crash());
        }
        for bytes in files {
            let mut m = Medium::new(bytes.clone(), Random::new(1));
            m.read_only = true;
            let mut i = fba_on(&below, Some(Shared::new(m)), None);
            for (&g, may) in GROUPS.iter().zip(&may) {
                let b = read_group(&mut i, g).unwrap_or_else(|e| panic!("{what}: {g}: {e}"));
                assert!(may.contains(&b), "{what}: {g} is none it may be");
            }
            if closed {
                assert!(!i.not_closed(), "{what}: not closed");
                let length = bytes.len() as u64;
                i.tables().agrees(&bytes[512..1024], length, &what);
            }
        }
    }
}

const WITHIN: Fsync = Fsync::Within(Duration::ZERO);

/// Runs that failed before a fault was put right, one for each fault.
const FAILED: [(u64, Format, Compression, Fsync); 12] = {
    use Compression::{None, Zlib};
    use Format::{Compressed as Cckd, Compressed64 as Cckd64};
    [
        // A track in the space of a longer one whose write failed, at the
        // end of the file, which then ended before the space did.
        (31, Cckd, Zlib, Fsync::Never),
        // An entry like the one before it was left out although another,
        // whose write had failed, was in the file.
        (136, Cckd, None, WITHIN),
        // The same of an entry of a null track, which has no space.
        (1239, Cckd, None, Fsync::Always),
        // The space of such entries, and of a table for a track that was
        // not written, at a close.
        (3, Cckd, Zlib, Fsync::Never),
        (101, Cckd, None, Fsync::Never),
        (4, Cckd, None, Fsync::Always),
        // Closed after a synchronization that failed.
        (9, Cckd, Zlib, WITHIN),
        // "opened" not written again after a close that failed late, or a
        // synchronization that failed.
        (1, Cckd, None, WITHIN),
        (7, Cckd, None, Fsync::Always),
        // Data not written again after a synchronization that failed.
        (84, Cckd, None, WITHIN),
        // A table written again while the entry to it was on the disk.
        (5810, Cckd64, Zlib, WITHIN),
        // A table with a rest of a free space behind it, without any
        // failure.
        (10307, Cckd, Zlib, Fsync::Never),
    ]
};

/// The first seed of a test and the number of them, `runs` unless
/// `FERRITE_FAULTS_SEED` and `FERRITE_FAULTS_RUNS` say otherwise.
fn seeds(runs: u64) -> (u64, u64) {
    let number =
        |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().expect("a number"));
    (
        number("FERRITE_FAULTS_SEED", 1),
        number("FERRITE_FAULTS_RUNS", runs),
    )
}

/// Whatever fails, the image opens, by itself or as a shadow file on
/// others, each track is one that was written there and, after a write
/// that worked, the last; with [`Fsync::Always`] after a failure of the
/// host too. After a close no space is lost. The files below a shadow
/// file are never written.
#[test]
fn images_on_a_medium_that_fails_at_random() {
    for (seed, format, compression, fsync) in FAILED {
        run(seed, 0, format, compression, fsync, Served::No);
    }
    let (first, runs) = seeds(5);
    for seed in first..first + runs {
        for format in [Format::Compressed, Format::Compressed64] {
            for compression in [Compression::None, Compression::Zlib] {
                for fsync in [Fsync::Never, Fsync::Always, WITHIN] {
                    for shadows in 0..3 {
                        run(seed, shadows, format, compression, fsync, Served::No);
                    }
                }
            }
        }
    }
}

/// The same where writes are handed over to whoever serves the image's
/// compactor, which is done with [`Fsync::Always`] only: a write said to
/// be written is on the disk.
#[test]
fn writes_handed_over_on_a_medium_that_fails_at_random() {
    let (first, runs) = seeds(5);
    for seed in first..first + runs {
        for format in [Format::Compressed, Format::Compressed64] {
            for compression in [Compression::None, Compression::Zlib] {
                for shadows in 0..3 {
                    for served in [Served::Later, Served::Beside] {
                        run(seed, shadows, format, compression, Fsync::Always, served);
                    }
                }
            }
        }
    }
}

/// The same of uncompressed images, whose tracks are written in their
/// place: one whose write failed is whole again once a write worked.
#[test]
fn plain_images_on_a_medium_that_fails_at_random() {
    let (first, runs) = seeds(5);
    for seed in first..first + runs {
        let of = |fsync, served| run(seed, 0, Format::Plain, Compression::None, fsync, served);
        of(Fsync::Never, Served::No);
        of(WITHIN, Served::No);
        for served in [Served::No, Served::Later, Served::Beside] {
            of(Fsync::Always, served);
        }
    }
}

/// The host fails while a CFBA image is closed, at any of the close's
/// synchronizations, after it had written of itself what came before: an
/// image whose header says that it was closed has everything.
#[test]
fn a_cfba_header_says_closed_only_with_all_on_the_disk() {
    let (first, runs) = seeds(40);
    let (mut open, mut closed, mut chains) = (0, 0, 0);
    for seed in first..first + runs {
        let mut random = Random::new(seed);
        let medium = Shared::new(Medium::new(Vec::new(), Random::new(seed ^ 0x5555)));
        let mut image = fba_on(&[], None, Some(medium.clone()));
        // As a run finds it: a new one is "opened" from the first.
        image.close().unwrap();
        let left = Arc::new(Mutex::new(Vec::new()));
        // With each disk, how many synchronizations had ended before; and
        // what was written at the first one.
        let ended = Arc::new(Mutex::new(0));
        let (m, disks, count) = (medium.clone(), Arc::clone(&left), Arc::clone(&ended));
        let at_first = Arc::new(Mutex::new(Vec::new()));
        let written = Arc::clone(&at_first);
        image.set_sync(Arc::new(move || {
            let mut ended = count.lock().unwrap();
            if *ended == 0 {
                *written.lock().unwrap() = m.0.lock().unwrap().data.clone();
            }
            for _ in 0..4 {
                let disk = m.0.lock().unwrap().after_a_crash();
                disks.lock().unwrap().push((*ended, disk));
            }
            *ended += 1;
            m.sync()
        }));
        for step in 0..12 {
            let g = GROUPS[random.below(GROUPS.len())];
            let mut b = read_group(&mut image, g).unwrap();
            let fill = random.below(256);
            for (i, b) in b.iter_mut().enumerate() {
                *b = (fill + i * random.below(3)) as u8;
            }
            image.write(g * GROUP_BLOCKS, &b).unwrap();
            if step == 5 {
                medium.sync().unwrap();
            }
        }
        assert_eq!(
            *ended.lock().unwrap(),
            1,
            "\"opened\", before the first write"
        );
        *ended.lock().unwrap() = 0;
        left.lock().unwrap().clear();
        image.close().unwrap();
        // The free space chain is not written before that: entries on the
        // disk may still point to where it goes.
        let now = medium.0.lock().unwrap().data.clone();
        let word =
            |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let chain = word(&now, 512 + 20);
        if chain != 0 {
            chains += 1;
            let there = chain..chain + 8;
            assert!(
                at_first.lock().unwrap()[there.clone()] != now[there],
                "seed {seed}: the chain"
            );
        }
        for (ended, disk) in std::mem::take(&mut *left.lock().unwrap()) {
            // Left open, it holds all the groups too once the close's first
            // synchronization has ended.
            let is_open = disk[512 + 3] & 0x80 != 0;
            if is_open && ended == 0 {
                continue;
            }
            *if is_open { &mut open } else { &mut closed } += 1;
            let mut i = FbaImage::open(
                Shared::new(Medium::new(disk.clone(), Random::new(1))),
                0,
                None,
            )
            .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            for g in GROUPS {
                let there =
                    read_group(&mut i, g).unwrap_or_else(|e| panic!("seed {seed}: {g}: {e}"));
                assert!(
                    there == read_group(&mut image, g).unwrap(),
                    "seed {seed}: {g}"
                );
            }
            if is_open {
                continue;
            }
            // The chain its header names is on the disk, all of it.
            let mut at = word(&disk, 512 + 20);
            while at != 0 {
                assert!(
                    disk[at..at + 8] == now[at..at + 8],
                    "seed {seed}: the chain at {at:#x}"
                );
                at = word(&disk, at);
            }
            let length = disk.len() as u64;
            i.tables()
                .agrees(&disk[512..1024], length, &format!("seed {seed}"));
        }
    }
    assert!(
        open > 0 && closed > 0 && chains > 0,
        "{open} left open, {closed} closed, {chains} chains"
    );
}

/// The same of CFBA images.
#[test]
fn fba_images_on_a_medium_that_fails_at_random() {
    let (first, runs) = seeds(8);
    for seed in first..first + runs {
        for shadows in 0..3 {
            run_fba(seed, shadows);
        }
    }
}

/// After a synchronization that failed, a track that cannot be read to be
/// written again keeps no other from the disk, and is told until it can.
#[test]
fn a_track_that_cannot_be_written_again() {
    let file = Shared::new(Medium::new(Vec::new(), Random::new(1)));
    let mut image = CkdImage::create(file.clone(), HEADER, 1).unwrap();
    file.sync().unwrap();
    let f = file.clone();
    image.set_fsync(WITHIN, Arc::new(move || f.sync()));
    let mut random = Random::new(1);
    let tracks = [(0, 1), (0, 2)].map(|(c, h)| {
        let t = content(&mut random, (c, h));
        image.write_track(c, h, &t).unwrap();
        t
    });
    image.write_through().unwrap();
    // The tracks are not written again at once either.
    file.0.lock().unwrap().fails = 1;
    assert!(image.write_back(None).is_err());
    let at = [1, 2].map(|h| 512 + h * SIZE);
    {
        let mut m = file.0.lock().unwrap();
        m.fails = 0;
        m.unreadable = Some(at[0]);
        // Neither of them reached the disk.
        m.since.clear();
        m.disk[512..].fill(0);
    }
    assert!(image.write_back(None).is_err());
    let on_disk = |i: usize| file.0.lock().unwrap().disk[at[i]..at[i] + SIZE] == tracks[i];
    assert!(!on_disk(0));
    assert!(on_disk(1));
    file.0.lock().unwrap().unreadable = None;
    image.write_back(None).unwrap();
    assert!(on_disk(0) && on_disk(1));
    assert_eq!(image.oldest_change(), None);
}

/// With [`Fsync::Always`] a compressed track is on the disk before its
/// entry is written: one that cannot be read after the synchronization of
/// its entry failed keeps no other from the disk, nor its next version.
#[test]
fn an_entry_whose_track_cannot_be_read() {
    let file = Shared::new(Medium::new(Vec::new(), Random::new(1)));
    let (format, none) = (Format::Compressed, Compression::None);
    let mut image = CkdImage::create_compressed(file.clone(), HEADER, 1, format, none).unwrap();
    file.sync().unwrap();
    let fails = Arc::new(Mutex::new(false));
    let (f, entry_fails) = (file.clone(), Arc::clone(&fails));
    let track = Mutex::new(None);
    let sync = move || {
        let mut m = f.0.lock().unwrap();
        let written = |size: fn(usize) -> bool| m.since.iter().rfind(|(_, b)| size(b.len()));
        // A table has 2048 bytes, an entry 8.
        if let Some((at, _)) = written(|n| (9..2048).contains(&n)) {
            *track.lock().unwrap() = Some(*at);
        }
        if written(|n| n == 8).is_some() && *entry_fails.lock().unwrap() {
            m.unreadable = *track.lock().unwrap();
            return Err(io::Error::other("a synchronization that fails"));
        }
        drop(m);
        f.sync()
    };
    image.set_fsync(Fsync::Always, Arc::new(sync));
    let mut random = Random::new(1);
    let mut write = |image: &mut CkdImage<Shared>, h: u16| {
        let t = content(&mut random, (0, h));
        image.write_track(0, h, &t).unwrap();
        (t, image.write_through().is_ok())
    };
    // The first makes the table.
    assert!(write(&mut image, 1).1);
    *fails.lock().unwrap() = true;
    assert!(!write(&mut image, 2).1);
    *fails.lock().unwrap() = false;
    assert!(file.0.lock().unwrap().unreadable.is_some());

    let (third, done) = write(&mut image, 3);
    assert!(done, "another track");
    let (second, done) = write(&mut image, 2);
    assert!(done, "its next version");
    // On the disk, as another run finds it.
    let disk = file.0.lock().unwrap().disk.clone();
    let mut i = CkdImage::open(Cursor::new(disk)).unwrap();
    assert!(i.read_track(0, 2).unwrap() == second);
    assert!(i.read_track(0, 3).unwrap() == third);
}

/// The host fails at any time after an earlier close, while tracks or
/// groups are written, packed and closed again: an image whose header says
/// that it was closed is whole, and as one of the two closes left it. The
/// images are synchronized with [`Fsync::Never`], a CFBA image as always.
#[test]
fn a_header_says_closed_only_of_a_whole_image() {
    use Compression::{None as Stored, Zlib};
    let kinds = [
        Some((Format::Compressed, Stored)),
        Some((Format::Compressed, Zlib)),
        Some((Format::Compressed64, Stored)),
        Some((Format::Compressed64, Zlib)),
        None, // CFBA
    ];
    let (first, runs) = seeds(8);
    for kind in kinds {
        let (mut open, mut before, mut after) = (0, 0, 0);
        let mut damaged = Vec::new();
        for seed in first..first + runs {
            for (disk, states) in host_failures(seed, kind) {
                if disk[512 + 3] & 0x80 != 0 {
                    open += 1;
                    continue;
                }
                match whole(kind, &disk) {
                    Ok(now) if now == states[0] => before += 1,
                    Ok(now) if now == states[1] => after += 1,
                    Ok(_) => damaged.push(format!("seed {seed}: of neither close")),
                    Err(e) => damaged.push(format!("seed {seed}: {e}")),
                }
            }
        }
        assert!(
            damaged.is_empty(),
            "{kind:?}: {} of {} images that say closed are damaged, the first: {}",
            damaged.len(),
            damaged.len() + before + after,
            damaged[0]
        );
        // Fewer runs than usual need not meet each case.
        assert!(
            runs < 8 || open > 0 && before > 0 && after > 0,
            "{kind:?}: {open} open, {before} as before, {after} as after"
        );
    }
}

/// The host fails at any time from the creation of a compressed image to
/// the end of its first close: what the disk then has says that it was
/// closed only if it is the whole image, never an empty or a damaged one.
/// Once the close has ended, the disk has it closed.
#[test]
fn a_new_image_says_closed_only_when_it_is_whole() {
    use Compression::{None as Stored, Zlib};
    // The compressed device header: its version, and the option "opened".
    let says_closed = |disk: &[u8]| {
        disk.get(512..516)
            .is_some_and(|h| h[..3] != [0; 3] && h[3] & 0x80 == 0)
    };
    let kinds = [
        Some((Format::Compressed, Stored)),
        Some((Format::Compressed, Zlib)),
        Some((Format::Compressed64, Stored)),
        Some((Format::Compressed64, Zlib)),
        None, // CFBA
    ];
    let (first, runs) = seeds(20);
    for kind in kinds {
        let (mut open, mut closed) = (0, 0);
        for seed in first..first + runs {
            let mut random = Random::new(seed);
            let medium = Shared::new(Medium::new(Vec::new(), Random::new(seed ^ 0x5555)));
            let disks = Arc::new(Mutex::new(Vec::new()));
            let fail = |m: &Shared, disks: &Mutex<Vec<Vec<u8>>>| {
                for _ in 0..4 {
                    let disk = m.0.lock().unwrap().after_a_crash();
                    disks.lock().unwrap().push(disk);
                }
            };
            let (m, d) = (medium.clone(), Arc::clone(&disks));
            let sync = Arc::new(move || {
                fail(&m, &d);
                m.sync()
            });
            // None written, some or all, as a volume may be empty.
            let written = random.below(TRACKS.len() + 1);
            match kind {
                Some((format, compression)) => {
                    let file = medium.clone();
                    let mut image =
                        CkdImage::create_compressed(file, HEADER, 40, format, compression).unwrap();
                    fail(&medium, &disks);
                    image.set_fsync(Fsync::Never, sync);
                    for &(c, h) in &TRACKS[..written] {
                        let t = content(&mut random, (c, h));
                        image.write_track(c, h, &t).unwrap();
                        if random.one_in(2) {
                            image.write_back(None).unwrap();
                        }
                        fail(&medium, &disks);
                    }
                    image.into_inner().unwrap();
                }
                None => {
                    let mut image = fba_on(&[], None, Some(medium.clone()));
                    fail(&medium, &disks);
                    image.set_sync(sync);
                    for &g in GROUPS.iter().take(written) {
                        let n = GROUP_BLOCKS.min(BLOCKS - g * GROUP_BLOCKS) as usize;
                        let fill = vec![random.below(256) as u8; n * BLOCK];
                        image.write(g * GROUP_BLOCKS, &fill).unwrap();
                        fail(&medium, &disks);
                    }
                    image.close().unwrap();
                }
            }
            let now = whole(kind, &medium.data()).unwrap();
            let last = medium.0.lock().unwrap().disk.clone();
            assert!(last == medium.data(), "seed {seed}: all is on the disk");
            assert!(says_closed(&last), "seed {seed}: closed");
            for disk in std::mem::take(&mut *disks.lock().unwrap()) {
                if !says_closed(&disk) {
                    open += 1;
                    continue;
                }
                closed += 1;
                let there = whole(kind, &disk)
                    .unwrap_or_else(|e| panic!("{kind:?}, seed {seed}, says closed: {e}"));
                assert!(there == now, "{kind:?}, seed {seed}: closed, not whole");
            }
        }
        assert!(
            runs < 20 || open > 0 && closed > 0,
            "{kind:?}: {open} open, {closed} closed"
        );
    }
}

/// What the disk may have when the host fails, taken at every write
/// through and before every synchronization that follows a close, each
/// with the contents the image had at that close and at the next.
#[allow(clippy::type_complexity)]
fn host_failures(
    seed: u64,
    kind: Option<(Format, Compression)>,
) -> Vec<(Vec<u8>, [Vec<Vec<u8>>; 2])> {
    let mut random = Random::new(seed);
    let medium = Shared::new(Medium::new(Vec::new(), Random::new(seed ^ 0x5555)));
    let disks = Arc::new(Mutex::new(Vec::new()));
    let fail = |m: &Shared, disks: &Mutex<Vec<Vec<u8>>>| {
        for _ in 0..3 {
            let disk = m.0.lock().unwrap().after_a_crash();
            disks.lock().unwrap().push(disk);
        }
    };
    let (m, d) = (medium.clone(), Arc::clone(&disks));
    let sync = Arc::new(move || {
        fail(&m, &d);
        m.sync()
    });
    let mut states = Vec::new();
    match kind {
        Some((format, compression)) => {
            let file = medium.clone();
            let mut image =
                CkdImage::create_compressed(file, HEADER, 40, format, compression).unwrap();
            image.set_fsync(Fsync::Never, sync);
            for _ in 0..2 {
                disks.lock().unwrap().clear();
                for _ in 0..10 {
                    let (c, h) = TRACKS[random.below(TRACKS.len())];
                    let t = content(&mut random, (c, h));
                    image.write_track(c, h, &t).unwrap();
                    image.write_through().unwrap();
                    if random.one_in(3) {
                        image.write_back(None).unwrap();
                    }
                    fail(&medium, &disks);
                }
                image.flush().unwrap();
                fail(&medium, &disks);
                states.push(whole(kind, &medium.data()).unwrap());
            }
        }
        None => {
            let mut image = fba_on(&[], None, Some(medium.clone()));
            image.set_sync(sync);
            for _ in 0..2 {
                disks.lock().unwrap().clear();
                for _ in 0..10 {
                    let g = GROUPS[random.below(GROUPS.len())];
                    let mut b = read_group(&mut image, g).unwrap();
                    let (fill, step) = (random.below(256), random.below(3));
                    for (i, b) in b.iter_mut().enumerate() {
                        *b = (fill + i * step) as u8;
                    }
                    image.write(g * GROUP_BLOCKS, &b).unwrap();
                    fail(&medium, &disks);
                }
                image.close().unwrap();
                fail(&medium, &disks);
                states.push(whole(kind, &medium.data()).unwrap());
            }
        }
    }
    let states: [Vec<Vec<u8>>; 2] = states.try_into().unwrap();
    let disks = std::mem::take(&mut *disks.lock().unwrap());
    disks.into_iter().map(|d| (d, states.clone())).collect()
}

/// The contents of the image `disk`, or what is wrong with it.
fn whole(kind: Option<(Format, Compression)>, disk: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let file = Cursor::new(disk.to_vec());
    if kind.is_some() {
        let mut i = CkdImage::open(file).map_err(|e| format!("does not open: {e}"))?;
        let read = |&(c, h): &(u16, u16)| {
            i.read_track(c, h)
                .map_err(|e| format!("track {c} {h}: {e}"))
        };
        TRACKS.iter().map(read).collect()
    } else {
        let mut i = FbaImage::open(file, 0, None).map_err(|e| format!("does not open: {e}"))?;
        let read = |&g: &u32| {
            let mut b = vec![0; GROUP_BLOCKS.min(BLOCKS - g * GROUP_BLOCKS) as usize * BLOCK];
            i.read(g * GROUP_BLOCKS, &mut b)
                .map_err(|e| format!("group {g}: {e}"))?;
            Ok(b)
        };
        GROUPS.iter().map(read).collect()
    }
}

/// The host fails while an image is repaired that a run did not close, of
/// whose writes, the option "opened" too, the disk may lack any: once the
/// repair's first synchronization has ended, before which the repair
/// changes nothing, the image is whole, and says that it was closed only
/// with its free space chain.
#[test]
fn a_repair_says_closed_only_of_a_whole_image() {
    let ckd = Some((Format::Compressed, Compression::Zlib));
    let (first, runs) = seeds(20);
    for kind in [ckd, None] {
        let (mut open, mut closed) = (0, 0);
        for seed in first..first + runs {
            let mut random = Random::new(seed);
            let medium = Shared::new(Medium::new(Vec::new(), Random::new(seed ^ 0x5555)));
            // Closed and on the disk; then written, and left like that.
            match kind {
                Some((format, compression)) => {
                    let file = medium.clone();
                    let mut image =
                        CkdImage::create_compressed(file, HEADER, 40, format, compression).unwrap();
                    for end in [true, false] {
                        for at in TRACKS {
                            let t = content(&mut random, at);
                            image.write_track(at.0, at.1, &t).unwrap();
                            image.write_through().unwrap();
                        }
                        if end {
                            image.flush().unwrap();
                            medium.sync().unwrap();
                        }
                    }
                    // Not dropped, which would close it.
                    std::mem::forget(image);
                }
                None => {
                    let mut image = fba_on(&[], None, Some(medium.clone()));
                    for end in [true, false] {
                        for g in GROUPS {
                            let fill = [random.below(256) as u8; BLOCK];
                            image.write(g * GROUP_BLOCKS, &fill).unwrap();
                        }
                        if end {
                            image.close().unwrap();
                            medium.sync().unwrap();
                        }
                    }
                }
            }
            let left = medium.data();
            assert!(left[512 + 3] & 0x80 != 0, "seed {seed}: left open");
            let now = whole(kind, &left).unwrap();
            let disks = Arc::new(Mutex::new(Vec::new()));
            let (m, d) = (medium.clone(), Arc::clone(&disks));
            let (ended, before) = (Mutex::new(false), left);
            let sync = Arc::new(move || {
                let mut ended = ended.lock().unwrap();
                // The chain is written over space that entries on the disk
                // may still point to: not before the first one.
                assert!(*ended || m.data() == before, "the chain");
                for _ in 0..if *ended { 4 } else { 0 } {
                    let disk = m.0.lock().unwrap().after_a_crash();
                    d.lock().unwrap().push(disk);
                }
                *ended = true;
                m.sync()
            });
            if kind.is_some() {
                let mut image = CkdImage::open(medium.clone()).unwrap();
                image.set_fsync(Fsync::Never, sync);
                image.repair().unwrap();
            } else {
                let mut image = fba_on(&[], Some(medium.clone()), None);
                image.set_sync(sync);
                image.close().unwrap();
            }
            let mut disks = std::mem::take(&mut *disks.lock().unwrap());
            disks.push(medium.0.lock().unwrap().disk.clone());
            let last = disks.len() - 1;
            for (n, disk) in disks.into_iter().enumerate() {
                let there = whole(kind, &disk).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                assert!(there == now, "seed {seed}: not as the run left it");
                let is_open = disk[512 + 3] & 0x80 != 0;
                assert!(!(is_open && n == last), "seed {seed}: not closed");
                *if is_open { &mut open } else { &mut closed } += 1;
                if is_open {
                    continue;
                }
                let (header, length) = (&disk[512..1024], disk.len() as u64);
                let (file, what) = (Cursor::new(disk.clone()), format!("seed {seed}"));
                if kind.is_some() {
                    let i = CkdImage::open(file).unwrap();
                    i.tables().agrees(header, length, &what);
                } else {
                    let i = FbaImage::open(file, 0, None).unwrap();
                    i.tables().agrees(header, length, &what);
                }
            }
        }
        assert!(
            runs < 20 || open > 0 && closed > 0,
            "{kind:?}: {open} open, {closed} closed"
        );
    }
}

/// Before a CFBA image's first write its option "opened", and nothing
/// else, is written and synchronized, once until a close. If that fails,
/// it is told at once and once, the image is written all the same, and no
/// later close works: what was lost is not known.
#[test]
fn a_cfba_image_is_written_though_opened_is_not_synchronized() {
    for fails in [false, true] {
        let medium = Shared::new(Medium::new(Vec::new(), Random::new(1)));
        let mut image = fba_on(&[], None, Some(medium.clone()));
        image.close().unwrap();
        // What the file had at each synchronization.
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (m, s) = (medium.clone(), Arc::clone(&seen));
        image.set_sync(Arc::new(move || {
            let mut seen = s.lock().unwrap();
            seen.push(m.data());
            if fails && seen.len() == 1 {
                return Err(io::Error::other("no sync"));
            }
            m.sync()
        }));
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&told);
        image.tell_unsynced(Arc::new(move |e| to.lock().unwrap().push(e.to_owned())));
        let mut opened = medium.data();
        assert!(opened[512 + 3] & 0x80 == 0);
        opened[512 + 3] |= 0x80;

        image.write(7, &[0xF1; BLOCK]).unwrap();
        let expected: &[&str] = if fails { &["no sync"] } else { &[] };
        assert_eq!(*told.lock().unwrap(), expected, "at once");
        image.write(300, &[0xF2; BLOCK]).unwrap();
        assert!(
            *seen.lock().unwrap() == [opened],
            "once, and only the option"
        );
        assert_eq!(*told.lock().unwrap(), expected, "once");
        for _ in 0..2 {
            assert_eq!(image.close().is_err(), fails);
        }
        let file = medium.data();
        assert_eq!(file[512 + 3] & 0x80 != 0, fails, "still opened");
        let mut left = FbaImage::open(Cursor::new(file), 0, None).unwrap();
        for (block, fill) in [(7, 0xF1), (300, 0xF2)] {
            let mut b = [0; BLOCK];
            left.read(block, &mut b).unwrap();
            assert_eq!(b, [fill; BLOCK]);
        }
        // After a close that worked, the next write does it again.
        if !fails {
            let before = seen.lock().unwrap().len();
            image.write(7, &[0xF3; BLOCK]).unwrap();
            assert_eq!(seen.lock().unwrap().len(), before + 1);
        }
    }
}

/// A CFBA image whose option "opened" the file does not take is not
/// written, and the next write tries it again.
#[test]
fn a_cfba_image_is_not_written_without_opened() {
    let medium = Shared::new(Medium::new(Vec::new(), Random::new(1)));
    let mut image = fba_on(&[], None, Some(medium.clone()));
    image.close().unwrap();
    let m = medium.clone();
    image.set_sync(Arc::new(move || m.sync()));
    let before = medium.data();
    medium.0.lock().unwrap().unwritable = Some(512 + 3);
    assert!(image.write(7, &[0xF1; BLOCK]).is_err());
    assert!(medium.data() == before, "nothing is written");
    medium.0.lock().unwrap().unwritable = None;
    image.write(7, &[0xF1; BLOCK]).unwrap();
    assert!(medium.0.lock().unwrap().disk[512 + 3] & 0x80 != 0);
    image.close().unwrap();
}
