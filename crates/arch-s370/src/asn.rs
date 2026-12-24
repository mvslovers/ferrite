//! ASN translation and ASN authorization of the dual-address-space facility
//! (GA22-7000-10, "ASN Translation", pp. 3-13 to 3-17; "ASN Authorization",
//! pp. 3-17 to 3-20), and SET SECONDARY ASN and LOAD ADDRESS SPACE
//! PARAMETERS, which use them. DAS tracing is in `trace`.
//!
//! The ASN-first table and the ASN-second table are in real storage; their
//! entries are fetched without key-controlled protection. There is no
//! buffering of translation results: every instruction translates afresh.

use ferrite_mem::MainStorage;

use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, Stop, exc};
use crate::trace::SET_SECONDARY_ASN;

/// CR14 bit 12: ASN-translation control.
pub(crate) const CR14_ASN_TRANSLATION: u32 = 0x0008_0000;

/// CR1 bit 31 and ASN-second-table entry bit 95: space-switch-event
/// control.
const SPACE_SWITCH_EVENT: u32 = 0x0000_0001;

/// The fields of an ASN-second-table entry used by the instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AsnSecondEntry {
    /// Authority-table origin (a real address).
    pub(crate) ato: u32,
    /// Authorization index.
    pub(crate) ax: u16,
    /// Authority-table length, in units of 16 entries less one.
    pub(crate) atl: u16,
    /// Segment-table designation.
    pub(crate) std: u32,
    /// Linkage-table designation.
    pub(crate) ltd: u32,
}

/// Why an ASN cannot be translated: the invalid bit of the ASN-first-table
/// or the ASN-second-table entry is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    Afx,
    Asx,
}

impl Cpu {
    /// Translates an ASN (pp. 3-15 to 3-17), in the order of "Priority of
    /// ASN-Translation Exceptions" (p. 6-35). Addressing and
    /// ASN-translation-specification exceptions are returned as errors, an
    /// invalid entry as [`Unavailable`].
    pub(crate) fn translate_asn(
        &self,
        mem: &MainStorage,
        asn: u16,
    ) -> Exec<Result<AsnSecondEntry, Unavailable>> {
        // AFX = ASN bits 0-9, ASX = bits 10-15; CR14 bits 20-31 are the
        // ASN-first-table origin, with 12 zeros appended.
        let afto = (self.cr[14] & 0xFFF) << 12;
        let afte_addr = afto.wrapping_add(u32::from(asn >> 6) * 4) & ADDR_MASK;
        let afte = self.table_entry::<4>(mem, afte_addr)? as u32;
        if afte & 0x8000_0000 != 0 {
            return Ok(Err(Unavailable::Afx));
        }
        if afte & 0x7F00_000F != 0 {
            return Err(exc(P::AsnTranslationSpecification));
        }
        let aste_addr = (afte & 0x00FF_FFF0).wrapping_add(u32::from(asn & 0x3F) * 16) & ADDR_MASK;
        // The entry is 16-byte aligned: both halves are in one block.
        let first = self.table_entry::<8>(mem, aste_addr)?;
        let second = self.table_entry::<8>(mem, aste_addr + 8)?;
        let words = [
            (first >> 32) as u32,
            first as u32,
            (second >> 32) as u32,
            second as u32,
        ];
        if words[0] & 0x8000_0000 != 0 {
            return Ok(Err(Unavailable::Asx));
        }
        // Bits 1-7, 30-31, 60-63 and 97-103 must be zero; bits 90-94 of
        // the segment-table designation are not checked.
        if words[0] & 0x7F00_0003 != 0 || words[1] & 0xF != 0 || words[3] & 0x7F00_0000 != 0 {
            return Err(exc(P::AsnTranslationSpecification));
        }
        Ok(Ok(AsnSecondEntry {
            ato: words[0] & 0x00FF_FFFC,
            ax: (words[1] >> 16) as u16,
            atl: ((words[1] >> 4) & 0xFFF) as u16,
            std: words[2],
            ltd: words[3],
        }))
    }

    /// The program exception for an ASN that cannot be translated, or is
    /// not authorized: the ASN is stored at locations 146-147, with zeros
    /// at 144-145 (p. 6-18).
    pub(crate) fn asn_exception(&self, asn: u16, e: P) -> Stop {
        self.translation_exception.set(u32::from(asn));
        exc(e)
    }

    /// The exception for an unavailable ASN.
    pub(crate) fn asn_unavailable(&self, asn: u16, why: Unavailable) -> Stop {
        let e = match why {
            Unavailable::Afx => P::AfxTranslation,
            Unavailable::Asx => P::AsxTranslation,
        };
        self.asn_exception(asn, e)
    }

    /// ASN authorization (pp. 3-18 to 3-20): the primary (P) or secondary
    /// (S) authority bit of `ax` in the authority table of an address
    /// space. An index beyond the table length is not authorized; the
    /// length is tested before the entry is fetched (p. 10-43).
    pub(crate) fn authorized(
        &self,
        mem: &MainStorage,
        space: &AsnSecondEntry,
        ax: u16,
        secondary: bool,
    ) -> Exec<bool> {
        if ax >> 4 > space.atl {
            return Ok(false);
        }
        // Four entries per byte, P and S bits from the left.
        let addr = space.ato.wrapping_add(u32::from(ax >> 2)) & ADDR_MASK;
        let byte = self.table_entry::<1>(mem, addr)? as u8;
        let bit = 2 * (ax & 3) as u32 + u32::from(secondary);
        Ok(byte & (0x80 >> bit) != 0)
    }

    /// SET SECONDARY ASN (pp. 10-41 to 10-44): the ASN in R1 bits 16-31
    /// becomes the secondary ASN. To the primary ASN, the primary segment
    /// table designation becomes the secondary one; to another ASN, the
    /// ASN is translated and secondary authorization is tested with the
    /// current authorization index.
    pub(crate) fn set_secondary_asn(&mut self, mem: &MainStorage, r1: usize) -> Exec {
        if !self.psw.dat() || self.cr[14] & CR14_ASN_TRANSLATION == 0 {
            return Err(exc(P::SpecialOperation));
        }
        let trace = self.trace_plan(mem, self.operand_space())?;
        let (old_psw, old_sasn) = (self.psw, self.cr[3] as u16);
        let asn = self.gpr[r1] as u16;
        let std = if asn == self.cr[4] as u16 {
            self.cr[1]
        } else {
            let space = match self.translate_asn(mem, asn)? {
                Ok(space) => space,
                Err(why) => return Err(self.asn_unavailable(asn, why)),
            };
            let ax = (self.cr[4] >> 16) as u16;
            if !self.authorized(mem, &space, ax, true)? {
                return Err(self.asn_exception(asn, P::SecondaryAuthority));
            }
            space.std
        };
        self.cr[3] = (self.cr[3] & 0xFFFF_0000) | u32::from(asn);
        self.cr[7] = std;
        if let Some(plan) = trace {
            let pasn = self.cr[4] as u16;
            self.trace(
                mem,
                plan,
                SET_SECONDARY_ASN,
                &old_psw,
                [pasn, asn, 0, old_sasn],
                0,
            );
        }
        Ok(())
    }

    /// LOAD ADDRESS SPACE PARAMETERS (pp. 10-12 to 10-19). The doubleword
    /// at `a1` holds the new PKM, SASN, AX and PASN; bits 29-31 of `a2`
    /// force ASN translation, take the AX from the operand, and skip
    /// secondary authorization. The control registers are changed only
    /// with condition code 0.
    pub(crate) fn load_address_space_parameters(
        &mut self,
        mem: &MainStorage,
        a1: u32,
        a2: u32,
    ) -> Exec {
        if self.cr[14] & CR14_ASN_TRANSLATION == 0 {
            return Err(exc(P::SpecialOperation));
        }
        if !a1.is_multiple_of(8) {
            return Err(exc(P::Specification));
        }
        let d = self.fetch_be::<8>(mem, a1)?;
        let (pkm, sasn, ax_d, pasn) = (
            (d >> 48) as u16,
            (d >> 32) as u16,
            (d >> 16) as u16,
            d as u16,
        );
        let (force, take_ax, skip_auth) = (a2 & 4 != 0, a2 & 2 != 0, a2 & 1 != 0);
        let (old_pasn, old_sasn, old_ax) = (
            self.cr[4] as u16,
            self.cr[3] as u16,
            (self.cr[4] >> 16) as u16,
        );

        // The primary ASN, translated if forced or changed (cc 1: not
        // available; cc 3: a space-switch event is specified).
        let (pstd, ax_p, ltd) = if force || pasn != old_pasn {
            let Ok(space) = self.translate_asn(mem, pasn)? else {
                self.psw.cc = 1;
                return Ok(());
            };
            if (self.cr[1] | space.std) & SPACE_SWITCH_EVENT != 0 {
                self.psw.cc = 3;
                return Ok(());
            }
            (space.std, Some(space.ax), space.ltd)
        } else {
            (self.cr[1], None, self.cr[5])
        };
        let ax = if take_ax {
            ax_d
        } else {
            ax_p.unwrap_or(old_ax)
        };

        // The secondary ASN (cc 2: not available or not authorized).
        let sstd = if sasn == pasn {
            pstd
        } else if !force && skip_auth && sasn == old_sasn {
            self.cr[7]
        } else {
            let Ok(space) = self.translate_asn(mem, sasn)? else {
                self.psw.cc = 2;
                return Ok(());
            };
            if !skip_auth && !self.authorized(mem, &space, ax, true)? {
                self.psw.cc = 2;
                return Ok(());
            }
            space.std
        };

        self.cr[3] = (u32::from(pkm) << 16) | u32::from(sasn);
        self.cr[4] = (u32::from(ax) << 16) | u32::from(pasn);
        self.cr[1] = pstd;
        self.cr[5] = ltd;
        self.cr[7] = sstd;
        self.psw.cc = 0;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::psw::Psw;

    /// ASN tables for the unit tests: the ASN-first table at X'1000', the
    /// ASN-second table at X'2000' with ASN 1 (AX 1, STD X'00010000') and
    /// ASN 2 (AX 2, STD X'00020001', with the space-switch-event control),
    /// both with the authority table at X'3000'. Both segment tables
    /// (X'10000', X'20000') translate the first 64K to themselves (page
    /// table X'8100', 4K pages, 64K segments). The CPU is in the EC mode
    /// with DAT on, PASN 1 and AX 1.
    pub(crate) fn das() -> (Cpu, MainStorage) {
        let mem = MainStorage::new(256 * 1024);
        for table in [0x10000, 0x20000] {
            mem.write(table, &0xF000_8100u32.to_be_bytes()).unwrap();
        }
        let pages: Vec<u8> = (0..16u16).flat_map(|p| (p << 4).to_be_bytes()).collect();
        mem.write(0x8100, &pages).unwrap();
        mem.write(0x1000, &0x0000_2000u32.to_be_bytes()).unwrap();
        for (asn, ax, std) in [(1u32, 1u32, 0x0001_0000u32), (2, 2, 0x0002_0001)] {
            let entry = [0x0000_3000, ax << 16, std, 0x8000_4000];
            let bytes: Vec<u8> = entry.iter().flat_map(|w: &u32| w.to_be_bytes()).collect();
            mem.write(0x2000 + 16 * u64::from(asn), &bytes).unwrap();
        }
        // AX 0: P; AX 1: P and S; AX 2: S; AX 3: none.
        mem.write(0x3000, &[0b1011_0100]).unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[0] = 0x0080_0000;
        cpu.cr[1] = 0x0001_0000;
        cpu.cr[3] = 0x8000_0001;
        cpu.cr[4] = 0x0001_0001;
        cpu.cr[14] = CR14_ASN_TRANSLATION | 0x001;
        (cpu, mem)
    }

    #[test]
    fn authority_table_bits() {
        let (cpu, mem) = das();
        let Ok(space) = cpu.translate_asn(&mem, 1).ok().unwrap() else {
            panic!("ASN 1 not translated");
        };
        let bits: Vec<(bool, bool)> = (0..4)
            .map(|ax| {
                (
                    cpu.authorized(&mem, &space, ax, false).ok().unwrap(),
                    cpu.authorized(&mem, &space, ax, true).ok().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            bits,
            [(true, false), (true, true), (false, true), (false, false)]
        );
        // Beyond the table length (16 entries): not authorized.
        assert!(!cpu.authorized(&mem, &space, 16, false).ok().unwrap());
    }

    #[test]
    fn lasp_with_a_space_switch_event_sets_cc_3() {
        let (mut cpu, mem) = das();
        cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        // PKM X'8000', SASN 1, AX 1, PASN 2: the ASN-second-table entry of
        // ASN 2 specifies the event.
        mem.write(0x500, &[0x80, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x02])
            .unwrap();
        let before = cpu.cr;
        cpu.load_address_space_parameters(&mem, 0x500, 0)
            .ok()
            .unwrap();
        assert_eq!((cpu.psw.cc, cpu.cr), (3, before));
        // Forced translation of PASN 1 with the control on in CR1.
        mem.write(0x508, &[0x80, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01])
            .unwrap();
        cpu.cr[1] |= 1;
        cpu.load_address_space_parameters(&mem, 0x508, 4)
            .ok()
            .unwrap();
        assert_eq!(cpu.psw.cc, 3);
        cpu.cr[1] &= !1;
        cpu.load_address_space_parameters(&mem, 0x508, 4)
            .ok()
            .unwrap();
        assert_eq!((cpu.psw.cc, cpu.cr[5]), (0, 0x8000_4000));
    }
}
