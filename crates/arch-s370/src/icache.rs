//! The instruction cache of a CPU: the text of the instructions fetched,
//! kept by the 2K block of absolute storage they are in, and the block
//! the CPU fetches from, so that fetching an instruction again needs
//! neither translation, the access checks nor a read of storage.
//!
//! An instruction is taken from the cache only while what its fetch
//! depended on is unchanged:
//! - its text was not written: storage marks the halfwords of the
//!   instructions kept and counts the writes to them per line of
//!   [`CODE_LINE`](ferrite_mem::CODE_LINE) bytes, by the CPU and by
//!   channel data transfer
//!   ([`MainStorage::code_version`]); each instruction kept carries the
//!   version of the line where it begins (a write to its part in the next
//!   line changes that version too), so that a store next to code changes
//!   nothing, and a store into code makes only the instructions of that
//!   line be compared with storage again;
//! - the context of the fetch: the virtual block, DAT, the primary segment-
//!   table designation, the TLB's generation, the PSW key, the prefix,
//!   and the storage keys ([`MainStorage::key_generation`]), so that
//!   protection and the reference bit (reset by RRB) are as for a fetch
//!   from storage.
//!
//! Instructions that cross a 2K block are not kept. Nor is an instruction
//! that a program goes on writing ([`ICache::changing`]): each store into
//! it would make the instructions kept of its line be compared with
//! storage again.
//!
//! The cache remembers the context in which it last fetched from each
//! virtual block, and the block it kept for it ([`Entered`]): when the
//! CPU comes back to a block in the same context, as after a call into
//! another block and the return, the block is the one to fetch from again
//! without a fetch from storage. This is what the access cache does for
//! operands, and holds for the same reason: nothing a fetch depends on
//! changes without changing the context.
//!
//! With the text of an instruction, the cache keeps what executes it in a
//! run of instructions: its handler and its fields decoded
//! ([`crate::general::runner`]), so that a run neither looks up the
//! handler nor decodes the text again.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use ferrite_mem::{BlockVersions, KEY_BLOCK, MainStorage};

use crate::general::{Op, Stepper};

/// The blocks kept, direct-mapped by block number: 2 MiB of text. With
/// 256, what MVS executes for a job did not fit: the blocks took each
/// other's places, and a copy of a million records kept 20 million
/// instructions anew, which 1,024 bring down to 6 million; more keep no
/// fewer (D91).
const BLOCKS: usize = 1024;
/// The halfwords of a block.
const SLOTS: usize = (KEY_BLOCK / 2) as usize;

/// The instructions kept for a block, one for each of its halfwords: 32K
/// of the host's storage, allocated when the place is first given to a
/// block, so that a CPU has as many as the blocks it executed from need.
type Place = Box<[Cell<Slot>; SLOTS]>;

/// A place that keeps no instruction.
fn empty_place() -> Place {
    vec![Cell::new(Slot::default()); SLOTS]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!("as many as a block has halfwords"))
}

/// An instruction kept: its text and length (0 for none) in the bytes of
/// a word, as [`Text`]; the handler that executes it in a run of
/// instructions and its fields decoded; the version of its line, and the
/// epoch of its place, with [`UNHANDLED`] for an instruction that a run
/// does not execute by a handler and [`NAMED`] for one whose handler a
/// run calls by name.
#[derive(Clone, Copy, Debug)]
struct Slot {
    text: u64,
    handler: Stepper,
    op: Op,
    version: u32,
    epoch: u32,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            text: 0,
            handler: crate::general::unhandled,
            op: Op::default(),
            version: 0,
            epoch: 0,
        }
    }
}

/// In the epoch of an instruction kept: a run does not execute it by a
/// handler ([`Block::handler`] does not find it).
const UNHANDLED: u32 = 1 << 31;

/// In the epoch of an instruction kept: its stepper is one of those that
/// a run calls by name ([`crate::general::named`]).
const NAMED: u32 = 1 << 30;

/// What the epoch of an instruction kept has besides the epoch.
const FLAGS: u32 = UNHANDLED | NAMED;

/// The text of an instruction in bytes 0 to 5 of a word (in the host's
/// byte order, as its bytes in storage), and its length in byte 6: one
/// word, which a handler takes by value and decodes in a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Text(u64);

impl Text {
    /// The text of an instruction of `len` bytes.
    #[inline(always)]
    pub(crate) fn new(bytes: [u8; 6], len: u32) -> Self {
        let [b0, b1, b2, b3, b4, b5] = bytes;
        Self(u64::from_ne_bytes([b0, b1, b2, b3, b4, b5, len as u8, 0]))
    }

    /// The text and its length as one word.
    #[inline(always)]
    pub(crate) fn word(self) -> u64 {
        self.0
    }

    /// The text of [`Self::word`].
    #[inline(always)]
    pub(crate) fn from_word(word: u64) -> Self {
        Self(word)
    }

    /// Byte `k` of the text (0 to 5), or the length (6).
    #[inline(always)]
    pub(crate) fn byte(self, k: usize) -> u8 {
        self.0.to_ne_bytes()[k]
    }

    /// The length.
    #[inline(always)]
    pub(crate) fn len(self) -> u32 {
        u32::from(self.byte(6))
    }

    /// The bytes of the text.
    #[inline(always)]
    pub(crate) fn bytes(self) -> [u8; 6] {
        let [b0, b1, b2, b3, b4, b5, _, _] = self.0.to_ne_bytes();
        [b0, b1, b2, b3, b4, b5]
    }

    /// Whether the first `len` (2, 4 or 6) of the bytes `now` are those
    /// of the text: one comparison of words, not of bytes one by one.
    #[inline(always)]
    fn begins(self, now: [u8; 6], len: u32) -> bool {
        // The first bytes are the low ones of a little-endian word.
        let word = |b: [u8; 6]| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], 0, 0]);
        let other = 8 * (8 - len.clamp(1, 6));
        (word(self.bytes()) ^ word(now)) << other == 0
    }
}

/// Whether two contexts differ: their words compared one by one.
#[inline(always)]
fn differ(a: &Context, b: &Context) -> bool {
    a[0] != b[0] || a[1] != b[1] || a[2] != b[2] || a[3] != b[3]
}

/// What a fetch depends on besides the contents of storage, packed: the
/// virtual block, the PSW key, DAT and the TLB's generation; the primary
/// segment-table designation and the prefix; the storage keys'
/// generation; the storage.
pub(crate) type Context = [u64; 4];

/// The context of a fetch at `ia` (see [`Context`]).
#[inline(always)]
pub(crate) fn context(
    ia: u32,
    key: u8,
    dat: Option<(u32, u32)>,
    prefix: u32,
    mem: &MainStorage,
) -> Context {
    let (std, tlb) = dat.unwrap_or((0, 0));
    [
        u64::from(ia >> 11)
            | u64::from(key) << 16
            | u64::from(dat.is_some()) << 24
            | u64::from(tlb) << 32,
        u64::from(std) | u64::from(prefix) << 32,
        mem.key_generation(),
        std::ptr::from_ref(mem) as u64,
    ]
}

/// A virtual block fetched from before: the context of the fetch, with
/// the virtual block in it; the absolute block, and its place in the
/// cache.
#[derive(Clone, Copy)]
struct Entered {
    context: Context,
    abs: u64,
    place: usize,
}

/// The virtual blocks remembered, direct-mapped by block number, each
/// for PSW key 0 and for the other keys ([`entered`]): as many virtual
/// blocks as the cache has places, or a block that keeps its place
/// would be fetched from anew for the block that took its entry here.
const ENTERED: usize = 2 * BLOCKS;

/// The place of a context among the blocks remembered: by its virtual
/// block, and by whether its PSW key is 0, so that a block fetched from
/// with key 0 and with another key in turn is remembered for both. A
/// program of the supervisor that sets its key to the caller's with SET
/// PSW KEY FROM ADDRESS goes on in its block with that key, and back.
#[inline(always)]
fn entered(context: &Context) -> usize {
    let key = context[0] >> 16 & 0xFF;
    ((context[0] as usize) << 1 | usize::from(key != 0)) % ENTERED
}

/// An instruction that was written where it was kept: its absolute
/// address plus one (0 for none), how often it was found written, its
/// text as it was last fetched since, and how often in a row it was
/// fetched with that text.
#[derive(Clone, Copy, Default)]
struct Changing {
    at: u64,
    text: u64,
    written: u8,
    same: u8,
}

/// The instructions remembered as written, direct-mapped by address.
const CHANGING: usize = 64;

/// The instructions remembered as written.
type Written = [Cell<Changing>; CHANGING];

/// The times an instruction is found written where it was kept before it
/// is taken for one that a program goes on writing, and is kept no more;
/// and the times in a row it is then fetched with the same text before
/// it is kept once more, to see whether the program still writes it.
const WRITTEN: u8 = 2;
const UNCHANGED: u8 = 200;

/// Looks at the instruction kept in `slot` for the absolute address
/// `abs` before it is kept again or anew: whether it was itself written
/// since it was kept (its halfwords are no more all marked as code,
/// [`MainStorage::is_code`]) and that not for the first time. Then it is
/// taken for one that a program goes on writing, and is kept no more
/// ([`ICache::changing`]). A write beside it, into its line, is none to
/// it.
fn found_written(table: &Written, mem: &MainStorage, slot: &Cell<Slot>, abs: u64) -> bool {
    let len = u64::from(Text(slot.get().text).len().min(6));
    if mem.is_code(abs, len) {
        return false;
    }
    let cell = &table[(abs as usize >> 1) % CHANGING];
    let mut c = cell.get();
    if c.at != abs + 1 {
        c = Changing {
            at: abs + 1,
            ..Changing::default()
        };
    }
    c.written += 1;
    cell.set(c);
    if c.written < WRITTEN {
        return false;
    }
    slot.set(Slot::default());
    true
}

/// The branch addresses remembered, direct-mapped by the address of the
/// instruction.
const TARGETS: usize = 1024;

struct State {
    /// The context of the block the CPU fetches from; all ones for none.
    context: Cell<Context>,
    /// The absolute address of that block, its place in the cache and the
    /// epoch of the place.
    abs: Cell<u64>,
    place: Cell<usize>,
    epoch: Cell<u32>,
    /// The absolute block in each place, plus one; 0 for none.
    tags: Box<[Cell<u64>]>,
    /// Counts the blocks a place was given: the instructions kept for an
    /// earlier block have another epoch.
    epochs: Box<[Cell<u32>]>,
    /// The blocks fetched from before, by virtual block; a context of all
    /// ones for none.
    entered: Box<[Cell<Entered>]>,
    /// Where the branches last went, by the address of the instruction.
    targets: [Cell<u32>; TARGETS],
    /// The instructions found written where they were kept, by their
    /// absolute addresses ([`ICache::changing`]).
    changing: Written,
    /// The places, each allocated when first used ([`ICache::place`]).
    places: Box<[OnceCell<Place>]>,
    /// A place that is given to no block, for [`ICache::none`].
    none: OnceCell<Place>,
}

/// The instruction cache. It is a cache: the clones of a CPU share it, and
/// it takes no part in comparisons of CPU states.
#[derive(Clone)]
pub struct ICache(Rc<State>);

impl Default for ICache {
    fn default() -> Self {
        Self(Rc::new(State {
            context: Cell::new([u64::MAX; 4]),
            abs: Cell::new(0),
            place: Cell::new(0),
            epoch: Cell::new(0),
            tags: (0..BLOCKS).map(|_| Cell::new(0)).collect(),
            epochs: (0..BLOCKS).map(|_| Cell::new(1)).collect(),
            entered: (0..ENTERED)
                .map(|_| {
                    Cell::new(Entered {
                        context: [u64::MAX; 4],
                        abs: 0,
                        place: 0,
                    })
                })
                .collect(),
            targets: [const { Cell::new(0) }; TARGETS],
            changing: [const {
                Cell::new(Changing {
                    at: 0,
                    text: 0,
                    written: 0,
                    same: 0,
                })
            }; CHANGING],
            places: (0..BLOCKS).map(|_| OnceCell::new()).collect(),
            none: OnceCell::new(),
        }))
    }
}

impl std::fmt::Debug for ICache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ICache")
    }
}

impl PartialEq for ICache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ICache {}

/// The epoch of no place: of [`ICache::none`]. The epochs of the places
/// are below it.
const NO_EPOCH: u32 = NAMED - 1;

// No epoch has a bit of the flags.
const _: () = assert!(NO_EPOCH & FLAGS == 0);

/// The instructions kept for the block the CPU fetches from (see
/// [`ICache::current`]). A place that keeps none has an epoch of 0, which
/// no block has.
#[derive(Clone, Copy)]
pub(crate) struct Block<'a> {
    slots: &'a [Cell<Slot>; SLOTS],
    epoch: u32,
    versions: BlockVersions<'a>,
    abs: u64,
}

impl Block<'_> {
    /// The handler of the instruction at `ia` in this block and its
    /// fields, if it is kept and a run executes it by a handler, and
    /// whether the handler is one that a run calls by name.
    #[inline(always)]
    pub(crate) fn handler(&self, ia: u32) -> Option<(Stepper, Op, bool)> {
        let offset = ia as usize & 0x7FF;
        let s = self.slots[offset >> 1].get();
        (s.epoch & !NAMED == self.epoch && s.version == self.versions.get(offset)).then_some((
            s.handler,
            s.op,
            s.epoch & NAMED != 0,
        ))
    }

    /// The instruction at `ia` in this block, if it is kept.
    #[inline]
    pub(crate) fn get(&self, ia: u32) -> Option<Text> {
        let offset = ia as usize & 0x7FF;
        let s = self.slots[offset >> 1].get();
        (s.epoch & !FLAGS == self.epoch && s.version == self.versions.get(offset))
            .then_some(Text(s.text))
    }

    /// The length of the instruction at `ia` that [`Self::handler`] gave.
    #[inline(always)]
    pub(crate) fn len(&self, ia: u32) -> u32 {
        Text(self.slots[(ia as usize & 0x7FF) >> 1].get().text).len()
    }
}

impl ICache {
    /// The instruction at `ia`, if it is kept for this context.
    #[inline]
    pub(crate) fn get(&self, context: &Context, mem: &MainStorage, ia: u32) -> Option<Text> {
        if differ(&self.0.context.get(), context) && !self.enter(context) {
            return None;
        }
        self.get_current(mem, ia)
    }

    /// The instruction at `ia` in `block` whose line was written since it
    /// was kept, if its text in storage is unchanged: it is kept again,
    /// with the line's version. A store next to code, into its line, then
    /// costs a comparison of the text instead of a fetch. The text is
    /// compared after its halfwords are marked again
    /// ([`MainStorage::code_version`]). Not kept again, and no more kept
    /// at all, is an instruction that was itself written, and that not
    /// for the first time ([`Self::changing`]).
    pub(crate) fn revalidate(&self, block: &Block<'_>, mem: &MainStorage, ia: u32) -> Option<Text> {
        let offset = ia as usize & 0x7FF;
        let cell = &block.slots[offset >> 1];
        let s = cell.get();
        if s.epoch & !FLAGS != block.epoch {
            return None;
        }
        let t = Text(s.text);
        let len = t.len().min(6);
        if len == 0 {
            return None;
        }
        let abs = block.abs + offset as u64;
        if found_written(&self.0.changing, mem, cell, abs) {
            return None;
        }
        let version = mem.code_version(abs, u64::from(len)).ok()?;
        let mut now = [0u8; 6];
        mem.read_code(abs, &mut now[..len as usize]).ok()?;
        if !t.begins(now, len) {
            return None;
        }
        cell.set(Slot { version, ..s });
        Some(t)
    }

    /// Where the instruction at `ia` went when it last branched, or
    /// another at its place in the table: a guess at where it goes now,
    /// which the CPU compares with where it goes ([`crate::Cpu::branched`]).
    #[inline(always)]
    pub(crate) fn target(&self, ia: u32) -> u32 {
        self.0.targets[(ia >> 1) as usize % TARGETS].get()
    }

    /// Remembers that the instruction at `ia` branched to `to`.
    #[cold]
    #[inline(never)]
    pub(crate) fn learn(&self, ia: u32, to: u32) {
        self.0.targets[(ia >> 1) as usize % TARGETS].set(to);
    }

    /// Makes the block that was fetched from in `context` before the one
    /// the CPU fetches from, if its place still keeps it: the context is
    /// that of the fetch that was checked, so that a fetch now would find
    /// the same block and pass the same checks.
    fn enter(&self, context: &Context) -> bool {
        let s = &*self.0;
        let e = s.entered[entered(context)].get();
        if differ(&e.context, context) || s.tags[e.place].get() != e.abs + 1 {
            return false;
        }
        s.context.set(*context);
        s.abs.set(e.abs);
        s.place.set(e.place);
        s.epoch.set(s.epochs[e.place].get());
        true
    }

    /// The block that was fetched from in `context` before, if its place
    /// still keeps it, for a run that changes its block: by the rule of
    /// [`Self::enter`], and without making it the block of the last fetch
    /// (which [`Self::fill`] does for what it keeps).
    #[inline]
    pub(crate) fn block<'a>(
        &'a self,
        context: &Context,
        mem: &'a MainStorage,
    ) -> Option<Block<'a>> {
        let s = &*self.0;
        let e = s.entered[entered(context)].get();
        if differ(&e.context, context) || s.tags[e.place].get() != e.abs + 1 {
            return None;
        }
        Some(Block {
            slots: s.places[e.place].get()?,
            epoch: s.epochs[e.place].get(),
            versions: mem.block_versions(e.abs)?,
            abs: e.abs,
        })
    }

    /// [`Self::get`] for the context of the last hit or fill, which the
    /// caller knows to be in effect.
    #[inline]
    pub(crate) fn get_current(&self, mem: &MainStorage, ia: u32) -> Option<Text> {
        let slots = self.0.places[self.0.place.get()].get()?;
        let offset = ia as usize & 0x7FF;
        let s = slots[offset >> 1].get();
        let t = Text(s.text);
        (t.len() != 0
            && s.epoch & !FLAGS == self.0.epoch.get()
            && s.version == mem.version(self.0.abs.get() + offset as u64))
        .then_some(t)
    }

    /// The block of the last hit or fill, for a run of instructions in its
    /// context: valid until the next fill in another context or block.
    #[inline]
    pub(crate) fn current<'a>(&'a self, mem: &'a MainStorage) -> Option<Block<'a>> {
        let s = &*self.0;
        let slots = s.places[s.place.get()].get()?;
        Some(Block {
            slots,
            epoch: s.epoch.get(),
            versions: mem.block_versions(s.abs.get())?,
            abs: s.abs.get(),
        })
    }

    /// A block that keeps no instruction, for a run that has none.
    pub(crate) fn none<'a>(&'a self, mem: &'a MainStorage) -> Option<Block<'a>> {
        Some(Block {
            slots: self.0.none.get_or_init(empty_place),
            epoch: NO_EPOCH,
            versions: mem.block_versions(0)?,
            abs: 0,
        })
    }

    /// The slots of a place, allocated when first used.
    fn place(&self, place: usize) -> &[Cell<Slot>; SLOTS] {
        self.0.places[place].get_or_init(empty_place)
    }

    /// The place of the instruction at `abs`, if one is kept there,
    /// whatever the version of its line.
    fn kept_at(&self, abs: u64) -> Option<&Cell<Slot>> {
        let block = abs & !(KEY_BLOCK - 1);
        let place = (block / KEY_BLOCK) as usize & (BLOCKS - 1);
        let slot = &self.0.places[place].get()?[(abs as usize & 0x7FF) >> 1];
        let s = slot.get();
        (self.0.tags[place].get() == block + 1
            && s.epoch & !FLAGS == self.0.epochs[place].get()
            && Text(s.text).len() != 0)
            .then_some(slot)
    }

    /// Whether the instruction at `abs`, fetched as `text`, is one that a
    /// program goes on writing: it was found written [`WRITTEN`] times
    /// where it was kept ([`found_written`]). Such an instruction is not
    /// kept. So its halfwords are not marked as code, and the stores into
    /// it change no version: the instructions kept of its line stay kept,
    /// where each store made every one of them be compared with storage
    /// again. (A program that sets a switch in an instruction for every
    /// record it reads does that a million times, mostly with the value
    /// the switch has.) Whether the program still writes it cannot be
    /// seen while it is not marked. So the fetch that finds it with the
    /// same text for the [`UNCHANGED`]th time in a row keeps it once
    /// more: found written again, it is not kept from then on.
    fn changing(&self, abs: u64, text: Text) -> bool {
        let cell = &self.0.changing[(abs as usize >> 1) % CHANGING];
        let mut c = cell.get();
        if c.at != abs + 1 || c.written < WRITTEN {
            return false;
        }
        c.same = if c.text == text.0 { c.same + 1 } else { 1 };
        c.text = text.0;
        if c.same >= UNCHANGED {
            (c.written, c.same) = (WRITTEN - 1, 0);
        }
        cell.set(c);
        c.written >= WRITTEN
    }

    /// Keeps the instruction fetched at `ia` from the absolute address
    /// `abs`, and whether it was kept: not if its text in storage is no
    /// more what was fetched, and not if a program goes on writing it
    /// ([`Self::changing`]). It is read again after its halfwords are
    /// marked, since a write between the fetch and the marks changes no
    /// version ([`MainStorage::code_version`]).
    pub(crate) fn fill(
        &self,
        context: Context,
        mem: &MainStorage,
        ia: u32,
        abs: u64,
        bytes: [u8; 6],
        len: u32,
    ) -> bool {
        let text = Text::new(bytes, len);
        // Before its halfwords are marked again: whether it was written
        // where it is kept.
        let found = self
            .kept_at(abs)
            .is_some_and(|slot| found_written(&self.0.changing, mem, slot, abs));
        if found || self.changing(abs, text) {
            crate::stats::count(crate::stats::Counter::Changing, 1);
            return false;
        }
        let Ok(version) = mem.code_version(abs, u64::from(len)) else {
            return false;
        };
        let n = (len as usize).min(6);
        let mut now = [0u8; 6];
        if mem.read_code(abs, &mut now[..n]).is_err() || !text.begins(now, len) {
            return false;
        }
        let block = abs & !(KEY_BLOCK - 1);
        if differ(&self.0.context.get(), &context) || self.0.abs.get() != block {
            let place = (block / KEY_BLOCK) as usize & (BLOCKS - 1);
            if self.0.tags[place].get() != block + 1 {
                self.0.tags[place].set(block + 1);
                let mut next = self.0.epochs[place].get() + 1;
                if next >= NO_EPOCH {
                    // The epochs of the place are used up: what it keeps
                    // is discarded, and they begin again.
                    for slot in self.place(place) {
                        slot.set(Slot::default());
                    }
                    next = 1;
                }
                self.0.epochs[place].set(next);
            }
            self.0.context.set(context);
            self.0.abs.set(block);
            self.0.place.set(place);
            self.0.epoch.set(self.0.epochs[place].get());
            self.0.entered[entered(&context)].set(Entered {
                context,
                abs: block,
                place,
            });
        }
        let (handler, op, flags) = match crate::general::runner(text) {
            Some((handler, op)) if crate::general::named(handler) => (handler, op, NAMED),
            Some((handler, op)) => (handler, op, 0),
            None => (Slot::default().handler, Op::default(), UNHANDLED),
        };
        self.place(self.0.place.get())[(ia as usize & 0x7FF) >> 1].set(Slot {
            text: text.0,
            handler,
            op,
            version,
            epoch: self.0.epoch.get() | flags,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::{Cpu, Psw, Reset, RunState, Step};
    use ferrite_mem::{MainStorage, StorageKey};

    fn cpu(mem: &MainStorage, program: &[u8]) -> Cpu {
        mem.write(0x1000, program).unwrap();
        let mut cpu = Cpu::new();
        cpu.reset(Reset::InitialCpu);
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        cpu
    }

    fn steps(cpu: &mut Cpu, mem: &MainStorage, n: usize) {
        for _ in 0..n {
            assert_eq!(cpu.step(mem), Step::Executed, "{:06X}", cpu.psw.address);
        }
    }

    /// An instruction whose text was written after it was fetched and
    /// before it is kept, when no mark told the write of it: not kept,
    /// since no version of its line would ever tell that it changed.
    #[test]
    fn text_written_between_its_fetch_and_its_keeping() {
        use super::{ICache, context};

        let mem = MainStorage::new(64 * 1024);
        let cache = ICache::default();
        let context = context(0x1000, 0, None, 0, &mem);
        // LR 1,2 is fetched; then another CPU stores LR 1,3 there.
        let fetched = [0x18, 0x12, 0, 0, 0, 0];
        mem.write(0x1000, &fetched[..2]).unwrap();
        let version = mem.version(0x1000);
        mem.write(0x1000, &[0x18, 0x13]).unwrap();
        assert_eq!(mem.version(0x1000), version, "no mark, no new version");
        assert!(!cache.fill(context, &mem, 0x1000, 0x1000, fetched, 2));
        assert!(cache.get(&context, &mem, 0x1000).is_none());
        // What is in storage now is kept.
        assert!(cache.fill(context, &mem, 0x1000, 0x1000, [0x18, 0x13, 0, 0, 0, 0], 2));
        assert_eq!(
            cache
                .get(&context, &mem, 0x1000)
                .map(|t| t.bytes()[..2].to_vec()),
            Some(vec![0x18, 0x13])
        );
        // A write to the instruction is told by the line's version now.
        mem.write(0x1001, &[0x14]).unwrap();
        assert_ne!(mem.version(0x1000), version);
        assert!(cache.get(&context, &mem, 0x1000).is_none());
    }

    /// An instruction is kept again after a write to its line that left
    /// its text as it was, while another thread changes the text, as a
    /// CPU's store does: either it is not kept again, or the line's
    /// version tells of the store. It is never kept as it was with the
    /// version of the line as it is.
    #[test]
    fn kept_again_while_another_thread_stores() {
        use super::{ICache, context};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        const ROUNDS: u32 = 300_000;
        // Two instructions in turn, with the same place among those
        // remembered as written: neither is found written twice, which
        // would end its keeping.
        const AT: [u32; 2] = [0x1000, 0x1080];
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
        // Without a second host CPU the two never meet.
        if std::thread::available_parallelism().map_or(1, usize::from) < 2 {
            return;
        }
        let mem = Arc::new(MainStorage::new(64 * 1024));
        let (go, done) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        // Waits until `at` is `k`; then a little longer in some rounds,
        // so that the two meet in every order.
        fn wait(go: &AtomicU32, at: &AtomicU32, k: u32, late: u32) {
            let mut spins = 0u32;
            while at.load(Ordering::Acquire) != k {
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
        let storing = {
            let (mem, go, done) = (Arc::clone(&mem), Arc::clone(&go), Arc::clone(&done));
            std::thread::spawn(move || {
                let _guard = Guard(Arc::clone(&go));
                for k in 1..=ROUNDS {
                    wait(&go, &go, 3 * k + 1, k.wrapping_mul(7) % 6);
                    // LR 1,3 in the place of LR 1,2.
                    let at = u64::from(AT[k as usize % 2]);
                    mem.write(at + 1, &[0x13]).unwrap();
                    done.fetch_add(1, Ordering::AcqRel);
                }
            })
        };
        // The cache is the keeping thread's own.
        let keeping = {
            let (mem, go, done) = (Arc::clone(&mem), Arc::clone(&go), Arc::clone(&done));
            std::thread::spawn(move || {
                let _guard = Guard(Arc::clone(&go));
                let cache = ICache::default();
                let lr = [0x18, 0x12, 0, 0, 0, 0];
                let mut stale = 0;
                for k in 1..=ROUNDS {
                    let at = AT[k as usize % 2];
                    let context = context(at, 0, None, 0, &mem);
                    // LR 1,2 kept, then written with the text left as
                    // it is: its marks are reset.
                    wait(&go, &go, 3 * k, 0);
                    mem.write(u64::from(at), &lr[..2]).unwrap();
                    assert!(cache.fill(context, &mem, at, u64::from(at), lr, 2));
                    mem.write(u64::from(at), &lr[..2]).unwrap();
                    assert!(cache.get(&context, &mem, at).is_none());
                    done.fetch_add(1, Ordering::AcqRel);
                    wait(&go, &go, 3 * k + 1, k.wrapping_mul(3) % 6);
                    let again = cache.revalidate(&cache.current(&mem).unwrap(), &mem, at);
                    done.fetch_add(1, Ordering::AcqRel);
                    // When the other thread has stored too.
                    wait(&go, &go, 3 * k + 2, 0);
                    let kept = cache.get(&context, &mem, at);
                    if again.is_some() && kept.is_some_and(|t| t.byte(1) == 0x12) {
                        stale += 1;
                    }
                    done.fetch_add(1, Ordering::AcqRel);
                }
                stale
            })
        };
        // Each round in three parts, each begun when the one before is
        // done: the instruction kept and written; the two at once; what
        // is kept then.
        for k in 1..=ROUNDS {
            for (part, threads) in [(0, 1), (1, 2), (2, 1)] {
                done.store(0, Ordering::Release);
                go.store(3 * k + part, Ordering::Release);
                wait(&go, &done, threads, 0);
            }
        }
        storing.join().unwrap();
        assert_eq!(
            keeping.join().unwrap(),
            0,
            "kept as it was before the store"
        );
    }

    /// An instruction written where it is kept is kept again the first
    /// time. Found written once more it is kept no more, and the stores
    /// into it change no version from then on: the instruction beside it
    /// stays kept. The fetch that finds it with the same text for the
    /// [`super::UNCHANGED`]th time in a row keeps it once more; found
    /// written then, it is not kept at once.
    #[test]
    fn an_instruction_written_again_and_again() {
        use super::{ICache, UNCHANGED, context};

        let mem = MainStorage::new(64 * 1024);
        let cache = ICache::default();
        let context = context(0x1000, 0, None, 0, &mem);
        // LR 1,2, the one written, and AR 3,4 beside it.
        let (lr, ar) = ([0x18, 0x12, 0, 0, 0, 0], [0x1A, 0x34, 0, 0, 0, 0]);
        mem.write(0x1000, &[0x18, 0x12, 0x1A, 0x34]).unwrap();
        let fetched = |ia: u32, text| cache.fill(context, &mem, ia, u64::from(ia), text, 2);
        assert!(fetched(0x1000, lr) && fetched(0x1002, ar));
        let kept = |ia| cache.get(&context, &mem, ia).is_some();
        let again = |ia| {
            cache
                .revalidate(&cache.current(&mem).unwrap(), &mem, ia)
                .is_some()
        };
        // Written with the text it has: both are to be compared with
        // storage, and both are kept again.
        mem.write(0x1001, &[0x12]).unwrap();
        assert!(!kept(0x1000) && !kept(0x1002));
        assert!(again(0x1000) && again(0x1002));
        assert!(kept(0x1000) && kept(0x1002));
        // Once more: the one written is kept no more, and not marked.
        mem.write(0x1001, &[0x12]).unwrap();
        assert!(!again(0x1000) && again(0x1002));
        assert!(!fetched(0x1000, lr));
        assert!(!mem.is_code(0x1000, 2) && mem.is_code(0x1002, 2));
        // Another instruction with the same place among those remembered
        // as written is kept.
        mem.write(0x1080, &lr[..2]).unwrap();
        assert!(fetched(0x1080, lr));
        // So a store into it changes no version: the other stays kept.
        mem.write(0x1001, &[0x12]).unwrap();
        assert!(!kept(0x1000) && kept(0x1002));
        // Fetched with the same text, and with another in between: the
        // count begins again.
        for _ in 2..UNCHANGED {
            assert!(!fetched(0x1000, lr));
        }
        mem.write(0x1001, &[0x13]).unwrap();
        assert!(!fetched(0x1000, [0x18, 0x13, 0, 0, 0, 0]));
        mem.write(0x1001, &[0x12]).unwrap();
        for _ in 1..UNCHANGED {
            assert!(!fetched(0x1000, lr));
        }
        // The last of the fetches with the same text keeps it once more.
        assert!(fetched(0x1000, lr));
        assert!(kept(0x1000) && mem.is_code(0x1000, 2));
        // Found written then, it is not kept at once.
        mem.write(0x1001, &[0x12]).unwrap();
        assert!(!kept(0x1002));
        assert!(!again(0x1000) && again(0x1002));
        assert!(!fetched(0x1000, lr) && !mem.is_code(0x1000, 2));
    }

    /// An instruction is found written by the fetch that would keep it
    /// anew too, as a single step makes it, which compares nothing.
    #[test]
    fn an_instruction_found_written_when_it_is_fetched() {
        use super::{ICache, context};

        let mem = MainStorage::new(64 * 1024);
        let cache = ICache::default();
        let context = context(0x1000, 0, None, 0, &mem);
        let lr = [0x18, 0x12, 0, 0, 0, 0];
        mem.write(0x1000, &lr[..2]).unwrap();
        let fetched = || cache.fill(context, &mem, 0x1000, 0x1000, lr, 2);
        assert!(fetched());
        // A write beside it, into its line, is none to it, however often.
        for beside in [0x1010u32, 0x1012, 0x1014, 0x1016] {
            mem.write(u64::from(beside), &lr[..2]).unwrap();
            assert!(cache.fill(context, &mem, beside, u64::from(beside), lr, 2));
            mem.write(u64::from(beside) + 1, &[0x12]).unwrap();
            assert!(cache.get(&context, &mem, 0x1000).is_none());
            assert!(fetched());
        }
        // Written: kept anew the first time, and not the second.
        mem.write(0x1001, &[0x12]).unwrap();
        assert!(cache.get(&context, &mem, 0x1000).is_none());
        assert!(fetched());
        mem.write(0x1001, &[0x12]).unwrap();
        assert!(!fetched());
        assert!(cache.get(&context, &mem, 0x1000).is_none());
        assert!(!mem.is_code(0x1000, 2));
    }

    /// An instruction is found written only where it is kept: not one
    /// that was written while its block had lost its place to another,
    /// and so is kept anew however often that comes about.
    #[test]
    fn an_instruction_written_while_its_block_was_not_kept() {
        use super::{BLOCKS, ICache, context};
        use ferrite_mem::KEY_BLOCK;

        let mem = MainStorage::new(4 << 20);
        let cache = ICache::default();
        let context = |ia| context(ia, 0, None, 0, &mem);
        // Two blocks with the same place in the cache.
        let (a, b) = (0x1000u32, 0x1000 + BLOCKS as u32 * KEY_BLOCK as u32);
        let lr = [0x18, 0x12, 0, 0, 0, 0];
        for at in [a + 0x10, a + 0x20, b + 0x10] {
            mem.write(u64::from(at), &lr[..2]).unwrap();
        }
        let fetched = |ia: u32| cache.fill(context(ia), &mem, ia, u64::from(ia), lr, 2);
        // Written while the other block has the place, which keeps an
        // instruction at the same offset.
        for _ in 0..4 {
            assert!(fetched(a + 0x10));
            assert!(fetched(b + 0x10));
            mem.write(u64::from(a) + 0x11, &[0x12]).unwrap();
        }
        // Written while the other block has the place, and fetched when
        // its own block has it again: what the place kept of it before
        // is of another epoch.
        for _ in 0..4 {
            assert!(fetched(a + 0x10));
            assert!(fetched(b + 0x10));
            mem.write(u64::from(a) + 0x11, &[0x12]).unwrap();
            assert!(fetched(a + 0x20));
        }
    }

    /// Two instructions X'80' apart have one place among those remembered
    /// as written. Written in turn, neither is taken for one that a
    /// program goes on writing: the tests of two threads, here and in
    /// `tests/mp_threads.rs`, keep an instruction that way while another
    /// thread stores into it.
    #[test]
    fn two_instructions_written_in_turn() {
        use super::{ICache, context};

        let mem = MainStorage::new(64 * 1024);
        let cache = ICache::default();
        let context = context(0x2000, 0, None, 0, &mem);
        let lr = [0x18, 0x12, 0, 0, 0, 0];
        for at in [0x2000u32, 0x2080] {
            mem.write(u64::from(at), &lr[..2]).unwrap();
            assert!(cache.fill(context, &mem, at, u64::from(at), lr, 2));
        }
        for k in 0..20 {
            let at = [0x2000u32, 0x2080][k % 2];
            mem.write(u64::from(at) + 1, &[0x12]).unwrap();
            assert!(cache.get(&context, &mem, at).is_none());
            assert!(
                cache
                    .revalidate(&cache.current(&mem).unwrap(), &mem, at)
                    .is_some()
            );
        }
    }

    /// Runs `rounds` times round a loop of six instructions.
    fn rounds(cpu: &mut Cpu, mem: &MainStorage, rounds: u64) {
        let mut left = 6 * rounds;
        while left > 0 {
            let (n, step) = cpu.run(mem, left);
            assert_eq!(step, Step::Executed, "{:06X}", cpu.psw.address);
            left -= n;
        }
    }

    /// A program sets a switch in one of its instructions each time
    /// round its loop, to the value it has, as some do for every record
    /// they read. When the instruction was found written twice it is
    /// kept no more: the stores change no version, and the other
    /// instructions of its line stay kept. It is kept once more for
    /// every [`super::UNCHANGED`] times it is fetched, which the next
    /// store ends.
    #[test]
    fn a_switch_set_in_an_instruction_each_time_round_a_loop() {
        let mem = MainStorage::new(64 * 1024);
        let mut cpu = cpu(
            &mem,
            &[
                0x92, 0x12, 0xC0, 0x09, // 1000  MVI   9(12),X'12'   the switch
                0x1A, 0x56, //             1004  AR    5,6
                0x1A, 0x56, //             1006  AR    5,6
                0x18, 0x12, //             1008  LR    1,2           with the switch
                0x1A, 0x71, //             100A  AR    7,1
                0x47, 0xF0, 0xC0, 0x00, // 100C  BC    15,0(,12)
            ],
        );
        (cpu.gpr[12], cpu.gpr[2], cpu.gpr[6]) = (0x1000, 3, 1);
        rounds(&mut cpu, &mem, 5);
        assert!(!mem.is_code(0x1008, 2) && mem.is_code(0x1004, 2));
        let version = mem.version(0x1000);
        rounds(&mut cpu, &mem, 100);
        assert_eq!(mem.version(0x1000), version);
        let block = cpu.icache.current(&mem).unwrap();
        assert!(block.handler(0x1004).is_some() && block.handler(0x100A).is_some());
        assert!(block.handler(0x1008).is_none());
        let unchanged = u64::from(super::UNCHANGED);
        rounds(&mut cpu, &mem, 3 * unchanged);
        assert_eq!(mem.version(0x1000).wrapping_sub(version), 3);
        let all = 105 + 3 * unchanged as u32;
        assert_eq!((cpu.gpr[5], cpu.gpr[7]), (2 * all, 3 * all));
    }

    /// The switch in a branch, whose stepper a run calls by name
    /// ([`crate::general::named`]): the mark of that in what is kept of
    /// an instruction is no part of its epoch, so the branch is found
    /// kept, found written, and kept no more, as any instruction is, in
    /// runs and in steps.
    #[test]
    fn a_switch_set_in_a_branch_each_time_round_a_loop() {
        for run in [true, false] {
            a_switch_in_a_branch(run);
        }
    }

    fn a_switch_in_a_branch(run: bool) {
        let rounds = |cpu: &mut Cpu, mem: &MainStorage, n: u64| {
            if run {
                rounds(cpu, mem, n);
            } else {
                steps(cpu, mem, 6 * n as usize);
            }
        };
        let mem = MainStorage::new(64 * 1024);
        let mut cpu = cpu(
            &mem,
            &[
                0x92, 0x00, 0xC0, 0x09, // 1000  MVI   9(12),X'00'   the switch
                0x1A, 0x56, //             1004  AR    5,6
                0x1A, 0x56, //             1006  AR    5,6
                0x47, 0x00, 0xC0, 0x40, // 1008  BC    0,X'40'(,12)  with the switch
                0x1A, 0x71, //             100C  AR    7,1
                0x47, 0xF0, 0xC0, 0x00, // 100E  BC    15,0(,12)
            ],
        );
        (cpu.gpr[12], cpu.gpr[1], cpu.gpr[6]) = (0x1000, 3, 1);
        // The first round keeps the branch with the switch, with the
        // mark of its stepper as the other branch has it.
        rounds(&mut cpu, &mem, 1);
        let block = cpu.icache.current(&mem).unwrap();
        let (with_switch, back, add) = (
            block.handler(0x1008).expect("kept"),
            block.handler(0x100E).expect("kept"),
            block.handler(0x1004).expect("kept"),
        );
        assert!(std::ptr::fn_addr_eq(with_switch.0, back.0));
        assert_eq!(with_switch.2, crate::general::named(with_switch.0));
        assert_eq!(back.2, with_switch.2);
        assert_eq!(add.2, crate::general::named(add.0));
        assert!(mem.is_code(0x1008, 2));
        rounds(&mut cpu, &mem, 4);
        assert!(!mem.is_code(0x1008, 2) && mem.is_code(0x1004, 2));
        let version = mem.version(0x1000);
        rounds(&mut cpu, &mem, 100);
        assert_eq!(mem.version(0x1000), version);
        let block = cpu.icache.current(&mem).unwrap();
        assert!(block.handler(0x1004).is_some() && block.handler(0x100E).is_some());
        assert!(block.handler(0x1008).is_none());
        let unchanged = u64::from(super::UNCHANGED);
        rounds(&mut cpu, &mem, 3 * unchanged);
        assert_eq!(mem.version(0x1000).wrapping_sub(version), 3);
        let all = 105 + 3 * unchanged as u32;
        assert_eq!((cpu.gpr[5], cpu.gpr[7]), (2 * all, 3 * all));
    }

    /// A program changes one of its instructions each time round its
    /// loop: it is executed as stored each time, and when it was found
    /// written twice it is kept no more, however often it is fetched.
    #[test]
    fn an_instruction_changed_each_time_round_a_loop() {
        let mem = MainStorage::new(64 * 1024);
        let mut cpu = cpu(
            &mem,
            &[
                0x97, 0x01, 0xC0, 0x09, // 1000  XI    9(12),X'01'   LR 1,2 or LR 1,3
                0x1A, 0x56, //             1004  AR    5,6
                0x1A, 0x56, //             1006  AR    5,6
                0x18, 0x12, //             1008  LR    1,2           the one changed
                0x1A, 0x71, //             100A  AR    7,1
                0x47, 0xF0, 0xC0, 0x00, // 100C  BC    15,0(,12)
            ],
        );
        (cpu.gpr[12], cpu.gpr[2], cpu.gpr[3], cpu.gpr[6]) = (0x1000, 3, 100, 1);
        rounds(&mut cpu, &mem, 6);
        assert_eq!(cpu.gpr[7], 3 * 103);
        assert!(!mem.is_code(0x1008, 2) && mem.is_code(0x1004, 2));
        let version = mem.version(0x1000);
        let more = 3 * u64::from(super::UNCHANGED);
        rounds(&mut cpu, &mem, more);
        assert_eq!(mem.version(0x1000), version);
        assert_eq!(cpu.gpr[7], (3 + more as u32 / 2) * 103);
        assert!(cpu.icache.current(&mem).unwrap().handler(0x1004).is_some());
    }

    /// A place is allocated when it is first given to a block, and a
    /// block keeps its place while another block 256 blocks on is fetched
    /// from: the cache has 1,024 places.
    #[test]
    fn places_for_the_blocks_fetched_from() {
        use super::{ICache, context};
        use ferrite_mem::KEY_BLOCK;

        let mem = MainStorage::new(4 << 20);
        let cache = ICache::default();
        let allocated =
            |cache: &ICache| cache.0.places.iter().filter(|p| p.get().is_some()).count();
        assert_eq!(allocated(&cache), 0);
        let lr = [0x18, 0x12, 0, 0, 0, 0];
        let (a, b) = (0x1000u32, 0x1000 + 256 * KEY_BLOCK as u32);
        for ia in [a, a + 2, b] {
            mem.write(u64::from(ia), &lr[..2]).unwrap();
        }
        let ctx = |ia: u32| context(ia, 0, None, 0, &mem);
        assert!(cache.fill(ctx(a), &mem, a, u64::from(a), lr, 2));
        assert_eq!(allocated(&cache), 1);
        assert!(cache.fill(ctx(b), &mem, b, u64::from(b), lr, 2));
        assert_eq!(allocated(&cache), 2);
        // Both are kept, each at its place.
        assert!(cache.get(&ctx(a), &mem, a).is_some());
        assert!(cache.get(&ctx(b), &mem, b).is_some());
        // Kept again in a block that has its place: no further place.
        assert!(cache.fill(ctx(a), &mem, a + 2, u64::from(a) + 2, lr, 2));
        assert_eq!(allocated(&cache), 2);
        // The block that keeps none has a place of its own, given to no
        // block.
        assert!(cache.none(&mem).is_some());
        assert_eq!(allocated(&cache), 2);
    }

    #[test]
    fn the_epochs_of_a_place_begin_again() {
        use super::{BLOCKS, ICache, NO_EPOCH, context};
        use ferrite_mem::KEY_BLOCK;

        let mem = MainStorage::new(4 << 20);
        let cache = ICache::default();
        let context = |ia| context(ia, 0, None, 0, &mem);
        // Two blocks with the same place in the cache.
        let (a, b) = (0x1000, 0x1000 + BLOCKS as u32 * KEY_BLOCK as u32);
        // What is kept is what is in storage.
        let lr = [0x18, 0x12, 0, 0, 0, 0];
        for at in [a + 0x10, a + 0x20, b] {
            mem.write(u64::from(at), &lr[..2]).unwrap();
        }
        assert!(cache.fill(context(a), &mem, a + 0x10, u64::from(a) + 0x10, lr, 2));
        assert!(cache.get(&context(a), &mem, a + 0x10).is_some());
        // And a branch, kept with the mark of a stepper that a run calls
        // by name, if it is one.
        let bc = [0x47, 0xF0, 0xC0, 0x00, 0, 0];
        mem.write(u64::from(a) + 0x30, &bc[..4]).unwrap();
        assert!(cache.fill(context(a), &mem, a + 0x30, u64::from(a) + 0x30, bc, 4));
        let kept = cache
            .current(&mem)
            .unwrap()
            .handler(a + 0x30)
            .expect("kept");
        assert_eq!(kept.2, crate::general::named(kept.0));
        let place = (u64::from(a) / KEY_BLOCK) as usize % BLOCKS;
        let epoch = cache.0.epochs[place].get();
        // The place was given to blocks until its epochs are used up: they
        // begin again, and the first block gets the epoch it had. What it
        // kept then is not kept now, with a mark or without.
        cache.0.epochs[place].set(NO_EPOCH - 1);
        assert!(cache.fill(context(b), &mem, b, u64::from(b), lr, 2));
        assert!(cache.fill(context(a), &mem, a + 0x20, u64::from(a) + 0x20, lr, 2));
        assert_eq!(cache.0.epochs[place].get(), epoch);
        assert!(cache.get(&context(a), &mem, a + 0x20).is_some());
        assert!(cache.get(&context(a), &mem, a + 0x10).is_none());
        assert!(cache.get(&context(a), &mem, a + 0x30).is_none());
        let block = cache.current(&mem).unwrap();
        assert!(block.handler(a + 0x30).is_none() && block.handler(a + 0x20).is_some());
    }

    /// An instruction that a run does not execute by a handler is kept,
    /// but not for [`super::Block::handler`]: SVC ends a run, STORE CLOCK
    /// and EXECUTE need what the run knows.
    #[test]
    fn instructions_without_a_handler_in_a_run() {
        let mem = MainStorage::new(64 * 1024);
        // LR 1,2; SPM 0; SVC 3
        let mut cpu = cpu(&mem, &[0x18, 0x12, 0x04, 0x00, 0x0A, 0x03]);
        mem.write(96, &[0, 0, 0, 0, 0, 0, 0x10, 0x00]).unwrap();
        cpu.gpr[2] = 7;
        for _ in 0..2 {
            assert_eq!(cpu.run(&mem, 3), (3, Step::SupervisorCall(3)));
            assert_eq!(cpu.gpr[1], 7);
        }
        let block = cpu.icache.current(&mem).unwrap();
        assert!(block.handler(0x1000).is_some());
        assert!(block.handler(0x1002).is_some());
        assert!(block.handler(0x1004).is_none());
        assert_eq!(block.len(0x1000), 2);
        assert!(cpu.icache.get_current(&mem, 0x1004).is_some());
    }

    /// A block is fetched from again without a fetch from storage in the
    /// context it was fetched from before, while its place keeps it; not
    /// in another context, and not when the place was given to another
    /// block.
    #[test]
    fn a_block_entered_again() {
        use super::{BLOCKS, ICache, context};
        use ferrite_mem::KEY_BLOCK;

        let mem = MainStorage::new(4 << 20);
        let cache = ICache::default();
        // With DAT: virtual blocks, and the absolute blocks they are in.
        let context = |ia, key| context(ia, key, Some((0x4000, 1)), 0, &mem);
        let (lr, ar) = ([0x18, 0x12, 0, 0, 0, 0], [0x1A, 0x12, 0, 0, 0, 0]);
        let (a, b, c) = (0x1000, 0x2800, 0x5000);
        let (abs_a, abs_b) = (0x3000, 0x7800);
        // What is kept is what is in storage.
        let abs_c = abs_a + BLOCKS as u64 * KEY_BLOCK;
        mem.write(abs_a, &lr[..2]).unwrap();
        mem.write(abs_b, &lr[..2]).unwrap();
        mem.write(abs_c, &ar[..2]).unwrap();
        assert!(cache.fill(context(a, 0), &mem, a, abs_a, lr, 2));
        assert!(cache.fill(context(b, 0), &mem, b, abs_b, lr, 2));
        for _ in 0..2 {
            assert!(cache.get(&context(a, 0), &mem, a).is_some());
            assert!(cache.get(&context(b, 0), &mem, b).is_some());
        }
        // With another PSW key, the fetch is to be checked.
        assert!(cache.get(&context(a, 1), &mem, a).is_none());
        assert!(cache.get(&context(a, 0), &mem, a).is_some());
        // After a change of storage keys too.
        mem.set_key(0x8000, StorageKey::from_byte(0x10)).unwrap();
        assert!(cache.get(&context(a, 0), &mem, a).is_none());
        assert!(cache.fill(context(a, 0), &mem, a, abs_a, lr, 2));
        assert!(cache.get(&context(a, 0), &mem, a).is_some());
        // The place of the first block given to another, which keeps
        // another instruction at the same offset.
        assert!(cache.fill(context(c, 0), &mem, c, abs_c, ar, 2));
        assert!(cache.get(&context(a, 0), &mem, a).is_none());
        assert_eq!(cache.get(&context(c, 0), &mem, c).unwrap().byte(0), 0x1A);
    }

    /// A block fetched from with two PSW keys in turn, as by a program
    /// that sets its key and goes on, is remembered for both: neither
    /// fetch is made again when the key comes back.
    #[test]
    fn a_block_entered_with_two_keys() {
        use super::{ICache, context};

        let mem = MainStorage::new(64 * 1024);
        let cache = ICache::default();
        let context = |key| context(0x1000, key, None, 0, &mem);
        let lr = [0x18, 0x12, 0, 0, 0, 0];
        mem.write(0x1000, &[0x18, 0x12, 0x18, 0x12]).unwrap();
        assert!(cache.fill(context(0), &mem, 0x1000, 0x1000, lr, 2));
        // With key 8 the fetch is to be checked; then it was.
        assert!(cache.get(&context(8), &mem, 0x1002).is_none());
        assert!(cache.fill(context(8), &mem, 0x1002, 0x1002, lr, 2));
        for _ in 0..2 {
            assert!(cache.get(&context(0), &mem, 0x1000).is_some());
            assert!(cache.get(&context(8), &mem, 0x1002).is_some());
        }
        // A third key was never checked.
        assert!(cache.get(&context(1), &mem, 0x1000).is_none());
        // After a change of storage keys, neither.
        mem.set_key(0x8000, StorageKey::from_byte(0x10)).unwrap();
        assert!(cache.get(&context(0), &mem, 0x1000).is_none());
        assert!(cache.get(&context(8), &mem, 0x1002).is_none());
    }

    /// A block left and entered again in a run is fetched from as its
    /// storage key allows then.
    #[test]
    fn fetch_protection_of_a_block_entered_again() {
        let mem = MainStorage::new(64 * 1024);
        // BCR 15,9, to X'1800'; there, BCR 15,10, back.
        let mut cpu = cpu(&mem, &[0x07, 0xF9]);
        mem.write(0x1800, &[0x07, 0xFA]).unwrap();
        cpu.gpr[9] = 0x1800;
        cpu.gpr[10] = 0x1000;
        cpu.psw.key = 2;
        mem.set_key(0x1000, StorageKey::from_byte(0x20)).unwrap();
        mem.set_key(0x1800, StorageKey::from_byte(0x20)).unwrap();
        assert_eq!(cpu.run(&mem, 5), (5, Step::Executed));
        assert_eq!(cpu.psw.address, 0x1800);
        // Key 3 with fetch protection for the first block.
        mem.set_key(0x1000, StorageKey::from_byte(0x38)).unwrap();
        let (n, step) = cpu.run(&mem, 5);
        assert_eq!(n, 2);
        assert!(matches!(step, Step::FetchException(_)), "{step:?}");
    }

    /// A run leaves the block of its instructions by going on past its
    /// end and by a branch, here to the offset of another instruction
    /// kept in the block it leaves.
    #[test]
    fn a_run_through_blocks() {
        let mem = MainStorage::new(64 * 1024);
        // LA 2,1(0,2); BC 15,X'7FC'(0,10)
        let mut cpu = cpu(&mem, &[0x41, 0x20, 0x20, 0x01, 0x47, 0xF0, 0xA7, 0xFC]);
        // At X'17FC': LA 4,1(0,4); in the next block: LA 3,1(0,3); BCT 8
        // back.
        let rest = [
            0x41, 0x40, 0x40, 0x01, 0x41, 0x30, 0x30, 0x01, 0x46, 0x80, 0xA0, 0x00,
        ];
        mem.write(0x17FC, &rest).unwrap();
        cpu.gpr[8] = 2000;
        cpu.gpr[10] = 0x1000;
        assert_eq!(cpu.run(&mem, 5000), (5000, Step::Executed));
        assert_eq!(
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[8]),
            (1000, 1000, 1000, 1000)
        );
        assert_eq!(cpu.psw.address, 0x1000);
    }

    #[test]
    fn an_instruction_changed_by_a_store_is_fetched_again() {
        let mem = MainStorage::new(64 * 1024);
        // AR 2,3; MVI X'1001',X'24' (AR 2,3 becomes AR 2,4); BCT 8 back.
        let mut cpu = cpu(
            &mem,
            &[0x1A, 0x23, 0x92, 0x24, 0xA0, 0x01, 0x46, 0x80, 0xA0, 0x00],
        );
        cpu.gpr[3] = 1;
        cpu.gpr[4] = 0x10;
        cpu.gpr[8] = 2;
        cpu.gpr[10] = 0x1000;
        steps(&mut cpu, &mem, 6);
        assert_eq!(cpu.gpr[2], 0x11);
    }

    #[test]
    fn a_write_to_a_block_of_code_from_outside() {
        let mem = MainStorage::new(64 * 1024);
        // AR 2,3; BCT 8 back.
        let mut cpu = cpu(&mem, &[0x1A, 0x23, 0x46, 0x80, 0xA0, 0x00]);
        cpu.gpr[3] = 1;
        cpu.gpr[4] = 0x10;
        cpu.gpr[8] = 2;
        cpu.gpr[10] = 0x1000;
        steps(&mut cpu, &mem, 2);
        // As by channel data transfer: AR 2,4.
        mem.write(0x1001, &[0x24]).unwrap();
        steps(&mut cpu, &mem, 1);
        assert_eq!(cpu.gpr[2], 0x11);
    }

    #[test]
    fn the_reference_bit_after_a_reset() {
        let mem = MainStorage::new(64 * 1024);
        // BCR 15,10: a loop on itself.
        let mut cpu = cpu(&mem, &[0x07, 0xFA]);
        cpu.gpr[10] = 0x1000;
        steps(&mut cpu, &mem, 2);
        assert!(mem.key(0x1000).unwrap().referenced());
        // RRB resets the bit (by SET STORAGE KEY here): the next fetch
        // sets it again.
        mem.set_key(0x1000, StorageKey::from_byte(0)).unwrap();
        steps(&mut cpu, &mem, 1);
        assert!(mem.key(0x1000).unwrap().referenced());
    }

    #[test]
    fn fetch_protection_after_a_key_change() {
        let mem = MainStorage::new(64 * 1024);
        let mut cpu = cpu(&mem, &[0x07, 0xFA]);
        cpu.gpr[10] = 0x1000;
        cpu.psw.key = 2;
        mem.set_key(0x1000, StorageKey::from_byte(0x20)).unwrap();
        steps(&mut cpu, &mem, 2);
        // Key 3 with fetch protection: the next fetch is a protection
        // exception.
        mem.set_key(0x1000, StorageKey::from_byte(0x38)).unwrap();
        assert!(matches!(cpu.step(&mem), Step::FetchException(_)));
    }

    #[test]
    fn stores_into_the_line_of_a_loop_in_a_run() {
        let mem = MainStorage::new(64 * 1024);
        // AR 2,3; ST 2,16(0,10), into the line of the loop; BCT 8 back.
        let mut cpu = cpu(
            &mem,
            &[0x1A, 0x23, 0x50, 0x20, 0xA0, 0x10, 0x46, 0x80, 0xA0, 0x00],
        );
        cpu.gpr[3] = 1;
        cpu.gpr[8] = 1000;
        cpu.gpr[10] = 0x1000;
        assert_eq!(cpu.run(&mem, 3000), (3000, Step::Executed));
        assert_eq!(cpu.gpr[2], 1000);
        assert_eq!(mem.read_u32(0x1010).unwrap(), 1000);
    }

    #[test]
    fn an_instruction_changed_by_a_store_in_a_run() {
        let mem = MainStorage::new(64 * 1024);
        // AR 2,3; MVI X'1001',X'24' (AR 2,3 becomes AR 2,4); BCT 8 back.
        let mut cpu = cpu(
            &mem,
            &[0x1A, 0x23, 0x92, 0x24, 0xA0, 0x01, 0x46, 0x80, 0xA0, 0x00],
        );
        cpu.gpr[3] = 1;
        cpu.gpr[4] = 0x10;
        cpu.gpr[8] = 3;
        cpu.gpr[10] = 0x1000;
        assert_eq!(cpu.run(&mem, 9), (9, Step::Executed));
        assert_eq!(cpu.gpr[2], 0x21);
    }

    #[test]
    fn an_instruction_across_two_lines_changed_by_a_store() {
        for run in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            // At X'1030': seven BCR 0,0; LA 2,1(0,2) across X'1040'; MVI
            // X'11'(10),2, at X'1041' (LA 2,2(0,2)), into its part in the
            // next line; BCT 8 back.
            let mut program = [0x07, 0x00].repeat(7);
            program.extend([0x41, 0x20, 0x20, 0x01, 0x92, 0x02, 0xA0, 0x11]);
            program.extend([0x46, 0x80, 0xA0, 0x00]);
            mem.write(0x1030, &program).unwrap();
            let mut cpu = cpu(&mem, &[]);
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x30]);
            cpu.gpr[8] = 3;
            cpu.gpr[10] = 0x1030;
            if run {
                assert_eq!(cpu.run(&mem, 30), (30, Step::Executed));
            } else {
                steps(&mut cpu, &mem, 30);
            }
            assert_eq!(cpu.gpr[2], 1 + 2 + 2, "{run}");
        }
    }
}
