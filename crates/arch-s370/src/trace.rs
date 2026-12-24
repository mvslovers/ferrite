//! DAS tracing (GA22-7000-10, "DAS Tracing", pp. 4-11 to 4-15).
//!
//! With bit 0 of the trace-table designation at logical location 84 set,
//! PROGRAM CALL, PROGRAM TRANSFER and SET SECONDARY ASN make a 32-byte
//! trace entry. The trace-table-entry header designated by bits 8-28 holds
//! the current, first and last entry controls; the entry is stored at the
//! updated current entry. The trace references are made in the address
//! space of the instruction's start: the primary space for PC and PT, the
//! operand space for SSAR. Key-controlled protection does not apply,
//! low-address and segment protection do.
//!
//! The trace exceptions are recognized before those of the instruction
//! (priority 8.A), but the header and entry are changed only when no
//! exception occurs: [`Cpu::trace_plan`] makes the tests, and
//! [`Cpu::trace`] stores when the instruction completes.

use ferrite_mem::MainStorage;

use crate::compare::Referenced;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, exc};
use crate::dat::Space;
use crate::psw::Psw;

/// The kinds of trace entries (byte 2, p. 4-15).
pub(crate) const PROGRAM_CALL: u8 = 0x90;
pub(crate) const PROGRAM_TRANSFER: u8 = 0xA0;
pub(crate) const SET_SECONDARY_ASN: u8 = 0xB0;

/// The accessed locations of a trace entry that is to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TracePlan {
    /// The logical address of the header.
    header: u32,
    /// The current-entry control of the header.
    current: Vec<u64>,
    /// The new current-entry control.
    value: u32,
    /// The 32 bytes of the entry.
    entry: Vec<u64>,
    /// The CPU identity at logical location 795.
    identity: u8,
}

impl Cpu {
    /// The absolute addresses of `len` bytes at a logical address of the
    /// trace, with no key-controlled protection.
    fn trace_access(
        &self,
        mem: &MainStorage,
        addr: u32,
        len: u32,
        store: bool,
        space: Space,
    ) -> Exec<Vec<u64>> {
        (0..len)
            .map(|i| self.access_in(mem, addr.wrapping_add(i), store, 0, space))
            .collect()
    }

    /// The trace's implicit references `referenced` to the bytes at the
    /// absolute addresses `abs`, the first at the logical address `addr`
    /// of the trace's space (D218, N123 (16)).
    fn trace_referenced(&self, addr: u32, abs: &[u64], referenced: Referenced) {
        if self.tests.storage {
            for (i, &a) in (0u32..).zip(abs) {
                self.storage_reference(addr.wrapping_add(i) & ADDR_MASK, a, 1, referenced);
            }
        }
    }

    /// A big-endian word at checked absolute locations.
    fn trace_word(mem: &MainStorage, abs: &[u64]) -> u32 {
        abs.iter()
            .fold(0, |w, &a| w << 8 | u32::from(mem.read_u8(a).unwrap_or(0)))
    }

    /// The tests of DAS tracing in the order of "Priority of Trace
    /// Exceptions" (p. 6-35); `None` if tracing is off.
    pub(crate) fn trace_plan(&self, mem: &MainStorage, space: Space) -> Exec<Option<TracePlan>> {
        let at = self.trace_access(mem, 84, 4, false, space)?;
        let designation = Self::trace_word(mem, &at);
        self.trace_referenced(84, &at, Referenced::ImplicitFetch);
        if designation & 0x8000_0000 == 0 {
            return Ok(None);
        }
        if designation & 0x7 != 0 {
            return Err(exc(P::Specification));
        }
        let header = designation & 0x00FF_FFF8;
        let controls = self.trace_access(mem, header, 8, true, space)?;
        self.trace_referenced(header, &controls, Referenced::ImplicitFetch);
        let last = self.trace_access(mem, header.wrapping_add(8), 4, false, space)?;
        self.trace_referenced(header.wrapping_add(8), &last, Referenced::ImplicitFetch);
        let current = Self::trace_word(mem, &controls[..4]);
        let first = Self::trace_word(mem, &controls[4..]);
        let next = current.wrapping_add(32);
        let value = if next < Self::trace_word(mem, &last) {
            next
        } else {
            first
        };
        if value & 0x1F != 0 {
            return Err(exc(P::Specification));
        }
        let entry = self.trace_access(mem, value & ADDR_MASK, 32, true, space)?;
        let identity = self.trace_access(mem, 795, 1, false, space)?;
        self.trace_referenced(795, &identity, Referenced::ImplicitFetch);
        Ok(Some(TracePlan {
            header,
            current: controls[..4].to_vec(),
            value,
            entry,
            identity: mem.read_u8(identity[0]).unwrap_or(0),
        }))
    }

    /// Makes the trace entry of a completed instruction (p. 4-15): the new
    /// PSW with the kind in byte 2, the halfwords of bytes 8-15, the ILC,
    /// cc and program mask of the old PSW, the CPU identity, the word of
    /// bytes 24-27 and TOD-clock bytes 3-6.
    pub(crate) fn trace(
        &self,
        mem: &MainStorage,
        plan: TracePlan,
        kind: u8,
        old: &Psw,
        halfwords: [u16; 4],
        word: u32,
    ) {
        let mut entry = [0u8; 32];
        entry[..8].copy_from_slice(&self.psw.to_bytes());
        entry[2] = kind;
        for (i, h) in halfwords.iter().enumerate() {
            entry[8 + 2 * i..10 + 2 * i].copy_from_slice(&h.to_be_bytes());
        }
        entry[20] = 2 << 6 | old.cc << 4 | old.program_mask;
        entry[21] = plan.identity;
        entry[24..28].copy_from_slice(&word.to_be_bytes());
        entry[28..32].copy_from_slice(&self.tod.value.to_be_bytes()[3..7]);
        for (a, b) in plan.current.iter().zip(plan.value.to_be_bytes()) {
            self.wr(mem, *a, b);
        }
        for (a, b) in plan.entry.iter().zip(entry) {
            self.wr(mem, *a, b);
        }
        self.trace_referenced(plan.header, &plan.current, Referenced::ImplicitStore);
        self.trace_referenced(
            plan.value & ADDR_MASK,
            &plan.entry,
            Referenced::ImplicitStore,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asn::tests::das;
    use crate::cpu::Stop;

    /// The ASN tables and translation of [`das`], a trace header at
    /// X'5000' with entries from X'5100' to X'5160', and tracing on.
    fn tracing() -> (Cpu, MainStorage) {
        let (mut cpu, mem) = das();
        mem.write(84, &0x8000_5000u32.to_be_bytes()).unwrap();
        mem.write(
            0x5000,
            &[0, 0, 0x51, 0x00, 0, 0, 0x51, 0x00, 0, 0, 0x51, 0x60],
        )
        .unwrap();
        mem.write(795, &[0x42]).unwrap();
        cpu.psw.address = 0x1004;
        cpu.psw.cc = 2;
        (cpu, mem)
    }

    fn entry(mem: &MainStorage, at: u64) -> [u8; 32] {
        let mut e = [0u8; 32];
        mem.read(at, &mut e).unwrap();
        e
    }

    #[test]
    fn ssar_entry() {
        let (mut cpu, mem) = tracing();
        cpu.gpr[3] = 2;
        cpu.set_secondary_asn(&mem, 3).ok().unwrap();
        // The updated current entry is X'5120'.
        assert_eq!(mem.read_u32(0x5000).unwrap(), 0x5120);
        let e = entry(&mem, 0x5120);
        assert_eq!(e[..8], [0x04, 0x08, 0xB0, 0x00, 0x00, 0x00, 0x10, 0x04]);
        // PASN 1, new SASN 2, old SASN 1; ILC 2 and cc 2; CPU identity.
        assert_eq!(e[8..16], [0, 1, 0, 2, 0, 0, 0, 1]);
        assert_eq!((e[20], e[21]), (0xA0, 0x42));
        assert_eq!(cpu.cr[3] as u16, 2);
    }

    #[test]
    fn wraps_to_the_first_entry() {
        let (mut cpu, mem) = tracing();
        mem.write(0x5000, &0x5140u32.to_be_bytes()).unwrap();
        cpu.gpr[3] = 1;
        cpu.set_secondary_asn(&mem, 3).ok().unwrap();
        // X'5160' is not less than the last-entry control.
        assert_eq!(mem.read_u32(0x5000).unwrap(), 0x5100);
        assert_eq!(entry(&mem, 0x5100)[2], SET_SECONDARY_ASN);
    }

    #[test]
    fn pt_entry() {
        let (mut cpu, mem) = tracing();
        cpu.cr[5] = 0x8000_0000;
        cpu.gpr[1] = 0xFFFF_0001;
        cpu.gpr[2] = 0x0000_2000;
        cpu.program_transfer(&mem, 1, 2).ok().unwrap();
        let e = entry(&mem, 0x5120);
        assert_eq!(e[..8], [0x04, 0x08, 0xA0, 0x00, 0x00, 0x00, 0x20, 0x00]);
        assert_eq!(e[8..16], [0, 1, 0, 0, 0, 1, 0, 0]);
    }

    #[test]
    fn exceptions_leave_the_table_unchanged() {
        let exception = |r: Exec| match r {
            Err(Stop::Exception(e, _)) => e,
            _ => panic!("no exception"),
        };
        // Bits 29-31 of the designation.
        let (mut cpu, mem) = tracing();
        mem.write(84, &0x8000_5004u32.to_be_bytes()).unwrap();
        assert_eq!(exception(cpu.set_secondary_asn(&mem, 3)), P::Specification);
        // A new current entry not on a 32-byte boundary.
        let (mut cpu, mem) = tracing();
        mem.write(0x5000, &0x5108u32.to_be_bytes()).unwrap();
        assert_eq!(exception(cpu.set_secondary_asn(&mem, 3)), P::Specification);
        // Low-address protection for a header in locations 0-511.
        let (mut cpu, mem) = tracing();
        mem.write(84, &0x8000_0100u32.to_be_bytes()).unwrap();
        cpu.cr[0] |= 0x1000_0000;
        assert_eq!(exception(cpu.set_secondary_asn(&mem, 3)), P::Protection);
        // An ASN exception after the tests: nothing is stored.
        let (mut cpu, mem) = tracing();
        mem.write(0x1004, &0x8000_0000u32.to_be_bytes()).unwrap();
        cpu.gpr[3] = 0x40;
        assert_eq!(exception(cpu.set_secondary_asn(&mem, 3)), P::AfxTranslation);
        assert_eq!(mem.read_u32(0x5000).unwrap(), 0x5100);
    }

    /// The trace's references are implicit, at logical addresses of the
    /// trace's space (N123 (16)): the designation, the header and the
    /// CPU identity fetched in the order of the tests, then the current
    /// entry control and the entry stored.
    #[test]
    fn the_trace_references_are_compared() {
        use crate::compare::{Action, Compare, Reference, Space as At};
        let (mut cpu, mem) = tracing();
        for (reference, address) in [
            (Reference::Fetch, 0x57),
            (Reference::Any, 0x5003),
            (Reference::Fetch, 0x500B),
            (Reference::Fetch, 0x31B),
            (Reference::Store, 0x5121),
        ] {
            cpu.config
                .set_compare(Compare {
                    reference,
                    address,
                    space: At::Logical,
                    action: Action::Trace,
                    cpu: None,
                })
                .unwrap();
        }
        cpu.take_tests(&mem);
        cpu.gpr[3] = 2;
        cpu.set_secondary_asn(&mem, 3).ok().unwrap();
        let trace: Vec<_> = cpu
            .config
            .trace(None)
            .iter()
            .map(|e| (e.compare, e.referenced, e.address))
            .collect();
        let (fetch, store) = (Referenced::ImplicitFetch, Referenced::ImplicitStore);
        assert_eq!(
            trace,
            [
                (1, fetch, 0x57),
                (2, fetch, 0x5003),
                (3, fetch, 0x500B),
                (4, fetch, 0x31B),
                (2, store, 0x5003),
                (5, store, 0x5121),
            ]
        );
    }
}
