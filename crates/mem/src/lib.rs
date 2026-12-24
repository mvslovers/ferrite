//! Main storage and storage keys of a CPC.
//!
//! All guest storage accesses are atomic (so that several PUs and channel
//! data transfer can later share storage without data races) and
//! big-endian. Storage keys are kept per 2K block for all architectures,
//! the two of a 4K block in one atomic halfword, so that both change in
//! one access (D189).
//!
//! For CPUs that keep decoded instructions, storage counts the writes to
//! the halfwords of instructions kept, per line of [`CODE_LINE`] bytes
//! ([`MainStorage::code_version`]), and the changes of storage keys
//! ([`MainStorage::key_generation`]).
//!
//! Halfwords, words and doublewords on their boundaries are read and
//! written as one atomic access of their width ([`MainStorage::read_be`],
//! [`MainStorage::write_be`]), so that they are block-concurrent; other
//! multi-byte accesses go byte by byte. Current limitations, to be lifted
//! with multiprocessing:
//! - accesses of different widths to the same bytes are atomic only as
//!   long as storage is accessed by one thread at a time, as now;
//! - all accesses use relaxed ordering.

use std::fmt;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering, fence};

/// Size of the block covered by one storage key.
pub const KEY_BLOCK: u64 = 2048;

/// Storage sizes must be a multiple of this (one 4K page).
pub const PAGE: u64 = 4096;

/// The lines whose writes are counted for decoded instructions: small, as
/// programs keep data next to their code.
pub const CODE_LINE: u64 = 64;

/// An absolute address outside the configured main storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Addressing(pub u64);

impl fmt::Display for Addressing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "absolute address {:#x} is outside main storage", self.0)
    }
}

impl std::error::Error for Addressing {}

/// A storage key in its architected format (as stored by ISK):
/// bits 0-3 access-control bits, bit 4 fetch protection, bit 5 reference,
/// bit 6 change, bit 7 zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageKey(u8);

impl StorageKey {
    /// Fetch-protection bit.
    pub const FETCH: u8 = 0x08;
    /// Reference bit.
    pub const REFERENCE: u8 = 0x04;
    /// Change bit.
    pub const CHANGE: u8 = 0x02;

    /// Creates a key from its architected byte; bit 7 is ignored.
    pub const fn from_byte(b: u8) -> Self {
        Self(b & 0xFE)
    }

    /// The architected byte.
    pub const fn to_byte(self) -> u8 {
        self.0
    }

    /// Access-control bits (0-15).
    pub const fn access(self) -> u8 {
        self.0 >> 4
    }

    /// Whether fetches are protected.
    pub const fn fetch_protected(self) -> bool {
        self.0 & Self::FETCH != 0
    }

    /// Reference bit.
    pub const fn referenced(self) -> bool {
        self.0 & Self::REFERENCE != 0
    }

    /// Change bit.
    pub const fn changed(self) -> bool {
        self.0 & Self::CHANGE != 0
    }
}

// The reinterpretation in `zeroed_doublewords` needs this.
const _: () = assert!(std::mem::align_of::<u64>() == std::mem::align_of::<AtomicU64>());

/// Allocates `len` zeroed atomic doublewords in one zero-initialised
/// allocation.
fn zeroed_doublewords(len: usize) -> Box<[AtomicU64]> {
    let words: Box<[u64]> = vec![0u64; len].into_boxed_slice();
    let raw = Box::into_raw(words) as *mut [AtomicU64];
    // SAFETY: `AtomicU64` has the same size and bit validity as `u64` and
    // an alignment of 8 (documented for targets with 64-bit atomics), so a
    // boxed slice of `u64` aligned to 8 can be reinterpreted as one of
    // `AtomicU64` of the same length; ownership is transferred unchanged.
    unsafe { Box::from_raw(raw) }
}

/// The keys of a 4K block's halfword (`MainStorage::keys`), the first first.
fn pair(word: u16) -> [StorageKey; 2] {
    [
        StorageKey::from_byte(word as u8),
        StorageKey::from_byte((word >> 8) as u8),
    ]
}

/// The lines of a 2K block: a bit each in the block's word of
/// [`MainStorage`]'s `blocks`.
const LINES_PER_BLOCK: usize = (KEY_BLOCK / CODE_LINE) as usize;
const _: () = assert!(LINES_PER_BLOCK == u32::BITS as usize);

/// The bits of the lines `from..to` of a 2K block in its word of
/// `blocks`, the first line's the lowest (`to` > `from`).
#[inline(always)]
fn lines_of_block(from: usize, to: usize) -> u32 {
    (u32::MAX >> (LINES_PER_BLOCK - (to - from))) << from
}

/// The order of the CPUs' fetches and stores of storage as other CPUs
/// observe them (GA22-7000-10 pp. 5-29, 5-32): the fetches of an
/// instruction after those of the instructions before it, its stores
/// after theirs; only a store may appear to come after a later fetch of
/// another location. That is what acquire loads and release stores give
/// (on x86 plain moves, on AArch64 its load-acquire and store-release);
/// a CPU serialization is a fence beyond them (`Cpu`).
///
/// The marks of code need more ([`MainStorage::code_version`]): whoever
/// writes storage must find the marks that another thread set before it
/// read what was written there, or that thread must read what was
/// written. So a write is followed by a full barrier before its look at
/// the marks ([`MainStorage::written`]), and the other side's accesses
/// are sequentially consistent.
const LOAD: Ordering = Ordering::Acquire;
const STORE: Ordering = Ordering::Release;

/// The bits of the halfwords of the bytes `from..to` of a line, the first
/// halfword leftmost (`to` > `from`, both within the line).
#[inline(always)]
fn halfwords(from: usize, to: usize) -> u32 {
    let (first, last) = (from / 2, (to - 1) / 2);
    (u32::MAX >> first) & (u32::MAX << (31 - last))
}

/// The eight bytes that begin `r` bytes (1 to 7) into the doubleword
/// `lo`, as loaded, and continue into the doubleword `hi` after it.
/// As one double shift (`SHRD` on x86).
#[inline(always)]
fn funnel(lo: u64, hi: u64, r: usize) -> u64 {
    let bits = 8 * r as u32;
    if cfg!(target_endian = "little") {
        ((u128::from(hi) << 64 | u128::from(lo)) >> bits) as u64
    } else {
        ((u128::from(lo) << 64 | u128::from(hi)) >> (64 - bits)) as u64
    }
}

/// The first byte, in storage order, that is not zero of a doubleword as
/// loaded (`v` not zero).
#[inline(always)]
fn first_byte(v: u64) -> usize {
    if cfg!(target_endian = "little") {
        v.trailing_zeros() as usize / 8
    } else {
        v.leading_zeros() as usize / 8
    }
}

/// The versions of the lines of a 2K block of storage
/// ([`MainStorage::block_versions`]).
#[derive(Clone, Copy)]
pub struct BlockVersions<'a>(&'a [AtomicU64; LINES_PER_BLOCK]);

impl BlockVersions<'_> {
    /// The version of the line of the byte at `offset` in the block.
    #[inline(always)]
    pub fn get(&self, offset: usize) -> u32 {
        version(self.0[(offset / CODE_LINE as usize) % LINES_PER_BLOCK].load(Ordering::Acquire))
    }
}

/// The version in the word of a line ([`MainStorage`]'s `lines`).
#[inline(always)]
fn version(line: u64) -> u32 {
    (line >> 32) as u32
}

/// The marks in the word of a line.
#[inline(always)]
fn marks(line: u64) -> u32 {
    line as u32
}

/// One more version of a line, in its word.
const NEXT_VERSION: u64 = 1 << 32;

/// Resets the marks `mask` of a line and counts its version up, in one
/// interlocked update of its word.
fn reset_marks(line: &AtomicU64, mask: u32) {
    let mut w = line.load(Ordering::Acquire);
    loop {
        let next = u64::from(version(w).wrapping_add(1)) << 32 | u64::from(marks(w) & !mask);
        match line.compare_exchange_weak(w, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(now) => w = now,
        }
    }
}

/// Main storage of a CPC and its storage keys.
pub struct MainStorage {
    /// The bytes, allocated as doublewords, so that halfwords, words and
    /// doublewords on their boundaries are aligned for atomic accesses of
    /// their width.
    doublewords: Box<[AtomicU64]>,
    /// The storage keys, one halfword per 4K block: the key of its first
    /// 2K block in the low byte, of its second in the high byte. Every
    /// access of a key is an access of its halfword, so that a CPU that
    /// sets or reads the two keys of a 4K block does so in one access
    /// (GA22-7000-10, p. 5-28; D189).
    keys: Box<[AtomicU16]>,
    /// Per line of [`CODE_LINE`] bytes, in one word, so that the CPUs of a
    /// configuration mark and write it with interlocked updates: in the
    /// high half its version, which counts the writes to halfwords of it
    /// marked as code; in the low half its marks, a bit per halfword (the
    /// first leftmost): a CPU keeps an instruction that it is part of.
    lines: Box<[AtomicU64]>,
    /// Per 2K block, a bit per line (the first the lowest) that is set
    /// before the line's marks are: a write of whole lines looks at the
    /// marks of those lines only whose bit is set. With one writer
    /// ([`Self::one_writer`]) a bit is reset when its line has no marks
    /// left; with more threads it stays set, as a thread that marks the
    /// line may have found it set and gone on.
    blocks: Box<[AtomicU32]>,
    /// Counts the changes of storage keys other than setting reference
    /// and change bits.
    key_generation: AtomicU64,
    /// Whether one thread at a time writes storage and marks code in it
    /// ([`Self::one_writer`]).
    one_writer: bool,
}

impl MainStorage {
    /// Allocates zeroed storage of `size` bytes (a positive multiple of 4K).
    pub fn new(size: u64) -> Self {
        assert!(
            size > 0 && size.is_multiple_of(PAGE),
            "storage size must be a positive multiple of 4K"
        );
        let len = usize::try_from(size).expect("storage size exceeds host address space");
        let lines = len / CODE_LINE as usize;
        Self {
            doublewords: zeroed_doublewords(len / 8),
            keys: (0..len / PAGE as usize)
                .map(|_| AtomicU16::new(0))
                .collect(),
            lines: (0..lines).map(|_| AtomicU64::new(0)).collect(),
            blocks: (0..lines / LINES_PER_BLOCK)
                .map(|_| AtomicU32::new(0))
                .collect(),
            key_generation: AtomicU64::new(0),
            one_writer: false,
        }
    }

    /// Declares that one thread at a time writes this storage and marks
    /// code in it, as the one CPU of a machine does, whose channel
    /// programs run on its thread: its writes then need no barrier
    /// before their look at the marks. Storage that the threads of
    /// several CPUs write is not to be declared so.
    pub fn one_writer(&mut self) {
        self.one_writer = true;
    }

    /// Whether the storage was declared as written by one thread at a
    /// time ([`Self::one_writer`]).
    pub fn has_one_writer(&self) -> bool {
        self.one_writer
    }

    /// Marks the halfwords of an instruction of `len` bytes (at most 6) at
    /// `abs` as code, and returns the version of the line where it begins:
    /// until it changes, they are not written. An instruction may continue
    /// in the first two halfwords of the next line; a write that resets
    /// marks there changes the version of this line too (`Self::written`).
    ///
    /// The text that is kept with the version is to be read after this,
    /// with [`Self::read_code`]: text read before may have been written
    /// since by a thread that found no mark, and no version tells it.
    /// Read after, either it is what that thread wrote, or the thread
    /// finds the marks and changes the version.
    pub fn code_version(&self, abs: u64, len: u64) -> Result<u32, Addressing> {
        self.check(abs, len.max(1))?;
        let line = (abs / CODE_LINE) as usize;
        let at = (abs % CODE_LINE) as usize;
        let end = at + len.max(1) as usize;
        // The marks are set and the version read in one access, so that a
        // write that resets the marks after them also changes the version.
        // The line's bit in its block is set before (`blocks`).
        let mark = |l: usize, mask: u32| {
            let word = &self.lines[l];
            let w = word.load(Ordering::SeqCst);
            if marks(w) & mask == mask {
                w
            } else {
                let (block, bit) = (
                    &self.blocks[l / LINES_PER_BLOCK],
                    1 << (l % LINES_PER_BLOCK),
                );
                if block.load(Ordering::SeqCst) & bit == 0 {
                    block.fetch_or(bit, Ordering::SeqCst);
                }
                word.fetch_or(u64::from(mask), Ordering::SeqCst)
            }
        };
        let w = mark(line, halfwords(at, end.min(CODE_LINE as usize)));
        if end > CODE_LINE as usize {
            mark(line + 1, halfwords(0, end - CODE_LINE as usize));
        }
        Ok(version(w))
    }

    /// Whether the halfwords of an instruction of `len` bytes (at most 6)
    /// at `abs` are all marked as code. After [`Self::code_version`] has
    /// marked them they are, until one of them is written: so the keeper
    /// of an instruction whose line has another version tells a write to
    /// the instruction itself from one beside it.
    pub fn is_code(&self, abs: u64, len: u64) -> bool {
        if self.check(abs, len.max(1)).is_err() {
            return false;
        }
        let line = (abs / CODE_LINE) as usize;
        let at = (abs % CODE_LINE) as usize;
        let end = at + len.max(1) as usize;
        let marked =
            |l: usize, mask: u32| marks(self.lines[l].load(Ordering::Acquire)) & mask == mask;
        marked(line, halfwords(at, end.min(CODE_LINE as usize)))
            && (end <= CODE_LINE as usize
                || marked(line + 1, halfwords(0, end - CODE_LINE as usize)))
    }

    /// Reads `buf.len()` bytes of text at `abs` after their halfwords
    /// were marked ([`Self::code_version`]): what a write that did not
    /// find the marks has stored is read.
    pub fn read_code(&self, abs: u64, buf: &mut [u8]) -> Result<(), Addressing> {
        let start = self.check(abs, buf.len() as u64)?;
        for (b, cell) in buf.iter_mut().zip(&self.bytes()[start..]) {
            *b = cell.load(Ordering::SeqCst);
        }
        Ok(())
    }

    /// The version of the line containing `abs` (see
    /// [`Self::code_version`]); a line outside storage has none that
    /// matches.
    #[inline]
    pub fn version(&self, abs: u64) -> u32 {
        self.lines
            .get((abs / CODE_LINE) as usize)
            .map_or(u32::MAX, |w| version(w.load(Ordering::Acquire)))
    }

    /// The versions of the lines of the 2K block containing `abs` (see
    /// [`Self::code_version`]), if it is in storage.
    #[inline]
    pub fn block_versions(&self, abs: u64) -> Option<BlockVersions<'_>> {
        let first = usize::try_from(abs / CODE_LINE).ok()? & !(LINES_PER_BLOCK - 1);
        self.lines
            .get(first..first + LINES_PER_BLOCK)?
            .try_into()
            .ok()
            .map(BlockVersions)
    }

    /// Counts the changes of storage keys, by SET STORAGE KEY, the reset of
    /// reference or change bits, or a clear; until it changes, no key
    /// changed but for reference and change bits being set.
    #[inline]
    pub fn key_generation(&self) -> u64 {
        self.key_generation.load(Ordering::Relaxed)
    }

    /// Counts a change of the storage keys where none changed: what was
    /// kept by [`Self::key_generation`] is not used again, as after a SET
    /// STORAGE KEY. For a diagnostic aid that begins to watch a block that
    /// the CPUs' caches of checked accesses may already have.
    pub fn renew_key_generation(&self) {
        self.key_generation.fetch_add(1, Ordering::Relaxed);
    }

    /// The bytes from `start` were written: the version of a line changes
    /// where they include a halfword marked as code, and the marks of the
    /// halfwords written are reset; if one of its first two halfwords was
    /// among them, which may belong to an instruction of the line before,
    /// the version of that line changes too. The marks of the other
    /// halfwords stay: who keeps an instruction there finds by them that
    /// it was not the one written ([`Self::is_code`]). Most writes are
    /// within one line without code: a load and a test, after the barrier
    /// that keeps the look at the marks behind the write for every other
    /// thread ([`Self::after_write`]).
    #[inline(always)]
    fn written(&self, start: usize, len: usize) {
        let line = CODE_LINE as usize;
        let l = start / line;
        if (start + len - 1) / line != l {
            self.written_lines(start, len);
            return;
        }
        self.after_write();
        let code = marks(self.lines[l].load(Ordering::SeqCst));
        if code != 0 {
            let at = start % line;
            let written = code & halfwords(at, at + len);
            if written != 0 {
                self.written_code(l, written);
            }
        }
    }

    /// [`Self::written`] for a byte, or a halfword, word or doubleword on
    /// its boundary (`len` of 1, 2, 4 or 8, `start` a multiple of it): it
    /// lies in one line, and its halfwords are a constant number of bits
    /// shifted to their place.
    #[inline(always)]
    fn written_unit(&self, start: usize, len: usize) {
        let line = CODE_LINE as usize;
        let l = start / line;
        self.after_write();
        let code = marks(self.lines[l].load(Ordering::SeqCst));
        if code != 0 {
            let mask = (u32::MAX << (32 - len.div_ceil(2))) >> ((start % line) / 2);
            if code & mask != 0 {
                self.written_code(l, code & mask);
            }
        }
    }

    /// [`Self::written`] for a write across lines: the first and the last
    /// line by the halfwords written; the lines between them, written
    /// whole, by their blocks' bits (`blocks`), as most blocks written
    /// have no code: one look per 2K block, and at the marks of a line
    /// only where its bit is set.
    ///
    /// A bit is set before its line's marks, and a thread that marks
    /// reads the text after both. So if the look at a block finds a bit
    /// not set, the write came before the marking in the order of the
    /// barrier and the sequentially consistent accesses, and the marking
    /// thread reads what was written; if it finds the bit set, it looks
    /// at the line's marks as before.
    #[inline(never)]
    fn written_lines(&self, start: usize, len: usize) {
        let line = CODE_LINE as usize;
        let end = start + len;
        let (first, last) = (start / line, (end - 1) / line);
        self.after_write();
        let part = |l: usize, mask: u32| {
            let code = marks(self.lines[l].load(Ordering::SeqCst));
            if code & mask != 0 {
                self.written_code(l, code & mask);
            }
        };
        part(first, halfwords(start - first * line, line));
        let mut l = first + 1;
        while l < last {
            let b = l / LINES_PER_BLOCK;
            let to = last.min((b + 1) * LINES_PER_BLOCK);
            let base = b * LINES_PER_BLOCK;
            let mut set =
                self.blocks[b].load(Ordering::SeqCst) & lines_of_block(l - base, to - base);
            while set != 0 {
                part(base + set.trailing_zeros() as usize, u32::MAX);
                set &= set - 1;
            }
            l = to;
        }
        part(last, halfwords(0, end - last * line));
    }

    /// Between a write and its look at the marks: a full barrier, where
    /// another thread may mark what was written. Without it the write
    /// could still be in the host's store buffer when the marks are
    /// read as not set, while the other thread, having set them, reads
    /// what was there before; both would be wrong for ever (the pattern
    /// of Dekker's mutual exclusion). With it, one of the two sees the
    /// other.
    ///
    /// The tests that fail without it fail on x86 only. On AArch64 the
    /// write is a store-release and the look at the marks a
    /// load-acquire of the sequentially consistent kind (`STLR`, `LDAR`),
    /// which is not reordered before it: there the order of the load
    /// alone keeps the two apart (seen on an Apple M2, where the tests
    /// pass without the barrier). So neither the barrier nor the order
    /// of that load is to be given up for the other.
    #[inline(always)]
    fn after_write(&self) {
        if !self.one_writer {
            fence(Ordering::SeqCst);
        }
    }

    /// [`Self::written`] for a write to the marked halfwords `written`
    /// of line `l`. With one writer the line's bit in its block is reset
    /// when no mark is left (`blocks`).
    #[inline(never)]
    fn written_code(&self, l: usize, written: u32) {
        reset_marks(&self.lines[l], written);
        if written & 0xC000_0000 != 0 && l > 0 {
            self.lines[l - 1].fetch_add(NEXT_VERSION, Ordering::AcqRel);
        }
        if self.one_writer && marks(self.lines[l].load(Ordering::SeqCst)) == 0 {
            self.blocks[l / LINES_PER_BLOCK]
                .fetch_and(!(1 << (l % LINES_PER_BLOCK)), Ordering::SeqCst);
        }
    }

    /// Size in bytes.
    pub fn size(&self) -> u64 {
        self.bytes().len() as u64
    }

    /// Clears all storage and keys (system reset clear).
    pub fn clear(&self) {
        for d in self.doublewords.iter() {
            d.store(0, STORE);
        }
        for k in self.keys.iter() {
            k.store(0, STORE);
        }
        for w in self.lines.iter() {
            reset_marks(w, u32::MAX);
        }
        if self.one_writer {
            for b in self.blocks.iter() {
                b.store(0, Ordering::SeqCst);
            }
        }
        self.key_generation.fetch_add(1, Ordering::Relaxed);
    }

    /// The bytes of storage.
    #[inline(always)]
    fn bytes(&self) -> &[AtomicU8] {
        let len = self.doublewords.len() * 8;
        // SAFETY: the doublewords are `len` bytes in one allocation;
        // `AtomicU8` has the size and alignment of `u8` and accepts any bit
        // pattern, so the bytes of an `AtomicU64` may be viewed as
        // `AtomicU8`s for as long as the doublewords are borrowed.
        unsafe { std::slice::from_raw_parts(self.doublewords.as_ptr().cast::<AtomicU8>(), len) }
    }

    /// Reads a big-endian halfword, word or doubleword (`N` = 2, 4 or 8)
    /// at `abs`: on its boundary as one atomic access, else byte by byte.
    #[inline(always)]
    pub fn read_be<const N: usize>(&self, abs: u64) -> Result<u64, Addressing> {
        let start = self.check(abs, N as u64)?;
        let p = self.bytes()[start..start + N].as_ptr();
        if start % N == 0 {
            // SAFETY: `p` points to `N` bytes of the allocation of the
            // doublewords, aligned to `N` (the allocation is aligned to 8),
            // and atomics of any width accept any bit pattern.
            unsafe {
                match N {
                    2 => {
                        return Ok(u64::from(u16::from_be((*p.cast::<AtomicU16>()).load(LOAD))));
                    }
                    4 => {
                        return Ok(u64::from(u32::from_be((*p.cast::<AtomicU32>()).load(LOAD))));
                    }
                    8 => {
                        return Ok(u64::from_be((*p.cast::<AtomicU64>()).load(LOAD)));
                    }
                    _ => {}
                }
            }
        }
        Ok(self.bytes()[start..start + N]
            .iter()
            .fold(0, |v, b| v << 8 | u64::from(b.load(LOAD))))
    }

    /// Writes the low `N` bytes of `v` big-endian as a halfword, word or
    /// doubleword (`N` = 2, 4 or 8) at `abs`: on its boundary as one atomic
    /// access, else byte by byte.
    #[inline(always)]
    pub fn write_be<const N: usize>(&self, abs: u64, v: u64) -> Result<(), Addressing> {
        let start = self.check(abs, N as u64)?;
        let p = self.bytes()[start..start + N].as_ptr();
        let aligned = start % N == 0;
        // SAFETY: as in `read_be`.
        unsafe {
            match N {
                2 if aligned => (*p.cast::<AtomicU16>()).store((v as u16).to_be(), STORE),
                4 if aligned => (*p.cast::<AtomicU32>()).store((v as u32).to_be(), STORE),
                8 if aligned => (*p.cast::<AtomicU64>()).store(v.to_be(), STORE),
                _ => {
                    for (k, b) in self.bytes()[start..start + N].iter().enumerate() {
                        b.store((v >> (8 * (N - 1 - k))) as u8, STORE);
                    }
                }
            }
        }
        if aligned {
            self.written_unit(start, N);
        } else {
            self.written(start, N);
        }
        Ok(())
    }

    /// Writes `words` big-endian from `abs`, as STORE MULTIPLE does: on a
    /// word boundary each word as one atomic access, else byte by byte.
    pub fn write_words(&self, abs: u64, words: &[u32]) -> Result<(), Addressing> {
        let n = words.len() * 4;
        let start = self.check(abs, n as u64)?;
        if n == 0 {
            return Ok(());
        }
        let bytes = &self.bytes()[start..start + n];
        if start % 4 == 0 {
            for (cells, w) in bytes.as_chunks::<4>().0.iter().zip(words) {
                // SAFETY: as in `read_be`: four bytes of the allocation of
                // the doublewords, aligned to 4.
                unsafe { (*cells.as_ptr().cast::<AtomicU32>()).store(w.to_be(), STORE) };
            }
        } else {
            for (cells, w) in bytes.as_chunks::<4>().0.iter().zip(words) {
                for (cell, b) in cells.iter().zip(w.to_be_bytes()) {
                    cell.store(b, STORE);
                }
            }
        }
        self.written(start, n);
        Ok(())
    }

    fn check(&self, abs: u64, len: u64) -> Result<usize, Addressing> {
        match abs.checked_add(len) {
            Some(end) if end <= self.size() => Ok(abs as usize),
            _ => Err(Addressing(abs)),
        }
    }

    /// Reads `buf.len()` bytes starting at `abs`. A halfword, word or
    /// doubleword on its boundary as one access (block-concurrent as other
    /// CPUs observe it, GA22-7000-10 p. 5-31); else the doublewords on
    /// their boundaries as one access each, the bytes before and after
    /// them one by one.
    pub fn read(&self, abs: u64, buf: &mut [u8]) -> Result<(), Addressing> {
        // Each unit as an array of its size: a copy of a length that the
        // compiler does not know is a call of the C library's memcpy,
        // which in a musl build costs more than the access.
        if abs.is_multiple_of(2)
            && let Ok(half) = <&mut [u8; 2]>::try_from(&mut *buf)
        {
            *half = (self.read_be::<2>(abs)? as u16).to_be_bytes();
            return Ok(());
        }
        if abs.is_multiple_of(4)
            && let Ok(word) = <&mut [u8; 4]>::try_from(&mut *buf)
        {
            *word = (self.read_be::<4>(abs)? as u32).to_be_bytes();
            return Ok(());
        }
        let start = self.check(abs, buf.len() as u64)?;
        let (head, body, _) = Self::split(start, buf.len());
        let bytes = self.bytes();
        for (b, cell) in buf[..head].iter_mut().zip(&bytes[start..]) {
            *b = cell.load(LOAD);
        }
        let words = &self.doublewords[(start + head) / 8..];
        for (chunk, word) in buf[head..head + body]
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(words)
        {
            chunk.copy_from_slice(&word.load(LOAD).to_ne_bytes());
        }
        let at = head + body;
        for (b, cell) in buf[at..].iter_mut().zip(&bytes[start + at..]) {
            *b = cell.load(LOAD);
        }
        Ok(())
    }

    /// The bytes of an area of `len` bytes at `start` before its first
    /// doubleword boundary, in whole doublewords, and after them.
    #[inline(always)]
    fn split(start: usize, len: usize) -> (usize, usize, usize) {
        let head = ((8 - start % 8) % 8).min(len);
        let body = (len - head) / 8 * 8;
        (head, body, len - head - body)
    }

    /// Writes `data` starting at `abs`. Keys are not changed. A halfword
    /// or word on its boundary is stored as one access (block-concurrent,
    /// p. 5-31); else the doublewords on their boundaries one access each,
    /// the bytes before and after them one by one.
    pub fn write(&self, abs: u64, data: &[u8]) -> Result<(), Addressing> {
        let unit = |n: usize| data.len() == n && abs.is_multiple_of(n as u64);
        if unit(2) {
            return self.write_be::<2>(abs, u64::from(u16::from_be_bytes([data[0], data[1]])));
        }
        if unit(4) {
            let w = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
            return self.write_be::<4>(abs, u64::from(w));
        }
        let start = self.check(abs, data.len() as u64)?;
        let (head, body, tail) = Self::split(start, data.len());
        let bytes = self.bytes();
        for (b, cell) in data[..head].iter().zip(&bytes[start..]) {
            cell.store(*b, STORE);
        }
        let words = &self.doublewords[(start + head) / 8..];
        for (chunk, word) in data[head..head + body].as_chunks::<8>().0.iter().zip(words) {
            let mut b = [0u8; 8];
            b.copy_from_slice(chunk);
            word.store(u64::from_ne_bytes(b), STORE);
        }
        let at = head + body;
        for (b, cell) in data[at..at + tail].iter().zip(&bytes[start + at..]) {
            cell.store(*b, STORE);
        }
        if !data.is_empty() {
            self.written(start, data.len());
        }
        Ok(())
    }

    /// Copies `len` bytes from `src` to `dst` one at a time, left to right:
    /// where the areas overlap, a byte stored is fetched again, as by MVC.
    pub fn copy_forward(&self, dst: u64, src: u64, len: u64) -> Result<(), Addressing> {
        let d = self.check(dst, len)?;
        let s = self.check(src, len)?;
        let n = len as usize;
        if n == 0 {
            return Ok(());
        }
        // Below 16 bytes the byte loop itself; the longer by doublewords,
        // out of line, so that the short, the most frequent, stay lean.
        if n < 16 {
            let bytes = self.bytes();
            for (x, y) in bytes[s..s + n].iter().zip(&bytes[d..d + n]) {
                y.store(x.load(LOAD), STORE);
            }
        } else {
            self.copy_words(d, s, n);
        }
        self.written(d, n);
        Ok(())
    }

    /// [`Self::copy_forward`] of 16 bytes or more, as the byte loop.
    #[inline(never)]
    fn copy_words(&self, d: usize, s: usize, n: usize) {
        // The target one byte to the right of the source, as MVC
        // propagates a byte through a field: each byte stored is the one
        // fetched for the next, so every byte is the first source byte,
        // fetched once as in the byte loop.
        if d == s + 1 {
            let first = self.bytes()[s].load(LOAD);
            self.fill_bytes::<false>(d, n, first);
            return;
        }
        let bytes = self.bytes();
        let copy = |from: usize, to: usize| {
            for (x, y) in bytes[s + from..s + to].iter().zip(&bytes[d + from..d + to]) {
                y.store(x.load(LOAD), STORE);
            }
        };
        // Areas aligned alike go by doublewords between their boundaries:
        // where the target is to the right of the source, the distance is
        // then a multiple of eight, and a doubleword fetched was stored
        // before, as in the byte loop.
        let mut done = 0;
        if let Some((head, words)) = Self::co_aligned(d, s, n) {
            copy(0, head);
            let (dw, sw) = ((d + head) / 8, (s + head) / 8);
            let from = &self.doublewords[sw..sw + words];
            let to = &self.doublewords[dw..dw + words];
            // In fours, each doubleword stored before the next is fetched.
            let ((from4, from1), (to4, to1)) = (from.as_chunks::<4>(), to.as_chunks::<4>());
            for (f, t) in from4.iter().zip(to4) {
                t[0].store(f[0].load(LOAD), STORE);
                t[1].store(f[1].load(LOAD), STORE);
                t[2].store(f[2].load(LOAD), STORE);
                t[3].store(f[3].load(LOAD), STORE);
            }
            for (f, t) in from1.iter().zip(to1) {
                t.store(f.load(LOAD), STORE);
            }
            done = head + words * 8;
        } else if !Self::refetched(d, s, n)
            && let Some((head, words, r)) = Self::shifted(d, s, n)
        {
            // Areas not aligned alike go by the target's doublewords, each
            // made of the two source doublewords that hold its bytes, each
            // of those loaded once, in fours: the four source doublewords
            // are loaded before the four target doublewords are stored. No
            // byte stored is fetched again, so this is the byte loop: a
            // source doubleword loaded lies wholly to the right of every
            // target doubleword stored before it, and where a target
            // doubleword is the place of a source doubleword of its four,
            // the byte loop too fetched those bytes before it stored them.
            copy(0, head);
            let (dw, sw) = ((d + head) / 8, (s + head) / 8);
            let from = &self.doublewords[sw..=sw + words];
            let to = &self.doublewords[dw..dw + words];
            let mut lo = from[0].load(LOAD);
            let ((to4, to1), (from4, from1)) = (to.as_chunks::<4>(), from[1..].as_chunks::<4>());
            for (t, f) in to4.iter().zip(from4) {
                let h = [
                    f[0].load(LOAD),
                    f[1].load(LOAD),
                    f[2].load(LOAD),
                    f[3].load(LOAD),
                ];
                t[0].store(funnel(lo, h[0], r), STORE);
                t[1].store(funnel(h[0], h[1], r), STORE);
                t[2].store(funnel(h[1], h[2], r), STORE);
                t[3].store(funnel(h[2], h[3], r), STORE);
                lo = h[3];
            }
            for (t, f) in to1.iter().zip(from1) {
                let hi = f.load(LOAD);
                t.store(funnel(lo, hi, r), STORE);
                lo = hi;
            }
            done = head + words * 8;
        }
        copy(done, n);
    }

    /// For areas of `n` bytes at `a` and `b` aligned alike within a
    /// doubleword: the bytes before the first doubleword boundary, and the
    /// whole doublewords after them. Below 16 bytes, the bytes alone.
    #[inline]
    fn co_aligned(a: usize, b: usize, n: usize) -> Option<(usize, usize)> {
        if (a ^ b) & 7 != 0 || n < 16 {
            return None;
        }
        let head = ((8 - a % 8) % 8).min(n);
        Some((head, (n - head) / 8))
    }

    /// For areas of `n` bytes at `a` and `b` not aligned alike within a
    /// doubleword: the bytes before `a`'s first doubleword boundary, the
    /// whole doublewords of `a` after them, and how far into its
    /// doubleword (1 to 7) the byte of `b` lies that goes with the first
    /// byte of the first of them. Each such doubleword of `a` goes with
    /// the bytes of two doublewords of `b`, both holding bytes of the area.
    /// Below 16 bytes, the bytes alone.
    #[inline]
    fn shifted(a: usize, b: usize, n: usize) -> Option<(usize, usize, usize)> {
        if (a ^ b) & 7 == 0 || n < 16 {
            return None;
        }
        let head = (8 - a % 8) % 8;
        Some((head, (n - head) / 8, (b + head) % 8))
    }

    /// Whether, processing `n` bytes from `src` into `dst` left to right a
    /// byte at a time, a byte stored is fetched again: the target begins
    /// within the source, to the right of its first byte.
    #[inline]
    fn refetched(dst: usize, src: usize, n: usize) -> bool {
        dst > src && dst < src + n
    }

    /// The first of `n` bytes at `a` and at `b` that differ, if any: its
    /// index and the two bytes, as fetched for the comparison. Below 16
    /// bytes byte by byte; the longer by doublewords, out of line.
    #[inline(always)]
    fn first_unequal(&self, a: usize, b: usize, n: usize) -> Option<(usize, u8, u8)> {
        if n >= 16 {
            return self.first_unequal_words(a, b, n);
        }
        let bytes = self.bytes();
        for (k, (x, y)) in bytes[a..a + n].iter().zip(&bytes[b..b + n]).enumerate() {
            let (x, y) = (x.load(LOAD), y.load(LOAD));
            if x != y {
                return Some((k, x, y));
            }
        }
        None
    }

    /// [`Self::first_unequal`] of 16 bytes or more.
    #[inline(never)]
    fn first_unequal_words(&self, a: usize, b: usize, n: usize) -> Option<(usize, u8, u8)> {
        let bytes = self.bytes();
        let unequal = |from: usize, to: usize| {
            bytes[a + from..a + to]
                .iter()
                .zip(&bytes[b + from..b + to])
                .enumerate()
                .map(|(k, (x, y))| (from + k, x.load(LOAD), y.load(LOAD)))
                .find(|&(_, x, y)| x != y)
        };
        // The first byte that differs of the doublewords `x` and `y` of the
        // bytes from `at`.
        let within = |at: usize, x: u64, y: u64| {
            let k = first_byte(x ^ y);
            (at + k, x.to_ne_bytes()[k], y.to_ne_bytes()[k])
        };
        let mut done = 0;
        if let Some((head, words)) = Self::co_aligned(a, b, n) {
            if let Some(j) = unequal(0, head) {
                return Some(j);
            }
            let (aw, bw) = ((a + head) / 8, (b + head) / 8);
            let (xs, ys) = (
                &self.doublewords[aw..aw + words],
                &self.doublewords[bw..bw + words],
            );
            // In fours, the four compared at once; the first that differs
            // of them is found again from the values loaded.
            let ((x4, x1), (y4, _)) = (xs.as_chunks::<4>(), ys.as_chunks::<4>());
            for (k, (x, y)) in x4.iter().zip(y4).enumerate() {
                let x = [
                    x[0].load(LOAD),
                    x[1].load(LOAD),
                    x[2].load(LOAD),
                    x[3].load(LOAD),
                ];
                let y = [
                    y[0].load(LOAD),
                    y[1].load(LOAD),
                    y[2].load(LOAD),
                    y[3].load(LOAD),
                ];
                if (x[0] ^ y[0]) | (x[1] ^ y[1]) | (x[2] ^ y[2]) | (x[3] ^ y[3]) != 0 {
                    let j = (0..4).find(|&j| x[j] != y[j]).unwrap_or(0);
                    return Some(within(head + 8 * (4 * k + j), x[j], y[j]));
                }
            }
            let at = 4 * x4.len();
            for (w, (x, y)) in x1.iter().zip(&ys[at..]).enumerate() {
                let (x, y) = (x.load(LOAD), y.load(LOAD));
                if x != y {
                    return Some(within(head + 8 * (at + w), x, y));
                }
            }
            done = head + words * 8;
        } else if let Some((head, words, r)) = Self::shifted(a, b, n) {
            if let Some(j) = unequal(0, head) {
                return Some(j);
            }
            let (aw, bw) = ((a + head) / 8, (b + head) / 8);
            let from = &self.doublewords[bw..=bw + words];
            let xs = &self.doublewords[aw..aw + words];
            let mut lo = from[0].load(LOAD);
            let ((x4, x1), (f4, f1)) = (xs.as_chunks::<4>(), from[1..].as_chunks::<4>());
            for (k, (x, f)) in x4.iter().zip(f4).enumerate() {
                let h = [
                    f[0].load(LOAD),
                    f[1].load(LOAD),
                    f[2].load(LOAD),
                    f[3].load(LOAD),
                ];
                let x = [
                    x[0].load(LOAD),
                    x[1].load(LOAD),
                    x[2].load(LOAD),
                    x[3].load(LOAD),
                ];
                let y = [
                    funnel(lo, h[0], r),
                    funnel(h[0], h[1], r),
                    funnel(h[1], h[2], r),
                    funnel(h[2], h[3], r),
                ];
                if (x[0] ^ y[0]) | (x[1] ^ y[1]) | (x[2] ^ y[2]) | (x[3] ^ y[3]) != 0 {
                    let j = (0..4).find(|&j| x[j] != y[j]).unwrap_or(0);
                    return Some(within(head + 8 * (4 * k + j), x[j], y[j]));
                }
                lo = h[3];
            }
            let at = 4 * x4.len();
            for (w, (x, f)) in x1.iter().zip(f1).enumerate() {
                let hi = f.load(LOAD);
                let (x, y) = (x.load(LOAD), funnel(lo, hi, r));
                if x != y {
                    return Some(within(head + 8 * (at + w), x, y));
                }
                lo = hi;
            }
            done = head + words * 8;
        }
        unequal(done, n)
    }

    /// Combines `len` bytes at `src` into those at `dst` with `f`, one at a
    /// time, left to right, as NC, OC, XC, MVN and MVZ do: where the areas
    /// overlap, a byte stored is fetched again. Returns whether a result
    /// byte is not zero. `f` combines the bytes of a target and a source
    /// doubleword, each with its own, as these instructions' operations
    /// are bitwise; for a byte it gets the bytes in the low bits.
    #[inline]
    pub fn combine_forward(
        &self,
        dst: u64,
        src: u64,
        len: u64,
        f: impl Fn(u64, u64) -> u64,
    ) -> Result<bool, Addressing> {
        let d = self.check(dst, len)?;
        let s = self.check(src, len)?;
        let n = len as usize;
        if n == 0 {
            return Ok(false);
        }
        // Below 16 bytes the byte loop itself, as in `copy_forward`.
        let any = if n < 16 {
            let bytes = self.bytes();
            let mut any = 0;
            for (x, t) in bytes[s..s + n].iter().zip(&bytes[d..d + n]) {
                let r = f(u64::from(t.load(LOAD)), u64::from(x.load(LOAD))) as u8;
                t.store(r, STORE);
                any |= r;
            }
            any != 0
        } else {
            self.combine_words(d, s, n, f)
        };
        self.written(d, n);
        Ok(any)
    }

    /// [`Self::combine_forward`] of 16 bytes or more, as the byte loop:
    /// whether a result byte is not zero.
    #[inline(never)]
    fn combine_words(&self, d: usize, s: usize, n: usize, f: impl Fn(u64, u64) -> u64) -> bool {
        let bytes = self.bytes();
        let combine = |from: usize, to: usize| {
            let mut any = 0;
            for (x, t) in bytes[s + from..s + to].iter().zip(&bytes[d + from..d + to]) {
                let r = f(u64::from(t.load(LOAD)), u64::from(x.load(LOAD))) as u8;
                t.store(r, STORE);
                any |= r;
            }
            any != 0
        };
        // By doublewords between the target's boundaries, as in
        // `copy_forward`: aligned alike, each target doubleword with the
        // source doubleword; else, where no byte stored is fetched again,
        // with the source bytes of two doublewords.
        let mut any = false;
        let mut done = 0;
        if let Some((head, words)) = Self::co_aligned(d, s, n) {
            // Each target doubleword stored before the next source
            // doubleword is loaded: to the right of the source by a
            // multiple of eight, the target is fetched again.
            any |= combine(0, head);
            let (dw, sw) = ((d + head) / 8, (s + head) / 8);
            let mut acc = 0;
            for (t, x) in self.doublewords[dw..dw + words]
                .iter()
                .zip(&self.doublewords[sw..sw + words])
            {
                let r = f(t.load(LOAD), x.load(LOAD));
                t.store(r, STORE);
                acc |= r;
            }
            any |= acc != 0;
            done = head + words * 8;
        } else if !Self::refetched(d, s, n)
            && let Some((head, words, r)) = Self::shifted(d, s, n)
        {
            // In fours, as in `copy_forward`.
            any |= combine(0, head);
            let (dw, sw) = ((d + head) / 8, (s + head) / 8);
            let from = &self.doublewords[sw..=sw + words];
            let to = &self.doublewords[dw..dw + words];
            let mut lo = from[0].load(LOAD);
            let mut acc = 0;
            let ((to4, to1), (from4, from1)) = (to.as_chunks::<4>(), from[1..].as_chunks::<4>());
            for (t, x) in to4.iter().zip(from4) {
                let h = [
                    x[0].load(LOAD),
                    x[1].load(LOAD),
                    x[2].load(LOAD),
                    x[3].load(LOAD),
                ];
                let o = [
                    t[0].load(LOAD),
                    t[1].load(LOAD),
                    t[2].load(LOAD),
                    t[3].load(LOAD),
                ];
                let v = [
                    f(o[0], funnel(lo, h[0], r)),
                    f(o[1], funnel(h[0], h[1], r)),
                    f(o[2], funnel(h[1], h[2], r)),
                    f(o[3], funnel(h[2], h[3], r)),
                ];
                for (t, v) in t.iter().zip(v) {
                    t.store(v, STORE);
                }
                acc |= v[0] | v[1] | v[2] | v[3];
                lo = h[3];
            }
            for (t, x) in to1.iter().zip(from1) {
                let hi = x.load(LOAD);
                let v = f(t.load(LOAD), funnel(lo, hi, r));
                t.store(v, STORE);
                acc |= v;
                lo = hi;
            }
            any |= acc != 0;
            done = head + words * 8;
        }
        any | combine(done, n)
    }

    /// Replaces each of `len` bytes at `dst`, left to right, by the byte of
    /// the 256-byte table at `table` that it designates, as TR does: where
    /// the areas overlap, a byte replaced is used again.
    pub fn translate_forward(&self, dst: u64, table: u64, len: u64) -> Result<(), Addressing> {
        let d = self.check(dst, len)?;
        let t = self.check(table, 256)?;
        let n = len as usize;
        if n == 0 {
            return Ok(());
        }
        let bytes = self.bytes();
        let table = &bytes[t..t + 256];
        for b in &bytes[d..d + n] {
            b.store(table[usize::from(b.load(LOAD))].load(LOAD), STORE);
        }
        self.written(d, n);
        Ok(())
    }

    /// The first of `len` bytes at `src` whose byte in the 256-byte table
    /// at `table` is not zero, as TRT finds it: its index and that byte.
    pub fn translate_test(
        &self,
        src: u64,
        table: u64,
        len: u64,
    ) -> Result<Option<(usize, u8)>, Addressing> {
        let s = self.check(src, len)?;
        let t = self.check(table, 256)?;
        let bytes = self.bytes();
        let table = &bytes[t..t + 256];
        Ok(bytes[s..s + len as usize]
            .iter()
            .enumerate()
            .map(|(k, b)| (k, table[usize::from(b.load(LOAD))].load(LOAD)))
            .find(|&(_, f)| f != 0))
    }

    /// Stores `len` copies of `byte` from `dst`.
    pub fn fill(&self, dst: u64, len: u64, byte: u8) -> Result<(), Addressing> {
        let d = self.check(dst, len)?;
        let n = len as usize;
        if n == 0 {
            return Ok(());
        }
        self.fill_bytes::<false>(d, n, byte);
        self.written(d, n);
        Ok(())
    }

    /// Stores `len` copies of `byte` from `dst` as the padding of MOVE
    /// LONG (D191). Those stores may be multiple-access references, whose
    /// intermediate results other CPUs and channels may observe
    /// (GA22-7000-10, p. 5-31); only the nonpadding part of the
    /// instruction is doubleword-concurrent and only MVC's first operand
    /// is stored left to right as they observe it (p. 5-32). So the
    /// doublewords are relaxed atomic stores after one release fence,
    /// where [`Self::fill`] makes each a store-release: a CPU or channel
    /// that sees one of them (every load of guest storage is an acquire
    /// load) sees the stores before the fence, and every later store of
    /// this thread, a store-release or a padding that begins with a fence
    /// of its own, comes after them all (p. 5-32). Another CPU may see the
    /// doublewords in any order, never one in part: each store stays an
    /// atomic access (D52). The bytes before the first doubleword boundary
    /// and after the last are store-releases, and the look at the marks
    /// of code follows the full barrier after the write as for every
    /// write (`Self::written`).
    pub fn pad(&self, dst: u64, len: u64, byte: u8) -> Result<(), Addressing> {
        let d = self.check(dst, len)?;
        let n = len as usize;
        if n == 0 {
            return Ok(());
        }
        self.fill_bytes::<true>(d, n, byte);
        // As after every write (D86): the full barrier, which orders the
        // relaxed stores too, and then the look at the marks of code.
        self.written(d, n);
        Ok(())
    }

    /// Stores `n` copies of `byte` from the checked offset `d`, by
    /// doublewords between their boundaries; the caller tells
    /// [`Self::written`]. As the padding of MOVE LONG (`PAD`) the
    /// doublewords are relaxed stores after a release fence ([`Self::pad`]).
    #[inline]
    fn fill_bytes<const PAD: bool>(&self, d: usize, n: usize, byte: u8) {
        let bytes = self.bytes();
        let (head, words) = Self::co_aligned(d, d, n).unwrap_or((n, 0));
        for b in &bytes[d..d + head] {
            b.store(byte, STORE);
        }
        // A constant of each form, so that every store is of one kind.
        let order = if PAD { Ordering::Relaxed } else { STORE };
        if PAD && words > 0 {
            fence(Ordering::Release);
        }
        let pattern = u64::from_ne_bytes([byte; 8]);
        // Eight stores a round: on AArch64 a store-release takes no
        // offset, and a loop of one store a round is bound by its
        // rounds.
        let (eights, rest) =
            self.doublewords[(d + head) / 8..(d + head) / 8 + words].as_chunks::<8>();
        for eight in eights {
            for w in eight {
                w.store(pattern, order);
            }
        }
        for w in rest {
            w.store(pattern, order);
        }
        for b in &bytes[d + head + 8 * words..d + n] {
            b.store(byte, STORE);
        }
    }

    /// The first of `len` bytes at `a` and at `b` that differ: its index
    /// and the two bytes.
    pub fn first_difference(
        &self,
        a: u64,
        b: u64,
        len: u64,
    ) -> Result<Option<(usize, u8, u8)>, Addressing> {
        let a = self.check(a, len)?;
        let b = self.check(b, len)?;
        Ok(self.first_unequal(a, b, len as usize))
    }

    /// The first of `len` bytes at `a` that is not `byte`: its index and
    /// the byte found.
    pub fn first_other(
        &self,
        a: u64,
        len: u64,
        byte: u8,
    ) -> Result<Option<(usize, u8)>, Addressing> {
        let a = self.check(a, len)?;
        let n = len as usize;
        let bytes = self.bytes();
        let other = |from: usize, to: usize| {
            bytes[a + from..a + to]
                .iter()
                .map(|x| x.load(LOAD))
                .enumerate()
                .find(|&(_, x)| x != byte)
                .map(|(k, x)| (from + k, x))
        };
        let (head, words) = Self::co_aligned(a, a, n).unwrap_or((n, 0));
        if let Some(found) = other(0, head) {
            return Ok(Some(found));
        }
        let pattern = u64::from_ne_bytes([byte; 8]);
        for (w, word) in self.doublewords[(a + head) / 8..(a + head) / 8 + words]
            .iter()
            .enumerate()
        {
            if word.load(LOAD) != pattern {
                let at = head + 8 * w;
                return Ok(other(at, at + 8));
            }
        }
        Ok(other(head + 8 * words, n))
    }

    /// Compares `len` bytes at `a` with those at `b`, as unsigned binary
    /// numbers, up to the first that differ.
    pub fn compare(&self, a: u64, b: u64, len: u64) -> Result<std::cmp::Ordering, Addressing> {
        let a = self.check(a, len)?;
        let b = self.check(b, len)?;
        Ok(self
            .first_unequal(a, b, len as usize)
            .map_or(std::cmp::Ordering::Equal, |(_, x, y)| x.cmp(&y)))
    }

    /// Compares the big-endian word or doubleword (`N` = 4 or 8) on its
    /// boundary at `abs` with `expected` and, if they are equal, replaces
    /// it with `new`, as one interlocked update that no other access to
    /// the location comes between (GA22-7000-10 p. 5-29): `Ok` with the
    /// value found if it was replaced, `Err` with it if not. It is a
    /// serialization point for the storage accesses around it.
    ///
    /// # Panics
    ///
    /// If `N` is not 4 or 8, or `abs` is not on its boundary.
    pub fn compare_and_swap<const N: usize>(
        &self,
        abs: u64,
        expected: u64,
        new: u64,
    ) -> Result<Result<u64, u64>, Addressing> {
        let start = self.check(abs, N as u64)?;
        assert!(start % N == 0, "an interlocked update on its boundary");
        let p = self.bytes()[start..start + N].as_ptr();
        // SAFETY: as in `read_be`; `p` is aligned to `N`.
        let result = unsafe {
            match N {
                4 => (*p.cast::<AtomicU32>())
                    .compare_exchange(
                        (expected as u32).to_be(),
                        (new as u32).to_be(),
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .map(|v| u64::from(u32::from_be(v)))
                    .map_err(|v| u64::from(u32::from_be(v))),
                8 => (*p.cast::<AtomicU64>())
                    .compare_exchange(
                        expected.to_be(),
                        new.to_be(),
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .map(u64::from_be)
                    .map_err(u64::from_be),
                _ => panic!("an interlocked update of a word or doubleword"),
            }
        };
        if result.is_ok() {
            self.written_unit(start, N);
        }
        Ok(result)
    }

    /// Replaces the byte at `abs` with `v` and returns the byte found, as
    /// one interlocked update (TEST AND SET, p. 7-38).
    pub fn swap_u8(&self, abs: u64, v: u8) -> Result<u8, Addressing> {
        let start = self.check(abs, 1)?;
        let old = self.bytes()[start].swap(v, Ordering::SeqCst);
        self.written_unit(start, 1);
        Ok(old)
    }

    /// Reads a byte.
    #[inline]
    pub fn read_u8(&self, abs: u64) -> Result<u8, Addressing> {
        let start = self.check(abs, 1)?;
        Ok(self.bytes()[start].load(LOAD))
    }

    /// Reads a big-endian halfword.
    pub fn read_u16(&self, abs: u64) -> Result<u16, Addressing> {
        Ok(self.read_be::<2>(abs)? as u16)
    }

    /// Reads a big-endian fullword.
    pub fn read_u32(&self, abs: u64) -> Result<u32, Addressing> {
        Ok(self.read_be::<4>(abs)? as u32)
    }

    /// Reads a big-endian doubleword.
    pub fn read_u64(&self, abs: u64) -> Result<u64, Addressing> {
        self.read_be::<8>(abs)
    }

    /// Writes a byte.
    #[inline]
    pub fn write_u8(&self, abs: u64, v: u8) -> Result<(), Addressing> {
        let start = self.check(abs, 1)?;
        self.bytes()[start].store(v, STORE);
        self.written_unit(start, 1);
        Ok(())
    }

    /// Writes a big-endian halfword.
    pub fn write_u16(&self, abs: u64, v: u16) -> Result<(), Addressing> {
        self.write_be::<2>(abs, u64::from(v))
    }

    /// Writes a big-endian fullword.
    pub fn write_u32(&self, abs: u64, v: u32) -> Result<(), Addressing> {
        self.write_be::<4>(abs, u64::from(v))
    }

    /// Writes a big-endian doubleword.
    pub fn write_u64(&self, abs: u64, v: u64) -> Result<(), Addressing> {
        self.write_be::<8>(abs, v)
    }

    /// The halfword of the keys of the 4K block containing `abs`, and the
    /// shift of the key of the 2K block containing it.
    #[inline(always)]
    fn key_word(&self, abs: u64) -> Result<(&AtomicU16, u32), Addressing> {
        self.check(abs, 1)?;
        let shift = ((abs / KEY_BLOCK) & 1) as u32 * 8;
        Ok((&self.keys[(abs / PAGE) as usize], shift))
    }

    /// A key changed other than by reference and change bits being set.
    fn key_changed(&self) {
        self.key_generation.fetch_add(1, Ordering::Relaxed);
    }

    /// The key of the 2K block containing `abs`.
    #[inline]
    pub fn key(&self, abs: u64) -> Result<StorageKey, Addressing> {
        let (word, shift) = self.key_word(abs)?;
        Ok(StorageKey::from_byte(
            (word.load(Ordering::Relaxed) >> shift) as u8,
        ))
    }

    /// Sets the key of the 2K block containing `abs`.
    pub fn set_key(&self, abs: u64, key: StorageKey) -> Result<(), Addressing> {
        self.swap_key(abs, key).map(drop)
    }

    /// Sets the key of the 2K block containing `abs` and gives the key it
    /// replaced, in one access, so that no reference or change bit set
    /// in between is lost.
    pub fn swap_key(&self, abs: u64, key: StorageKey) -> Result<StorageKey, Addressing> {
        let (word, shift) = self.key_word(abs)?;
        let new = u16::from(key.to_byte()) << shift;
        // `fetch_update`'s loop, with its orderings, written out: Rust
        // 1.100 deprecates `fetch_update` for `try_update`, which the
        // MSRV, 1.89, does not have.
        let mut old = word.load(Ordering::Relaxed);
        while let Err(w) = word.compare_exchange_weak(
            old,
            old & !(0xFF << shift) | new,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            old = w;
        }
        self.key_changed();
        Ok(StorageKey::from_byte((old >> shift) as u8))
    }

    /// Resets the reference bit of the 2K block containing `abs` and gives
    /// its key from before, in one access.
    pub fn reset_reference(&self, abs: u64) -> Result<StorageKey, Addressing> {
        let (word, shift) = self.key_word(abs)?;
        let old = word.fetch_and(
            !(u16::from(StorageKey::REFERENCE) << shift),
            Ordering::Relaxed,
        );
        self.key_changed();
        Ok(StorageKey::from_byte((old >> shift) as u8))
    }

    /// The keys of the two 2K blocks of the 4K block containing `abs`, the
    /// first first, in one access.
    pub fn keys_4k(&self, abs: u64) -> Result<[StorageKey; 2], Addressing> {
        let (word, _) = self.key_word(abs)?;
        Ok(pair(word.load(Ordering::Relaxed)))
    }

    /// Sets both keys of the 4K block containing `abs` to `key` and gives
    /// the keys they replaced, in one access.
    pub fn swap_keys_4k(&self, abs: u64, key: StorageKey) -> Result<[StorageKey; 2], Addressing> {
        let (word, _) = self.key_word(abs)?;
        let k = u16::from(key.to_byte());
        let old = word.swap(k << 8 | k, Ordering::Relaxed);
        self.key_changed();
        Ok(pair(old))
    }

    /// Resets the reference bits of both keys of the 4K block containing
    /// `abs` and gives the keys from before, in one access.
    pub fn reset_references_4k(&self, abs: u64) -> Result<[StorageKey; 2], Addressing> {
        let (word, _) = self.key_word(abs)?;
        let r = u16::from(StorageKey::REFERENCE);
        let old = word.fetch_and(!(r << 8 | r), Ordering::Relaxed);
        self.key_changed();
        Ok(pair(old))
    }

    /// Sets the reference bit, and the change bit if `changed`, of the block
    /// containing `abs`.
    #[inline]
    pub fn mark(&self, abs: u64, changed: bool) -> Result<(), Addressing> {
        let bits = StorageKey::REFERENCE | if changed { StorageKey::CHANGE } else { 0 };
        let (word, shift) = self.key_word(abs)?;
        let bits = u16::from(bits) << shift;
        // Most accesses find the bits set: a load, and the read-modify-write
        // only when a bit is still to be set.
        if word.load(Ordering::Relaxed) & bits != bits {
            word.fetch_or(bits, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Absolute addresses of all 4K pages whose change bit is set in any block.
    pub fn changed_pages(&self) -> Vec<u64> {
        let c = u16::from(StorageKey::CHANGE);
        (0..self.keys.len())
            .filter(|&p| self.keys[p].load(Ordering::Relaxed) & (c << 8 | c) != 0)
            .map(|p| p as u64 * PAGE)
            .collect()
    }

    /// Clears the change bits of all blocks.
    pub fn reset_change_bits(&self) {
        let c = u16::from(StorageKey::CHANGE);
        for k in self.keys.iter() {
            k.fetch_and(!(c << 8 | c), Ordering::Relaxed);
        }
        self.key_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_endian_round_trip() {
        let m = MainStorage::new(64 * 1024);
        m.write_u32(0x100, 0x1234_5678).unwrap();
        assert_eq!(m.read_u8(0x100).unwrap(), 0x12);
        assert_eq!(m.read_u16(0x102).unwrap(), 0x5678);
        assert_eq!(m.read_u32(0x100).unwrap(), 0x1234_5678);
        m.write_u64(0x200, 0x0102_0304_0506_0708).unwrap();
        assert_eq!(m.read_u64(0x200).unwrap(), 0x0102_0304_0506_0708);
    }

    #[test]
    fn addressing_at_the_end_of_storage() {
        let m = MainStorage::new(4096);
        assert!(m.write_u32(4092, 1).is_ok());
        assert_eq!(m.write_u32(4093, 1), Err(Addressing(4093)));
        assert_eq!(m.read_u8(4096), Err(Addressing(4096)));
        assert_eq!(m.read_u8(u64::MAX), Err(Addressing(u64::MAX)));
    }

    #[test]
    fn halfwords_words_and_doublewords_on_and_off_their_boundaries() {
        let mem = MainStorage::new(PAGE);
        let data: Vec<u8> = (1..=32).collect();
        mem.write(0, &data).unwrap();
        for at in 0..16u64 {
            let want = |n: usize| {
                data[at as usize..at as usize + n]
                    .iter()
                    .fold(0u64, |v, &b| v << 8 | u64::from(b))
            };
            assert_eq!(mem.read_be::<2>(at).unwrap(), want(2), "{at}");
            assert_eq!(mem.read_be::<4>(at).unwrap(), want(4), "{at}");
            assert_eq!(mem.read_be::<8>(at).unwrap(), want(8), "{at}");
        }
        for at in 0..16u64 {
            for (n, v) in [(2, 0xA1A2), (4, 0xB1B2_B3B4), (8, 0xC1C2_C3C4_C5C6_C7C8)] {
                mem.write(0, &data).unwrap();
                match n {
                    2 => mem.write_be::<2>(at, v).unwrap(),
                    4 => mem.write_be::<4>(at, v).unwrap(),
                    _ => mem.write_be::<8>(at, v).unwrap(),
                }
                let mut want = data.clone();
                for k in 0..n {
                    want[at as usize + k] = (v >> (8 * (n - 1 - k))) as u8;
                }
                let mut got = vec![0u8; 32];
                mem.read(0, &mut got).unwrap();
                assert_eq!(got, want, "{n} at {at}");
            }
        }
        // A word at the end of storage, and beyond.
        assert!(mem.read_be::<4>(PAGE - 4).is_ok());
        assert!(mem.read_be::<4>(PAGE - 2).is_err());
        assert!(mem.write_be::<8>(PAGE - 4, 0).is_err());
        // A write of a word changes the version of code it covers.
        let v = mem.code_version(0x40, 2).unwrap();
        mem.write_be::<4>(0x40, 0).unwrap();
        assert_ne!(mem.version(0x40), v);
    }

    #[test]
    fn reads_and_writes_of_any_length_at_any_offset() {
        let mem = MainStorage::new(PAGE);
        let data: Vec<u8> = (0..64u8)
            .map(|b| b.wrapping_mul(37).wrapping_add(11))
            .collect();
        for at in 0..16u64 {
            for len in 0..40usize {
                mem.write(0, &[0xEE; 80]).unwrap();
                mem.write(at, &data[..len]).unwrap();
                let mut want = vec![0xEE; 80];
                want[at as usize..at as usize + len].copy_from_slice(&data[..len]);
                let mut all = vec![0u8; 80];
                mem.read(0, &mut all).unwrap();
                assert_eq!(all, want, "write {len} at {at}");
                let mut part = vec![0u8; len];
                mem.read(at, &mut part).unwrap();
                assert_eq!(part, data[..len], "read {len} at {at}");
            }
        }
    }

    #[test]
    fn words_on_and_off_their_boundaries() {
        let mem = MainStorage::new(PAGE);
        for at in 0..8u64 {
            mem.write(0, &[0xEE; 32]).unwrap();
            mem.write_words(at, &[0x0102_0304, 0x0506_0708]).unwrap();
            let mut want = vec![0xEE; 32];
            want[at as usize..at as usize + 8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            let mut got = vec![0u8; 32];
            mem.read(0, &mut got).unwrap();
            assert_eq!(got, want, "{at}");
        }
        assert!(mem.write_words(PAGE - 4, &[1, 2]).is_err());
        let v = mem.code_version(0x44, 2).unwrap();
        mem.write_words(0x40, &[0, 0]).unwrap();
        assert_ne!(mem.version(0x44), v);
    }

    #[test]
    fn copies_fills_and_comparisons_by_doublewords_as_by_bytes() {
        let mem = MainStorage::new(PAGE);
        let data: Vec<u8> = (0..96u8)
            .map(|b| b.wrapping_mul(29).wrapping_add(7))
            .collect();
        // The byte loop of MVC, the reference.
        let forward = |m: &mut Vec<u8>, d: usize, s: usize, n: usize| {
            for j in 0..n {
                m[d + j] = m[s + j];
            }
        };
        for (d, s) in [
            (16, 0),
            (0, 16),
            (8, 0),
            (24, 0),
            (16, 16),
            (17, 1),
            (3, 11),
            (40, 1),
        ] {
            for n in [0, 1, 7, 8, 9, 23, 40, 56] {
                mem.write(0, &data).unwrap();
                mem.copy_forward(d as u64, s as u64, n as u64).unwrap();
                let mut want = data.clone();
                forward(&mut want, d, s, n);
                let mut got = vec![0u8; 96];
                mem.read(0, &mut got).unwrap();
                assert_eq!(got, want, "copy {n} from {s} to {d}");
            }
        }
        for (d, n) in [(0, 40), (3, 40), (5, 2), (8, 0), (1, 70)] {
            mem.write(0, &data).unwrap();
            mem.fill(d, n, 0x40).unwrap();
            let mut want = data.clone();
            want[d as usize..(d + n) as usize].fill(0x40);
            let mut got = vec![0u8; 96];
            mem.read(0, &mut got).unwrap();
            assert_eq!(got, want, "fill {n} at {d}");
            if n > 0 {
                assert_eq!(mem.first_other(d, n, 0x40).unwrap(), None);
                mem.write(d + n - 1, &[0x41]).unwrap();
                assert_eq!(
                    mem.first_other(d, n, 0x40).unwrap(),
                    Some(((n - 1) as usize, 0x41))
                );
            }
        }
        for (a, b) in [(0u64, 48u64), (3, 51), (3, 50)] {
            for at in [0usize, 5, 13, 30] {
                mem.write(0, &data).unwrap();
                mem.write(b, &data[..40]).unwrap();
                mem.write(a, &data[..40]).unwrap();
                assert_eq!(mem.first_difference(a, b, 40).unwrap(), None);
                assert_eq!(mem.compare(a, b, 40).unwrap(), std::cmp::Ordering::Equal);
                mem.write(b + at as u64, &[data[at] ^ 0x80]).unwrap();
                let want = (at, data[at], data[at] ^ 0x80);
                assert_eq!(
                    mem.first_difference(a, b, 40).unwrap(),
                    Some(want),
                    "{a} {b} {at}"
                );
                assert_eq!(mem.compare(a, b, 40).unwrap(), want.1.cmp(&want.2));
            }
        }
    }

    /// Moves, combinations and comparisons of areas at every pair of
    /// offsets within three doublewords, aligned alike or not, apart or
    /// overlapping either way, give what the byte loop gives.
    #[test]
    fn moves_combinations_and_comparisons_at_any_offsets_as_by_bytes() {
        let mem = MainStorage::new(PAGE);
        let data: Vec<u8> = (0..160u32)
            .map(|b| (b.wrapping_mul(0x9E37_79B9) >> 24) as u8)
            .collect();
        let snapshot = || {
            let mut got = vec![0u8; data.len()];
            mem.read(0, &mut got).unwrap();
            got
        };
        // The operations of NC, OC, XC, MVN and MVZ on a doubleword, and on
        // a byte as the byte loop does them.
        type Operation = fn(u64, u64) -> u64;
        let ops: [(&str, Operation); 5] = [
            ("and", |a, b| a & b),
            ("or", |a, b| a | b),
            ("xor", |a, b| a ^ b),
            ("numerics", |a, b| {
                (a & 0xF0F0_F0F0_F0F0_F0F0) | (b & 0x0F0F_0F0F_0F0F_0F0F)
            }),
            ("zones", |a, b| {
                (a & 0x0F0F_0F0F_0F0F_0F0F) | (b & 0xF0F0_F0F0_F0F0_F0F0)
            }),
        ];
        for d in 0..24usize {
            for s in 0..24usize {
                for n in [1usize, 2, 15, 16, 17, 23, 31, 32, 33, 40, 63, 64, 65, 100] {
                    mem.write(0, &data).unwrap();
                    mem.copy_forward(d as u64, s as u64, n as u64).unwrap();
                    let mut want = data.clone();
                    for j in 0..n {
                        want[d + j] = want[s + j];
                    }
                    assert_eq!(snapshot(), want, "copy {n} from {s} to {d}");
                    for (name, f) in ops {
                        mem.write(0, &data).unwrap();
                        let any = mem
                            .combine_forward(d as u64, s as u64, n as u64, f)
                            .unwrap();
                        let mut want = data.clone();
                        let mut nonzero = false;
                        for j in 0..n {
                            want[d + j] = f(u64::from(want[d + j]), u64::from(want[s + j])) as u8;
                            nonzero |= want[d + j] != 0;
                        }
                        assert_eq!(snapshot(), want, "{name} {n} from {s} into {d}");
                        assert_eq!(any, nonzero, "{name} {n} from {s} into {d}");
                    }
                }
            }
        }
        // Comparisons: equal areas, then one byte changed at each place.
        for a in 0..16u64 {
            for b in 80..96u64 {
                for n in [16usize, 17, 31, 40, 64] {
                    mem.write(0, &data).unwrap();
                    mem.write(b, &data[..n]).unwrap();
                    mem.write(a, &data[..n]).unwrap();
                    assert_eq!(mem.first_difference(a, b, n as u64).unwrap(), None);
                    assert_eq!(
                        mem.compare(a, b, n as u64).unwrap(),
                        std::cmp::Ordering::Equal
                    );
                    for (at, &byte) in data[..n].iter().enumerate() {
                        let other = byte ^ (1 << (at % 8));
                        mem.write(b + at as u64, &[other]).unwrap();
                        assert_eq!(
                            mem.first_difference(a, b, n as u64).unwrap(),
                            Some((at, byte, other)),
                            "{n} at {a} and {b}, unequal at {at}"
                        );
                        assert_eq!(
                            mem.compare(a, b, n as u64).unwrap(),
                            byte.cmp(&other),
                            "{n} at {a} and {b}, unequal at {at}"
                        );
                        mem.write(b + at as u64, &[byte]).unwrap();
                    }
                }
            }
        }
    }

    #[test]
    fn storage_of_one_writer() {
        let mut m = MainStorage::new(4096);
        assert!(!m.has_one_writer());
        m.one_writer();
        assert!(m.has_one_writer());
        // Its writes are told to the marks as any.
        let version = m.code_version(0x40, 2).unwrap();
        m.write(0x41, &[1]).unwrap();
        assert_ne!(m.version(0x40), version);
    }

    #[test]
    fn text_read_after_its_marks() {
        let m = MainStorage::new(4096);
        m.write(0x7FE, &[0x47, 0xF0, 0xB0, 0x10]).unwrap();
        let mut text = [0u8; 4];
        m.read_code(0x7FE, &mut text).unwrap();
        assert_eq!(text, [0x47, 0xF0, 0xB0, 0x10]);
        assert!(m.read_code(4094, &mut text).is_err());
        assert!(m.read_code(4096, &mut text[..1]).is_err());
    }

    /// A thread writes text while another marks it and then reads it, as
    /// a CPU stores into what another CPU is fetching for the first
    /// time. Either the reader has what was written, or the write found
    /// the marks and changed the version: never the old text with the
    /// version unchanged, which would stay in an instruction cache for
    /// ever.
    #[test]
    fn a_write_and_a_mark_at_the_same_time() {
        meet(
            PAGE,
            500_000,
            |_| 0x100,
            |mem, at, k| {
                mem.write_be::<4>(at, u64::from(k | 0x8000_0000)).unwrap();
            },
        );
    }

    /// As [`a_write_and_a_mark_at_the_same_time`], the write one of 1K
    /// whose middle lines are looked at by their blocks' bits (`blocks`):
    /// the text is in such a line, another in each round, whose bit is not
    /// yet set when the round begins.
    #[test]
    fn a_write_of_many_lines_and_a_mark_at_the_same_time() {
        meet(
            4 << 20,
            60_000,
            |k| 0x100 + CODE_LINE * u64::from(k - 1),
            |mem, at, k| {
                mem.fill(at - 0x100, 0x400, (k % 0xFE) as u8 + 1).unwrap();
            },
        );
    }

    /// As [`a_write_of_many_lines_and_a_mark_at_the_same_time`], the write
    /// the padding of MOVE LONG, whose doublewords are relaxed stores
    /// (D191): the barrier after the write keeps the look at the marks
    /// behind them as behind store-releases.
    #[test]
    fn a_padding_of_many_lines_and_a_mark_at_the_same_time() {
        meet(
            4 << 20,
            60_000,
            |k| 0x100 + CODE_LINE * u64::from(k - 1),
            |mem, at, k| {
                mem.pad(at - 0x100, 0x400, (k % 0xFE) as u8 + 1).unwrap();
            },
        );
    }

    /// The padding of MOVE LONG stores what a fill stores, at every offset
    /// within a doubleword and for every length up to 20 doublewords: the
    /// bytes before the first boundary, the doublewords by eights and
    /// alone, and the bytes after the last boundary (D191); and it tells
    /// the marks of code.
    #[test]
    fn a_padding_stores_what_a_fill_stores() {
        let mem = MainStorage::new(PAGE);
        let data: Vec<u8> = (0..256u32).map(|k| (k as u8) ^ 0x5A).collect();
        for d in 0..16u64 {
            for n in 0..=160u64 {
                mem.write(0, &data).unwrap();
                mem.pad(d, n, 0x40).unwrap();
                let mut want = data.clone();
                want[d as usize..(d + n) as usize].fill(0x40);
                let mut got = vec![0u8; 256];
                mem.read(0, &mut got).unwrap();
                assert_eq!(got, want, "pad {n} at {d}");
            }
        }
        let v = mem.code_version(0x3F8, 2).unwrap();
        mem.pad(0x203, 0x3FA, 0).unwrap();
        assert_ne!(mem.version(0x3F8), v);
        assert!(!mem.is_code(0x3F8, 2));
    }

    /// The padding of MOVE LONG keeps its place among the stores of the
    /// instructions before and after it (D191; GA22-7000-10, p. 5-32): a
    /// thread that sees a byte of it sees the store before it, and one
    /// that sees the store after it sees every byte of it. The area
    /// begins and ends off a doubleword boundary. On x86, where every
    /// store is a plain move, it cannot fail. On AArch64 it can, but need
    /// not: on an Apple M2 it passed three runs of three with the release
    /// fence of the padding taken out. So it is no proof of the fence,
    /// which rests on the manual's pp. 5-31 and 5-32.
    #[test]
    fn a_padding_between_two_stores() {
        use std::sync::Barrier;

        const BEFORE: u64 = 0x10;
        const AFTER: u64 = 0x20;
        const AREA: u64 = 0x103;
        const LEN: u64 = 0x3FA;
        const ROUNDS: u32 = 250;
        // Without a second host CPU the two never meet.
        if std::thread::available_parallelism().map_or(1, |n| n.get()) < 2 {
            return;
        }
        let mem = MainStorage::new(PAGE);
        for _ in 0..200 {
            mem.fill(0, PAGE, 0).unwrap();
            let start = Barrier::new(2);
            std::thread::scope(|s| {
                s.spawn(|| {
                    start.wait();
                    for k in 1..=ROUNDS {
                        mem.write_u32(BEFORE, k).unwrap();
                        mem.pad(AREA, LEN, k as u8).unwrap();
                        mem.write_u32(AFTER, k).unwrap();
                    }
                });
                s.spawn(|| {
                    start.wait();
                    let mut area = vec![0u8; LEN as usize];
                    loop {
                        let after = mem.read_u32(AFTER).unwrap();
                        mem.read(AREA, &mut area).unwrap();
                        assert!(area.iter().all(|&b| u32::from(b) >= after), "{after}");
                        let last = mem.read_u8(AREA + LEN - 9).unwrap();
                        let before = mem.read_u32(BEFORE).unwrap();
                        assert!(before >= u32::from(last), "{before} {last}");
                        if after == ROUNDS {
                            break;
                        }
                    }
                });
            });
        }
    }

    /// The meeting of a writing and a marking thread in storage of `size`
    /// bytes, `rounds` times: in round `k` the text is at `at(k)`, and the
    /// writer stores with `write`, which writes its four bytes with a
    /// value other than the old one.
    fn meet(size: u64, rounds: u32, at: fn(u32) -> u64, write: fn(&MainStorage, u64, u32)) {
        use std::sync::Arc;
        use std::sync::atomic::AtomicU32;

        const OLD: u32 = 0x1812_1812;
        // Without a second host CPU the two never meet.
        if std::thread::available_parallelism().map_or(1, usize::from) < 2 {
            return;
        }
        let mem = Arc::new(MainStorage::new(size));
        let (go, done) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        // What the marking thread got: the version and the text.
        let got = Arc::new(AtomicU64::new(0));
        /// What ends the waiting of the others when a thread fails.
        const FAILED: u32 = u32::MAX;
        struct Guard(Arc<AtomicU32>);
        impl Drop for Guard {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    self.0.store(FAILED, Ordering::Release);
                }
            }
        }
        // Waits for round `k`; a little later in some rounds, so that
        // the two meet in every order.
        fn wait(go: &AtomicU32, k: u32, late: u32) {
            let mut spins = 0u32;
            while go.load(Ordering::Acquire) != k {
                assert_ne!(go.load(Ordering::Acquire), FAILED, "another thread failed");
                spins += 1;
                if spins.is_multiple_of(1 << 12) {
                    std::thread::yield_now();
                } else {
                    std::hint::spin_loop();
                }
            }
            for _ in 0..late {
                std::hint::spin_loop();
            }
        }
        let writer = {
            let (mem, go, done) = (Arc::clone(&mem), Arc::clone(&go), Arc::clone(&done));
            std::thread::spawn(move || {
                let _guard = Guard(Arc::clone(&go));
                for k in 1..=rounds {
                    wait(&go, k, k.wrapping_mul(7) % 5);
                    write(&mem, at(k), k);
                    done.fetch_add(1, Ordering::AcqRel);
                }
            })
        };
        let marker = {
            let (mem, go, done) = (Arc::clone(&mem), Arc::clone(&go), Arc::clone(&done));
            let got = Arc::clone(&got);
            std::thread::spawn(move || {
                let _guard = Guard(Arc::clone(&go));
                for k in 1..=rounds {
                    wait(&go, k, k.wrapping_mul(3) % 5);
                    let version = mem.code_version(at(k), 4).unwrap();
                    let mut text = [0u8; 4];
                    mem.read_code(at(k), &mut text).unwrap();
                    let text = u32::from_be_bytes(text);
                    got.store(
                        u64::from(version) << 32 | u64::from(text),
                        Ordering::Release,
                    );
                    done.fetch_add(1, Ordering::AcqRel);
                }
            })
        };
        let mut stale = 0;
        for k in 1..=rounds {
            // The old text, unmarked: a write to marked text resets its
            // marks.
            mem.write_be::<4>(at(k), u64::from(OLD)).unwrap();
            mem.write_be::<4>(at(k), u64::from(OLD)).unwrap();
            done.store(0, Ordering::Release);
            go.store(k, Ordering::Release);
            let mut spins = 0u32;
            while done.load(Ordering::Acquire) != 2 {
                assert_ne!(go.load(Ordering::Acquire), FAILED, "a thread failed");
                spins += 1;
                if spins.is_multiple_of(1 << 12) {
                    std::thread::yield_now();
                } else {
                    std::hint::spin_loop();
                }
            }
            let got = got.load(Ordering::Acquire);
            let (version, text) = ((got >> 32) as u32, got as u32);
            if text == OLD && m_version(&mem, at(k)) == version {
                stale += 1;
            }
        }
        writer.join().unwrap();
        marker.join().unwrap();
        assert_eq!(stale, 0, "old text kept with the version unchanged");
    }

    fn m_version(mem: &MainStorage, abs: u64) -> u32 {
        mem.version(abs)
    }

    #[test]
    fn writes_to_code_by_halfwords() {
        let mem = MainStorage::new(PAGE);
        // An instruction of 4 bytes at 0x10, kept.
        let v = mem.code_version(0x10, 4).unwrap();
        // Data next to it, in its line: the version is unchanged.
        mem.write(0x14, &[1, 2, 3, 4]).unwrap();
        mem.write(0x0F, &[9]).unwrap();
        assert_eq!(mem.version(0x10), v);
        // Its second halfword: the version changes, once.
        mem.write(0x13, &[5]).unwrap();
        assert_ne!(mem.version(0x10), v);
        let w = mem.version(0x10);
        mem.write(0x12, &[5]).unwrap();
        assert_eq!(mem.version(0x10), w);
        // Kept again: marked again.
        assert_eq!(mem.code_version(0x10, 4).unwrap(), w);
        mem.write(0x10, &[0x1A]).unwrap();
        assert_ne!(mem.version(0x10), w);
        // Another line is not affected.
        assert_eq!(mem.version(0x50), mem.code_version(0x50, 2).unwrap());
    }

    /// A byte, and a halfword, word or doubleword on its boundary, written
    /// anywhere in a line with code at any of its halfwords: the version of
    /// the line changes if and only if the halfword is among those written.
    #[test]
    fn units_written_over_code() {
        let line = 3 * CODE_LINE;
        for len in [1, 2, 4, 8] {
            for at in (0..CODE_LINE).step_by(len as usize) {
                for code in (0..CODE_LINE).step_by(2) {
                    let m = MainStorage::new(PAGE);
                    let version = m.code_version(line + code, 2).unwrap();
                    match len {
                        1 => m.write_u8(line + at, 0x47).unwrap(),
                        2 => m.write_be::<2>(line + at, 0x4700).unwrap(),
                        4 => m.write_be::<4>(line + at, 0x4700_0000).unwrap(),
                        _ => m.write_be::<8>(line + at, 0x4700 << 48).unwrap(),
                    }
                    let written = code + 2 > at && code < at + len;
                    assert_eq!(
                        m.version(line + code) != version,
                        written,
                        "{len} bytes at {at}, code at {code}"
                    );
                }
            }
        }
    }

    /// A write across many lines changes the version of each line in
    /// which it writes a halfword marked as code: of the first and the
    /// last by the halfwords written, of those between them wherever
    /// they are marked.
    #[test]
    fn a_write_across_many_lines_over_code() {
        // From byte 6 of line 1 to byte 15 of line 31.
        let (start, end) = (CODE_LINE + 6, 31 * CODE_LINE + 16);
        let changes = |at: u64| {
            let m = MainStorage::new(PAGE);
            let version = m.code_version(at, 2).unwrap();
            m.fill(start, end - start, 0x40).unwrap();
            m.version(at) != version
        };
        assert!(changes(start));
        assert!(changes(CODE_LINE + 62));
        for line in 2..31 {
            assert!(changes(line * CODE_LINE), "line {line}");
            assert!(changes(line * CODE_LINE + 30), "line {line}");
            assert!(changes(line * CODE_LINE + 62), "line {line}");
        }
        assert!(changes(31 * CODE_LINE));
        assert!(changes(end - 2));
        // The halfwords before and after those written.
        assert!(!changes(8));
        assert!(!changes(CODE_LINE));
        assert!(!changes(start - 2));
        assert!(!changes(end));
        assert!(!changes(31 * CODE_LINE + 62));
        assert!(!changes(32 * CODE_LINE));
    }

    /// A write of whole lines across 2K blocks finds the code of each
    /// block by the bits of its lines (`blocks`). With one writer a line's
    /// bit is reset with its last mark and set again when it is marked
    /// again; with more threads it stays.
    #[test]
    fn a_write_across_blocks_over_code() {
        for one in [false, true] {
            let mut m = MainStorage::new(2 * PAGE);
            if one {
                m.one_writer();
            }
            // From the middle of the first block to the middle of the
            // fourth; code in each block, at their ends and in the last
            // line written.
            let (start, end) = (0x400, 0x1C00);
            let code = [0x4C0, 0x7C0, 0x800, 0xFFE, 0x1000, 0x17FE, 0x1800, 0x1BFE];
            let versions: Vec<u32> = code
                .iter()
                .map(|&a| m.code_version(a, 2).unwrap())
                .collect();
            let outside = m.code_version(0x1C00, 2).unwrap();
            m.fill(start, end - start, 0x40).unwrap();
            for (&a, &v) in code.iter().zip(&versions) {
                assert_ne!(m.version(a), v, "{a:X}");
                assert!(!m.is_code(a, 2), "{a:X}");
            }
            assert_eq!(m.version(0x1C00), outside);
            let bit = |a: u64| {
                m.blocks[(a / KEY_BLOCK) as usize].load(Ordering::SeqCst)
                    >> ((a % KEY_BLOCK) / CODE_LINE)
                    & 1
            };
            for &a in &code {
                assert_eq!(bit(a), u32::from(!one), "{a:X}");
            }
            assert_eq!(bit(0x1C00), 1);
            // Marked again, and written again.
            let v = m.code_version(0x900, 4).unwrap();
            assert_eq!(bit(0x900), 1);
            m.fill(start, end - start, 0).unwrap();
            assert_ne!(m.version(0x900), v);
        }
    }

    /// A write resets the marks of the halfwords it writes and of no
    /// others: who keeps an instruction finds by its marks whether it was
    /// the one written, or one beside it in its line.
    #[test]
    fn the_marks_of_what_was_not_written_stay() {
        let mem = MainStorage::new(PAGE);
        // Three instructions in a line: of 2, 4 and 6 bytes.
        for (at, len) in [(0x40, 2), (0x42, 4), (0x46, 6)] {
            assert!(!mem.is_code(at, len));
            mem.code_version(at, len).unwrap();
            assert!(mem.is_code(at, len));
        }
        // A part of what is marked is not all of it; nothing outside
        // storage is code.
        assert!(!mem.is_code(0x4A, 4) && !mem.is_code(PAGE - 2, 6));
        let v = mem.version(0x40);
        // The second halfword of the second: its version changes, and it
        // is no more marked; the other two are.
        mem.write(0x45, &[1]).unwrap();
        assert_ne!(mem.version(0x40), v);
        assert!(mem.is_code(0x40, 2) && !mem.is_code(0x42, 4) && mem.is_code(0x46, 6));
        // Marked again by its keeper; a write across the first two.
        mem.code_version(0x42, 4).unwrap();
        mem.write(0x41, &[2, 3]).unwrap();
        assert!(!mem.is_code(0x40, 2) && !mem.is_code(0x42, 4) && mem.is_code(0x46, 6));
        // A write across two lines: the last halfword of the one and the
        // first of the other, and not what else they have.
        for at in [0x40, 0x7E, 0x80, 0x90] {
            mem.code_version(at, 2).unwrap();
        }
        mem.write(0x7E, &[4, 5, 6, 7]).unwrap();
        assert!(mem.is_code(0x40, 2) && mem.is_code(0x90, 2));
        assert!(!mem.is_code(0x7E, 2) && !mem.is_code(0x80, 2));
        // A write of many lines over it.
        mem.write(0x00, &[0; 0x100]).unwrap();
        assert!(!mem.is_code(0x46, 6) && !mem.is_code(0x90, 2));
    }

    #[test]
    fn writes_to_an_instruction_across_two_lines() {
        let mem = MainStorage::new(PAGE);
        // An instruction of 6 bytes at 0x7C: 4 bytes in its line, 2 in the
        // next.
        let v = mem.code_version(0x7C, 6).unwrap();
        // Its part in the next line: its version changes.
        mem.write(0x81, &[1]).unwrap();
        assert_ne!(mem.version(0x7C), v);
        // Kept again; then another instruction of the next line is written:
        // the marks of the first one's part there stay, and its version,
        // and the next write to that part is seen.
        let v = mem.code_version(0x7C, 6).unwrap();
        mem.code_version(0x90, 2).unwrap();
        mem.write(0x90, &[2]).unwrap();
        assert_eq!(mem.version(0x7C), v);
        assert!(mem.is_code(0x7C, 6) && !mem.is_code(0x90, 2));
        mem.write(0x80, &[4]).unwrap();
        assert_ne!(mem.version(0x7C), v);
        assert!(!mem.is_code(0x7C, 6));
        // A write to data in the next line, after the instruction: no
        // change.
        let v = mem.code_version(0x7C, 6).unwrap();
        mem.write(0x84, &[3]).unwrap();
        assert_eq!(mem.version(0x7C), v);
    }

    #[test]
    fn keys_cover_2k_blocks() {
        let m = MainStorage::new(8192);
        m.set_key(0x800, StorageKey::from_byte(0x58)).unwrap();
        assert_eq!(m.key(0xFFF).unwrap().access(), 5);
        assert!(m.key(0xFFF).unwrap().fetch_protected());
        assert_eq!(m.key(0x7FF).unwrap(), StorageKey::default());
    }

    #[test]
    fn change_tracking_per_page() {
        let m = MainStorage::new(4 * 4096);
        m.mark(0x1800, true).unwrap();
        m.mark(0x2000, false).unwrap();
        assert_eq!(m.changed_pages(), vec![0x1000]);
        assert!(m.key(0x2000).unwrap().referenced());
        m.reset_change_bits();
        assert!(m.changed_pages().is_empty());
        assert!(m.key(0x1800).unwrap().referenced());
    }

    /// The two keys of a 4K block share a halfword (D189): each 2K key is
    /// set, marked and reset alone, and the pair in one access.
    #[test]
    fn the_keys_of_a_4k_block() {
        let m = MainStorage::new(2 * PAGE);
        let k = StorageKey::from_byte;
        // One half alone: the other and the next block keep theirs.
        assert_eq!(m.swap_key(0x1800, k(0x36)).unwrap(), k(0));
        assert_eq!(m.keys_4k(0x1000).unwrap(), [k(0), k(0x36)]);
        assert_eq!(m.keys_4k(0x1FFF).unwrap(), [k(0), k(0x36)]);
        assert_eq!(m.keys_4k(0).unwrap(), [k(0), k(0)]);
        // A mark sets the bits of its half only.
        m.mark(0x1000, true).unwrap();
        assert_eq!(m.keys_4k(0x1800).unwrap(), [k(0x06), k(0x36)]);
        // A half's reset gives its key from before and keeps the change bit.
        assert_eq!(m.reset_reference(0x17FF).unwrap(), k(0x06));
        assert_eq!(m.key(0x1000).unwrap(), k(0x02));
        assert_eq!(m.key(0x1800).unwrap(), k(0x36));
        // The pair: the old keys back, both set alike, in one access, which
        // changes the generation once.
        let generation = m.key_generation();
        assert_eq!(m.swap_keys_4k(0x1234, k(0x94)).unwrap(), [k(0x02), k(0x36)]);
        assert_eq!(m.key_generation(), generation + 1);
        assert_eq!(m.keys_4k(0x1000).unwrap(), [k(0x94), k(0x94)]);
        m.mark(0x1800, true).unwrap();
        // Both reference bits reset in one access, the change bits kept.
        assert_eq!(m.reset_references_4k(0x1000).unwrap(), [k(0x94), k(0x96)]);
        assert_eq!(m.key_generation(), generation + 2);
        assert_eq!(m.keys_4k(0x1000).unwrap(), [k(0x90), k(0x92)]);
        // Bit 7 of the operand is no part of a key.
        m.swap_keys_4k(0, k(0xFF)).unwrap();
        assert_eq!(m.keys_4k(0).unwrap(), [k(0xFE), k(0xFE)]);
        assert!(m.keys_4k(0x2000).is_err());
        // A clear zeroes both.
        m.clear();
        assert_eq!(m.keys_4k(0x1000).unwrap(), [k(0), k(0)]);
    }
}
