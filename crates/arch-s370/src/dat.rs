//! S/370 dynamic address translation (GA22-7000-10, "Dynamic Address
//! Translation", pp. 3-22 to 3-38).
//!
//! DAT is on in EC mode with PSW bit 5. A virtual address is translated
//! through the segment table designated by CR1 (primary space) or CR7
//! (secondary space), and a page table. Tables are in real storage.
//!
//! The translation-lookaside buffer ([`Tlb`], pp. 3-31 to 3-35) keeps the
//! translations made, for 2K blocks of virtual addresses, by the segment-
//! table designation they were made with. It is cleared by PTLB, SET
//! PREFIX, IPTE (all of it, which p. 10-12 permits; on every CPU of the
//! configuration, [`Tlb`]), a CPU reset, and a
//! change of the translation format in CR0; a change of CR1 or CR7 needs
//! none, as an entry is used only with the designation it was made with.
//! Storage keys are not part of an entry (p. 3-32): they are checked at
//! each access. LRA walks the tables in storage (p. 3-34).
//!
//! Model choices, as observed on the oracle:
//! - all four translation formats are installed;
//! - segment-table entry bits 4-7 cause a translation-specification
//!   exception; bit 29 is segment protection, bit 30 (common segment) is
//!   ignored;
//! - with 4K-byte pages and the facility `extended-real-addressing`
//!   installed (standard, D137), page-table entry bits 13-14 are bits 6
//!   and 7 of a 26-bit page-frame real address (pp. 3-26, 3-31); without
//!   it, either bit on is a translation-specification exception (p. 6-27);
//!   bit 15 is ignored. The table origins stay 24-bit real addresses (pp.
//!   3-24, 3-25, 3-30, 3-31);
//! - the translation-exception address has its rightmost 11 bits zero,
//!   with X'02' in the rightmost byte for a secondary-space address (the
//!   rightmost 11 or 12 bits are unpredictable, p. 3-43);
//! - instructions are fetched from the primary space also in the
//!   secondary-space mode.
//!
//! The page-fault assist of the MVS assists' 3033 extension
//! (GA22-7079-1, pp. 9-12) is not performed, by decision: every
//! page-translation exception is a program interruption, as when CR0 bit 13
//! is zero, also with the facility `mvs-assists-3033x` installed. For
//! instruction and data fetches the manual lets a model always take the
//! interruption (p. 9); for stores it is a deviation, which the facility
//! catalogue's `limits` names.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::LazyLock;

use ferrite_mem::MainStorage;

use crate::FacilitySet;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, exc};

/// The index of `extended-real-addressing` in the facility catalogue.
static EXTENDED_REAL_ADDRESSING: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "extended-real-addressing")
        .map(|f| f.index)
});

/// Whether `facilities` has extended real addressing (GA22-7000-10, pp.
/// 1-1, 3-26, D-3; D137).
pub fn extended_real_addressing(facilities: &FacilitySet) -> bool {
    EXTENDED_REAL_ADDRESSING.is_some_and(|i| facilities.contains(i))
}

/// The entries of the TLB.
const TLB_ENTRIES: usize = 1024;

/// The translation of a 2K block of virtual addresses.
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    /// The generation of the TLB the entry was made in; 0 is never one.
    generation: u32,
    /// The block's virtual address, bits 8-20.
    block: u32,
    /// The segment-table designation (CR1 or CR7) it was made with.
    std: u32,
    /// The real address of the block.
    real: u32,
    /// The segment is store-protected.
    protected: bool,
}

struct TlbState {
    entries: Box<[Cell<Entry>]>,
    /// Entries of other generations are not used: incrementing it clears
    /// the TLB.
    generation: Cell<u32>,
    /// The storage the entries were made with.
    storage: Cell<usize>,
}

/// The TLB of a CPU. It is a cache: clones of a CPU share it, and it takes
/// no part in comparisons of CPU states. Entries are made for one main
/// storage; another clears them. In a configuration of more CPUs, IPTE
/// clears the TLBs of all: the other CPUs at their next interruption point
/// (`order::PURGE_TLB`).
#[derive(Clone)]
pub struct Tlb(Rc<TlbState>);

impl Default for Tlb {
    fn default() -> Self {
        Self(Rc::new(TlbState {
            entries: vec![Cell::new(Entry::default()); TLB_ENTRIES].into_boxed_slice(),
            generation: Cell::new(1),
            storage: Cell::new(0),
        }))
    }
}

impl std::fmt::Debug for Tlb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tlb")
    }
}

impl PartialEq for Tlb {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Tlb {}

impl Tlb {
    #[inline]
    fn slot(std: u32, v: u32) -> usize {
        ((v >> 11) ^ (std >> 6) ^ (std >> 16)) as usize & (TLB_ENTRIES - 1)
    }

    /// The generation: it changes when the TLB is cleared.
    #[inline]
    pub(crate) fn generation(&self) -> u32 {
        self.0.generation.get()
    }

    /// Clears the TLB.
    pub(crate) fn clear(&self) {
        let g = self.0.generation.get().wrapping_add(1);
        if g == 0 {
            for e in self.0.entries.iter() {
                e.set(Entry::default());
            }
            self.0.generation.set(1);
        } else {
            self.0.generation.set(g);
        }
    }

    /// The real address of the block of `v` and its segment protection,
    /// if the TLB has them for `std`.
    #[inline]
    fn lookup(&self, mem: &MainStorage, std: u32, v: u32) -> Option<(u32, bool)> {
        if self.0.storage.get() != std::ptr::from_ref(mem) as usize {
            return None;
        }
        let e = self.0.entries[Self::slot(std, v)].get();
        (e.generation == self.0.generation.get() && e.block == v >> 11 && e.std == std)
            .then_some((e.real, e.protected))
    }

    fn insert(&self, mem: &MainStorage, std: u32, v: u32, real: u32, protected: bool) {
        let storage = std::ptr::from_ref(mem) as usize;
        if self.0.storage.get() != storage {
            self.clear();
            self.0.storage.set(storage);
        }
        self.0.entries[Self::slot(std, v)].set(Entry {
            generation: self.0.generation.get(),
            block: v >> 11,
            std,
            real,
            protected,
        });
    }
}

/// The address spaces of the dual-address-space facility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Space {
    Primary,
    Secondary,
}

/// The space that instructions are fetched from, in every mode. In the
/// secondary-space mode "it is unpredictable whether instructions,
/// including the target of EXECUTE, are fetched from the primary address
/// space or the secondary address space" (GA22-7000-10, p. 3-6): the
/// primary space here, as on the oracle (a model choice). An operand
/// that an instruction addresses relative to itself is in this space
/// too ([`crate::cpu::Cpu::fetch_beside_instruction`]).
pub(crate) const INSTRUCTION_SPACE: Space = Space::Primary;

/// The translation format from CR0 bits 8-12 (table, p. 3-24).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Format {
    /// 4K-byte pages (else 2K).
    pub(crate) page_4k: bool,
    /// 1M-byte segments (else 64K).
    pub(crate) segment_1m: bool,
}

impl Format {
    /// The format in CR0, or `None` for an invalid code.
    pub(crate) fn from_cr0(cr0: u32) -> Option<Self> {
        let (page_4k, segment_1m) = match (cr0 >> 19) & 0x1F {
            0b01000 => (false, false),
            0b01010 => (false, true),
            0b10000 => (true, false),
            0b10010 => (true, true),
            _ => return None,
        };
        Some(Self {
            page_4k,
            segment_1m,
        })
    }

    /// Number of bits of the byte index.
    pub(crate) const fn byte_bits(self) -> u32 {
        if self.page_4k { 12 } else { 11 }
    }

    /// Number of bits of the page index.
    pub(crate) const fn page_bits(self) -> u32 {
        (if self.segment_1m { 20 } else { 16 }) - self.byte_bits()
    }

    /// Segment index and page index of a virtual address (p. 3-27).
    pub(crate) fn split(self, vaddr: u32) -> (u32, u32) {
        let v = vaddr & ADDR_MASK;
        let segment_shift = if self.segment_1m { 20 } else { 16 };
        let page = (v >> self.byte_bits()) & ((1 << self.page_bits()) - 1);
        (v >> segment_shift, page)
    }

    /// The invalid bit of a page-table entry (bit 12 or 13).
    pub(crate) const fn invalid_bit(self) -> u16 {
        if self.page_4k { 0x0008 } else { 0x0004 }
    }

    /// The real address of the page of a valid page-table entry, or
    /// `None` for an entry with a format error, which is a
    /// translation-specification exception (pp. 3-31, 6-27): bit 14 on
    /// with 2K pages; with 4K pages, bit 13 or 14 on without extended real
    /// addressing (`extended`). With it, bits 13 and 14 of a 4K-page entry
    /// are bits 6 and 7 of the page-frame real address (p. 3-26).
    pub(crate) const fn frame(self, pte: u16, extended: bool) -> Option<u32> {
        if self.page_4k {
            if !extended && pte & 0x0006 != 0 {
                return None;
            }
            Some(((pte as u32 & 0xFFF0) << 8) | ((pte as u32 & 0x0006) << 23))
        } else if pte & 0x0002 != 0 {
            None
        } else {
            Some((pte as u32 & 0xFFF8) << 8)
        }
    }
}

/// The result of walking the translation tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Walk {
    /// The real address, and whether the segment is store-protected.
    Real { real: u32, protected: bool },
    /// The segment index is beyond the segment table; the address of the
    /// entry that would have been fetched.
    SegmentLength(u32),
    /// The segment-table entry at this address is invalid.
    SegmentInvalid(u32),
    /// The page index is beyond the page table.
    PageLength(u32),
    /// The page-table entry at this address is invalid.
    PageInvalid(u32),
}

impl Cpu {
    /// Whether the CPU has extended real addressing (D137).
    pub(crate) fn extended_real(&self) -> bool {
        extended_real_addressing(&self.facilities)
    }

    /// The address space of storage operands: secondary in the
    /// secondary-space mode (DAT on, PSW bit 16).
    pub(crate) fn operand_space(&self) -> Space {
        if self.psw.dat() && self.psw.space_control {
            Space::Secondary
        } else {
            Space::Primary
        }
    }

    /// Fetches a table entry of `N` bytes at a real address: prefixing
    /// applies, protection does not; addressing exception if it is not
    /// available (pp. 3-28, 3-30).
    pub(crate) fn table_entry<const N: usize>(&self, mem: &MainStorage, real: u32) -> Exec<u64> {
        table_entry::<N, true>(mem, self.prefix, real)
    }

    /// Walks the segment and page tables for a virtual address ("Translation
    /// Process", pp. 3-29 to 3-31), in the order of "Priority of Access
    /// Exceptions" (p. 6-34). Translation-specification and addressing
    /// exceptions are returned as errors, the other outcomes as [`Walk`].
    pub(crate) fn walk(&self, mem: &MainStorage, vaddr: u32, space: Space) -> Exec<Walk> {
        let std = match space {
            Space::Primary => self.cr[1],
            Space::Secondary => self.cr[7],
        };
        self.walk_std(mem, vaddr, std)
    }

    /// [`Self::walk`] through the segment-table designation `std`.
    pub(crate) fn walk_std(&self, mem: &MainStorage, vaddr: u32, std: u32) -> Exec<Walk> {
        walk_tables::<true>(
            mem,
            self.cr[0],
            self.prefix,
            vaddr,
            std,
            self.extended_real(),
        )
    }

    /// Translates a virtual address for a storage reference. Segment- and
    /// page-translation exceptions record the translation-exception
    /// address, stored at locations 144-147 by the interruption (p. 3-43).
    #[inline]
    pub(crate) fn translate(
        &self,
        mem: &MainStorage,
        vaddr: u32,
        space: Space,
    ) -> Exec<(u32, bool)> {
        let std = match space {
            Space::Primary => self.cr[1],
            Space::Secondary => self.cr[7],
        };
        let v = vaddr & ADDR_MASK;
        if let Some((block, protected)) = self.tlb.lookup(mem, std, v) {
            return Ok((block | (v & 0x7FF), protected));
        }
        self.translate_walk(mem, vaddr, space, std, v)
    }

    /// [`Self::translate`] without a TLB entry: the tables are walked and
    /// the entry made.
    #[inline(never)]
    fn translate_walk(
        &self,
        mem: &MainStorage,
        vaddr: u32,
        space: Space,
        std: u32,
        v: u32,
    ) -> Exec<(u32, bool)> {
        let e = match self.walk(mem, vaddr, space)? {
            Walk::Real { real, protected } => {
                self.tlb.insert(mem, std, v, real & !0x7FF, protected);
                return Ok((real, protected));
            }
            Walk::SegmentLength(_) | Walk::SegmentInvalid(_) => P::SegmentTranslation,
            Walk::PageLength(_) | Walk::PageInvalid(_) => P::PageTranslation,
        };
        let page = vaddr & ADDR_MASK & !0x7FF;
        let secondary = if space == Space::Secondary {
            0x8000_0002
        } else {
            0
        };
        self.translation_exception.set(secondary | page);
        Err(exc(e))
    }
}

/// A table entry of `N` bytes at a real address: prefixing applies,
/// protection does not; addressing exception if it is not available (pp.
/// 3-28, 3-30). With `MARK` the reference bit of its block is set, as the
/// translation of a storage reference does; without, nothing changes (the
/// operator's display, D63).
pub(crate) fn table_entry<const N: usize, const MARK: bool>(
    mem: &MainStorage,
    prefix: u32,
    real: u32,
) -> Exec<u64> {
    let abs = crate::cpu::prefixed(prefix, real);
    let mut b = [0u8; N];
    mem.read(abs, &mut b)?;
    if MARK {
        let _ = mem.mark(abs, false);
    }
    Ok(b.iter().fold(0, |a, &x| (a << 8) | u64::from(x)))
}

/// The walk of [`Cpu::walk_std`] with the CPU's CR0 and prefix given, and
/// whether extended real addressing is installed: with `MARK` as for a
/// storage reference, without for the operator's display, which sets no
/// reference bit (D63).
pub(crate) fn walk_tables<const MARK: bool>(
    mem: &MainStorage,
    cr0: u32,
    prefix: u32,
    vaddr: u32,
    std: u32,
    extended: bool,
) -> Exec<Walk> {
    let format = Format::from_cr0(cr0).ok_or_else(|| exc(P::TranslationSpecification))?;
    let (sx, px) = format.split(vaddr);
    let sto = std & 0x00FF_FFC0;
    let ste_addr = sto.wrapping_add(sx * 4) & ADDR_MASK;
    // The length is in units of 16 entries; 1M segments always fit.
    if !format.segment_1m && std >> 24 < sx >> 4 {
        return Ok(Walk::SegmentLength(ste_addr));
    }
    let ste = table_entry::<4, MARK>(mem, prefix, ste_addr)? as u32;
    if ste & 1 != 0 {
        return Ok(Walk::SegmentInvalid(ste_addr));
    }
    if ste & 0x0F00_0000 != 0 {
        return Err(exc(P::TranslationSpecification));
    }
    let pto = ste & 0x00FF_FFF8;
    let pte_addr = pto.wrapping_add(px * 2) & ADDR_MASK;
    // The length is in sixteenths of the largest page table.
    if ste >> 28 < px >> (format.page_bits() - 4) {
        return Ok(Walk::PageLength(pte_addr));
    }
    let pte = table_entry::<2, MARK>(mem, prefix, pte_addr)? as u16;
    if pte & format.invalid_bit() != 0 {
        return Ok(Walk::PageInvalid(pte_addr));
    }
    let frame = format
        .frame(pte, extended)
        .ok_or_else(|| exc(P::TranslationSpecification))?;
    let real = frame | (vaddr & ((1 << format.byte_bits()) - 1));
    Ok(Walk::Real {
        real,
        protected: ste & 0x4 != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let f = Format::from_cr0(0x0080_0000).unwrap();
        assert_eq!((f.page_4k, f.segment_1m), (true, false));
        assert_eq!(f.split(0x12_3456), (0x12, 0x3));
        let f = Format::from_cr0(0x0090_0000).unwrap();
        assert_eq!(f.split(0x12_3456), (0x1, 0x23));
        let f = Format::from_cr0(0x0040_0000).unwrap();
        assert_eq!(f.split(0x12_3456), (0x12, 0x6));
        let f = Format::from_cr0(0x0050_0000).unwrap();
        assert_eq!(f.split(0x12_3456), (0x1, 0x46));
        assert_eq!(Format::from_cr0(0), None);
    }

    /// Bits 13 and 14 of a 4K-page entry: real-address bits 6 and 7 with
    /// extended real addressing, else a format error (pp. 3-26, 3-31,
    /// 6-27; D137); bit 15 ignored; bit 14 of a 2K-page entry an error
    /// either way.
    #[test]
    fn extended_storage_address_bits() {
        let f4 = Format::from_cr0(0x0080_0000).unwrap();
        assert_eq!(f4.frame(0x0054, true), Some(0x0200_5000));
        assert_eq!(f4.frame(0x0052, true), Some(0x0100_5000));
        assert_eq!(f4.frame(0xFFF6, true), Some(0x03FF_F000));
        assert_eq!(f4.frame(0x0051, true), Some(0x0000_5000));
        assert_eq!(f4.frame(0x0054, false), None);
        assert_eq!(f4.frame(0x0052, false), None);
        assert_eq!(f4.frame(0x0051, false), Some(0x0000_5000));
        let f2 = Format::from_cr0(0x0040_0000).unwrap();
        assert_eq!(f2.frame(0x0050, true), Some(0x0000_5000));
        assert_eq!(f2.frame(0x0052, true), None);
        assert_eq!(f2.frame(0x0052, false), None);
    }
}
