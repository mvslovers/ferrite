//! The access cache of a CPU: for operand accesses with the PSW key in
//! the operand space, the absolute 2K block of a logical block accessed
//! before, for fetches and for stores, so that accessing it again needs
//! neither translation, the access checks nor setting the reference and
//! change bits.
//!
//! An entry is made after an access that was checked and has set the
//! reference bit, and for a store the change bit, of its block; a store
//! makes the entry for fetches too, since what permits a store permits a
//! fetch. It is used only while what the checks depended on is unchanged,
//! its context:
//! - DAT, the operand space, its segment-table designation and the TLB's
//!   generation: the translation as the TLB gives it;
//! - the PSW key, the prefix, low-address protection and the storage keys
//!   ([`MainStorage::key_generation`]): protection as checked, and the
//!   reference and change bits still set, as nothing but setting them
//!   leaves the generation unchanged;
//! - the storage.
//!
//! The entries of a context are used again when the CPU is back in it:
//! the cache remembers the last few contexts with their epochs
//! ([`CONTEXTS`]). A program of the supervisor that sets its PSW key to
//! its caller's and back alternates between two contexts, in each of
//! which nothing has changed that the checks depended on, or it would be
//! another context.
//!
//! The cache is in use only while a general instruction with a handler of
//! its own executes ([`crate::general::HANDLERS`]): these change none of
//! the context, so that it is compared once before them, and again at
//! each look of a run at the other CPUs, for the reference bits that
//! another CPU reset; and not while PER is in effect, which records
//! storage alteration byte by byte.
//!
//! A key that another CPU sets takes effect at once, as the key is
//! inspected, and the change bit set, concurrently with each reference
//! (GA22-7000-10 p. 5-28, D127): SET STORAGE KEY takes the cache of each
//! other CPU of the configuration out of use ([`Base::clear`]), and the
//! CPU puts it in use again with the keys of then at its next access the
//! cache does not answer. The reference bit is not subject to the
//! concurrency rules (p. 5-28): an RRB of another CPU takes effect at the
//! next look. No entry is made for stores into the first block while
//! low-address protection is on, nor for the block of the word that the
//! signal log watches (`FERRITE_SIGNAL_WATCH`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering, fence};

use ferrite_mem::{KEY_BLOCK, MainStorage};

/// The entries for fetches and for stores, direct-mapped by logical block.
const ENTRIES: usize = 256;

/// The contexts remembered besides the one in use, each with its epoch
/// and with entries of its own, so that two contexts in turn do not take
/// each other's places.
const CONTEXTS: usize = 3;

/// A context remembered: its epoch, and where its entries begin.
type Before = (Context, u64, usize);

// A place among all entries is taken modulo their number without a
// division.
const _: () = assert!((ENTRIES * (CONTEXTS + 1)).is_power_of_two());

/// What the checks of an access depend on besides the address, packed:
/// the PSW key, DAT, the secondary space, low-address protection and the
/// TLB's generation; the segment-table designation and the prefix; the
/// storage keys' generation; the storage.
pub(crate) type Context = [u64; 4];

/// The context of operand accesses (see [`Context`]).
#[inline(always)]
pub(crate) fn context(
    key: u8,
    dat: Option<(u32, u32)>,
    secondary: bool,
    low_address: bool,
    prefix: u32,
    mem: &MainStorage,
) -> Context {
    let (std, tlb) = dat.unwrap_or((0, 0));
    [
        u64::from(key)
            | u64::from(dat.is_some()) << 8
            | u64::from(secondary) << 9
            | u64::from(low_address) << 10
            | u64::from(tlb) << 32,
        u64::from(std) | u64::from(prefix) << 32,
        mem.key_generation(),
        std::ptr::from_ref(mem) as u64,
    ]
}

/// Whether two contexts differ.
#[inline(always)]
fn differ(a: &Context, b: &Context) -> bool {
    a[0] != b[0] || a[1] != b[1] || a[2] != b[2] || a[3] != b[3]
}

/// An entry: the epoch of its context shifted left by 16 bits, or'ed with
/// the logical block; and the absolute block.
#[derive(Clone, Copy, Debug)]
struct Entry {
    tag: u64,
    abs: u64,
}

/// No entry: its tag matches nothing looked up.
const EMPTY: Entry = Entry {
    tag: u64::MAX,
    abs: 0,
};

struct State {
    /// The context of the entries made, and its epoch, counted from 1.
    context: Cell<Context>,
    epoch: Cell<u64>,
    /// The epoch given last: one is never given twice, so that the
    /// entries of a context that is forgotten are never used again.
    last: Cell<u64>,
    /// The contexts in use before, and which of them is forgotten next.
    before: [Cell<Before>; CONTEXTS],
    oldest: Cell<usize>,
    /// Where the entries of the context in use begin.
    at: Cell<usize>,
    /// The epoch in use, shifted left by 16 bits; 0 while not in use,
    /// or after another CPU set a key.
    base: Arc<Base>,
    /// The CPU has the cache in use: between [`ACache::enable`] and
    /// [`ACache::disable`].
    on: Cell<bool>,
    /// The CPU is one of several in its configuration.
    mp: bool,
    fetches: [Cell<Entry>; ENTRIES * (CONTEXTS + 1)],
    stores: [Cell<Entry>; ENTRIES * (CONTEXTS + 1)],
}

/// The base of a CPU's cache, which the other CPUs of its configuration
/// clear when they set a key. In a cache line of its own: the CPU loads
/// it at each access the cache answers.
#[repr(align(128))]
#[derive(Debug, Default)]
pub(crate) struct Base(AtomicU64);

impl Base {
    /// Another CPU set a key: the cache is out of use until its CPU puts
    /// it in use again, with the keys of then. Called after the key was
    /// set and counted ([`MainStorage::key_generation`]), and after a
    /// fence with sequential consistency (see [`ACache::enable`]).
    pub(crate) fn clear(&self) {
        self.0.store(0, Ordering::Relaxed);
    }
}

/// The access cache. It is a cache: the clones of a CPU share it, and it
/// takes no part in comparisons of CPU states.
#[derive(Clone)]
pub struct ACache(Rc<State>);

impl Default for ACache {
    /// The cache of a CPU alone, or of a CPU made apart from a
    /// configuration.
    fn default() -> Self {
        Self::of(Arc::default(), false)
    }
}

impl std::fmt::Debug for ACache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ACache")
    }
}

impl PartialEq for ACache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ACache {}

impl ACache {
    /// The cache of a CPU whose base is `base`, which the other CPUs of
    /// its configuration clear where `mp`.
    pub(crate) fn of(base: Arc<Base>, mp: bool) -> Self {
        Self(Rc::new(State {
            context: Cell::new([u64::MAX; 4]),
            epoch: Cell::new(0),
            last: Cell::new(0),
            before: std::array::from_fn(|k| Cell::new(([u64::MAX; 4], 0, (k + 1) * ENTRIES))),
            oldest: Cell::new(0),
            at: Cell::new(0),
            base,
            on: Cell::new(false),
            mp,
            fetches: [const { Cell::new(EMPTY) }; ENTRIES * (CONTEXTS + 1)],
            stores: [const { Cell::new(EMPTY) }; ENTRIES * (CONTEXTS + 1)],
        }))
    }

    /// Puts the cache in use for accesses in `context`: the entries made
    /// in another context are not used.
    ///
    /// With other CPUs the keys are looked at again after the base is
    /// stored, past a fence with sequential consistency, as another CPU
    /// that sets a key counts it, fences and then clears the base: either
    /// that clear comes after this store, or the keys' generation looked
    /// at here is the new one and the cache stays out of use, as the
    /// context has the old one. Then the CPU puts it in use again at its
    /// next access the cache does not answer ([`Self::cleared`]).
    #[inline]
    pub(crate) fn enable(&self, mem: &MainStorage, context: &Context) {
        let s = &*self.0;
        if differ(&s.context.get(), context) {
            self.change(context);
        }
        s.base.0.store(s.epoch.get() << 16, Ordering::Relaxed);
        s.on.set(true);
        if s.mp {
            fence(Ordering::SeqCst);
            if mem.key_generation() != context[2] {
                s.base.clear();
            }
        }
    }

    /// The cache is in use and its base was cleared by another CPU that
    /// set a key: the CPU puts it in use again before it makes an entry.
    #[inline]
    pub(crate) fn cleared(&self) -> bool {
        let s = &*self.0;
        s.on.get() && s.base.0.load(Ordering::Relaxed) == 0
    }

    /// Makes `context` the context in use: with the epoch and the entries
    /// it had if it is one of those remembered, so that the entries made
    /// in it are used again; else with a new epoch and the entries of the
    /// one remembered longest, of which none has the new epoch. The
    /// context left is remembered.
    #[cold]
    #[inline(never)]
    fn change(&self, context: &Context) {
        let s = &*self.0;
        crate::stats::count(crate::stats::Counter::AccessContexts, 1);
        let left = (s.context.get(), s.epoch.get(), s.at.get());
        let found = s.before.iter().find(|b| !differ(&b.get().0, context));
        let (place, epoch) = match found {
            Some(place) => (place, place.get().1),
            None => {
                let oldest = s.oldest.get();
                s.oldest.set((oldest + 1) % CONTEXTS);
                s.last.set(s.last.get() + 1);
                (&s.before[oldest], s.last.get())
            }
        };
        s.at.set(place.get().2);
        place.set(left);
        s.context.set(*context);
        s.epoch.set(epoch);
    }

    /// Takes the cache out of use.
    #[inline]
    pub(crate) fn disable(&self) {
        let s = &*self.0;
        s.on.set(false);
        s.base.0.store(0, Ordering::Relaxed);
    }

    /// The absolute address of the byte at the logical address `logical`
    /// (24 bits) for a fetch or a store, if the cache has its block.
    #[inline(always)]
    pub(crate) fn get(&self, logical: u32, store: bool) -> Option<u64> {
        let s = &*self.0;
        let block = logical >> 11;
        let entries = if store { &s.stores } else { &s.fetches };
        let e = entries[(s.at.get() + block as usize % ENTRIES) % entries.len()].get();
        let base = s.base.0.load(Ordering::Relaxed);
        (e.tag == base | u64::from(block)).then(|| e.abs | u64::from(logical & 0x7FF))
    }

    /// Makes the entry of the block of `logical` after a checked access to
    /// the absolute address `abs` that has set the reference bit, and for
    /// a store the change bit; nothing while the cache is not in use.
    #[inline]
    pub(crate) fn fill(&self, logical: u32, abs: u64, store: bool) {
        let s = &*self.0;
        let base = s.base.0.load(Ordering::Relaxed);
        if base == 0 {
            return;
        }
        let block = logical >> 11;
        let e = Entry {
            tag: base | u64::from(block),
            abs: abs & !(KEY_BLOCK - 1),
        };
        let at = (s.at.get() + block as usize % ENTRIES) % s.fetches.len();
        s.fetches[at].set(e);
        if store {
            s.stores[at].set(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Cpu, ProgramException, Psw, Reset, RunState, Step};
    use ferrite_mem::{MainStorage, StorageKey};

    /// Low-address protection in CR0.
    const LAP: u32 = 0x1000_0000;

    fn cpu(mem: &MainStorage, program: &[u8]) -> Cpu {
        mem.write(0x1000, program).unwrap();
        let mut cpu = Cpu::new();
        cpu.reset(Reset::InitialCpu);
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        cpu
    }

    /// One instruction, by a step or in a run of one.
    fn one(cpu: &mut Cpu, mem: &MainStorage, run: bool) -> Step {
        if run {
            cpu.run(mem, 1).1
        } else {
            cpu.step(mem)
        }
    }

    fn both(test: impl Fn(bool)) {
        test(false);
        test(true);
    }

    /// The entries of a context are used again when it is in use again,
    /// while it is one of the last few; a context forgotten begins anew,
    /// and its entries are never used again.
    #[test]
    fn a_context_in_use_again() {
        use super::{ACache, CONTEXTS, context};

        let mem = MainStorage::new(64 * 1024);
        let cache = ACache::default();
        let of = |key| context(key, None, false, false, 0, &mem);
        // Key 0 fetches from one block, key 8 from another and stores.
        cache.enable(&mem, &of(0));
        cache.fill(0x1234, 0x1234, false);
        assert_eq!(cache.get(0x1238, false), Some(0x1238));
        cache.enable(&mem, &of(8));
        assert_eq!(cache.get(0x1238, false), None);
        cache.fill(0x2800, 0x5800, true);
        for _ in 0..3 {
            cache.enable(&mem, &of(0));
            assert_eq!(cache.get(0x1238, false), Some(0x1238));
            assert_eq!(cache.get(0x2804, false), None);
            cache.enable(&mem, &of(8));
            assert_eq!(cache.get(0x2804, true), Some(0x5804));
            assert_eq!(cache.get(0x1238, false), None);
        }
        // An entry of one context for a block of which the other has an
        // entry: each keeps its own.
        cache.fill(0x1000, 0x7000, false);
        assert_eq!(cache.get(0x1238, false), Some(0x7238));
        cache.enable(&mem, &of(0));
        assert_eq!(cache.get(0x1238, false), Some(0x1238));
        // As many other contexts as are remembered: key 0 is still one
        // of them, key 8 is forgotten.
        for key in 1..=CONTEXTS as u8 {
            cache.enable(&mem, &of(key));
            assert_eq!(cache.get(0x1238, false), None);
            assert_eq!(cache.get(0x2804, true), None);
        }
        cache.enable(&mem, &of(0));
        assert_eq!(cache.get(0x1238, false), Some(0x1238));
        cache.enable(&mem, &of(8));
        assert_eq!(cache.get(0x2804, true), None);
        // And what a forgotten context left is not used by a new one
        // that takes its place among those remembered.
        for key in 9..16 {
            cache.enable(&mem, &of(key));
            assert_eq!(cache.get(0x1238, false), None);
            assert_eq!(cache.get(0x2804, true), None);
        }
        // Not in use: nothing is found.
        cache.enable(&mem, &of(0));
        cache.fill(0x1234, 0x1234, false);
        cache.disable();
        assert_eq!(cache.get(0x1238, false), None);
    }

    /// A key another CPU sets clears the base of the cache, which then
    /// answers nothing and makes no entry until it is put in use again,
    /// with the keys of then; a reference bit another CPU resets leaves
    /// the entries in use until the next look (GA22-7000-10 p. 5-28: the
    /// reference bit is not subject to the concurrency rules).
    #[test]
    fn an_entry_after_a_key_set() {
        use super::{ACache, Base, context};
        use std::sync::Arc;

        let mem = MainStorage::new(64 * 1024);
        let base = Arc::new(Base::default());
        let cache = ACache::of(Arc::clone(&base), true);
        let now = || context(0, None, false, false, 0, &mem);
        cache.enable(&mem, &now());
        cache.fill(0x1234, 0x5234, true);
        assert_eq!(cache.get(0x1238, true), Some(0x5238));
        assert!(!cache.cleared());
        // RRB on another CPU.
        mem.reset_reference(0x5000).unwrap();
        assert_eq!(cache.get(0x1238, true), Some(0x5238));
        // SSK on another CPU.
        mem.set_key(0x5000, StorageKey::from_byte(0)).unwrap();
        base.clear();
        assert!(cache.cleared());
        assert_eq!(cache.get(0x1238, true), None);
        assert_eq!(cache.get(0x1238, false), None);
        cache.fill(0x1234, 0x5234, true);
        assert_eq!(cache.get(0x1238, true), None);
        // In use again with the keys of now: no entry of before is used.
        cache.enable(&mem, &now());
        assert!(!cache.cleared());
        assert_eq!(cache.get(0x1238, true), None);
        cache.fill(0x1234, 0x5234, true);
        assert_eq!(cache.get(0x1238, true), Some(0x5238));
        // Put in use with the keys of before, a key having been set and
        // the base cleared first: out of use again at once.
        let before = now();
        mem.set_key(0x5000, StorageKey::from_byte(0x10)).unwrap();
        cache.enable(&mem, &before);
        assert!(cache.cleared());
        assert_eq!(cache.get(0x1238, true), None);
        // Out of use: not cleared, and nothing to put in use again.
        cache.disable();
        assert!(!cache.cleared());
    }

    /// SET STORAGE KEY on a CPU of a configuration clears the bases of
    /// the other CPUs' caches, not its own.
    #[test]
    fn a_key_set_clears_the_other_caches() {
        let mem = MainStorage::new(64 * 1024);
        let config = crate::Configuration::new(3);
        let cpus: Vec<_> = (0..3).map(|a| config.cpu(a)).collect();
        for cpu in &cpus {
            cpu.acache.enable(&mem, &cpu.access_context(&mem));
            cpu.acache.fill(0x1234, 0x5234, true);
        }
        config.keys_set(1);
        let found: Vec<_> = cpus.iter().map(|c| c.acache.get(0x1238, true)).collect();
        assert_eq!(found, [None, Some(0x5238), None]);
        // A CPU alone has no other.
        let alone = crate::Configuration::new(1);
        let cpu = alone.cpu(0);
        cpu.acache.enable(&mem, &cpu.access_context(&mem));
        cpu.acache.fill(0x1234, 0x5234, true);
        alone.keys_set(0);
        assert_eq!(cpu.acache.get(0x1238, true), Some(0x5238));
    }

    #[test]
    fn protection_after_a_key_change() {
        both(|run| {
            let mem = MainStorage::new(64 * 1024);
            // ST 5,0(0,6) three times.
            let st = [0x50, 0x50, 0x60, 0x00];
            let mut cpu = cpu(&mem, &[st, st, st].concat());
            cpu.gpr[6] = 0x8000;
            cpu.psw.key = 2;
            mem.set_key(0x8000, StorageKey::from_byte(0x20)).unwrap();
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            // As by SSK on another CPU.
            mem.set_key(0x8000, StorageKey::from_byte(0x30)).unwrap();
            assert_eq!(
                one(&mut cpu, &mem, run),
                Step::ProgramInterruption(ProgramException::Protection)
            );
        });
    }

    #[test]
    fn the_reference_and_change_bits_after_a_reset() {
        both(|run| {
            let mem = MainStorage::new(64 * 1024);
            // L 5,0(0,6); ST 5,4(0,6); L; ST.
            let p = [0x58, 0x50, 0x60, 0x00, 0x50, 0x50, 0x60, 0x04];
            let mut cpu = cpu(&mem, &[p, p].concat());
            cpu.gpr[6] = 0x8000;
            for _ in 0..2 {
                assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            }
            let key = mem.key(0x8000).unwrap();
            assert!(key.referenced() && key.changed());
            // As by RRB and a reset of the change bits.
            mem.set_key(0x8000, StorageKey::from_byte(0)).unwrap();
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            let key = mem.key(0x8000).unwrap();
            assert!(key.referenced() && !key.changed());
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            assert!(mem.key(0x8000).unwrap().changed());
        });
    }

    #[test]
    fn low_address_protection() {
        both(|run| {
            let mem = MainStorage::new(64 * 1024);
            // MVI 600,X'FF'; MVI 100,X'FF'.
            let program = [0x92, 0xFF, 0x02, 0x58, 0x92, 0xFF, 0x00, 0x64];
            // On: a store above 511 makes no entry for the block.
            let mut cpu = cpu(&mem, &program);
            cpu.cr[0] |= LAP;
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            assert_eq!(
                one(&mut cpu, &mem, run),
                Step::ProgramInterruption(ProgramException::Protection)
            );
            // Turned on after the entry was made.
            let mut cpu = self::cpu(&mem, &program);
            cpu.cr[0] &= !LAP;
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            cpu.cr[0] |= LAP;
            assert_eq!(
                one(&mut cpu, &mem, run),
                Step::ProgramInterruption(ProgramException::Protection)
            );
        });
    }

    #[test]
    fn a_new_translation_after_a_purge() {
        both(|run| {
            let mem = MainStorage::new(256 * 1024);
            // L 5,0(0,6) three times, at virtual X'1000' = real X'1000'.
            let l = [0x58, 0x50, 0x60, 0x00];
            let mut cpu = cpu(&mem, &[l, l, l].concat());
            // Segment table at X'10000', page table at X'11000': 4K pages,
            // 64K segments, the first 64K one to one.
            mem.write(0x10000, &(0xF000_0000u32 | 0x11000).to_be_bytes())
                .unwrap();
            for page in 0..16u16 {
                mem.write(0x11000 + u64::from(page) * 2, &(page << 4).to_be_bytes())
                    .unwrap();
            }
            mem.write(0x8000, &1u32.to_be_bytes()).unwrap();
            mem.write(0xA000, &2u32.to_be_bytes()).unwrap();
            cpu.cr[0] = (cpu.cr[0] & !0x00F8_0000) | 0x0080_0000;
            cpu.cr[1] = 0x0001_0000;
            cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.gpr[6] = 0x8000;
            for _ in 0..2 {
                assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
                assert_eq!(cpu.gpr[5], 1);
            }
            // Page 8 to X'A000', and the TLB purged, as by IPTE or PTLB.
            mem.write(0x11010, &0x00A0u16.to_be_bytes()).unwrap();
            cpu.tlb.clear();
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            assert_eq!(cpu.gpr[5], 2);
        });
    }

    #[test]
    fn mvc_and_clc_from_the_cache() {
        both(|run| {
            let mem = MainStorage::new(64 * 1024);
            // MVC 1(9,6),0(6) three times; CLC 0(4,6),16(6) three times.
            let mvc = [0xD2, 0x08, 0x60, 0x01, 0x60, 0x00];
            let clc = [0xD5, 0x03, 0x60, 0x00, 0x60, 0x10];
            let mut cpu = cpu(&mem, &[mvc, mvc, mvc, clc, clc, clc].concat());
            cpu.gpr[6] = 0x8000;
            mem.write(0x8000, &[0xAB]).unwrap();
            for _ in 0..2 {
                assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            }
            // From the cache: the byte stored is fetched again.
            mem.write(0x8000, &[0xCD]).unwrap();
            cpu.acache.enable(&mem, &cpu.access_context(&mem));
            assert!(cpu.acache.get(0x8000, true).is_some());
            cpu.acache.disable();
            assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            let mut b = [0u8; 11];
            mem.read(0x8000, &mut b).unwrap();
            assert_eq!(
                b,
                [
                    0xCD, 0xCD, 0xCD, 0xCD, 0xCD, 0xCD, 0xCD, 0xCD, 0xCD, 0xCD, 0
                ]
            );
            for (second, cc) in [(0xCE, 1), (0xCC, 2), (0xCD, 0)] {
                mem.write(0x8010, &[0xCD, 0xCD, 0xCD, second]).unwrap();
                assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
                assert_eq!(cpu.psw.cc, cc);
            }
        });
    }

    #[test]
    fn combining_from_the_cache() {
        type F = fn(u8, u8) -> u8;
        let ops: [(u8, F); 5] = [
            (0xD1, |a, b| (a & 0xF0) | (b & 0x0F)),
            (0xD3, |a, b| (a & 0x0F) | (b & 0xF0)),
            (0xD4, |a, b| a & b),
            (0xD6, |a, b| a | b),
            (0xD7, |a, b| a ^ b),
        ];
        // Apart (first operand at 0, second at 16), and overlapping (first
        // operand at 1, second at 0), length 5.
        for (d1, d2) in [(0x00u8, 0x10u8), (0x01, 0x00)] {
            for (op, f) in ops {
                both(|run| {
                    let mem = MainStorage::new(64 * 1024);
                    let i = [op, 0x04, 0x60, d1, 0x60, d2];
                    let mut cpu = cpu(&mem, &[i, i, i].concat());
                    cpu.gpr[6] = 0x8000;
                    let init = [
                        0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                    ];
                    let init = [&init[..], &[0xF0, 0x0F, 0xFF, 0x00, 0x55]].concat();
                    mem.write(0x8000, &init).unwrap();
                    // The byte loop, three times.
                    let mut want = init.clone();
                    let mut nonzero = false;
                    for _ in 0..3 {
                        nonzero = false;
                        for k in 0..5 {
                            let (a, b) = (usize::from(d1) + k, usize::from(d2) + k);
                            want[a] = f(want[a], want[b]);
                            nonzero |= want[a] != 0;
                        }
                    }
                    for _ in 0..3 {
                        assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
                    }
                    let mut got = vec![0u8; want.len()];
                    mem.read(0x8000, &mut got).unwrap();
                    assert_eq!(got, want, "{op:02X} {d1} {d2}");
                    if matches!(op, 0xD4 | 0xD6 | 0xD7) {
                        assert_eq!(cpu.psw.cc, u8::from(nonzero), "{op:02X}");
                    }
                });
            }
        }
    }

    #[test]
    fn translating_from_the_cache() {
        // TR 0(5,6),16(6), and TR 20(5,6),16(6) with the first operand in
        // the table: a byte replaced may be used as a table byte again.
        for d1 in [0x00u8, 0x14] {
            both(|run| {
                let mem = MainStorage::new(64 * 1024);
                let i = [0xDC, 0x04, 0x60, d1, 0x60, 0x10];
                let mut cpu = cpu(&mem, &[i, i, i].concat());
                cpu.gpr[6] = 0x8000;
                let init: Vec<u8> = (0..0x110u32).map(|k| (k * 7 + 3) as u8).collect();
                mem.write(0x8000, &init).unwrap();
                let mut want = init.clone();
                for _ in 0..3 {
                    for k in 0..5 {
                        let at = usize::from(d1) + k;
                        want[at] = want[0x10 + usize::from(want[at])];
                    }
                }
                for _ in 0..3 {
                    assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
                }
                let mut got = vec![0u8; want.len()];
                mem.read(0x8000, &mut got).unwrap();
                assert_eq!(got, want, "{d1}");
            });
        }
        // TRT 0(5,6),16(6): the third byte found, the last, none.
        for (hit, cc) in [(Some(2u32), 1u8), (Some(4), 2), (None, 0)] {
            both(|run| {
                let mem = MainStorage::new(64 * 1024);
                let i = [0xDD, 0x04, 0x60, 0x00, 0x60, 0x10];
                let mut cpu = cpu(&mem, &[i, i, i].concat());
                cpu.gpr[6] = 0x8000;
                cpu.gpr[1] = 0xAA00_0000;
                cpu.gpr[2] = 0xBBBB_BB00;
                mem.write(0x8000, &[1, 2, 3, 4, 5]).unwrap();
                if let Some(k) = hit {
                    mem.write(0x8010 + 1 + u64::from(k), &[0x77]).unwrap();
                }
                for _ in 0..3 {
                    assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
                }
                assert_eq!(cpu.psw.cc, cc);
                match hit {
                    Some(k) => {
                        assert_eq!(cpu.gpr[1], 0xAA00_8000 + k);
                        assert_eq!(cpu.gpr[2], 0xBBBB_BB77);
                    }
                    None => assert_eq!((cpu.gpr[1], cpu.gpr[2]), (0xAA00_0000, 0xBBBB_BB00)),
                }
            });
        }
    }

    #[test]
    fn multiple_registers_from_the_cache() {
        both(|run| {
            let mem = MainStorage::new(64 * 1024);
            // STM 14,3,2(11), off a word boundary, wrapping; then LM 4,9
            // back, three times each.
            let stm = [0x90, 0xE3, 0xB0, 0x02];
            let lm = [0x98, 0x49, 0xB0, 0x02];
            let mut cpu = cpu(&mem, &[stm, stm, stm, lm, lm, lm].concat());
            cpu.gpr[11] = 0x8000;
            for (r, v) in [
                (14, 0x0E0E_0E0E),
                (15, 0x0F0F_0F0F),
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 4),
            ] {
                cpu.gpr[r] = v;
            }
            for _ in 0..6 {
                assert_eq!(one(&mut cpu, &mem, run), Step::Executed);
            }
            assert_eq!(
                (*cpu.gpr)[4..10],
                [0x0E0E_0E0E, 0x0F0F_0F0F, 1, 2, 3, 4],
                "{run}"
            );
            assert_eq!(mem.read_u32(0x8002).unwrap(), 0x0E0E_0E0E);
        });
    }
}
