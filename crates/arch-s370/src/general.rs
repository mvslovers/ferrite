//! S/370 general instructions (GA22-7000-10, chapter 7) and LOAD PSW. The
//! decimal (chapter 8) and floating-point instructions (chapter 9) are
//! dispatched from here to [`crate::decimal`] and [`crate::float`].
//!
//! Not yet implemented: STORE CLOCK (needs the time-of-day clock).

use std::cmp::Ordering;
use std::sync::LazyLock;

use ferrite_arch::general::relative_long_address;
use ferrite_isa::S370_TABLES;
use ferrite_mem::MainStorage;

use crate::compare::{Referenced, Used};
use crate::cpu::{ADDR_MASK, Cpu, Exec, Extent, ProgramException as P, Stop, exc};
use crate::psw::Psw;

mod fast;
pub(crate) use fast::{
    Op, STOPPED, Stepper, dispatch, handler, long_form, named, runner, stepper, unhandled,
};

/// Bytes per unit of operation of COMPARE LOGICAL LONG (model choice, as
/// observed on the oracle).
const CLCL_UNIT: u32 = 0x700;

/// The block within which every byte has the access checks of the first
/// (the unit of storage keys and the smallest page).
const BLOCK: u32 = 0x800;

/// Condition code of a comparison (0 equal, 1 low, 2 high).
/// The index of `execute-extensions` in the facility catalogue.
static EXECUTE_EXTENSIONS: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "execute-extensions")
        .map(|f| f.index)
});

/// The address of the target of EXECUTE RELATIVE LONG at the address
/// `ia`: "the contents of the RI2 field are a signed binary integer
/// specifying the number of halfwords that is added to the address of
/// the instruction" (SA22-7832-12, p. 7-255).
pub(crate) fn execute_relative_long_target(insn: &[u8; 6], ia: u32) -> u32 {
    let i2 = i32::from_be_bytes([insn[2], insn[3], insn[4], insn[5]]);
    relative_long_address(u64::from(ia), i2, crate::x370::MODE) as u32
}

fn cc_compare<T: Ord>(a: T, b: T) -> u8 {
    match a.cmp(&b) {
        Ordering::Equal => 0,
        Ordering::Less => 1,
        Ordering::Greater => 2,
    }
}

/// Condition code of a signed result (0 zero, 1 negative, 2 positive).
fn cc_signed(v: i64) -> u8 {
    cc_compare(v, 0)
}

/// Condition code of a logical operation result (0 zero, 1 not zero).
fn cc_zero(v: u32) -> u8 {
    u8::from(v != 0)
}

/// Operand fields of the instruction formats.
struct Fields {
    r1: usize,
    r2: usize,
    b2: usize,
    d2: u32,
    b4: usize,
    d4: u32,
}

impl Fields {
    fn new(insn: &[u8; 6]) -> Self {
        Self {
            r1: usize::from(insn[1] >> 4),
            r2: usize::from(insn[1] & 0xF),
            b2: usize::from(insn[2] >> 4),
            d2: (u32::from(insn[2] & 0xF) << 8) | u32::from(insn[3]),
            b4: usize::from(insn[4] >> 4),
            d4: (u32::from(insn[4] & 0xF) << 8) | u32::from(insn[5]),
        }
    }
}

impl Cpu {
    fn even(r: usize) -> Exec {
        if r & 1 != 0 {
            Err(exc(P::Specification))
        } else {
            Ok(())
        }
    }

    pub(crate) fn overflow(&mut self) -> Exec {
        self.psw.cc = 3;
        if self.psw.program_mask & Psw::FIXED_POINT_OVERFLOW != 0 {
            Err(exc(P::FixedPointOverflow))
        } else {
            Ok(())
        }
    }

    /// Signed add (GA22-7000-10, "Add", p. 7-7).
    fn add_signed(&mut self, r1: usize, b: i32) -> Exec {
        let (sum, overflow) = (self.gpr[r1] as i32).overflowing_add(b);
        self.gpr[r1] = sum as u32;
        if overflow {
            return self.overflow();
        }
        self.psw.cc = cc_signed(sum.into());
        Ok(())
    }

    /// Signed subtract (GA22-7000-10, "Subtract").
    fn sub_signed(&mut self, r1: usize, b: i32) -> Exec {
        let (diff, overflow) = (self.gpr[r1] as i32).overflowing_sub(b);
        self.gpr[r1] = diff as u32;
        if overflow {
            return self.overflow();
        }
        self.psw.cc = cc_signed(diff.into());
        Ok(())
    }

    /// Logical add: cc 0 zero, 1 not zero, 2 zero with carry, 3 not zero
    /// with carry (GA22-7000-10, "Add Logical").
    fn add_logical(&mut self, r1: usize, b: u32) {
        let (sum, carry) = self.gpr[r1].overflowing_add(b);
        self.gpr[r1] = sum;
        self.psw.cc = u8::from(sum != 0) | (u8::from(carry) << 1);
    }

    /// Logical subtract: the second operand's ones complement and a one
    /// are added (GA22-7000-10, "Subtract Logical").
    fn sub_logical(&mut self, r1: usize, b: u32) {
        let (t, c1) = self.gpr[r1].overflowing_add(!b);
        let (diff, c2) = t.overflowing_add(1);
        self.gpr[r1] = diff;
        self.psw.cc = u8::from(diff != 0) | (u8::from(c1 || c2) << 1);
    }

    /// A successful branch, a PER event (p. 4-19).
    pub(crate) fn branch(&mut self, target: u32) {
        self.psw.address = target & ADDR_MASK;
        self.per_branch();
    }

    pub(crate) fn condition(&self, mask: usize) -> bool {
        mask & (8 >> self.psw.cc) != 0
    }

    /// BAL/BALR link information: ILC, cc, program mask and the updated
    /// instruction address (GA22-7000-10, "Branch and Link").
    fn link_bc(&self) -> u32 {
        (u32::from(self.psw.ilc) << 30)
            | (u32::from(self.psw.cc) << 28)
            | (u32::from(self.psw.program_mask) << 24)
            | self.psw.address
    }

    fn pair(&self, r: usize) -> u64 {
        (u64::from(self.gpr[r]) << 32) | u64::from(self.gpr[r + 1])
    }

    fn set_pair(&mut self, r: usize, v: u64) {
        self.gpr[r] = (v >> 32) as u32;
        self.gpr[r + 1] = v as u32;
    }

    /// Executes the operation of a fetched instruction at `ia`. The PSW
    /// address already points to the next sequential instruction.
    pub(crate) fn operation(&mut self, mem: &MainStorage, insn: &[u8; 6], ia: u32) -> Exec {
        let op = insn[0];
        // An instruction without a stepper (crate::general::stepper), or
        // the target of EXECUTE.
        crate::stats::count_insn(insn);
        // The frequent instructions have handlers of their own.
        if let Some((handler, fields)) = handler(insn) {
            return handler(self, mem, fields);
        }
        // Where two instructions have one operation code, the one whose
        // facility is installed (X'84' and X'85'). The operation code's
        // second part is in the second byte, or in the sixth (X'E3',
        // X'EB').
        let catalogue = S370_TABLES.lookup_for(op, S370_TABLES.second_byte(insn), &self.facilities);
        // Not an S/370 instruction (GA22-7000-10, "Operation Exception",
        // p. 6-21), or privileged in the problem state ("Privileged-
        // Operation Exception", p. 6-23).
        let Some(entry) = catalogue else {
            return Err(exc(P::Operation));
        };
        // An instruction of a facility that is not installed is not an
        // instruction of this CPU either (p. 6-21; D56): the facilities of
        // the configuration (`Cpu::facilities`).
        if !self.facilities.contains(entry.facility.index) {
            self.note_not_installed(entry.facility, ia, insn);
            return Err(exc(P::Operation));
        }
        // Unless the virtual-machine extended-facility assist executes
        // one of the twelve MVS-dependent instructions (GA22-7072-0,
        // p. 12; D119): with `mvs-assists` not installed they are
        // operation exceptions above, so its CR6 bit 29 has no effect.
        if self.psw.problem
            && entry.privileged
            && !self.extended_facility_assisted(entry.facility.index)
        {
            return Err(exc(P::PrivilegedOperation));
        }

        let f = Fields::new(insn);
        let (r1, r3) = (f.r1, f.r2);
        let x2 = f.r2;
        let rx = || self.effective(x2, f.b2, f.d2);
        let rs = || self.effective(0, f.b2, f.d2);

        match op {
            // ---------------------------------------------------------
            // RR format
            // ---------------------------------------------------------
            // SVC: the interruption code is instruction bits 8-15.
            0x0A => return Err(Stop::SupervisorCall(insn[1])),
            // ---------------------------------------------------------
            // RX format
            // ---------------------------------------------------------
            // EX (p. 7-19)
            0x44 => self.execute_target(mem, r1, rx())?,
            // ---------------------------------------------------------
            // RS and SI formats
            // ---------------------------------------------------------
            // LPSW (p. 10-21): doubleword-aligned operand. An invalid new
            // PSW causes an early specification exception with ILC 0, and
            // the invalid PSW is stored as the old PSW (pp. 6-7, 6-9).
            0x82 => {
                let ea = rs();
                if ea & 7 != 0 {
                    return Err(exc(P::Specification));
                }
                // LPSW serializes (p. 5-33); its operand may be fetched
                // before the earlier stores complete (p. 5-34).
                self.serialize();
                let mut b = [0u8; 8];
                self.fetch(mem, ea, &mut b)?;
                let ilc = self.psw.ilc;
                // CP's time up to a virtual machine's dispatch, for the
                // timer assist.
                self.vm_timer_assist_enters(mem, b[1] & 0x01 != 0);
                self.psw = Psw::from_bytes(b);
                // Model choice: the ILC field keeps the last instruction's.
                self.psw.ilc = ilc;
                if !self.accepts(&self.psw) {
                    return Err(Stop::Exception(P::Specification, 0));
                }
            }
            // Instructions beyond S/370 (`crate::x370`): those of
            // ESA/390's immediate-and-relative-instruction facility, and
            // IPM and DXR of 370-XA.
            0x71 | 0x84 | 0x85 | 0xA7 => self.immediate_and_relative(mem, insn, ia)?,
            // The mode instructions: TAM, SAM24, SAM31; BSM, BASSM. The
            // sort instructions (`crate::x370::sort`): UPT and CFC.
            0x01 if insn[1] == 0x02 => self.update_tree(mem)?,
            0xB2 if insn[1] == 0x1A => self.compare_and_form_codeword(mem, insn)?,
            0xB2 if insn[1] == 0x63 => self.compression_call(mem, insn)?,
            0x01 => self.addressing_mode(insn)?,
            0x0B | 0x0C => self.branch_and_set_mode(insn)?,
            0xB2 if matches!(insn[1], 0x22 | 0x2D | 0x44 | 0x45 | 0x52) => self.x370_rre(insn)?,
            // The floating-point-support sign handling
            // (`crate::x370::fps`): LPDFR, LNDFR, CPSDR, LCDFR.
            0xB3 if matches!(insn[1], 0x70..=0x73) => self.sign_handling(insn)?,
            // HFP multiply-and-add/subtract (`crate::x370::hfp`):
            // MAER, MSER, MADR, MSDR; MAE, MSE, MAD, MSD.
            0xB3 if matches!(insn[1], 0x2E | 0x2F | 0x3E | 0x3F) => self.multiply_add(mem, insn)?,
            0xED if matches!(insn[5], 0x2E | 0x2F | 0x3E | 0x3F) => self.multiply_add(mem, insn)?,
            // The HFP unnormalized extensions: MAYLR, MYLR, MAYR, MYR,
            // MAYHR, MYHR; MAYL, MYL, MAY, MY, MAYH, MYH.
            0xB3 if matches!(insn[1], 0x38..=0x3D) => self.multiply_unnormalized(mem, insn)?,
            0xED if matches!(insn[5], 0x38..=0x3D) => self.multiply_unnormalized(mem, insn)?,
            // The HFP extensions (`crate::x370::hfpx`): the extended
            // format's instructions, the conversions, MEER, and LDE, LXD,
            // LXE, SQE, SQD, MEE.
            0xB3 if matches!(
                insn[1],
                0x24..=0x26 | 0x36 | 0x37 | 0x60..=0x63 | 0x66 | 0x67 | 0x69 | 0x77 | 0x7F
                    | 0xB4..=0xB6 | 0xB8..=0xBA
            ) =>
            {
                self.hfp_extensions_rr(insn)?
            }
            0xED if matches!(insn[5], 0x24..=0x26 | 0x34 | 0x35 | 0x37) => {
                self.hfp_extensions_rx(mem, insn)?
            }
            // The binary floating point (`crate::x370::bfp`): the
            // floating-point-control register's SRNM, STFPC, LFPC, SFPC and
            // EFPC, and the instructions that do not round.
            0xB2 if matches!(insn[1], 0x99 | 0x9C | 0x9D | 0xB8) => {
                self.fpc_instruction(mem, insn)?
            }
            0xB3 if matches!(insn[1], 0x84 | 0x8C) => self.fpc_instruction(mem, insn)?,
            // The IEEE-exception simulation: LFAS, SFASR.
            0xB2 if insn[1] == 0xBD => self.fpc_and_signal(mem, insn)?,
            0xB3 if insn[1] == 0x85 => self.fpc_and_signal(mem, insn)?,
            0xB3 if matches!(
                insn[1],
                0x00..=0x06 | 0x08 | 0x09 | 0x10..=0x13 | 0x18 | 0x19 | 0x40..=0x43 | 0x48 | 0x49
            ) =>
            {
                self.bfp_exact_rr(insn)?
            }
            0xED if matches!(insn[5], 0x04..=0x06 | 0x08 | 0x09 | 0x10..=0x12 | 0x18 | 0x19) => {
                self.bfp_exact_rx(mem, insn)?
            }
            // Those that round: the arithmetic and the square root, MULTIPLY
            // AND ADD/SUBTRACT, LOAD ROUNDED, and the instructions between
            // a number and an integer.
            0xB3 if matches!(
                insn[1],
                0x07 | 0x0A..=0x0D | 0x14..=0x17 | 0x1A..=0x1D | 0x4A..=0x4D
            ) =>
            {
                self.bfp_arithmetic(mem, insn)?
            }
            0xED if matches!(insn[5], 0x07 | 0x0A..=0x0D | 0x14 | 0x15 | 0x17 | 0x1A..=0x1D) => {
                self.bfp_arithmetic(mem, insn)?
            }
            0xB3 if matches!(insn[1], 0x0E | 0x0F | 0x1E | 0x1F) => {
                self.bfp_multiply_add(mem, insn)?
            }
            0xED if matches!(insn[5], 0x0E | 0x0F | 0x1E | 0x1F) => {
                self.bfp_multiply_add(mem, insn)?
            }
            0xB3 if matches!(insn[1], 0x44..=0x46) => self.bfp_load_rounded(insn)?,
            0xB3 if matches!(
                insn[1],
                0x47 | 0x57 | 0x5F | 0x90..=0x92 | 0x94..=0x96 | 0x98..=0x9A | 0x9C..=0x9E
            ) =>
            {
                self.bfp_integer(insn)?
            }
            0xB3 if matches!(insn[1], 0x53 | 0x5B) => self.bfp_divide_to_integer(insn)?,
            // Those with storage operands of any length: CLCLE, MVCLE;
            // CKSM, MVST, CLST, SRST, TRE, CUUTF, CUTFU.
            0xA8 | 0xA9 => self.long_extended(mem, insn)?,
            // The rest of N3 (`crate::x370::n3`): ALCR, SLBR, MLR, DLR,
            // LRVR, EPSW; ALC, SLB, ML, DL, LRV, LRVH, STRV, STRVH; RLL;
            // LARL, BRCL, BRASL. Extended-translation facility 2
            // (`crate::x370::etf2`): TRTT, TRTO, TROT, TROO; MVCLU,
            // CLCLU; TP; PKU, UNPKU, PKA, UNPKA.
            0xB9 if matches!(insn[1], 0x90..=0x93) => self.translate_characters(mem, insn)?,
            // Extended-translation facility 3 and the parsing-enhancement
            // facility (`crate::x370::etf3`).
            0xB9 if matches!(insn[1], 0xB0..=0xB3 | 0xBD..=0xBF) => {
                self.extended_translation_3(mem, insn)?
            }
            0xD0 => self.translate_and_test_reverse(mem, insn)?,
            0xEB if matches!(insn[5], 0x8E | 0x8F) => self.long_unicode(mem, insn)?,
            0xEB if insn[5] == 0xC0 => self.test_decimal(mem, insn)?,
            0xE1 | 0xE2 | 0xE9 | 0xEA => self.pack_unpack(mem, insn)?,
            // What z/Architecture alone has (`crate::x370::z`): the
            // halfword immediates of X'A5', the long-displacement
            // facility's forms of RX instructions, MSY and LB, and the
            // extended-immediate facility's instructions.
            0xB9 if matches!(insn[1], 0x26 | 0x27 | 0x94 | 0x95) => {
                self.extended_immediate_rre(insn)?
            }
            // The distinct-operands facility (`crate::x370::distinct`):
            // ARK, SRK, ALRK, SLRK, NRK, ORK, XRK; AHIK, ALHSIK; SRAK,
            // SLAK, SRLK, SLLK.
            0xB9 if matches!(insn[1], 0xF4 | 0xF6..=0xFB) => self.distinct_operands_rrf(insn)?,
            0xEC if matches!(insn[5], 0xD8 | 0xDA) => self.distinct_operands_immediate(insn)?,
            0xEB if matches!(insn[5], 0xDC..=0xDF) => self.distinct_operands_shift(insn)?,
            // The load/store-on-condition facility 1
            // (`crate::x370::onc`): LOCR; LOC, STOC.
            0xB9 if insn[1] == 0xF2 => self.load_on_condition_register(insn),
            0xEB if matches!(insn[5], 0xF2 | 0xF3) => self.on_condition_storage(mem, insn)?,
            // The interlocked-access facility 1
            // (`crate::x370::interlocked`): LAA, LAAL, LAN, LAX, LAO;
            // LPD.
            0xEB if matches!(insn[5], 0xF4 | 0xF6..=0xF8 | 0xFA) => {
                self.load_and_update(mem, insn)?
            }
            0xC8 if insn[1] & 0xF == 0x4 => self.load_pair_disjoint(mem, insn)?,
            // The compare-and-swap-and-store facility
            // (`crate::x370::csst`).
            0xC8 if insn[1] & 0xF == 0x2 => self.compare_and_swap_and_store(mem, insn)?,
            // The general-instructions extension (`crate::x370::gie`):
            // compare and branch, compare and trap, storage operands
            // relative to the instruction, MSFI, the immediate operands
            // for storage; PFD and PFDRL do nothing, and MFY and MHY are
            // M and MH with the format RXY.
            0xB9 if matches!(insn[1], 0x72 | 0x73) => self.compare_and_trap(insn)?,
            // The message-security assist (`crate::x370::msa`): KMAC, KM,
            // KMC, KIMD and KLMD, PCKMO of its extension 3, KMF, KMO,
            // KMCTR and PCC of its extension 4, and PRNO of its extensions
            // 5 and 7.
            0xB9 if matches!(
                insn[1],
                0x1E | 0x2A | 0x2B | 0x2D | 0x2E | 0x2F | 0x3E | 0x3F
            ) =>
            {
                self.message_security(mem, insn)?
            }
            0xB9 if insn[1] == 0x28 => self.pckmo(mem)?,
            0xB9 if insn[1] == 0x2C => self.pcc(mem)?,
            0xB9 if insn[1] == 0x3C => self.prno(mem, insn)?,
            0xEC if matches!(insn[5], 0x72 | 0x73) => self.compare_and_trap(insn)?,
            0xEC => self.compare_and_branch(insn, ia)?,
            // EXRL
            0xC6 if insn[1] & 0xF == 0x0 => {
                self.execute_target(mem, r1, execute_relative_long_target(insn, ia))?;
            }
            0xC4 | 0xC6 => self.relative_long_storage(mem, insn, ia)?,
            0xC2 if insn[1] & 0xF == 0x1 => self.multiply_single_immediate(insn)?,
            0xE5 if insn[1] >= 0x40 => self.storage_halfword_immediate(mem, insn)?,
            0xEB if matches!(insn[5], 0x6A | 0x6E | 0x7A | 0x7E) => {
                self.add_to_storage(mem, insn)?
            }
            0xE3 if insn[5] == 0x36 => {}
            0xB9 => self.n3_rre(insn)?,
            0xA5 => self.halfword_immediate(insn)?,
            0xE3 if matches!(insn[5], 0x12 | 0x94 | 0x95) => {
                self.extended_immediate_rxy(mem, insn)?
            }
            0xE3 if matches!(insn[5], 0x51 | 0x76) => self.long_displacement_own(mem, insn)?,
            0xE3 if matches!(insn[5], 0x06 | 0x26 | 0x50 | 0x54..=0x5C | 0x5E | 0x5F | 0x78..=0x7C) => {
                long_form(self, mem, insn)?
            }
            0xE3 => self.n3_rxy(mem, insn)?,
            0xEB => self.n3_rsy(insn)?,
            0xC0 if matches!(insn[1] & 0xF, 0x0 | 0x4 | 0x5) => self.relative_long(insn, ia)?,
            0xC0 | 0xC2 => self.extended_immediate(insn)?,
            0xB2 if matches!(insn[1], 0x41 | 0x55 | 0x57 | 0x5D | 0x5E | 0xA5..=0xA7) => {
                self.x370_storage(mem, insn)?
            }
            // Control instructions (chapter 10)
            0x08 | 0x09 | 0x80 | 0xAC | 0xAD | 0xAE | 0xB2 | 0xB6 | 0xB7 | 0xD9..=0xDB | 0xE5 => {
                self.control(mem, insn, rs())?
            }
            // The CP assist (`crate::cpa`).
            0xE6 => self.cp_assist(mem, insn)?,
            // X'75', Hercules' TCP/IP instruction (`crate::tcpip`).
            0x75 => self.tcpip(mem, x2, f.b2, f.d2)?,
            // DIAGNOSE (p. 10-5; `crate::diagnose`): its code is the
            // halfword of bytes 2-3, by VM's convention.
            0x83 => {
                let code = u32::from(u16::from_be_bytes([insn[2], insn[3]]));
                self.diagnose(mem, r1, r3, code)?
            }
            // I/O instructions (chapter 13)
            0x9C..=0x9F => {
                let op = u16::from_be_bytes([insn[0], insn[1] & 0x01]);
                self.io_instruction(mem, op, rs())?
            }
            // LRA (RX format)
            0xB1 => self.load_real_address(mem, r1, rx())?,
            // ---------------------------------------------------------
            // SS format
            // ---------------------------------------------------------
            0xE8 => {
                let a1 = self.effective(0, f.b2, f.d2);
                let a2 = self.effective(0, f.b4, f.d4);
                self.storage_storage(mem, op, u32::from(insn[1]) + 1, a1, a2)?;
            }
            0xF1..=0xF3 => {
                let a1 = self.effective(0, f.b2, f.d2);
                let a2 = self.effective(0, f.b4, f.d4);
                let l1 = u32::from(insn[1] >> 4) + 1;
                let l2 = u32::from(insn[1] & 0xF) + 1;
                self.decimal_move(mem, op, a1, l1, a2, l2)?;
            }
            // ED, EDMK (pp. 8-6, 8-9)
            0xDE | 0xDF => {
                let a1 = self.effective(0, f.b2, f.d2);
                let a2 = self.effective(0, f.b4, f.d4);
                self.edit(mem, op == 0xDF, u32::from(insn[1]) + 1, a1, a2)?;
            }
            // SRP (p. 8-10): L1 and the rounding digit I3; the second-operand
            // address is the shift value.
            0xF0 => {
                let a1 = self.effective(0, f.b2, f.d2);
                let shift = self.effective(0, f.b4, f.d4);
                let l1 = u32::from(insn[1] >> 4) + 1;
                self.shift_and_round(mem, a1, l1, insn[1] & 0xF, shift)?;
            }
            // ZAP, CP, AP, SP, MP, DP
            0xF8..=0xFD => {
                let a1 = self.effective(0, f.b2, f.d2);
                let a2 = self.effective(0, f.b4, f.d4);
                let l1 = u32::from(insn[1] >> 4) + 1;
                let l2 = u32::from(insn[1] & 0xF) + 1;
                self.decimal(mem, op, a1, l1, a2, l2)?;
            }
            _ => {
                return Err(
                    self.unimplemented(format!("{} ({}) at {ia:06X}", entry.mnemonic, entry.name))
                );
            }
        }
        Ok(())
    }

    /// Registers R1 through R3, wrapping around from 15 to 0.
    /// Whether `len` bytes from the logical address `addr` lie in one 2K
    /// block, whose bytes all pass or fail the access checks alike.
    fn in_block(addr: u32, len: u32) -> bool {
        (addr & 0x7FF) + len <= 0x800
    }

    fn range(r1: usize, r3: usize) -> impl Iterator<Item = usize> {
        let n = (r3 + 16 - r1) % 16 + 1;
        (0..n).map(move |i| (r1 + i) % 16)
    }

    /// DIVIDE: remainder to R1, quotient to R1+1. A zero divisor or a
    /// quotient outside 32 bits suppresses the operation (p. 7-17, p. 6-20).
    fn divide(&mut self, r1: usize, divisor: i32) -> Exec {
        let dividend = self.pair(r1) as i64;
        let divisor = i64::from(divisor);
        let (Some(q), Some(r)) = (dividend.checked_div(divisor), dividend.checked_rem(divisor))
        else {
            return Err(exc(P::FixedPointDivide));
        };
        let Ok(q) = i32::try_from(q) else {
            return Err(exc(P::FixedPointDivide));
        };
        self.gpr[r1] = r as i32 as u32;
        self.gpr[r1 + 1] = q as u32;
        Ok(())
    }

    /// Operand registers of MOVE LONG and COMPARE LOGICAL LONG: addresses
    /// in bits 8-31 of R1 and R2, lengths in bits 8-31 of R1+1 and R2+1, and
    /// the padding byte in bits 0-7 of R2+1. R1 and R2 must be even.
    fn long_operands(&self, r1: usize, r2: usize) -> Exec<(u32, u32, u32, u32, u8)> {
        Self::even(r1)?;
        Self::even(r2)?;
        Ok((
            self.gpr[r1] & ADDR_MASK,
            self.gpr[r1 + 1] & ADDR_MASK,
            self.gpr[r2] & ADDR_MASK,
            self.gpr[r2 + 1] & ADDR_MASK,
            (self.gpr[r2 + 1] >> 24) as u8,
        ))
    }

    /// Updates the operand registers of MOVE LONG and COMPARE LOGICAL LONG:
    /// bits 0-7 of R1 and R2 become zero, bits 0-7 of R1+1 and R2+1 are
    /// unchanged (pp. 7-16, 7-25).
    fn set_long_operands(&mut self, r1: usize, a1: u32, l1: u32, r2: usize, a2: u32, l2: u32) {
        self.gpr[r1] = a1;
        self.gpr[r1 + 1] = (self.gpr[r1 + 1] & !ADDR_MASK) | l1;
        self.gpr[r2] = a2;
        self.gpr[r2 + 1] = (self.gpr[r2 + 1] & !ADDR_MASK) | l2;
    }

    /// MOVE LONG (GA22-7000-10, pp. 7-24 to 7-27). The bytes are moved left
    /// to right, and the first operand is padded when the second is shorter.
    ///
    /// Model choices, as observed on the oracle (the amount of data per unit
    /// of operation is not architected, pp. 5-9, 5-10; the condition code
    /// is unpredictable after an interruption, p. 7-25):
    /// - each byte is a unit of operation: when an access exception ends
    ///   the operation, the registers show the bytes moved;
    /// - the registers and the condition code are set once the first byte
    ///   has been moved; an access exception for the first byte leaves
    ///   them unchanged.
    ///
    /// The instruction is interrupted between units only by a storage
    /// compare that stops (D218 Q4 (b)): after the unit whose fetch or
    /// store it matched, with the registers so far and the PSW at the
    /// instruction, which the next start executes from there. No
    /// interruption can become pending during it.
    fn move_long(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        let (mut a1, mut l1, mut a2, mut l2, pad) = self.long_operands(r1, r2)?;
        // Destructive overlap (programming note 6, pp. 7-26, 7-27): op1
        // would be used as a source after data was moved into it. Only the
        // participating part of op2 counts; a move of at most one byte is
        // never destructive.
        let n = l1.min(l2);
        if n > 1 {
            let last = (a2 + n - 1) & ADDR_MASK;
            let (left, right) = (a1 <= a2, a1 > last);
            let moves = if last < a2 {
                left && right
            } else {
                left || right
            };
            if !moves {
                self.set_long_operands(r1, a1, l1, r2, a2, l2);
                self.psw.cc = 3;
                return Ok(());
            }
        }
        let cc = cc_compare(l1, l2);
        let original = l1;
        // The bytes moved when the CPU last made known that it goes on
        // (`lead.rs`).
        let mut told = 0;
        // Whether a storage compare that stops ended the operation after
        // the unit it matched.
        let mut interrupted = false;
        // By chunks up to the end of a 2K block of either operand, within
        // which the access checks of the first byte are those of each: in
        // the order of the bytes, the second operand's fetch, then the
        // first operand's store. An exception thus comes at the first byte
        // of a chunk, as in a byte loop.
        let outcome = loop {
            if l1 == 0 {
                break Ok(());
            }
            let mut n = l1.min(BLOCK - a1 % BLOCK);
            let src = if l2 > 0 {
                n = n.min(l2).min(BLOCK - a2 % BLOCK);
                match self.access(mem, a2, false) {
                    Ok(s) => Some(s),
                    Err(e) => break Err(e),
                }
            } else {
                None
            };
            // A store with an access exception is no storage-alteration
            // event (p. 4-19), those of the units before it are (p. 4-21,
            // rules 2 to 4). For an addressing or protection exception,
            // termination for PER (rule 4), a model may indicate it all
            // the same (the figure on p. 4-22, note 2); Ferrite does not.
            let seen = self.per_store_area.get();
            let dst = match self.access(mem, a1, true) {
                Ok(d) => d,
                Err(e) => {
                    self.per_store_area.set(seen);
                    break Err(e);
                }
            };
            // The storage compares (D218): a byte whose fetch or store
            // a compare that stops matches ends the chunk, its unit the
            // operation's last.
            if self.tests.storage {
                let fetched = src.and_then(|s| self.storage_stop_at(a2, s, n, Referenced::Fetch));
                let stored = self.storage_stop_at(a1, dst, n, Referenced::Store);
                if let Some(k) = fetched.into_iter().chain(stored).min() {
                    n = k + 1;
                    interrupted = true;
                }
                if let Some(s) = src {
                    self.storage_reference(a2, s, n, Referenced::Fetch);
                }
                self.storage_reference(a1, dst, n, Referenced::Store);
            }
            if self.per.get().is_some() {
                for k in 1..n {
                    self.per_store((a1 + k) & ADDR_MASK);
                }
            }
            match src {
                Some(s) => {
                    let _ = mem.copy_forward(dst, s, u64::from(n));
                    let _ = mem.mark(s, false);
                }
                None => {
                    let _ = mem.pad(dst, u64::from(n), pad);
                }
            }
            let _ = mem.mark(dst, true);
            self.per_stored.set(true);
            a1 = (a1 + n) & ADDR_MASK;
            l1 -= n;
            if l2 > 0 {
                a2 = (a2 + n) & ADDR_MASK;
                l2 -= n;
            }
            if original - l1 - told >= crate::lead::UNIT {
                told = original - l1;
                self.lead_unit();
            }
            if interrupted {
                break Ok(());
            }
        };
        if outcome.is_ok() || l1 != original {
            self.set_long_operands(r1, a1, l1, r2, a2, l2);
            self.psw.cc = cc;
        }
        if interrupted && l1 != 0 {
            self.psw.address = self.tests.at;
        }
        if outcome.is_err() && l1 != original {
            self.per_partial();
        }
        outcome
    }

    /// COMPARE LOGICAL LONG (GA22-7000-10, pp. 7-15, 7-16). The shorter
    /// operand is padded on the right. The operation ends at the first
    /// unequal byte, which the addresses then designate.
    ///
    /// Model choice, as observed on the oracle: a unit of operation is
    /// [`CLCL_UNIT`] bytes. When an access exception ends the operation, the
    /// registers show the units completed, and the condition code is
    /// unchanged. A storage compare that stops interrupts it at the end of
    /// the unit with the fetch it matched (D218 Q4 (b)), with the
    /// registers so far, the condition code unchanged and the PSW at the
    /// instruction, which the next start executes from there.
    fn compare_logical_long(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        let (mut a1, mut l1, mut a2, mut l2, pad) = self.long_operands(r1, r2)?;
        let start = (a1, l1, a2, l2);
        let mut compared = 0u32;
        // The bytes compared at the end of the unit with a fetch that a
        // storage compare that stops matched.
        let mut stop_at: Option<u32> = None;
        // The bytes compared when the CPU last made known that it goes
        // on (`lead.rs`).
        let mut told = 0;
        // By chunks up to the end of a 2K block of either operand, within
        // which the access checks of the first byte are those of each: in
        // the order of the bytes, the first operand, then the second. An
        // exception thus comes at the first byte of a chunk, as in a byte
        // loop.
        let outcome = loop {
            if l1 == 0 && l2 == 0 {
                break Ok(Some(0));
            }
            let mut n = u32::MAX;
            if l1 > 0 {
                n = n.min(l1).min(BLOCK - a1 % BLOCK);
            }
            if l2 > 0 {
                n = n.min(l2).min(BLOCK - a2 % BLOCK);
            }
            let x = if l1 > 0 {
                match self.access(mem, a1, false) {
                    Ok(x) => Some(x),
                    Err(e) => break Err(e),
                }
            } else {
                None
            };
            let y = if l2 > 0 {
                match self.access(mem, a2, false) {
                    Ok(y) => Some(y),
                    Err(e) => break Err(e),
                }
            } else {
                None
            };
            let len = u64::from(n);
            let unequal = match (x, y) {
                (Some(x), Some(y)) => mem.first_difference(x, y, len).ok().flatten(),
                (Some(x), None) => mem
                    .first_other(x, len, pad)
                    .ok()
                    .flatten()
                    .map(|(k, b)| (k, b, pad)),
                (None, Some(y)) => mem
                    .first_other(y, len, pad)
                    .ok()
                    .flatten()
                    .map(|(k, b)| (k, pad, b)),
                (None, None) => None,
            };
            for abs in [x, y].into_iter().flatten() {
                let _ = mem.mark(abs, false);
            }
            let mut unequal = unequal;
            if self.tests.storage {
                // The bytes fetched, up to the unequal one; the unit with
                // the first that a compare that stops matches is the last.
                let m = unequal.map_or(n, |(k, _, _)| k as u32 + 1);
                if stop_at.is_none() {
                    let first = x.and_then(|x| self.storage_stop_at(a1, x, m, Referenced::Fetch));
                    let second = y.and_then(|y| self.storage_stop_at(a2, y, m, Referenced::Fetch));
                    if let Some(s) = first.into_iter().chain(second).min() {
                        stop_at = Some(((compared + s) / CLCL_UNIT + 1) * CLCL_UNIT);
                    }
                }
                let r = stop_at.map_or(m, |end| m.min(end - compared));
                if let Some(x) = x {
                    self.storage_reference(a1, x, r, Referenced::Fetch);
                }
                if let Some(y) = y {
                    self.storage_reference(a2, y, r, Referenced::Fetch);
                }
                // The unit ends before the unequal byte: the bytes up to
                // its end are equal.
                if r < m {
                    unequal = None;
                    n = r;
                }
            }
            let k = unequal.map_or(n, |(k, _, _)| k as u32);
            if l1 > 0 {
                a1 = (a1 + k) & ADDR_MASK;
                l1 -= k;
            }
            if l2 > 0 {
                a2 = (a2 + k) & ADDR_MASK;
                l2 -= k;
            }
            compared += k;
            if let Some((_, b1, b2)) = unequal {
                break Ok(Some(cc_compare(b1, b2)));
            }
            if compared - told >= crate::lead::UNIT {
                told = compared;
                self.lead_unit();
            }
            if stop_at == Some(compared) && (l1 > 0 || l2 > 0) {
                break Ok(None);
            }
        };
        match outcome {
            Ok(Some(cc)) => {
                self.set_long_operands(r1, a1, l1, r2, a2, l2);
                self.psw.cc = cc;
                Ok(())
            }
            Ok(None) => {
                self.set_long_operands(r1, a1, l1, r2, a2, l2);
                self.psw.address = self.tests.at;
                Ok(())
            }
            Err(e) => {
                // The registers at the end of the last unit completed.
                let done = compared / CLCL_UNIT * CLCL_UNIT;
                if done > 0 {
                    let (a1, l1, a2, l2) = start;
                    let (d1, d2) = (done.min(l1), done.min(l2));
                    self.set_long_operands(
                        r1,
                        (a1 + d1) & ADDR_MASK,
                        l1 - d1,
                        r2,
                        (a2 + d2) & ADDR_MASK,
                        l2 - d2,
                    );
                    self.per_partial();
                }
                Err(e)
            }
        }
    }

    /// Monitor event: the class to locations 148-149 and the monitor code
    /// to 156-159, then a program interruption that completes MONITOR CALL
    /// (GA22-7000-10, "Monitor Event", p. 6-21).
    fn monitor_event(&self, mem: &MainStorage, class: u8, code: u32) -> Exec {
        self.store_implicit(mem, 148, &[0, class])
            .map_err(|w| self.unimplemented(w))?;
        self.store_implicit(mem, 156, &(code & ADDR_MASK).to_be_bytes())
            .map_err(|w| self.unimplemented(w))?;
        Err(exc(P::MonitorEvent))
    }

    /// EXECUTE: the target is modified by R1 bits 24-31 and executed in
    /// place of EX; the instruction address and ILC stay those of EX
    /// (GA22-7000-10, "Execute", p. 7-19). EXECUTE RELATIVE LONG is the
    /// same with its target at a relative address, which is even always
    /// (SA22-7832-12, pp. 7-255 and 7-256). The instruction that R1
    /// makes of what is in storage is the target, and "an execute
    /// exception is recognized" when it is EXECUTE, or EXECUTE RELATIVE
    /// LONG on a CPU that has the execute-extensions facility; on one
    /// without it that is no instruction, and an operation exception.
    fn execute_target(&mut self, mem: &MainStorage, r1: usize, addr: u32) -> Exec {
        let fetched = self.fetch_text(mem, addr);
        // The target's instruction-fetching event goes by its address:
        // it is indicated also when an access exception prohibits the
        // fetch, which the manual calls unpredictable (pp. 4-19, 4-20;
        // model choice, as on the oracle), but not for an odd address.
        if addr & 1 == 0 {
            self.per_fetch(addr);
        }
        let (mut target, _) = fetched?;
        if r1 != 0 {
            target[1] |= self.gpr[r1] as u8;
        }
        let relative_long = target[0] == 0xC6
            && target[1] & 0xF == 0
            && EXECUTE_EXTENSIONS.is_some_and(|i| self.facilities.contains(i));
        if target[0] == 0x44 || relative_long {
            return Err(exc(P::Execute));
        }
        if let Some(step) = self.tests.record.recording() {
            step.executes(addr & ADDR_MASK, &target);
        }
        self.operation(mem, &target, addr)?;
        // Model choice: after the target completes, the (unarchitected) ILC
        // of the current PSW is the target's, as on the oracle.
        self.psw.ilc = (ferrite_isa::length(target[0]) / 2) as u8;
        Ok(())
    }

    /// SI-format storage instructions on one byte. Inlined into the
    /// handler of each, which gives its opcode.
    #[inline(always)]
    fn storage_immediate(&mut self, mem: &MainStorage, op: u8, i2: u8, addr: u32) -> Exec {
        match op {
            // TS: leftmost bit to the cc, byte set to ones (p. 7-38).
            // The fetch and the store are one interlocked update (p. 5-29).
            0x93 => {
                let abs = self.operand(mem, addr, 1, Used::Update)?;
                self.serialize();
                let b = mem.swap_u8(abs, 0xFF).unwrap_or(0);
                self.serialize();
                self.per_stored.set(true);
                self.psw.cc = b >> 7;
            }
            0x94 | 0x96 | 0x97 => {
                let abs = self.operand(mem, addr, 1, Used::Update)?;
                let b = mem.read_u8(abs).unwrap_or(0);
                let r = match op {
                    0x94 => b & i2,
                    0x96 => b | i2,
                    _ => b ^ i2,
                };
                let _ = mem.write_u8(abs, r);
                self.per_stored.set(true);
                self.psw.cc = u8::from(r != 0);
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// SS-format instructions with one length field: processed one byte at
    /// a time, so that overlapping operands behave as architected.
    ///
    /// Model choice, as on the oracle (operand access exceptions have no
    /// defined order, p. 6-31): MVN, MVZ, NC, OC and XC check the first
    /// operand for access before the second; MVC and MVCIN, like MVO, PACK
    /// and UNPK, the second before the first.
    fn storage_storage(&mut self, mem: &MainStorage, op: u8, len: u32, a1: u32, a2: u32) -> Exec {
        match op {
            // MVN, MVC, MVZ, NC, OC, XC
            0xD1..=0xD4 | 0xD6 | 0xD7 => {
                // The first operand of the others is an update (D218).
                let (src, dst) = if op == 0xD2 {
                    let src = self.extent(mem, a2, len, false)?;
                    (src, self.extent(mem, a1, len, true)?)
                } else {
                    let dst = self.extent_as(mem, a1, len, Used::Update)?;
                    (self.extent(mem, a2, len, false)?, dst)
                };
                // Byte by byte, left to right; the reference and change
                // bits once per block afterwards (the same bits). Operands
                // in one block each that do not overlap so that a byte is
                // stored before it is fetched go by blocks: the same.
                let mut nonzero = false;
                let blocks = match (src.single(), dst.single()) {
                    (Some((s, _)), Some((d, _))) if !(d > s && d < s + u64::from(len)) => {
                        Some((s, d))
                    }
                    _ => None,
                };
                if let Some((s, d)) = blocks {
                    let n = len as usize;
                    let mut b2 = [0u8; 256];
                    let mut r = [0u8; 256];
                    let _ = mem.read(s, &mut b2[..n]);
                    // MVC stores the second operand as it was read, with
                    // no copy (one of a length that the compiler does not
                    // know would be a call of memcpy).
                    if op != 0xD2 {
                        let _ = mem.read(d, &mut r[..n]);
                        for (b1, b2) in r[..n].iter_mut().zip(&b2[..n]) {
                            *b1 = match op {
                                0xD1 => (*b1 & 0xF0) | (b2 & 0x0F),
                                0xD3 => (*b1 & 0x0F) | (b2 & 0xF0),
                                0xD4 => *b1 & b2,
                                0xD6 => *b1 | b2,
                                _ => *b1 ^ b2,
                            };
                        }
                        nonzero = r[..n].iter().any(|&b| b != 0);
                    }
                    let result = if op == 0xD2 { &b2 } else { &r };
                    let _ = mem.write(d, &result[..n]);
                }
                if blocks.is_none() {
                    for (s, d) in src.addresses().zip(dst.addresses()) {
                        let b2 = mem.read_u8(s).unwrap_or(0);
                        let r = match op {
                            0xD2 => b2,
                            _ => {
                                let b1 = mem.read_u8(d).unwrap_or(0);
                                match op {
                                    0xD1 => (b1 & 0xF0) | (b2 & 0x0F),
                                    0xD3 => (b1 & 0x0F) | (b2 & 0xF0),
                                    0xD4 => b1 & b2,
                                    0xD6 => b1 | b2,
                                    _ => b1 ^ b2,
                                }
                            }
                        };
                        nonzero |= r != 0;
                        let _ = mem.write_u8(d, r);
                    }
                }
                src.mark(mem, false);
                dst.mark(mem, true);
                if len != 0 {
                    self.per_stored.set(true);
                }
                if matches!(op, 0xD4 | 0xD6 | 0xD7) {
                    self.psw.cc = u8::from(nonzero);
                }
            }
            // CLC. Model choice, as on the oracle: the operands are
            // accessed byte by byte as the comparison proceeds, the first
            // operand first, so that bytes to the right of the first
            // unequal byte are not accessed (they may or may not be,
            // p. 7-14; the operands have no defined order, pp. 6-32, 6-33).
            0xD5 => {
                // Operands in one block each: the checks of their first
                // bytes, in the same order, are those of all. With storage
                // compares the bytes go one by one, so that each compared
                // is one referenced (D218).
                if !self.tests.storage && Self::in_block(a1, len) && Self::in_block(a2, len) {
                    let x = self.access_cached(mem, a1, false)?;
                    let y = self.access_cached(mem, a2, false)?;
                    let _ = mem.mark(x, false);
                    let _ = mem.mark(y, false);
                    let mut cc = 0;
                    for i in 0..u64::from(len) {
                        cc = cc_compare(
                            mem.read_u8(x + i).unwrap_or(0),
                            mem.read_u8(y + i).unwrap_or(0),
                        );
                        if cc != 0 {
                            break;
                        }
                    }
                    self.psw.cc = cc;
                    return Ok(());
                }
                let mut cc = 0;
                for i in 0..len {
                    let x = self.fetch_byte(mem, a1.wrapping_add(i))?;
                    let y = self.fetch_byte(mem, a2.wrapping_add(i))?;
                    cc = cc_compare(x, y);
                    if cc != 0 {
                        break;
                    }
                }
                self.psw.cc = cc;
            }
            // TR, TRT: table bytes are accessed only when used. TR does not
            // change the cc; TRT sets it on completion only.
            0xDC | 0xDD => {
                // TRT accesses the first operand only up to the byte that
                // ends the operation, and only the table bytes it uses
                // (p. 7-40). Model choice, as on the oracle: an operand
                // within one 2K block, the first operand or the whole table,
                // is accessed before the operation. This is equivalent, as
                // the operation uses a byte of each and access is uniform
                // within a 2K block; the operands have no defined order
                // (pp. 6-32, 6-33).
                // With storage compares, TR's first operand is an update,
                // and no byte is accessed before it is used, so that each
                // compared is one referenced (D218): the same exceptions,
                // in the same order.
                let p1 = if op == 0xDC {
                    self.extent_as(mem, a1, len, Used::Update)?
                } else if self.tests.storage {
                    Extent::default()
                } else {
                    let within = |addr: u32, n: u32| (addr & 0x7FF) + n <= 0x800;
                    if within(a1, len) {
                        self.access_cached(mem, a1, false)?;
                    }
                    if within(a2, 256) {
                        self.access_cached(mem, a2, false)?;
                    }
                    Extent::default()
                };
                // A table in one block: one check for every byte used (each
                // operation uses one), and a table byte is read when used.
                // TRT uses the first byte of its first operand before the
                // table: that byte is checked first, as in the loop.
                let table = if !self.tests.storage && Self::in_block(a2, 256) {
                    if op == 0xDD {
                        self.access_cached(mem, a1, false)?;
                    }
                    Some(self.access_cached(mem, a2, false)?)
                } else {
                    None
                };
                if op == 0xDC && table.is_none() {
                    // TR: the table bytes are checked first, so that a
                    // nullifying exception leaves the first operand
                    // unchanged. The arguments are the same in both passes:
                    // each byte is replaced only after it has been used.
                    for a in p1.addresses() {
                        let arg = mem.read_u8(a)?;
                        let table = a2.wrapping_add(u32::from(arg));
                        self.extent_as(mem, table, 1, Used::Check(false))?;
                    }
                }
                let mut cc = 0;
                let mut found = None;
                let mut checked = p1.addresses();
                for i in 0..len as usize {
                    // TR has checked its operand already; TRT checks here.
                    let a = match checked.next() {
                        Some(a) => a,
                        None => self.access_cached(mem, a1.wrapping_add(i as u32), false)?,
                    };
                    let arg = Self::rd(mem, a);
                    let fb = match table {
                        Some(t) => Self::rd(mem, t + u64::from(arg)),
                        None => {
                            let t = self.extent(mem, a2.wrapping_add(u32::from(arg)), 1, false)?;
                            Self::rd(mem, t.first())
                        }
                    };
                    if op == 0xDC {
                        self.wr(mem, a, fb);
                    } else if fb != 0 {
                        found = Some((a1.wrapping_add(i as u32) & ADDR_MASK, fb));
                        cc = if i as u32 + 1 == len { 2 } else { 1 };
                        break;
                    }
                }
                if op == 0xDD {
                    if let Some((addr, fb)) = found {
                        self.gpr[1] = (self.gpr[1] & 0xFF00_0000) | addr;
                        self.gpr[2] = (self.gpr[2] & 0xFFFF_FF00) | u32::from(fb);
                    }
                    self.psw.cc = cc;
                }
            }
            // MVCIN: the second-operand address designates its rightmost byte.
            0xE8 => {
                let src = self.extent(mem, a2.wrapping_sub(len - 1) & ADDR_MASK, len, false)?;
                let dst = self.extent(mem, a1, len, true)?;
                // Model choice for overlapping operands (results are
                // unpredictable): op2 is fetched completely first. Each
                // part of an operand is read or written as one area, by
                // doublewords between its boundaries.
                let n = len as usize;
                let mut b = [0u8; 256];
                let mut at = 0;
                for (abs, k) in src.parts() {
                    let _ = mem.read(abs, &mut b[at..at + k as usize]);
                    at += k as usize;
                }
                b[..n].reverse();
                let mut at = 0;
                for (abs, k) in dst.parts() {
                    let _ = mem.write(abs, &b[at..at + k as usize]);
                    at += k as usize;
                }
                src.mark(mem, false);
                dst.mark(mem, true);
                self.per_stored.set(true);
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// MVO, PACK, UNPK: processed right to left, one byte at a time.
    fn decimal_move(
        &mut self,
        mem: &MainStorage,
        op: u8,
        a1: u32,
        l1: u32,
        a2: u32,
        l2: u32,
    ) -> Exec {
        // The addresses of each operand, right to left, without a list.
        // MVO's first operand is an update (D218).
        let src = self.extent(mem, a2, l2, false)?;
        let used = if op == 0xF1 {
            Used::Update
        } else {
            Used::Store
        };
        let dst = self.extent_as(mem, a1, l1, used)?;
        // Operands that do not overlap: the source read at once, the result
        // made in a buffer and stored at once, which is what the byte loop
        // gives them.
        let apart = |a: u32, n: u32, b: u32| b.wrapping_sub(a) & ADDR_MASK >= n;
        if apart(a1, l1, a2) && apart(a2, l2, a1) {
            let (n1, n2) = (l1 as usize, l2 as usize);
            let mut source = [0u8; 16];
            let mut at = 0;
            for (abs, n) in src.parts() {
                let _ = mem.read(abs, &mut source[at..at + n as usize]);
                let _ = mem.mark(abs, false);
                at += n as usize;
            }
            // The source bytes right to left, then zeros.
            let mut s = source[..n2]
                .iter()
                .rev()
                .copied()
                .chain(std::iter::repeat(0));
            let mut result = [0u8; 16];
            let rightmost = s.next().unwrap_or(0);
            match op {
                0xF1 => {
                    let last = dst.addresses().next_back().map_or(0, |a| Self::rd(mem, a));
                    result[n1 - 1] = (rightmost << 4) | (last & 0x0F);
                    let mut carry = rightmost >> 4;
                    for r in result[..n1 - 1].iter_mut().rev() {
                        let next = s.next().unwrap_or(0);
                        *r = (next << 4) | carry;
                        carry = next >> 4;
                    }
                }
                0xF2 => {
                    result[n1 - 1] = rightmost.rotate_left(4);
                    for r in result[..n1 - 1].iter_mut().rev() {
                        let lo = s.next().unwrap_or(0) & 0x0F;
                        let hi = s.next().unwrap_or(0) & 0x0F;
                        *r = (hi << 4) | lo;
                    }
                }
                _ => {
                    result[n1 - 1] = rightmost.rotate_left(4);
                    let mut digits = source[..n2.saturating_sub(1)]
                        .iter()
                        .rev()
                        .flat_map(|b| [b & 0x0F, b >> 4]);
                    for r in result[..n1 - 1].iter_mut().rev() {
                        *r = 0xF0 | digits.next().unwrap_or(0);
                    }
                }
            }
            let mut at = 0;
            for (abs, n) in dst.parts() {
                let _ = mem.write(abs, &result[at..at + n as usize]);
                let _ = mem.mark(abs, true);
                at += n as usize;
            }
            self.per_stored.set(true);
            return Ok(());
        }
        let mut s = src.addresses().rev().map(|a| Self::rd(mem, a));
        let mut d = dst.addresses().rev();
        match op {
            // MVO: second-operand digits shifted left one digit, the sign
            // of the first operand kept (p. 7-26).
            0xF1 => {
                let last = d.next().unwrap();
                let first_src = s.next().unwrap_or(0);
                self.wr(mem, last, (first_src << 4) | (Self::rd(mem, last) & 0x0F));
                let mut carry = first_src >> 4;
                for a in d {
                    let next = s.next().unwrap_or(0);
                    self.wr(mem, a, (next << 4) | carry);
                    carry = next >> 4;
                }
            }
            // PACK: zone and digit of the rightmost byte exchanged, then
            // two digits per byte (p. 7-29).
            0xF2 => {
                let last = d.next().unwrap();
                let b = s.next().unwrap_or(0);
                self.wr(mem, last, b.rotate_left(4));
                for a in d {
                    let lo = s.next().map_or(0, |b| b & 0x0F);
                    let hi = s.next().map_or(0, |b| b & 0x0F);
                    self.wr(mem, a, (hi << 4) | lo);
                }
            }
            // UNPK: zone and digit of the rightmost byte exchanged, then one
            // digit per byte with zone F (p. 7-39).
            0xF3 => {
                let last = d.next().unwrap();
                let b = s.next().unwrap_or(0);
                self.wr(mem, last, b.rotate_left(4));
                // Digits right to left; source bytes are read when needed.
                let mut digits = s.flat_map(|b| [b & 0x0F, b >> 4]);
                for a in d {
                    self.wr(mem, a, 0xF0 | digits.next().unwrap_or(0));
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

/// SHIFT LEFT SINGLE/DOUBLE: the sign is kept and the numeric bits are
/// shifted; overflow if a bit unlike the sign leaves bit position 1
/// (GA22-7000-10, pp. 7-32, 7-33). `width` is 32 or 64.
fn shift_left_arith(v: i64, n: u32, width: u32) -> (i64, bool) {
    let sign_bit = 1u64 << (width - 1);
    let mask = if width == 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    let raw = (v as u64) & mask;
    let sign = raw & sign_bit;
    let mut numeric = raw & !sign_bit;
    let mut overflow = false;
    for _ in 0..n {
        let out = numeric & (sign_bit >> 1);
        if (out != 0) != (sign != 0) {
            overflow = true;
        }
        numeric = (numeric << 1) & !sign_bit & mask;
    }
    let result = sign | numeric;
    let signed = if width == 64 {
        result as i64
    } else {
        i64::from(result as u32 as i32)
    };
    (signed, overflow)
}

/// CONVERT TO DECIMAL: 15 digits and a sign of 1100 (plus) or 1101 (minus).
fn to_packed(v: i32) -> [u8; 8] {
    let mut digits = i64::from(v).unsigned_abs();
    let mut nibbles = [0u8; 16];
    nibbles[15] = if v < 0 { 0xD } else { 0xC };
    for n in nibbles[..15].iter_mut().rev() {
        *n = (digits % 10) as u8;
        digits /= 10;
    }
    let mut out = [0u8; 8];
    for (i, o) in out.iter_mut().enumerate() {
        *o = (nibbles[2 * i] << 4) | nibbles[2 * i + 1];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decimal::decode;

    #[test]
    fn packed_round_trip() {
        let value = |b: &[u8]| decode(b).ok().map(|p| p.value());
        assert_eq!(to_packed(-12345), [0, 0, 0, 0, 0, 0x12, 0x34, 0x5D]);
        assert_eq!(value(&to_packed(i32::MIN)), Some(i128::from(i32::MIN)));
        assert_eq!(value(&[0, 0, 0, 0, 0, 0, 0x01, 0x2F]), Some(12));
        assert!(value(&[0, 0, 0, 0, 0, 0, 0x01, 0x29]).is_none());
        assert!(value(&[0, 0, 0, 0, 0, 0, 0x0A, 0x2C]).is_none());
    }

    #[test]
    fn shift_left_overflow() {
        assert_eq!(shift_left_arith(1, 30, 32), (1 << 30, false));
        assert_eq!(shift_left_arith(1, 31, 32), (0, true));
        assert_eq!(shift_left_arith(-1, 5, 32), (-32, false));
        // A zero unlike the sign leaves bit position 1: overflow.
        assert_eq!(
            shift_left_arith(i64::from(i32::MIN), 1, 32),
            (i64::from(i32::MIN), true)
        );
    }
}
