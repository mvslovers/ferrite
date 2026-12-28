//! The registers that an instruction uses, by a rule (D263): for the
//! display of an instruction step, which shows them beside those that the
//! instruction changed.
//!
//! The rule:
//!
//! - the register fields of the instruction's format, but not a field
//!   that is a mask, or that the instruction ignores;
//! - the base and the index registers, except number 0, which means none
//!   (GA22-7000-10 p. 5-5), as R2 of a branch and
//!   R1 of EXECUTE;
//! - the whole range of LOAD and STORE MULTIPLE and of LOAD and STORE
//!   CONTROL, which wraps from 15 to 0;
//! - both registers of a pair, general or floating-point;
//! - the registers that an instruction uses without naming them, by
//!   [`implied`].
//!
//! It does not know what DIAGNOSE, the instructions of the assists (X'E5'
//! and X'E6') and X'75' use beside their fields, the parameter of the one
//! order of SIGNAL PROCESSOR that has one (ESA/390's, X'11'), nor the
//! control registers that take part in an address or an authorization.

use crate::{Format, Insn};

/// Registers by number, the register n as the bit of value 2 to the n.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegistersUsed {
    /// The general registers.
    pub gpr: u16,
    /// The control registers.
    pub cr: u16,
    /// The floating-point registers.
    pub fpr: u16,
}

/// The register `r`.
const fn one(r: u8) -> u16 {
    1 << (r & 15)
}

/// The register `r`, none for number 0.
const fn unless_zero(r: u8) -> u16 {
    one(r) & !1
}

/// The even-odd pair of general registers of which `r` is one.
const fn pair(r: u8) -> u16 {
    one(r & !1) | one(r | 1)
}

/// The pair of floating-point registers of an extended operand of which
/// `r` is one: 0 and 2, 4 and 6, and so on.
const fn extended(r: u8) -> u16 {
    one(r & !2) | one(r | 2)
}

/// The registers from `first` to `last`, wrapping from 15 to 0.
const fn range(first: u8, last: u8) -> u16 {
    let count = (last.wrapping_sub(first) & 15) + 1;
    let ones = if count == 16 {
        u16::MAX
    } else {
        (1 << count) - 1
    };
    ones.rotate_left((first & 15) as u32)
}

/// The general registers that the instruction uses without a field for
/// them.
fn implied(insn: &Insn) -> u16 {
    match insn.mnemonic {
        // GA22-7000-10, pp. 8-9 (EDMK), 7-40 (TRT), 10-8 (IPK), 10-26 (PC)
        // and 10-51 (TB); TRTR is as TRT, SA22-7832-12, p. 7-415.
        "EDMK" => one(1),
        "TRT" | "TRTR" => one(1) | one(2),
        "IPK" => one(2),
        "PC" => one(3) | one(4) | one(14),
        "TB" => one(0),
        // The sort instructions, SA22-7201-08, pp. 7-36 and 7-141.
        "CFC" => range(1, 3),
        "UPT" => range(0, 5),
        // The strings': the ending or the test character in register 0,
        // the padding byte or the table in register 1. SA22-7832-12,
        // pp. 7-301 (MVST), 7-165 (CLST), 7-372 (SRST), 7-374 (SRSTU),
        // 7-415 (TRE) and 7-410 (TRTE, TRTRE).
        "MVST" | "CLST" | "SRST" | "SRSTU" | "TRE" => one(0),
        "TRTE" | "TRTRE" => one(1),
        // The function code or the options in register 0, the parameter
        // block, the list or the table in register 1. SA22-7201-08,
        // pp. 7-51 (CUSE), 7-134 (TRTT to TROO), 7-26 (KM, KMC), 7-61
        // (KMAC) and 7-55 (KIMD, KLMD); SA22-7208-01, 1.2.1 (CMPSC);
        // SA22-7832-12, pp. 7-145 (CSST), 7-91 (KMF), 7-119 (KMO), 7-106
        // (KMCTR), 7-316 (PCC), 10-75 (PCKMO) and 7-352 (PRNO).
        "CUSE" | "TRTT" | "TRTO" | "TROT" | "TROO" | "CMPSC" | "CSST" | "KM" | "KMC" | "KMF"
        | "KMO" | "KMCTR" | "KMAC" | "KIMD" | "KLMD" | "PCC" | "PCKMO" | "PRNO" => one(0) | one(1),
        _ => 0,
    }
}

/// The registers that the instruction `bytes`, whose entry is `insn`,
/// uses, by the rule at the head of this module. `bytes` has the whole
/// instruction; none are used of a shorter one.
pub fn registers_used(insn: &Insn, bytes: &[u8]) -> RegistersUsed {
    let mut b = [0u8; 6];
    let len = crate::length(bytes.first().copied().unwrap_or(0));
    let Some(whole) = bytes.get(..len) else {
        return RegistersUsed::default();
    };
    b[..len].copy_from_slice(whole);
    let hi = |k: usize| b[k] >> 4;
    let lo = |k: usize| b[k] & 0xF;
    let base = unless_zero(hi(2));
    let index = unless_zero(lo(1));
    let m = insn.mnemonic;
    let mut used = RegistersUsed {
        gpr: implied(insn),
        ..RegistersUsed::default()
    };
    match insn.format {
        Format::Rr => rr(m, b[0], hi(1), lo(1), &mut used),
        Format::Rx => {
            used.gpr |= base | index;
            match (m, b[0]) {
                // A mask.
                ("BC", _) => {}
                ("EX", _) => used.gpr |= unless_zero(hi(1)),
                ("M" | "D", _) => used.gpr |= pair(hi(1)),
                ("MXD", _) => used.fpr |= extended(hi(1)),
                ("MS" | "TCPIP", _) => used.gpr |= one(hi(1)),
                (_, 0x60..=0x7F) => used.fpr |= one(hi(1)),
                _ => used.gpr |= one(hi(1)),
            }
        }
        Format::Rs => {
            used.gpr |= base;
            match m {
                "LM" | "STM" => used.gpr |= range(hi(1), lo(1)),
                "LCTL" | "STCTL" => used.cr |= range(hi(1), lo(1)),
                // The second field a mask, or ignored.
                "CLM" | "ICM" | "STCM" | "SLA" | "SLL" | "SRA" | "SRL" => used.gpr |= one(hi(1)),
                "SLDA" | "SLDL" | "SRDA" | "SRDL" => used.gpr |= pair(hi(1)),
                // The increment, and the comparand in the odd register.
                "BXH" | "BXLE" => used.gpr |= one(hi(1)) | one(lo(1)) | one(lo(1) | 1),
                "CDS" | "MVCLE" | "CLCLE" => used.gpr |= pair(hi(1)) | pair(lo(1)),
                _ => used.gpr |= one(hi(1)) | one(lo(1)),
            }
        }
        // PURGE TLB and INSERT PSW KEY ignore their address.
        Format::S if matches!(m, "PTLB" | "IPK") => {}
        Format::S | Format::Si | Format::Sil | Format::Siy | Format::Rsl => used.gpr |= base,
        Format::Rre => rre(m, b[0], hi(3), lo(3), &mut used),
        Format::E => {}
        // The field a mask.
        Format::Ri | Format::Ril if matches!(m, "BRC" | "BRCL" | "PFDRL") => {}
        Format::Ril if m == "EXRL" => used.gpr |= unless_zero(hi(1)),
        Format::Ri | Format::Ril | Format::RieA | Format::RieC => used.gpr |= one(hi(1)),
        Format::Rsi => used.gpr |= one(hi(1)) | one(lo(1)) | one(lo(1) | 1),
        Format::Rxy => {
            used.gpr |= base | index;
            match m {
                "PFD" => {}
                "ML" | "DL" | "MFY" => used.gpr |= pair(hi(1)),
                _ => used.gpr |= one(hi(1)),
            }
        }
        Format::Rsy => {
            used.gpr |= base;
            used.gpr |= match m {
                "MVCLU" | "CLCLU" => pair(hi(1)) | pair(lo(1)),
                _ => one(hi(1)) | one(lo(1)),
            };
        }
        Format::RsyB | Format::Ris => used.gpr |= base | one(hi(1)),
        Format::Rrs => used.gpr |= base | one(hi(1)) | one(lo(1)),
        Format::RieB | Format::RieD => used.gpr |= one(hi(1)) | one(lo(1)),
        Format::Rrf => {
            used.gpr |= match m {
                "CU14" | "CU24" => pair(hi(3)) | pair(lo(3)),
                "TRTE" | "TRTRE" => pair(hi(3)) | one(lo(3)),
                _ => one(hi(3)) | one(lo(3)),
            };
        }
        Format::RrfA => used.gpr |= one(hi(3)) | one(lo(3)) | one(hi(2)),
        Format::RrfB if m == "KMCTR" => {
            used.gpr |= one(hi(3)) | pair(lo(3)) | one(hi(2));
        }
        Format::RrfB | Format::RrfB4 => used.fpr |= one(hi(3)) | one(lo(3)) | one(hi(2)),
        Format::RrfE => match m {
            "FIEBR" | "FIDBR" => used.fpr |= one(hi(3)) | one(lo(3)),
            "FIXBR" => used.fpr |= extended(hi(3)) | extended(lo(3)),
            // From fixed.
            "CXLFBR" => (used.gpr, used.fpr) = (one(lo(3)), extended(hi(3))),
            "CELFBR" | "CDLFBR" => (used.gpr, used.fpr) = (one(lo(3)), one(hi(3))),
            // To fixed.
            "CFXR" | "CFXBR" | "CLFXBR" => {
                (used.gpr, used.fpr) = (one(hi(3)), extended(lo(3)));
            }
            _ => (used.gpr, used.fpr) = (one(hi(3)), one(lo(3))),
        },
        Format::Rrd => {
            used.fpr |= one(hi(3)) | one(lo(3));
            used.fpr |= match m {
                "MAYR" | "MYR" => extended(hi(2)),
                _ => one(hi(2)),
            };
        }
        Format::Rxf => {
            used.gpr |= base | index;
            used.fpr |= one(hi(1));
            used.fpr |= match m {
                "MAY" | "MY" => extended(hi(4)),
                _ => one(hi(4)),
            };
        }
        Format::Rxe => {
            used.gpr |= base | index;
            used.fpr |= match m {
                "LXD" | "LXE" | "LXDB" | "LXEB" | "MXDB" | "TCXB" => extended(hi(1)),
                _ => one(hi(1)),
            };
        }
        Format::Sse | Format::SsL | Format::SsL2 | Format::SsL1L2 | Format::SsL1I3 => {
            used.gpr |= base | unless_zero(hi(4));
        }
        Format::Ssf | Format::SsfR3Last => {
            used.gpr |= base | unless_zero(hi(4));
            used.gpr |= if m == "LPD" { pair(hi(1)) } else { one(hi(1)) };
        }
        Format::SsR1R3 => used.gpr |= base | unless_zero(hi(4)) | one(hi(1)) | one(lo(1)),
        // DIAGNOSE: the fields that VM gives its two registers.
        Format::Unknown => used.gpr |= one(hi(1)) | one(lo(1)),
    }
    used
}

/// The registers of the RR format.
fn rr(m: &str, op: u8, r1: u8, r2: u8, used: &mut RegistersUsed) {
    match (m, op) {
        // No register field.
        ("SVC", _) => {}
        ("SPM", _) => used.gpr |= one(r1),
        // R1 a mask; R2 zero means no branch.
        ("BCR", _) => used.gpr |= unless_zero(r2),
        ("BALR" | "BASR" | "BASSM" | "BCTR", _) => used.gpr |= one(r1) | unless_zero(r2),
        ("BSM", _) => used.gpr |= unless_zero(r1) | unless_zero(r2),
        ("MVCL" | "CLCL", _) => used.gpr |= pair(r1) | pair(r2),
        ("MR" | "DR", _) => used.gpr |= pair(r1) | one(r2),
        ("AXR" | "SXR" | "MXR", _) => used.fpr |= extended(r1) | extended(r2),
        ("MXDR", _) => used.fpr |= extended(r1) | one(r2),
        ("LRDR", _) => used.fpr |= one(r1) | extended(r2),
        (_, 0x20..=0x3F) => used.fpr |= one(r1) | one(r2),
        _ => used.gpr |= one(r1) | one(r2),
    }
}

/// The registers of the RRE format.
fn rre(m: &str, op: u8, r1: u8, r2: u8, used: &mut RegistersUsed) {
    match m {
        // The second field, or both, ignored.
        "PCC" | "PCKMO" => {}
        "IPM" | "IAC" | "EPAR" | "ESAR" | "SSAR" | "EFPC" | "SFPC" | "SFASR" => {
            used.gpr |= one(r1);
        }
        "TB" => used.gpr |= one(r2),
        "EPSW" => used.gpr |= one(r1) | unless_zero(r2),
        "MLR" | "DLR" => used.gpr |= pair(r1) | one(r2),
        "CKSM" => used.gpr |= one(r1) | pair(r2),
        "TRE" | "TRTT" | "TRTO" | "TROT" | "TROO" => used.gpr |= pair(r1) | one(r2),
        "CUSE" | "CUUTF" | "CUTFU" | "CU41" | "CU42" | "CMPSC" | "PRNO" => {
            used.gpr |= pair(r1) | pair(r2);
        }
        "KM" | "KMC" | "KMF" | "KMO" => used.gpr |= one(r1) | pair(r2),
        "KMAC" | "KIMD" | "KLMD" => used.gpr |= pair(r2),
        // Floating point from fixed.
        "CXFR" | "CXFBR" => (used.gpr, used.fpr) = (one(r2), extended(r1)),
        "CEFR" | "CDFR" | "CEFBR" | "CDFBR" => (used.gpr, used.fpr) = (one(r2), one(r1)),
        // Extended operands: both, the first, the second.
        "DXR" | "LPXR" | "LNXR" | "LTXR" | "LCXR" | "FIXR" | "CXR" | "SQXR" | "LPXBR" | "LNXBR"
        | "LTXBR" | "LCXBR" | "KXBR" | "CXBR" | "LDXBR" | "LEXBR" | "AXBR" | "SXBR" | "DXBR"
        | "MXBR" | "SQXBR" => used.fpr |= extended(r1) | extended(r2),
        "LXDR" | "LXER" | "LXDBR" | "LXEBR" | "MXDBR" => used.fpr |= extended(r1) | one(r2),
        "LEXR" => used.fpr |= one(r1) | extended(r2),
        "SQDR" | "SQER" => used.fpr |= one(r1) | one(r2),
        _ if op == 0xB3 => used.fpr |= one(r1) | one(r2),
        _ => used.gpr |= one(r1) | one(r2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::S370_TABLES;

    fn used(bytes: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut b = [0u8; 6];
        b[..bytes.len()].copy_from_slice(bytes);
        let insn = S370_TABLES
            .lookup(b[0], S370_TABLES.second_byte(&b))
            .unwrap();
        let u = registers_used(insn, bytes);
        let list = |m: u16| (0..16).filter(|r| m & one(*r) != 0).collect();
        (list(u.gpr), list(u.cr), list(u.fpr))
    }

    fn gprs(bytes: &[u8]) -> Vec<u8> {
        let (gpr, cr, fpr) = used(bytes);
        assert!(cr.is_empty() && fpr.is_empty(), "{bytes:02X?}");
        gpr
    }

    #[test]
    fn the_fields_of_each_format() {
        // L 2,16(0,12); L 2,16(3,12); L 0,16(0,0).
        assert_eq!(gprs(&[0x58, 0x20, 0xC0, 0x10]), [2, 12]);
        assert_eq!(gprs(&[0x58, 0x23, 0xC0, 0x10]), [2, 3, 12]);
        assert_eq!(gprs(&[0x58, 0x00, 0x00, 0x10]), [0]);
        // AR 1,2; AR 0,0 uses register 0.
        assert_eq!(gprs(&[0x1A, 0x12]), [1, 2]);
        assert_eq!(gprs(&[0x1A, 0x00]), [0]);
        // MVI 0(5),1; SSM 0(6); MVC 0(1,7),0(8); MVCK 0(1,2),0(3),4.
        assert_eq!(gprs(&[0x92, 0x01, 0x50, 0x00]), [5]);
        assert_eq!(gprs(&[0x80, 0x00, 0x60, 0x00]), [6]);
        assert_eq!(gprs(&[0xD2, 0x00, 0x70, 0x00, 0x80, 0x00]), [7, 8]);
        assert_eq!(gprs(&[0xD9, 0x14, 0x20, 0x00, 0x30, 0x00]), [1, 2, 3, 4]);
        // SVC 18.
        assert_eq!(gprs(&[0x0A, 0x12]), []);
    }

    /// A mask is no register, and number 0 of a branch or of EXECUTE none.
    #[test]
    fn masks_and_register_zero() {
        assert_eq!(gprs(&[0x47, 0xF0, 0xB0, 0x00]), [11]);
        assert_eq!(gprs(&[0x07, 0xFE]), [14]);
        assert_eq!(gprs(&[0x07, 0x00]), []);
        assert_eq!(gprs(&[0x05, 0xC0]), [12]);
        assert_eq!(gprs(&[0x44, 0x00, 0xB0, 0x00]), [11]);
        assert_eq!(gprs(&[0x44, 0x30, 0xB0, 0x00]), [3, 11]);
        // ICM 1,7,0(2).
        assert_eq!(gprs(&[0xBF, 0x17, 0x20, 0x00]), [1, 2]);
    }

    #[test]
    fn ranges_wrap() {
        // LM 14,1,12(13); STM 0,15,0(13); LM 3,3,0(0).
        assert_eq!(gprs(&[0x98, 0xE1, 0xD0, 0x0C]), [0, 1, 13, 14, 15]);
        assert_eq!(
            gprs(&[0x90, 0x0F, 0xD0, 0x00]),
            (0..16).collect::<Vec<u8>>()
        );
        assert_eq!(gprs(&[0x98, 0x33, 0x00, 0x00]), [3]);
        // LCTL 15,1,0(2).
        assert_eq!(
            used(&[0xB7, 0xF1, 0x20, 0x00]),
            (vec![2], vec![0, 1, 15], vec![])
        );
    }

    #[test]
    fn pairs_and_implied_registers() {
        // MVCL 2,4; DR 6,1; SLDL 8,4; BXLE 1,4,0(3); BXLE 1,5,0(3).
        assert_eq!(gprs(&[0x0E, 0x24]), [2, 3, 4, 5]);
        assert_eq!(gprs(&[0x1D, 0x61]), [1, 6, 7]);
        assert_eq!(gprs(&[0x8D, 0x80, 0x00, 0x04]), [8, 9]);
        assert_eq!(gprs(&[0x87, 0x14, 0x30, 0x00]), [1, 3, 4, 5]);
        assert_eq!(gprs(&[0x87, 0x15, 0x30, 0x00]), [1, 3, 5]);
        // TRT 0(1,5),0(6); IPK.
        assert_eq!(gprs(&[0xDD, 0x00, 0x50, 0x00, 0x60, 0x00]), [1, 2, 5, 6]);
        assert_eq!(gprs(&[0xB2, 0x0B, 0x00, 0x00]), [2]);
    }

    #[test]
    fn floating_point_registers() {
        // LD 2,0(3,4); ADR 0,6; AXR 0,4; MXDR 4,2.
        assert_eq!(
            used(&[0x68, 0x23, 0x40, 0x00]),
            (vec![3, 4], vec![], vec![2])
        );
        assert_eq!(used(&[0x2A, 0x06]), (vec![], vec![], vec![0, 6]));
        assert_eq!(used(&[0x36, 0x04]), (vec![], vec![], vec![0, 2, 4, 6]));
        assert_eq!(used(&[0x27, 0x42]), (vec![], vec![], vec![2, 4, 6]));
        // CEFR 2,5: from a general register.
        assert_eq!(used(&[0xB3, 0xB4, 0x00, 0x25]), (vec![5], vec![], vec![2]));
    }

    /// Every mnemonic that the rule names is in the catalogue: a name
    /// written wrong would leave its instruction to the format's rule.
    #[test]
    fn every_name_is_an_instruction_s() {
        let source = include_str!("registers.rs");
        let rule = source.split("#[cfg(test)]").next().unwrap();
        let mut names = 0;
        for line in rule.lines().filter(|l| !l.trim_start().starts_with("//")) {
            for name in line.split('"').skip(1).step_by(2) {
                assert!(S370_TABLES.by_mnemonic(name).is_some(), "{name}");
                names += 1;
            }
        }
        assert!(names > 100, "{names}");
    }
}
