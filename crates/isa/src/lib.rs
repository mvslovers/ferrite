//! The instruction catalogue: one machine-readable entry per instruction,
//! from which the decoder tables and the disassembler are generated, and
//! the facility catalogue, from which a configuration's facilities are
//! set (D56).
//!
//! The catalogue files in `catalog/` are compiled into static tables at
//! build time (`build.rs`); there are no run-time dependencies. The S/370
//! catalogue is taken from GA22-7000-10, Appendix B and C.

use std::fmt::Write as _;

pub use ferrite_arch::FacilitySet;

mod registers;

pub use registers::{RegistersUsed, registers_used};

/// Instruction formats (GA22-7000-10, "Instruction Formats", pp. 5-4 to
/// 5-6). SS-format instructions are split by their operand fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Register and register.
    Rr,
    /// Register and indexed storage.
    Rx,
    /// Register and storage.
    Rs,
    /// Storage and immediate operand.
    Si,
    /// Implied operand and storage (one- or two-byte opcode).
    S,
    /// Register and register, extended (two-byte opcode).
    Rre,
    /// The operation code alone, of two bytes (370-XA and later).
    E,
    /// Register and immediate operand of 16 bits; the operation code is
    /// the first byte and bits 12-15 (ESA/390).
    Ri,
    /// Two registers and a relative immediate operand of 16 bits
    /// (ESA/390).
    Rsi,
    /// Register and immediate operand of 32 bits; the operation code is
    /// the first byte and bits 12-15 (ESA/390 with z/Architecture's
    /// instructions).
    Ril,
    /// Register and indexed storage with a displacement of 20 bits, its
    /// high part in bits 32-39; the operation code is the first and the
    /// sixth byte (z/Architecture; ESA/390's RXE, where bits 32-39 are
    /// not assigned).
    Rxy,
    /// Two registers and storage with a displacement of 20 bits, as
    /// [`Format::Rxy`] (z/Architecture; ESA/390's RSE).
    Rsy,
    /// A register, a mask in bits 12-15 and storage with a displacement
    /// of 20 bits (z/Architecture's RSY-b: LOAD ON CONDITION).
    RsyB,
    /// Storage with a length in bits 8-11; the operation code is the
    /// first and the sixth byte, bits 12-15 and 32-39 are not assigned
    /// (ESA/390's TEST DECIMAL).
    Rsl,
    /// Two registers, a mask in bits 32-35 and a branch address of base
    /// and displacement; the operation code is the first and the sixth
    /// byte (z/Architecture's RRS: COMPARE AND BRANCH).
    Rrs,
    /// Register, a mask in bits 12-15, a branch address of base and
    /// displacement and an immediate operand of eight bits in the fifth
    /// byte; the operation code as [`Format::Rrs`] (RIS).
    Ris,
    /// Register, an immediate operand of 16 bits and a mask in bits
    /// 32-35 (z/Architecture's RIE-a: COMPARE IMMEDIATE AND TRAP).
    RieA,
    /// Two registers, a relative address of 16 bits and a mask in bits
    /// 32-35 (RIE-b: COMPARE AND BRANCH RELATIVE).
    RieB,
    /// Register, a mask in bits 12-15, a relative address of 16 bits and
    /// an immediate operand of eight bits in the fifth byte (RIE-c).
    RieC,
    /// Two registers and an immediate operand of 16 bits; bits 32-39
    /// are not assigned (RIE-d: ADD IMMEDIATE with a result register
    /// of its own).
    RieD,
    /// Two registers in the fourth byte and a mask in bits 16-19;
    /// two-byte opcode (z/Architecture's RRF-c: COMPARE AND TRAP).
    Rrf,
    /// Three registers: R3 in bits 16-19, R1 and R2 in the fourth
    /// byte; bits 20-23 are not assigned; two-byte opcode
    /// (z/Architecture's RRF-a: the distinct-operands facility).
    RrfA,
    /// Three registers as [`Format::RrfA`], written R1,R3,R2
    /// (z/Architecture's RRF-b: COPY SIGN).
    RrfB,
    /// Two registers in the fourth byte and a modifier in bits 16-19,
    /// written between them, R1,M3,R2; bits 20-23 are not assigned;
    /// two-byte opcode (z/Architecture's RRF-e: CONVERT TO FIXED).
    RrfE,
    /// Three registers and a modifier: R3 in bits 16-19, M4 in bits
    /// 20-23, R1 and R2 in the fourth byte, written R1,R3,R2,M4;
    /// two-byte opcode (z/Architecture's RRF-b with its modifier:
    /// DIVIDE TO INTEGER).
    RrfB4,
    /// Three registers: R1 in bits 16-19, R3 and R2 in the fourth byte;
    /// bits 20-23 are not assigned; two-byte opcode (z/Architecture's
    /// RRD, which SA22-7201-08 calls RRF: MULTIPLY AND ADD).
    Rrd,
    /// Register R3 in bits 8-11, storage of index, base and
    /// displacement as [`Format::Rx`], register R1 in bits 32-35; bits
    /// 36-39 are not assigned; the operation code is the first and the
    /// sixth byte (RXF: MULTIPLY AND ADD).
    Rxf,
    /// A register and storage of index, base and displacement as
    /// [`Format::Rx`], in six bytes: bits 32-39 are not assigned, and
    /// the operation code is the first and the sixth byte (RXE: LOAD
    /// LENGTHENED).
    Rxe,
    /// Storage and an immediate operand of 16 bits; two-byte opcode
    /// (z/Architecture's SIL).
    Sil,
    /// Storage with a displacement of 20 bits as [`Format::Rxy`], and an
    /// immediate operand of eight bits in the second byte; the operation
    /// code is the first and the sixth byte (SIY).
    Siy,
    /// Storage and storage, extended (two-byte opcode).
    Sse,
    /// A register and two storage operands; the operation code is the
    /// first byte and bits 12-15 (z/Architecture's SSF: LOAD PAIR
    /// DISJOINT).
    Ssf,
    /// SSF with the register as the last operand in the assembler's
    /// order (COMPARE AND SWAP AND STORE).
    SsfR3Last,
    /// Storage and storage with one length field.
    SsL,
    /// Storage and storage with one length field, the second operand's
    /// (ESA/390's PKA and PKU).
    SsL2,
    /// Storage and storage with two length fields.
    SsL1L2,
    /// Storage and storage with a length and an immediate field (SRP).
    SsL1I3,
    /// Storage and storage with two register fields (MVCK, MVCP, MVCS).
    SsR1R3,
    /// Not given by the architecture (DIAGNOSE).
    Unknown,
}

/// How an instruction sets the condition code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cc {
    /// Meaning of condition codes 0 to 3 ("--" = cannot occur).
    Set([&'static str; 4]),
    /// The condition code is not changed.
    Unchanged,
    /// The condition code is loaded from an operand (LPSW, SPM).
    Loaded,
    /// Model-dependent (DIAGNOSE).
    ModelDependent,
}

/// One catalogue entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    /// Assembler mnemonic ("" where the architecture gives none).
    pub mnemonic: &'static str,
    /// Instruction name.
    pub name: &'static str,
    /// Opcode: one byte, or two bytes for `opcode_bytes == 2`.
    pub opcode: u16,
    /// Length of the opcode in bytes.
    pub opcode_bytes: u8,
    /// The second byte holds the operation code in its bits 4-7 only
    /// (instruction bits 12-15); bits 8-11 are a register field, zero in
    /// `opcode` (the RI format).
    pub extension: bool,
    /// Instruction format.
    pub format: Format,
    /// Privileged instruction.
    pub privileged: bool,
    /// Semiprivileged instruction.
    pub semiprivileged: bool,
    /// Condition-code setting.
    pub cc: Cc,
    /// Program exceptions other than access exceptions.
    pub exceptions: &'static [&'static str],
    /// Operand alignment requirement ("" for none).
    pub alignment: &'static str,
    /// Interruptible instruction.
    pub interruptible: bool,
    /// The facility the instruction belongs to (`base` for the
    /// instructions that every System/370 has).
    pub facility: &'static Facility,
    /// Page of the instruction description in the Principles of Operation.
    pub page: &'static str,
    /// How completely Ferrite implements the instruction.
    pub implementation: Implementation,
    /// What of the instruction Ferrite does not do as its manual says, by
    /// decision ("" for a complete one).
    pub limits: &'static str,
}

/// How completely Ferrite implements an instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Implementation {
    /// As its manual describes it.
    Complete,
    /// On a simplified path that its manual allows a model, by decision;
    /// [`Insn::limits`] says which.
    Simplified,
}

/// Whether a machine of Ferrite has a facility (D56).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FacilityState {
    /// Installed, unless the configuration removes it, which only a
    /// [`Facility::removable`] one allows.
    Standard,
    /// Installed only when the configuration names it; no model installs
    /// it by default.
    Optional,
    /// Not modelled: it cannot be installed.
    Absent,
}

/// One entry of a facility catalogue (`catalog/s370-facilities.toml`).
#[derive(Debug, PartialEq, Eq)]
pub struct Facility {
    /// Its index in the catalogue and in a [`FacilitySet`].
    pub index: u8,
    /// Its name in the instruction catalogue and in `facilities` of
    /// `cpc.toml`.
    pub id: &'static str,
    /// Its name in short, as docs/reference/facilities.md has it.
    pub name: &'static str,
    /// Whether Ferrite has it.
    pub state: FacilityState,
    /// The configuration may remove it: Ferrite models a machine without it.
    pub removable: bool,
    /// The processor models, by their number, that all had the facility:
    /// for them the configuration may not remove it.
    pub fixed_on: &'static [&'static str],
    /// The facilities it needs installed.
    pub requires: &'static [&'static str],
    /// The facilities it stands for: installing it installs those of
    /// them that are modelled, and the others are reported
    /// ([`Installed::missing`]). Hercules' one switch for its S/370
    /// instruction extension is such a name.
    pub members: &'static [&'static str],
    /// The facilities it cannot be installed with: they take the same
    /// operation codes.
    pub excludes: &'static [&'static str],
    /// What of the facility Ferrite does not do as its manual says, by
    /// decision ("" when nothing).
    pub limits: &'static str,
}

/// The facilities of a configuration ([`facilities`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The facilities installed.
    pub set: FacilitySet,
    /// The optional facilities installed because an installed one
    /// requires them, in the order installed: the one installed with, and
    /// the one that requires it.
    pub with: Vec<(&'static str, &'static str)>,
    /// The members of an installed facility that are not modelled yet,
    /// each with the facility it is a member of.
    pub missing: Vec<(&'static str, &'static str)>,
}

/// The facilities of a configuration: the standard facilities of
/// `catalogue`, changed by `changes`, the list `facilities` of `cpc.toml`
/// (D56). An id installs an optional facility (a standard one is installed
/// anyway); `-id` removes a standard facility that is removable. An
/// optional facility that an installed one requires is installed with it
/// ([`Installed::with`]). A facility with members installs those that are
/// modelled and reports the others ([`Installed::missing`]). An unknown
/// id, an absent facility, a removal that the catalogue does not allow, a
/// facility that requires one removed or not modelled, and two facilities
/// that exclude each other are errors.
///
/// `model` is the configuration's processor model, as `cpc.toml` has it
/// (`3033`), or empty: it installs and removes nothing, but a facility
/// that every machine of the model had ([`Facility::fixed_on`]) cannot be
/// removed.
pub fn facilities(
    catalogue: &[&Facility],
    model: &str,
    changes: &[String],
) -> Result<Installed, String> {
    let find = |id: &str| {
        catalogue
            .iter()
            .copied()
            .find(|f| f.id == id)
            .ok_or_else(|| {
                let known: Vec<&str> = catalogue.iter().map(|f| f.id).collect();
                format!("facility {id:?} is not known (known: {})", known.join(", "))
            })
    };
    let mut set = standard_facilities(catalogue);
    for change in changes {
        if let Some(id) = change.strip_prefix('-') {
            let f = find(id)?;
            if let Some(number) = fixed_model(f, model) {
                return Err(format!(
                    "facility {id:?} cannot be removed from a {number}, which has it as standard"
                ));
            }
            match f.state {
                FacilityState::Standard if f.removable => set.remove(f.index),
                FacilityState::Standard => {
                    return Err(format!(
                        "facility {id:?} cannot be removed: Ferrite does not model a machine without it"
                    ));
                }
                FacilityState::Optional | FacilityState::Absent => {
                    return Err(format!(
                        "facility {id:?} is not a standard facility, so it cannot be removed"
                    ));
                }
            }
        } else {
            let f = find(change)?;
            match f.state {
                FacilityState::Standard => {}
                FacilityState::Optional => set.insert(f.index),
                FacilityState::Absent => {
                    return Err(format!("facility {change:?} is not modelled yet"));
                }
            }
        }
    }
    // The requirements and the members, until none is missing: each one
    // added may require more.
    let mut with = Vec::new();
    let mut missing = Vec::new();
    loop {
        let mut added = false;
        for f in catalogue {
            if !set.contains(f.index) {
                continue;
            }
            for &m in f.members {
                let member = find(m)?;
                match member.state {
                    FacilityState::Optional if !set.contains(member.index) => {
                        set.insert(member.index);
                        with.push((member.id, f.id));
                        added = true;
                    }
                    FacilityState::Absent if !missing.contains(&(member.id, f.id)) => {
                        missing.push((member.id, f.id));
                    }
                    _ => {}
                }
            }
            for &r in f.requires {
                let needed = find(r)?;
                if set.contains(needed.index) {
                    continue;
                }
                match needed.state {
                    FacilityState::Optional => {
                        set.insert(needed.index);
                        with.push((needed.id, f.id));
                        added = true;
                    }
                    FacilityState::Standard => {
                        return Err(format!(
                            "facility {:?} requires {r:?}, which the configuration removes",
                            f.id
                        ));
                    }
                    FacilityState::Absent => {
                        return Err(format!(
                            "facility {:?} requires {r:?}, which is not modelled yet",
                            f.id
                        ));
                    }
                }
            }
        }
        if !added {
            break;
        }
    }
    for f in catalogue {
        for &x in f.excludes {
            if set.contains(f.index) && set.contains(find(x)?.index) {
                return Err(format!(
                    "facility {:?} cannot be installed together with {x:?}: they take the same operation codes",
                    f.id
                ));
            }
        }
    }
    Ok(Installed { set, with, missing })
}

/// The number in the processor model `model` that is one of `f`'s
/// [`Facility::fixed_on`]: `4381` of `4381`, `4381-13` and `S/370 4381`.
fn fixed_model<'a>(f: &Facility, model: &'a str) -> Option<&'a str> {
    model
        .split(|c: char| !c.is_ascii_digit())
        .find(|n| f.fixed_on.contains(n))
}

/// The standard facilities of `catalogue`.
pub fn standard_facilities(catalogue: &[&Facility]) -> FacilitySet {
    let mut set = FacilitySet::default();
    for f in catalogue {
        if f.state == FacilityState::Standard {
            set.insert(f.index);
        }
    }
    set
}

/// Decoder tables for one catalogue.
pub struct Tables {
    insns: &'static [Insn],
    first: &'static [u16; 256],
    second: &'static [[u16; 256]],
    alternates: &'static [(u16, u16)],
}

impl Tables {
    /// All instructions, sorted by opcode.
    pub fn instructions(&self) -> &'static [Insn] {
        self.insns
    }

    /// Whether the operation codes that begin with `b0` have their
    /// second byte at the end of the instruction, in its sixth byte (the
    /// formats RXY and RSY: X'E3' and X'EB').
    #[inline]
    pub fn second_in_sixth_byte(&self, b0: u8) -> bool {
        self.first[b0 as usize] & 0xC000 == 0xC000
    }

    /// The byte of an instruction that holds the second part of its
    /// operation code, which [`Self::lookup`] takes as `b1`: the second
    /// byte, or the sixth ([`Self::second_in_sixth_byte`]).
    #[inline]
    pub fn second_byte(&self, insn: &[u8; 6]) -> u8 {
        if self.second_in_sixth_byte(insn[0]) {
            insn[5]
        } else {
            insn[1]
        }
    }

    /// Looks up the instruction whose operation code is `b0` and, where
    /// it has a second part, `b1` ([`Self::second_byte`]).
    pub fn lookup(&self, b0: u8, b1: u8) -> Option<&'static Insn> {
        // For the I/O opcodes 9C to 9F only bit 15 distinguishes the two
        // instructions; bits 8-14 are not checked (GA22-7000-10, "Operation
        // Exception", p. 6-21, and programming note 3, p. 6-22). For 9C this
        // holds without the suspend-and-resume facility, which Ferrite's
        // S/370 does not install (RESUME I/O is therefore not decoded).
        let b1 = if matches!(b0, 0x9C..=0x9F) {
            b1 & 1
        } else {
            b1
        };
        let e = self.first[b0 as usize];
        let index = if e & 0x8000 != 0 {
            self.second[(e & 0x3FFF) as usize][b1 as usize]
        } else {
            e
        };
        (index != 0).then(|| &self.insns[index as usize - 1])
    }

    /// [`Self::lookup`] for a configuration with the facilities
    /// `installed`: where instructions of several facilities share an
    /// operation code (X'84' and X'85': direct control's, and the
    /// immediate-and-relative-instruction facility's), the one whose
    /// facility is installed; if none is, the one whose facility could
    /// be, so that the operator is told of that one; else the first.
    ///
    /// Inline, as the CPU looks up each instruction here that a run does
    /// not execute itself.
    #[inline(always)]
    pub fn lookup_for(&self, b0: u8, b1: u8, installed: &FacilitySet) -> Option<&'static Insn> {
        let first = self.lookup(b0, b1)?;
        if self.alternates.is_empty() || installed.contains(first.facility.index) {
            return Some(first);
        }
        let others = || {
            self.alternates
                .iter()
                .filter(|(f, _)| std::ptr::eq(&self.insns[*f as usize], first))
                .map(|(_, a)| &self.insns[*a as usize])
        };
        others()
            .find(|i| installed.contains(i.facility.index))
            .or_else(|| {
                (first.facility.state == FacilityState::Absent)
                    .then(|| others().find(|i| i.facility.state == FacilityState::Optional))
                    .flatten()
            })
            .or(Some(first))
    }

    /// [`Self::lookup`], but where instructions of several facilities share
    /// an operation code, the one whose facility is `installed`; if none
    /// is, the first, S/370's own (X'84' WRITE DIRECT, X'85' READ DIRECT,
    /// GA22-7000-10 pp. 10-54, 10-36). What a program means by the code,
    /// for its name; [`Self::lookup_for`] is what the CPU makes of it.
    pub fn lookup_named(&self, b0: u8, b1: u8, installed: &FacilitySet) -> Option<&'static Insn> {
        let first = self.lookup(b0, b1)?;
        self.lookup_for(b0, b1, installed)
            .filter(|i| installed.contains(i.facility.index))
            .or(Some(first))
    }

    /// Looks up an instruction by mnemonic.
    pub fn by_mnemonic(&self, mnemonic: &str) -> Option<&'static Insn> {
        self.insns.iter().find(|i| i.mnemonic == mnemonic)
    }
}

include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

/// Instruction length in bytes from the first opcode byte
/// (GA22-7000-10, "Instruction Formats", p. 5-4).
pub const fn length(first_byte: u8) -> usize {
    match first_byte >> 6 {
        0 => 2,
        1 | 2 => 4,
        _ => 6,
    }
}

fn base_disp(b: u8, d: u16) -> String {
    format!("{d}({b})")
}

/// The signed displacement of 20 bits of the formats RXY and RSY: its
/// low 12 bits in bits 20-31 of the instruction, its high 8 in bits
/// 32-39.
pub const fn long_displacement(insn: &[u8; 6]) -> i32 {
    ((insn[4] as i8 as i32) << 12) | (((insn[2] & 0xF) as i32) << 8) | insn[3] as i32
}

fn long_disp(bytes: &[u8]) -> i32 {
    long_displacement(&[bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]])
}

/// Disassembles one instruction in assembler notation, or returns `None`
/// for an opcode that is not in the catalogue and for fewer bytes than its
/// [`length`]. Of two instructions with one operation code the first
/// is written, as by [`disassemble_for`] with neither installed.
pub fn disassemble(tables: &Tables, bytes: &[u8]) -> Option<String> {
    disassemble_for(tables, bytes, &FacilitySet::default())
}

/// [`disassemble`] for a CPU with the facilities `installed`
/// ([`Tables::lookup_named`]).
pub fn disassemble_for(tables: &Tables, bytes: &[u8], installed: &FacilitySet) -> Option<String> {
    let first = *bytes.first()?;
    let second = if tables.second_in_sixth_byte(first) {
        *bytes.get(5)?
    } else {
        *bytes.get(1).unwrap_or(&0)
    };
    let insn = tables.lookup_named(first, second, installed)?;
    let len = length(first);
    if bytes.len() < len {
        return None;
    }
    let hi = |b: u8| b >> 4;
    let lo = |b: u8| b & 0xF;
    let disp = |i: usize| (u16::from(lo(bytes[i])) << 8) | u16::from(bytes[i + 1]);
    // The mnemonic in a column of six, and a blank after one of six
    // letters (ALHSIK, CLHHSI).
    let mut s = format!(
        "{:<5} ",
        if insn.mnemonic.is_empty() {
            "?"
        } else {
            insn.mnemonic
        }
    );
    match insn.format {
        // Those whose fields are not all operands: the interruption code,
        // no second register, no address, a shift without a third one.
        Format::Rr if insn.mnemonic == "SVC" => write!(s, "{}", bytes[1]),
        Format::Rr if insn.mnemonic == "SPM" => write!(s, "{}", hi(bytes[1])),
        Format::S if matches!(insn.mnemonic, "IPK" | "PTLB") => Ok(()),
        Format::Rre
            if matches!(
                insn.mnemonic,
                "IPM" | "IAC" | "EPAR" | "ESAR" | "SSAR" | "EFPC" | "SFPC" | "SFASR"
            ) =>
        {
            write!(s, "{}", hi(bytes[3]))
        }
        Format::Rs if matches!(bytes[0], 0x88..=0x8F) => {
            write!(s, "{},{}", hi(bytes[1]), base_disp(hi(bytes[2]), disp(2)))
        }
        Format::Rr => write!(s, "{},{}", hi(bytes[1]), lo(bytes[1])),
        Format::Rx | Format::Rxe => write!(
            s,
            "{},{}({},{})",
            hi(bytes[1]),
            disp(2),
            lo(bytes[1]),
            hi(bytes[2])
        ),
        Format::Rs => write!(
            s,
            "{},{},{}",
            hi(bytes[1]),
            lo(bytes[1]),
            base_disp(hi(bytes[2]), disp(2))
        ),
        Format::Si => write!(
            s,
            "{},X'{:02X}'",
            base_disp(hi(bytes[2]), disp(2)),
            bytes[1]
        ),
        Format::S => write!(s, "{}", base_disp(hi(bytes[2]), disp(2))),
        Format::Rre => write!(s, "{},{}", hi(bytes[3]), lo(bytes[3])),
        Format::E => Ok(()),
        Format::Ri => write!(
            s,
            "{},{}",
            hi(bytes[1]),
            i16::from_be_bytes([bytes[2], bytes[3]])
        ),
        Format::Rsi => write!(
            s,
            "{},{},{}",
            hi(bytes[1]),
            lo(bytes[1]),
            i16::from_be_bytes([bytes[2], bytes[3]])
        ),
        Format::Ril => write!(
            s,
            "{},{}",
            hi(bytes[1]),
            i32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]])
        ),
        Format::Rxy => write!(
            s,
            "{},{}({},{})",
            hi(bytes[1]),
            long_disp(bytes),
            lo(bytes[1]),
            hi(bytes[2])
        ),
        Format::Rsy => write!(
            s,
            "{},{},{}({})",
            hi(bytes[1]),
            lo(bytes[1]),
            long_disp(bytes),
            hi(bytes[2])
        ),
        Format::RsyB => write!(
            s,
            "{},{}({}),{}",
            hi(bytes[1]),
            long_disp(bytes),
            hi(bytes[2]),
            lo(bytes[1])
        ),
        Format::Rsl => write!(s, "{}({},{})", disp(2), hi(bytes[1]) + 1, hi(bytes[2])),
        Format::Rrs => write!(
            s,
            "{},{},{},{}",
            hi(bytes[1]),
            lo(bytes[1]),
            hi(bytes[4]),
            base_disp(hi(bytes[2]), disp(2))
        ),
        Format::Ris => write!(
            s,
            "{},{},{},{}",
            hi(bytes[1]),
            bytes[4] as i8,
            lo(bytes[1]),
            base_disp(hi(bytes[2]), disp(2))
        ),
        Format::RieA => write!(
            s,
            "{},{},{}",
            hi(bytes[1]),
            i16::from_be_bytes([bytes[2], bytes[3]]),
            hi(bytes[4])
        ),
        Format::RieB => write!(
            s,
            "{},{},{},{}",
            hi(bytes[1]),
            lo(bytes[1]),
            hi(bytes[4]),
            i16::from_be_bytes([bytes[2], bytes[3]])
        ),
        Format::RieC => write!(
            s,
            "{},{},{},{}",
            hi(bytes[1]),
            bytes[4] as i8,
            lo(bytes[1]),
            i16::from_be_bytes([bytes[2], bytes[3]])
        ),
        Format::RieD => write!(
            s,
            "{},{},{}",
            hi(bytes[1]),
            lo(bytes[1]),
            i16::from_be_bytes([bytes[2], bytes[3]])
        ),
        Format::Rrf | Format::RrfA => {
            write!(s, "{},{},{}", hi(bytes[3]), lo(bytes[3]), hi(bytes[2]))
        }
        Format::RrfB => {
            write!(s, "{},{},{}", hi(bytes[3]), hi(bytes[2]), lo(bytes[3]))
        }
        Format::RrfE => {
            write!(s, "{},{},{}", hi(bytes[3]), hi(bytes[2]), lo(bytes[3]))
        }
        Format::RrfB4 => write!(
            s,
            "{},{},{},{}",
            hi(bytes[3]),
            hi(bytes[2]),
            lo(bytes[3]),
            lo(bytes[2])
        ),
        Format::Rrd => {
            write!(s, "{},{},{}", hi(bytes[2]), hi(bytes[3]), lo(bytes[3]))
        }
        Format::Rxf => write!(
            s,
            "{},{},{}({},{})",
            hi(bytes[4]),
            hi(bytes[1]),
            disp(2),
            lo(bytes[1]),
            hi(bytes[2])
        ),
        Format::Sil => write!(
            s,
            "{},{}",
            base_disp(hi(bytes[2]), disp(2)),
            i16::from_be_bytes([bytes[4], bytes[5]])
        ),
        Format::Siy => write!(
            s,
            "{}({}),{}",
            long_disp(bytes),
            hi(bytes[2]),
            bytes[1] as i8
        ),
        Format::Sse => write!(
            s,
            "{},{}",
            base_disp(hi(bytes[2]), disp(2)),
            base_disp(hi(bytes[4]), disp(4))
        ),
        Format::Ssf => write!(
            s,
            "{},{},{}",
            hi(bytes[1]),
            base_disp(hi(bytes[2]), disp(2)),
            base_disp(hi(bytes[4]), disp(4))
        ),
        Format::SsfR3Last => write!(
            s,
            "{},{},{}",
            base_disp(hi(bytes[2]), disp(2)),
            base_disp(hi(bytes[4]), disp(4)),
            hi(bytes[1])
        ),
        Format::SsL2 => write!(
            s,
            "{},{}({},{})",
            base_disp(hi(bytes[2]), disp(2)),
            disp(4),
            u16::from(bytes[1]) + 1,
            hi(bytes[4])
        ),
        Format::SsL => write!(
            s,
            "{}({},{}),{}",
            disp(2),
            u16::from(bytes[1]) + 1,
            hi(bytes[2]),
            base_disp(hi(bytes[4]), disp(4))
        ),
        Format::SsL1L2 => write!(
            s,
            "{}({},{}),{}({},{})",
            disp(2),
            hi(bytes[1]) + 1,
            hi(bytes[2]),
            disp(4),
            lo(bytes[1]) + 1,
            hi(bytes[4])
        ),
        Format::SsL1I3 => write!(
            s,
            "{}({},{}),{},{}",
            disp(2),
            hi(bytes[1]) + 1,
            hi(bytes[2]),
            base_disp(hi(bytes[4]), disp(4)),
            lo(bytes[1])
        ),
        Format::SsR1R3 => write!(
            s,
            "{}({},{}),{},{}",
            disp(2),
            hi(bytes[1]),
            hi(bytes[2]),
            base_disp(hi(bytes[4]), disp(4)),
            lo(bytes[1])
        ),
        Format::Unknown => write!(s, "X'{}'", hex(&bytes[..len])),
    }
    .ok()?;
    Some(s.trim_end().to_string())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_is_consistent() {
        let all = S370_TABLES.instructions();
        assert_eq!(all.len(), 602);
        for (index, i) in all.iter().enumerate() {
            if i.facility.id == "suspend-and-resume" {
                continue; // not decoded without the suspend-and-resume facility
            }
            let first = (i.opcode >> (8 * (u16::from(i.opcode_bytes) - 1))) as u8;
            // An instruction whose operation code ends in bits 12-15 is
            // found for every value of bits 8-11.
            let seconds: Vec<u8> = if i.extension {
                (0..16).map(|r| r << 4 | (i.opcode as u8 & 0xF)).collect()
            } else if i.opcode_bytes == 2 {
                vec![i.opcode as u8]
            } else {
                vec![0]
            };
            // One of two instructions with the same operation code is
            // found by the facility it is bound to.
            let shared = S370_TABLES
                .alternates
                .iter()
                .any(|(_, other)| usize::from(*other) == index);
            for second in seconds {
                let mut only = FacilitySet::default();
                only.insert(i.facility.index);
                assert_eq!(
                    S370_TABLES.lookup_for(first, second, &only),
                    Some(i),
                    "lookup of {} with its facility",
                    i.mnemonic
                );
                if !shared {
                    assert_eq!(
                        S370_TABLES.lookup(first, second),
                        Some(i),
                        "lookup of {}",
                        i.mnemonic
                    );
                }
            }
            let expected = match i.format {
                Format::Rr | Format::E => 2,
                Format::Rx
                | Format::Rs
                | Format::Si
                | Format::S
                | Format::Rre
                | Format::Rrf
                | Format::RrfA
                | Format::RrfB
                | Format::RrfE
                | Format::RrfB4
                | Format::Rrd
                | Format::Ri
                | Format::Rsi => 4,
                Format::Unknown => length(first),
                _ => 6,
            };
            assert_eq!(length(first), expected, "length of {}", i.mnemonic);
        }
        // X'84' and X'85' are WRITE DIRECT and READ DIRECT of the direct
        // control, and BRXH and BRXLE of the immediate-and-relative-
        // instruction facility; the two facilities exclude each other. So
        // do the two CP assists, whose 22 E6xx are the same instructions
        // on different CPs' control blocks (D121).
        let names: Vec<(&str, &str)> = S370_TABLES
            .alternates
            .iter()
            .map(|(a, b)| (all[usize::from(*a)].mnemonic, all[usize::from(*b)].mnemonic))
            .collect();
        assert_eq!(names[..2], [("WRD", "BRXH"), ("RDD", "BRXLE")]);
        assert_eq!(names.len(), 2 + 22);
        assert!(S370_TABLES.alternates[2..].iter().all(|(a, b)| {
            let (a, b) = (&all[usize::from(*a)], &all[usize::from(*b)]);
            let mut ids = [a.facility.id, b.facility.id];
            ids.sort_unstable();
            a.mnemonic == b.mnemonic
                && a.opcode == b.opcode
                && a.opcode >> 8 == 0xE6
                && ids == ["cp-assist", "cp-assist-vmsp"]
        }));
        // Neither installed: the instruction of the facility that can be
        // installed is the one named (FE0213I names its facility).
        let none = FacilitySet::default();
        assert_eq!(
            S370_TABLES.lookup_for(0x84, 0, &none).unwrap().mnemonic,
            "BRXH"
        );
        assert_eq!(S370_TABLES.lookup(0x84, 0).unwrap().mnemonic, "WRD");
        // The operation codes of X'E3' and X'EB' end in the sixth byte
        // (RXY, RSY), those of X'C0' in bits 12-15 (RIL).
        let lrv = [0xE3, 0x10, 0x20, 0x10, 0xFF, 0x1E];
        assert_eq!(S370_TABLES.second_byte(&lrv), 0x1E);
        assert_eq!(S370_TABLES.lookup(0xE3, 0x1E).unwrap().mnemonic, "LRV");
        assert_eq!(long_displacement(&lrv), -0xFF0);
        assert_eq!(
            disassemble(&S370_TABLES, &lrv).unwrap(),
            "LRV   1,-4080(0,2)"
        );
        let rll = [0xEB, 0x13, 0x20, 0x04, 0x01, 0x1D];
        assert_eq!(
            disassemble(&S370_TABLES, &rll).unwrap(),
            "RLL   1,3,4100(2)"
        );
        assert_eq!(S370_TABLES.second_byte(&[0xB9, 0x8D, 0, 0x12, 0, 0]), 0x8D);
        // Extended-translation facility 2: TP's length is in bits 8-11
        // (RSL), and PKA's one length field is its second operand's.
        let tp = [0xEB, 0x70, 0x30, 0x10, 0x00, 0xC0];
        assert_eq!(S370_TABLES.lookup(0xEB, 0xC0).unwrap().mnemonic, "TP");
        assert_eq!(disassemble(&S370_TABLES, &tp).unwrap(), "TP    16(8,3)");
        let pka = [0xE9, 0x1F, 0x30, 0x10, 0x40, 0x20];
        assert_eq!(
            disassemble(&S370_TABLES, &pka).unwrap(),
            "PKA   16(3),32(32,4)"
        );
        let unpku = [0xE2, 0x3F, 0x30, 0x10, 0x40, 0x20];
        assert_eq!(
            disassemble(&S370_TABLES, &unpku).unwrap(),
            "UNPKU 16(64,3),32(4)"
        );
        let mvclu = [0xEB, 0x24, 0x00, 0x20, 0x00, 0x8E];
        assert_eq!(
            disassemble(&S370_TABLES, &mvclu).unwrap(),
            "MVCLU 2,4,32(0)"
        );
        assert_eq!(
            disassemble(&S370_TABLES, &[0xB9, 0x93, 0x10, 0x24]).unwrap(),
            "TROO  2,4"
        );
        let brasl = [0xC0, 0xE5, 0xFF, 0xFF, 0xFF, 0xFE];
        assert_eq!(disassemble(&S370_TABLES, &brasl).unwrap(), "BRASL 14,-2");
        assert_eq!(S370_TABLES.lookup(0xC0, 0x70).unwrap().mnemonic, "LARL");
        assert_eq!(S370_TABLES.lookup(0xC0, 0x71), None);
        // The nine instructions of X'A7' leave seven of its extensions
        // unassigned.
        assert_eq!(S370_TABLES.lookup(0xA7, 0x3A).unwrap().mnemonic, "AHI");
        for ext in [2, 3, 7, 9, 0xB, 0xD, 0xF] {
            assert_eq!(S370_TABLES.lookup(0xA7, 0x30 | ext), None, "A7x{ext:X}");
        }
    }

    #[test]
    fn every_instruction_names_a_facility_of_the_catalogue() {
        for i in S370_TABLES.instructions() {
            assert!(
                S370_FACILITIES.iter().any(|f| std::ptr::eq(*f, i.facility)),
                "{}: {}",
                i.mnemonic,
                i.facility.id
            );
        }
        for (k, f) in S370_FACILITIES.iter().enumerate() {
            assert_eq!(usize::from(f.index), k, "{}", f.id);
        }
        assert_eq!(
            S370_TABLES.by_mnemonic("BASR").unwrap().facility.id,
            "branch-and-save"
        );
        assert_eq!(
            S370_TABLES.by_mnemonic("RDD").unwrap().facility.id,
            "direct-control"
        );
        assert_eq!(S370_TABLES.by_mnemonic("LA").unwrap().facility.id, "base");
    }

    #[test]
    fn what_ferrite_does_not_do_completely_is_marked() {
        // FIX PAGE and SVC ASSIST are no longer simplified; the
        // instructions of a CP assist not done yet are, no-ops: VM/370's,
        // the VM/SP line's.
        let simplified: Vec<(u16, &str, &str)> = S370_TABLES
            .instructions()
            .iter()
            .filter(|i| i.implementation == Implementation::Simplified)
            .map(|i| (i.opcode, i.facility.id, i.limits))
            .collect();
        assert!(!simplified.is_empty());
        assert!(simplified.iter().all(|(op, facility, limits)| {
            op >> 8 == 0xE6
                && match *facility {
                    "cp-assist" => limits.contains("CP's own code"),
                    "cp-assist-vmsp" => limits.contains("CP's own code"),
                    _ => false,
                }
        }));
        assert!(
            S370_TABLES
                .instructions()
                .iter()
                .filter(|i| i.implementation == Implementation::Complete)
                .all(|i| i.limits.is_empty())
        );
        // The facilities: the assists' complete forms have run with MVS/SP
        // on one CPU and on two; the 3033 extension names the page-fault
        // assist.
        let limits = |id: &str| S370_FACILITIES.iter().find(|f| f.id == id).unwrap().limits;
        assert_eq!(limits("mvs-assists"), "");
        assert!(limits("mvs-assists-3033x").contains("page-fault assist"));
        assert_eq!(limits("base"), "");
    }

    /// Every facility of GA22-7000-10's Appendix D (pp. D-1 to D-5) is in
    /// the catalogue, with its state (D115; D137; D189).
    #[test]
    fn every_facility_of_appendix_d_is_in_the_catalogue() {
        use FacilityState::{Absent, Optional, Standard};
        let appendix_d = [
            ("base", Standard),
            ("branch-and-save", Standard),
            ("channel-indirect-data-addressing", Standard),
            ("channel-set-switching", Standard),
            ("clear-io", Standard),
            ("command-retry", Absent),
            ("conditional-swapping", Standard),
            ("cpu-timer-and-clock-comparator", Standard),
            ("direct-control", Absent),
            ("dual-address-space", Standard),
            ("extended-facility", Standard),
            ("extended-precision-floating-point", Standard),
            ("extended-real-addressing", Standard),
            ("external-signals", Absent),
            ("fast-release", Absent),
            ("floating-point", Standard),
            ("halt-device", Standard),
            ("io-extended-logout", Absent),
            ("limited-channel-logout", Absent),
            ("move-inverse", Standard),
            ("multiprocessing", Standard),
            ("psw-key-handling", Standard),
            ("recovery-extension", Standard),
            ("segment-protection", Standard),
            ("service-signal", Absent),
            ("start-io-fast-queuing", Absent),
            ("storage-key-instruction-extension", Standard),
            ("storage-key-4k-byte-block", Optional),
            ("suspend-and-resume", Absent),
            ("test-block", Standard),
            ("translation", Standard),
            ("vector", Absent),
            ("31-bit-idaws", Standard),
        ];
        for (id, state) in appendix_d {
            let f = S370_FACILITIES.iter().find(|f| f.id == id);
            assert_eq!(f.map(|f| f.state), Some(state), "{id}");
        }
        // Of those, the two of D137 and dual address space can be removed.
        let removable: Vec<&str> = appendix_d
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| S370_FACILITIES.iter().any(|f| f.id == *id && f.removable))
            .collect();
        assert_eq!(
            removable,
            [
                "dual-address-space",
                "extended-real-addressing",
                "31-bit-idaws"
            ]
        );
    }

    /// Dual address space was an option of the 3033 and of the 3031, and
    /// older models did not have it; the models that all had it keep it.
    #[test]
    fn a_model_that_always_had_a_facility_keeps_it() {
        let without = ["-dual-address-space".to_string()];
        let das = S370_FACILITIES
            .iter()
            .find(|f| f.id == "dual-address-space")
            .unwrap()
            .index;
        for model in [
            "",
            "3031",
            "3032",
            "3033",
            "3033-U16",
            "168",
            "4341",
            "4341-12",
            "4361",
            "9081",
            "S/370 3033",
            "X",
        ] {
            let i = facilities(S370_FACILITIES, model, &without).unwrap();
            assert!(!i.set.contains(das), "{model}");
        }
        for (model, number) in [
            ("3081", "3081"),
            ("3083", "3083"),
            ("3084", "3084"),
            ("3090", "3090"),
            ("4381", "4381"),
            ("4381-13", "4381"),
            ("IBM 4381", "4381"),
            ("S/370 3090", "3090"),
            ("370/3081", "3081"),
        ] {
            let e = facilities(S370_FACILITIES, model, &without).unwrap_err();
            assert_eq!(
                e,
                format!(
                    "facility \"dual-address-space\" cannot be removed from a {number}, \
                     which has it as standard"
                )
            );
        }
        // Without the removal no model changes the standard set.
        for model in ["", "3033", "4381"] {
            let i = facilities(S370_FACILITIES, model, &[]).unwrap();
            assert_eq!(i.set, S370_STANDARD_FACILITIES, "{model}");
        }
        // The other removable facilities are fixed on no model.
        let era = ["-extended-real-addressing".to_string()];
        assert!(facilities(S370_FACILITIES, "4381", &era).is_ok());
    }

    #[test]
    fn the_standard_facilities_are_those_ferrite_has() {
        assert_eq!(
            standard_facilities(S370_FACILITIES),
            S370_STANDARD_FACILITIES
        );
        let installed = |id: &str| {
            let f = S370_FACILITIES.iter().find(|f| f.id == id).unwrap();
            S370_STANDARD_FACILITIES.contains(f.index)
        };
        for id in [
            "base",
            "floating-point",
            "translation",
            "dual-address-space",
            "multiprocessing",
        ] {
            assert!(installed(id), "{id}");
        }
        for id in [
            "direct-control",
            "suspend-and-resume",
            "mvs-assists",
            "mvs-assists-3033x",
        ] {
            assert!(!installed(id), "{id}");
        }
        // Without `facilities` in cpc.toml, the standard set.
        assert_eq!(
            facilities(S370_FACILITIES, "", &[]).map(|i| i.set),
            Ok(S370_STANDARD_FACILITIES)
        );
    }

    #[test]
    fn the_configuration_changes_the_facilities() {
        let f = |index, id, state, removable, requires| Facility {
            index,
            id,
            name: "",
            state,
            removable,
            fixed_on: &[],
            requires,
            members: &[],
            excludes: &[],
            limits: "",
        };
        use FacilityState::*;
        let base = f(0, "base", Standard, false, &[]);
        let fp = f(1, "fp", Standard, true, &[]);
        let assist = f(2, "assist", Optional, false, &[]);
        let ext = f(3, "ext", Optional, false, &["assist", "fp"]);
        let old = f(4, "old", Absent, false, &[]);
        let needs_old = f(5, "needs-old", Optional, false, &["old"]);
        let cat = [&base, &fp, &assist, &ext, &old, &needs_old];
        let installed = |changes: &[&str]| {
            let changes: Vec<String> = changes.iter().map(|c| c.to_string()).collect();
            facilities(&cat, "", &changes)
        };
        let s = |changes: &[&str]| installed(changes).map(|i| i.set);
        let set = |indices: &[u8]| {
            let mut t = FacilitySet::default();
            indices.iter().for_each(|&i| t.insert(i));
            t
        };
        assert_eq!(s(&[]), Ok(set(&[0, 1])));
        assert_eq!(s(&["assist"]), Ok(set(&[0, 1, 2])));
        assert_eq!(s(&["assist", "ext"]), Ok(set(&[0, 1, 2, 3])));
        assert_eq!(s(&["-fp"]), Ok(set(&[0])));
        assert_eq!(s(&["base"]), Ok(set(&[0, 1])));
        // An optional facility that one installed requires is installed
        // with it, and said so; not when the configuration names it.
        assert_eq!(
            installed(&["ext"]),
            Ok(Installed {
                set: set(&[0, 1, 2, 3]),
                with: vec![("assist", "ext")],
                missing: vec![],
            })
        );
        assert_eq!(installed(&["assist", "ext"]).unwrap().with, vec![]);
        let err = |changes: &[&str]| s(changes).unwrap_err();
        assert!(
            err(&["assist", "ext", "-fp"])
                .contains("\"ext\" requires \"fp\", which the configuration removes"),
            "{}",
            err(&["assist", "ext", "-fp"])
        );
        assert!(err(&["needs-old"]).contains("requires \"old\", which is not modelled yet"));
        assert!(err(&["-base"]).contains("cannot be removed"));
        assert!(err(&["-assist"]).contains("not a standard facility"));
        assert!(err(&["old"]).contains("not modelled"));
        assert!(
            err(&["nonsense"]).contains("not known (known: base, fp, assist, ext, old, needs-old)")
        );
        // The real catalogue: the assists are optional, the extension
        // only with the twelve.
        let real = |c: &str| facilities(S370_FACILITIES, "", &[c.to_string()]);
        assert!(real("mvs-assists").is_ok());
        assert_eq!(
            real("mvs-assists-3033x").unwrap().with,
            vec![("mvs-assists", "mvs-assists-3033x")]
        );
        let both = ["mvs-assists".to_string(), "mvs-assists-3033x".to_string()];
        assert!(
            facilities(S370_FACILITIES, "", &both)
                .unwrap()
                .with
                .is_empty()
        );
        assert!(
            real("-floating-point")
                .unwrap_err()
                .contains("cannot be removed")
        );
        assert!(
            real("direct-control")
                .unwrap_err()
                .contains("not modelled yet")
        );
    }

    /// A facility that stands for others installs those that are
    /// modelled and reports the rest; two that take the same operation
    /// codes are refused together.
    #[test]
    fn a_name_for_several_facilities_and_two_that_exclude_each_other() {
        let f = |index, id, state, members, excludes| Facility {
            index,
            id,
            name: "",
            state,
            removable: false,
            fixed_on: &[],
            requires: &[],
            members,
            excludes,
            limits: "",
        };
        use FacilityState::*;
        let base = f(0, "base", Standard, &[], &[]);
        let one = f(1, "one", Optional, &[], &[]);
        let two = f(2, "two", Optional, &[], &["old"]);
        let later = f(3, "later", Absent, &[], &[]);
        let all = f(4, "all", Optional, &["base", "one", "two", "later"], &[]);
        let old = f(5, "old", Optional, &[], &[]);
        let cat = [&base, &one, &two, &later, &all, &old];
        let installed = |changes: &[&str]| {
            let changes: Vec<String> = changes.iter().map(|c| c.to_string()).collect();
            facilities(&cat, "", &changes)
        };
        let set = |indices: &[u8]| {
            let mut t = FacilitySet::default();
            indices.iter().for_each(|&i| t.insert(i));
            t
        };
        assert_eq!(
            installed(&["all"]),
            Ok(Installed {
                set: set(&[0, 1, 2, 4]),
                with: vec![("one", "all"), ("two", "all")],
                missing: vec![("later", "all")],
            })
        );
        // A member the configuration names is not said to come with it.
        let named = installed(&["one", "all"]).unwrap();
        assert_eq!(named.with, vec![("two", "all")]);
        assert_eq!(named.missing, vec![("later", "all")]);
        // Without the name for all, nothing is missing.
        assert_eq!(installed(&["one"]).unwrap().missing, vec![]);
        // Two that take the same operation codes, also when one of them
        // comes as a member.
        let together = "\"two\" cannot be installed together with \"old\"";
        assert!(installed(&["two", "old"]).unwrap_err().contains(together));
        assert!(installed(&["old", "all"]).unwrap_err().contains(together));
        assert!(installed(&["old", "one"]).is_ok());
    }

    #[test]
    fn decodes_known_instructions() {
        let la = S370_TABLES.lookup(0x41, 0x00).unwrap();
        assert_eq!(la.mnemonic, "LA");
        assert_eq!(la.format, Format::Rx);
        let lpsw = S370_TABLES.lookup(0x82, 0x00).unwrap();
        assert!(lpsw.privileged);
        assert_eq!(lpsw.cc, Cc::Loaded);
        assert_eq!(S370_TABLES.lookup(0x9C, 0x00).unwrap().mnemonic, "SIO");
        assert_eq!(S370_TABLES.lookup(0x9C, 0x01).unwrap().mnemonic, "SIOF");
        assert_eq!(S370_TABLES.lookup(0xB2, 0x0A).unwrap().mnemonic, "SPKA");
        assert_eq!(S370_TABLES.by_mnemonic("MVCL").unwrap().opcode, 0x0E);
        assert!(S370_TABLES.by_mnemonic("MVCL").unwrap().interruptible);
    }

    #[test]
    fn unassigned_opcodes() {
        assert_eq!(S370_TABLES.lookup(0x00, 0x00), None);
        assert_eq!(S370_TABLES.lookup(0xB2, 0xFF), None);
        // Bits 8-14 of 9D-9F are not part of the opcode.
        assert_eq!(S370_TABLES.lookup(0x9D, 0xFE).unwrap().mnemonic, "TIO");
        assert_eq!(S370_TABLES.lookup(0x9E, 0x13).unwrap().mnemonic, "HDV");
        assert_eq!(S370_TABLES.lookup(0x9C, 0xDF).unwrap().mnemonic, "SIOF");
    }

    #[test]
    fn disassembly() {
        let d = |b: &[u8]| disassemble(&S370_TABLES, b).unwrap();
        assert_eq!(d(&[0x05, 0xC0]), "BALR  12,0");
        assert_eq!(d(&[0x41, 0x10, 0x0F, 0xFF]), "LA    1,4095(0,0)");
        assert_eq!(d(&[0x58, 0xF0, 0xC0, 0x5E]), "L     15,94(0,12)");
        assert_eq!(d(&[0x82, 0x00, 0x0F, 0x00]), "LPSW  3840(0)");
        assert_eq!(d(&[0x92, 0xC1, 0x10, 0x04]), "MVI   4(1),X'C1'");
        assert_eq!(
            d(&[0xD2, 0x07, 0x10, 0x00, 0x20, 0x08]),
            "MVC   0(8,1),8(2)"
        );
        assert_eq!(
            d(&[0xF2, 0x73, 0x10, 0x00, 0x20, 0x00]),
            "PACK  0(8,1),0(4,2)"
        );
        assert_eq!(d(&[0x90, 0xEC, 0xD0, 0x0C]), "STM   14,12,12(13)");
        // Three registers (RRF-a), two registers and an immediate
        // operand (RIE-d), two registers and a number of positions.
        assert_eq!(d(&[0xB9, 0xF9, 0x30, 0x12]), "SRK   1,2,3");
        assert_eq!(d(&[0xEC, 0x12, 0xFF, 0xFE, 0x00, 0xD8]), "AHIK  1,2,-2");
        assert_eq!(d(&[0xEC, 0x12, 0x7F, 0xFF, 0x00, 0xDA]), "ALHSIK 1,2,32767");
        assert_eq!(d(&[0xEB, 0x12, 0x30, 0x04, 0x00, 0xDF]), "SLLK  1,2,4(3)");
        // A register, storage and a mask (RSY-b); two registers and a
        // mask (RRF-c).
        assert_eq!(d(&[0xEB, 0x18, 0x3F, 0xFC, 0xFF, 0xF2]), "LOC   1,-4(3),8");
        assert_eq!(d(&[0xEB, 0x17, 0x30, 0x04, 0x00, 0xF3]), "STOC  1,4(3),7");
        assert_eq!(d(&[0xB9, 0xF2, 0x80, 0x12]), "LOCR  1,2,8");
        // A register and two storage operands (SSF).
        assert_eq!(
            d(&[0xC8, 0x24, 0x60, 0x08, 0x7F, 0xFC]),
            "LPD   2,8(6),4092(7)"
        );
        assert_eq!(d(&[0xEB, 0x13, 0x60, 0x04, 0x00, 0xF8]), "LAA   1,3,4(6)");
        assert_eq!(
            d(&[0xC8, 0x32, 0x60, 0x08, 0x7F, 0xFC]),
            "CSST  8(6),4092(7),3"
        );
        // Extended-translation facility 3 and the parsing enhancement.
        assert_eq!(d(&[0xB9, 0xB1, 0x10, 0x24]), "CU24  2,4,1");
        assert_eq!(d(&[0xB9, 0xB3, 0x00, 0x24]), "CU42  2,4");
        assert_eq!(d(&[0xB9, 0xBE, 0x00, 0x67]), "SRSTU 6,7");
        assert_eq!(d(&[0xB9, 0xBD, 0xC0, 0x24]), "TRTRE 2,4,12");
        assert_eq!(
            d(&[0xD0, 0x0F, 0x60, 0x0F, 0x70, 0x00]),
            "TRTR  15(16,6),0(7)"
        );
        // A mnemonic of six letters is not run into its operands.
        assert_eq!(d(&[0xE5, 0x55, 0x10, 0x04, 0x00, 0x09]), "CLHHSI 4(1),9");
        // The square-root facility.
        assert_eq!(d(&[0xB2, 0x44, 0x00, 0x42]), "SQDR  4,2");
        assert_eq!(d(&[0xB2, 0x45, 0x00, 0x06]), "SQER  0,6");
        // The sign handling: CPSDR is written R1,R3,R2.
        assert_eq!(d(&[0xB3, 0x70, 0x00, 0x42]), "LPDFR 4,2");
        assert_eq!(d(&[0xB3, 0x71, 0x00, 0x9F]), "LNDFR 9,15");
        assert_eq!(d(&[0xB3, 0x72, 0x60, 0x42]), "CPSDR 4,6,2");
        assert_eq!(d(&[0xB3, 0x73, 0x00, 0x13]), "LCDFR 1,3");
        // HFP multiply-and-add/subtract: R1,R3,R2 and R1,R3,D2(X2,B2),
        // with R1 where no other format has it.
        assert_eq!(d(&[0xB3, 0x2E, 0x40, 0x62]), "MAER  4,6,2");
        assert_eq!(d(&[0xB3, 0x3F, 0x90, 0xF1]), "MSDR  9,15,1");
        assert_eq!(
            d(&[0xED, 0x61, 0x21, 0x00, 0x40, 0x3E]),
            "MAD   4,6,256(1,2)"
        );
        assert_eq!(
            d(&[0xED, 0x20, 0xF0, 0x08, 0x00, 0x2F]),
            "MSE   0,2,8(0,15)"
        );
        assert_eq!(d(&[0xB3, 0x2F, 0x10, 0x23]), "MSER  1,2,3");
        assert_eq!(d(&[0xB3, 0x3E, 0xD0, 0x0C]), "MADR  13,0,12");
        assert_eq!(
            d(&[0xED, 0x8A, 0xB0, 0x00, 0xC0, 0x2E]),
            "MAE   12,8,0(10,11)"
        );
        assert_eq!(
            d(&[0xED, 0x10, 0x0F, 0xFF, 0x70, 0x3F]),
            "MSD   7,1,4095(0,0)"
        );
        // The HFP unnormalized extensions, in the same two formats.
        assert_eq!(d(&[0xB3, 0x38, 0x40, 0x62]), "MAYLR 4,6,2");
        assert_eq!(d(&[0xB3, 0x39, 0x10, 0x23]), "MYLR  1,2,3");
        assert_eq!(d(&[0xB3, 0x3A, 0x60, 0x0F]), "MAYR  6,0,15");
        assert_eq!(d(&[0xB3, 0x3B, 0xD0, 0x0C]), "MYR   13,0,12");
        assert_eq!(d(&[0xB3, 0x3C, 0x90, 0xF1]), "MAYHR 9,15,1");
        assert_eq!(d(&[0xB3, 0x3D, 0x00, 0x24]), "MYHR  0,2,4");
        assert_eq!(
            d(&[0xED, 0x61, 0x21, 0x00, 0x40, 0x38]),
            "MAYL  4,6,256(1,2)"
        );
        assert_eq!(
            d(&[0xED, 0x20, 0xF0, 0x08, 0x00, 0x39]),
            "MYL   0,2,8(0,15)"
        );
        assert_eq!(
            d(&[0xED, 0x8A, 0xB0, 0x00, 0xC0, 0x3A]),
            "MAY   12,8,0(10,11)"
        );
        assert_eq!(
            d(&[0xED, 0x10, 0x0F, 0xFF, 0x50, 0x3B]),
            "MY    5,1,4095(0,0)"
        );
        assert_eq!(
            d(&[0xED, 0x30, 0x10, 0x10, 0x70, 0x3C]),
            "MAYH  7,3,16(0,1)"
        );
        assert_eq!(
            d(&[0xED, 0xF4, 0x00, 0x01, 0xE0, 0x3D]),
            "MYH   14,15,1(4,0)"
        );
        // The HFP extensions: R1,R2; R1,M3,R2 with the modifier in
        // bits 16-19; R1,D2(X2,B2) in six bytes.
        for (code, text) in [
            (0x60u8, "LPXR  4,0"),
            (0x61, "LNXR  4,0"),
            (0x62, "LTXR  4,0"),
            (0x63, "LCXR  4,0"),
            (0x66, "LEXR  4,0"),
            (0x67, "FIXR  4,0"),
            (0x69, "CXR   4,0"),
            (0x24, "LDER  4,0"),
            (0x25, "LXDR  4,0"),
            (0x26, "LXER  4,0"),
            (0x36, "SQXR  4,0"),
            (0x37, "MEER  4,0"),
            (0x77, "FIER  4,0"),
            (0x7F, "FIDR  4,0"),
            (0xB4, "CEFR  4,0"),
            (0xB5, "CDFR  4,0"),
            (0xB6, "CXFR  4,0"),
        ] {
            assert_eq!(d(&[0xB3, code, 0x00, 0x40]), text);
        }
        assert_eq!(d(&[0xB3, 0x69, 0x00, 0xD9]), "CXR   13,9");
        assert_eq!(d(&[0xB3, 0xB8, 0x50, 0x12]), "CFER  1,5,2");
        assert_eq!(d(&[0xB3, 0xB9, 0x10, 0xF4]), "CFDR  15,1,4");
        assert_eq!(d(&[0xB3, 0xBA, 0x70, 0x3C]), "CFXR  3,7,12");
        for (code, text) in [
            (0x24u8, "LDE   4,256(1,2)"),
            (0x25, "LXD   4,256(1,2)"),
            (0x26, "LXE   4,256(1,2)"),
            (0x34, "SQE   4,256(1,2)"),
            (0x35, "SQD   4,256(1,2)"),
            (0x37, "MEE   4,256(1,2)"),
        ] {
            assert_eq!(d(&[0xED, 0x41, 0x21, 0x00, 0x00, code]), text);
        }
        assert_eq!(d(&[0xED, 0xD0, 0xF0, 0x08, 0x00, 0x35]), "SQD   13,8(0,15)");
    }

    /// Fields that are no operands are left out, as in the assembler
    /// language.
    #[test]
    fn only_operands_are_written() {
        for (bytes, text) in [
            (&[0x0A, 0x0D][..], "SVC   13"),
            (&[0x04, 0x10], "SPM   1"),
            (&[0x89, 0x20, 0x00, 0x03], "SLL   2,3(0)"),
            (&[0x8C, 0x20, 0x30, 0x04], "SRDL  2,4(3)"),
            (&[0xB2, 0x0B, 0x00, 0x00], "IPK"),
            (&[0xB2, 0x22, 0x00, 0x50], "IPM   5"),
            (&[0x90, 0xEC, 0xD0, 0x0C], "STM   14,12,12(13)"),
        ] {
            assert_eq!(disassemble(&S370_TABLES, bytes).unwrap(), text);
        }
    }

    /// Bytes that are no whole instruction, as from a damaged record: none.
    #[test]
    fn fewer_bytes_than_an_instruction_are_none() {
        assert_eq!(disassemble(&S370_TABLES, &[]), None);
        for first in 0..=0xFF {
            for second in 0..=0xFF {
                let bytes = [first, second, 0, 0, 0, second];
                for short in 1..length(first) {
                    assert_eq!(disassemble(&S370_TABLES, &bytes[..short]), None);
                }
                let _ = disassemble(&S370_TABLES, &bytes);
            }
        }
    }

    /// X'84' and X'85' are S/370's WRITE DIRECT and READ DIRECT, but on a
    /// CPU with the immediate-and-relative-instruction facility BRXH and
    /// BRXLE.
    #[test]
    fn the_name_of_a_shared_code_is_by_the_facility() {
        let mut relative = FacilitySet::default();
        let f = S370_FACILITIES
            .iter()
            .find(|f| f.id == "immediate-and-relative");
        relative.insert(f.unwrap().index);
        for (code, own, other) in [
            (0x84, "WRD   16(12),X'24'", "BRXH  2,4,-16368"),
            (0x85, "RDD   16(12),X'24'", "BRXLE 2,4,-16368"),
        ] {
            let bytes = [code, 0x24, 0xC0, 0x10];
            assert_eq!(disassemble(&S370_TABLES, &bytes).unwrap(), own);
            assert_eq!(
                disassemble_for(&S370_TABLES, &bytes, &relative).unwrap(),
                other
            );
        }
    }
}
