//! What the operator's display, store status and dump read of a CPU and
//! of main storage (D63): a CPU's state at an instruction boundary,
//! prefixing, and the translation of a virtual address as DAT does it,
//! but without side effects: no reference bit is set and no entry made
//! in the translation lookaside buffer.

use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, ProgramException, RunState, Stop};
use crate::dat::{Walk, walk_tables};
use crate::psw::Psw;

pub use crate::cpu::prefixed;

/// A CPU's state, taken between two instructions: what store status
/// stores (GA22-7000-10, pp. 3-43 to 3-45), with the CPU's state, its
/// address and identification, and the TOD clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// The CPU address.
    pub address: u16,
    /// Operating or stopped; a wait is in the PSW.
    pub state: RunState,
    /// The current PSW, as store status stores it: in the BC mode with a
    /// zero interruption code, and the ILC of the last instruction.
    pub psw: Psw,
    /// The prefix register.
    pub prefix: u32,
    /// General registers 0-15.
    pub gpr: [u32; 16],
    /// Control registers 0-15.
    pub cr: [u32; 16],
    /// Floating-point registers 0, 2, 4 and 6.
    pub fpr: [u64; 4],
    /// The additional floating-point registers 1, 3, 5, 7 and 8 to 15,
    /// when the basic floating-point extensions are installed.
    pub afp: Option<[u64; 12]>,
    /// The floating-point-control register, when the binary floating
    /// point is installed.
    pub fpc: Option<u32>,
    /// The CPU timer, as STORE CPU TIMER would store it.
    pub cpu_timer: u64,
    /// The clock comparator.
    pub clock_comparator: u64,
    /// The TOD clock.
    pub tod: u64,
    /// The CPU identification, as STORE CPU ID stores it.
    pub cpu_id: u64,
    /// The CPU has extended real addressing (D137): the page-table
    /// entries' bits 13 and 14 are real-address bits with 4K pages.
    pub extended_real_addressing: bool,
    /// The CPU has the storage-key 4K-byte block (D189): one storage key
    /// for each 4K block.
    pub single_key: bool,
}

impl Cpu {
    /// The CPU's state now ([`Snapshot`]).
    pub fn snapshot(&self) -> Snapshot {
        let mut gpr = [0; 16];
        for (r, g) in gpr.iter_mut().enumerate() {
            *g = self.gpr[r];
        }
        let mut psw = self.psw;
        if !psw.ec {
            psw.interruption_code = 0;
        }
        Snapshot {
            address: self.cpu_address,
            state: self.state,
            psw,
            prefix: self.prefix,
            gpr,
            cr: self.cr,
            fpr: self.fpr,
            afp: crate::x370::bfpe::installed(&self.facilities).then_some(self.afp),
            fpc: crate::x370::bfp::installed(&self.facilities).then_some(self.fpc),
            cpu_timer: self.cpu_timer_value(),
            clock_comparator: self.clock_comparator,
            tod: self.tod.value,
            cpu_id: self.cpu_id,
            extended_real_addressing: self.extended_real(),
            single_key: self.single_key(),
        }
    }
}

/// Why a virtual address has no real address, as the exception DAT
/// would recognize (pp. 3-29 to 3-31), with the real address of the
/// table entry concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Untranslated {
    /// CR0's translation format is invalid, or an entry has a bit that
    /// must be zero: translation specification.
    Specification,
    /// A table entry is outside main storage: addressing.
    Addressing,
    /// The segment index is beyond the segment table.
    SegmentLength(u32),
    /// The segment-table entry is invalid.
    SegmentInvalid(u32),
    /// The page index is beyond the page table.
    PageLength(u32),
    /// The page-table entry is invalid.
    PageInvalid(u32),
}

impl std::fmt::Display for Untranslated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Specification => write!(f, "translation-specification exception"),
            Self::Addressing => write!(f, "addressing exception at a table entry"),
            Self::SegmentLength(e) => {
                write!(
                    f,
                    "segment-translation exception (segment-table length, entry at {e:06X})"
                )
            }
            Self::SegmentInvalid(e) => {
                write!(
                    f,
                    "segment-translation exception (segment invalid, entry at {e:06X})"
                )
            }
            Self::PageLength(e) => {
                write!(
                    f,
                    "page-translation exception (page-table length, entry at {e:06X})"
                )
            }
            Self::PageInvalid(e) => {
                write!(
                    f,
                    "page-translation exception (page invalid, entry at {e:06X})"
                )
            }
        }
    }
}

/// The real address of the virtual address `vaddr` through the tables of
/// CR0 and the segment-table designation `std` (CR1 for the primary
/// space), the table entries fetched under `prefix`. As the translation of
/// a storage reference walks the tables, but nothing changes: no
/// reference bit is set and no TLB entry made. With `extended`, the CPU
/// has extended real addressing (D137).
pub fn real_of_virtual(
    mem: &MainStorage,
    cr0: u32,
    std: u32,
    prefix: u32,
    vaddr: u32,
    extended: bool,
) -> Result<u32, Untranslated> {
    match walk_tables::<false>(mem, cr0, prefix, vaddr, std, extended) {
        Ok(Walk::Real { real, .. }) => Ok(real),
        Ok(Walk::SegmentLength(e)) => Err(Untranslated::SegmentLength(e)),
        Ok(Walk::SegmentInvalid(e)) => Err(Untranslated::SegmentInvalid(e)),
        Ok(Walk::PageLength(e)) => Err(Untranslated::PageLength(e)),
        Ok(Walk::PageInvalid(e)) => Err(Untranslated::PageInvalid(e)),
        Err(Stop::Exception(ProgramException::Addressing, _)) => Err(Untranslated::Addressing),
        Err(_) => Err(Untranslated::Specification),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A segment table at X'1000' with one entry, segment 0: its page
    /// table at X'1100', page 1 at real X'5000' (4K pages, 64K segments),
    /// page 0 invalid.
    fn tables(mem: &MainStorage) -> (u32, u32) {
        let cr0 = 0x0080_0000; // 4K pages, 64K segments (bits 8-12 10000)
        let cr1 = 0x0000_1000; // length 0: 16 entries, table at X'1000'
        mem.write(0x1000, &0x1000_1100u32.to_be_bytes()).unwrap();
        mem.write(0x1100, &0x0008u16.to_be_bytes()).unwrap(); // page 0 invalid
        mem.write(0x1102, &0x0050u16.to_be_bytes()).unwrap(); // page 1 at X'5000'
        (cr0, cr1)
    }

    #[test]
    fn translates_without_changing_anything() {
        let mem = MainStorage::new(1 << 20);
        let (cr0, cr1) = tables(&mem);
        assert_eq!(real_of_virtual(&mem, cr0, cr1, 0, 0x1234, true), Ok(0x5234));
        // No reference bit on the tables' blocks.
        assert_eq!(mem.key(0x1000).unwrap().to_byte(), 0);
        assert_eq!(
            real_of_virtual(&mem, cr0, cr1, 0, 0x0010, true),
            Err(Untranslated::PageInvalid(0x1100))
        );
        // Segment 16 is beyond a table of 16 entries.
        assert_eq!(
            real_of_virtual(&mem, cr0, cr1, 0, 0x10_0000, true),
            Err(Untranslated::SegmentLength(0x1040))
        );
        assert_eq!(
            real_of_virtual(&mem, 0, cr1, 0, 0x1234, true),
            Err(Untranslated::Specification)
        );
        // The tables are fetched under the prefix: with the prefix
        // X'1000', real X'1000' and X'1102' are absolute 0 and X'102'.
        mem.write(0x0000, &0x1000_1100u32.to_be_bytes()).unwrap();
        mem.write(0x0102, &0x0050u16.to_be_bytes()).unwrap();
        mem.write(0x1000, &0x0000_0001u32.to_be_bytes()).unwrap();
        assert_eq!(
            real_of_virtual(&mem, cr0, cr1, 0, 0x1234, true),
            Err(Untranslated::SegmentInvalid(0x1000))
        );
        assert_eq!(
            real_of_virtual(&mem, cr0, cr1, 0x1000, 0x1234, true),
            Ok(0x5234)
        );
    }

    /// The snapshot's PSW is the one store status stores: in the BC mode
    /// with a zero interruption code; the registers as they are.
    #[test]
    fn snapshot() {
        let mut cpu = Cpu::new();
        cpu.psw.interruption_code = 0x0040;
        cpu.gpr[3] = 0x1234_5678;
        cpu.cr[1] = 0x0000_1000;
        cpu.prefix = 0x8000;
        let s = cpu.snapshot();
        assert_eq!(s.psw.interruption_code, 0);
        assert_eq!((s.gpr[3], s.cr[1], s.prefix), (0x1234_5678, 0x1000, 0x8000));
        cpu.psw.ec = true;
        assert_eq!(cpu.snapshot().psw.interruption_code, 0x0040);
    }

    #[test]
    fn prefixing() {
        assert_eq!(prefixed(0x8000, 0x10), 0x8010);
        assert_eq!(prefixed(0x8000, 0x8010), 0x10);
        assert_eq!(prefixed(0x8000, 0x9010), 0x9010);
        assert_eq!(prefixed(0, 0x10), 0x10);
    }
}
