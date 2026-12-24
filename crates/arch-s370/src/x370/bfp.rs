//! ESA/390's binary floating point on an S/370 (SA22-7201-08, chapter
//! 19): the floating-point-control register with its five
//! instructions, and the instructions whose operands are binary
//! floating-point numbers.
//!
//! What they compute is in `ferrite_arch::bfp`; here are the operands,
//! the result's place, the register and the exceptions.
//!
//! "All BFP instructions are subject to the AFP-register-control bit,
//! bit 13 of control register 0 ... otherwise, a BFP-instruction data
//! exception, DXC 2, is recognized" (p. 19-15). It comes before the
//! specification exception for a register that is no pair (the manual
//! leaves the order open; the oracle has this one).

use std::sync::LazyLock;

use ferrite_arch::bfp::{self, Format, Method, Outcome, Rounding, fpc};
use ferrite_isa::FacilitySet;
use ferrite_mem::MainStorage;

use super::bfpe::CR0_AFP_REGISTER_CONTROL;
use crate::cpu::{Cpu, Exec, ProgramException as P, exc};
use crate::float;

/// The index of `binary-floating-point` in the facility catalogue.
static FACILITY: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "binary-floating-point")
        .map(|f| f.index)
});

/// Whether the binary floating point is among `facilities`: with it
/// there is the floating-point-control register, which gets every
/// data-exception code ([`Cpu::interrupt`]).
pub(crate) fn installed(facilities: &FacilitySet) -> bool {
    FACILITY.is_some_and(|i| facilities.contains(i))
}

/// The index of `floating-point-extension` in the facility catalogue.
static EXTENSION: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "floating-point-extension")
        .map(|f| f.index)
});

/// The data-exception code of a BFP instruction without the
/// AFP-register-control bit.
const DXC_BFP_INSTRUCTION: u8 = 0x02;

/// The data-exception code of LOAD FPC AND SIGNAL and SET FPC AND
/// SIGNAL without the AFP-register-control bit: the one of a DFP
/// instruction, which the manual gives the two ("the use of DXC 2 and
/// DXC 3 for these floating-point-support (FPS) instructions is rather
/// arbitrary", SA22-7832-12, p. 9-11).
const DXC_DFP_INSTRUCTION: u8 = 0x03;

impl Cpu {
    /// Whether z/Architecture's floating-point extension is installed.
    /// It is asked when an instruction executes, as the manual words
    /// each instruction that it changes: "when the floating-point
    /// extension facility is installed, ...; when the floating-point
    /// extension facility is not installed, ...".
    fn fp_extension(&self) -> bool {
        EXTENSION.is_some_and(|i| self.facilities.contains(i))
    }

    /// How an instruction with the modifier M3 in bits 16-19 rounds, and
    /// its IEEE-inexact-exception control, bit 21: "bit 1 of the M4
    /// field is the IEEE-inexact-exception control (XxC). Bits 0, 2,
    /// and 3 are ignored" (SA22-7832-12, p. 19-20). The control is the
    /// floating-point extension's; so is the modifier of the
    /// instructions that had none before (`always` false: CONVERT FROM
    /// FIXED and LOAD ROUNDED), which without the extension round by
    /// the current mode whatever bits 16-23 are. A modifier that is
    /// none is a specification exception.
    fn bfp_method(&self, insn: &[u8; 6], always: bool) -> Exec<Method> {
        let extension = self.fp_extension();
        if !extension && !always {
            return Ok(Method::current(self.fpc));
        }
        let rounding = Rounding::of_modifier(insn[2] >> 4, self.fpc, extension);
        Ok(Method {
            rounding: rounding.ok_or(exc(P::Specification))?,
            inexact_suppressed: extension && insn[2] & 0x04 != 0,
        })
    }

    /// The data exception with the code 2 unless control register 0
    /// allows the instruction.
    fn bfp_instruction(&self) -> Exec {
        if self.cr[0] & CR0_AFP_REGISTER_CONTROL == 0 {
            self.data_exception_code.set(DXC_BFP_INSTRUCTION);
            return Err(exc(P::Data));
        }
        Ok(())
    }

    /// The operand of `format` in register `r`: the left half of a
    /// register for a short one, a register pair for an extended one.
    fn bfp_operand(&self, r: usize, format: Format) -> u128 {
        match format {
            Format::Short => u128::from(self.fp_reg(r) >> 32),
            Format::Long => u128::from(self.fp_reg(r)),
            Format::Extended => u128::from(self.fp_reg(r)) << 64 | u128::from(self.fp_reg(r + 2)),
        }
    }

    /// Places a result of `format` in register `r`: "it occupies the
    /// left half of the register, and the right half remains unchanged"
    /// for a short one (p. 19-4), the register for a long one, the pair
    /// for an extended one.
    fn set_bfp_operand(&mut self, r: usize, format: Format, bits: u128) {
        match format {
            Format::Short => {
                self.set_fp_reg(r, self.fp_reg(r) & 0xFFFF_FFFF | (bits as u64) << 32);
            }
            Format::Long => self.set_fp_reg(r, bits as u64),
            Format::Extended => {
                self.set_fp_reg(r, (bits >> 64) as u64);
                self.set_fp_reg(r + 2, bits as u64);
            }
        }
    }

    /// Ends an instruction by its [`Outcome`]: the flags are set, the
    /// condition code if it has one, and the data exception with its
    /// code is the instruction's end if it has one. The result is the
    /// caller's to place, before this.
    fn bfp_end<T>(&mut self, outcome: &Outcome<T>) -> Exec {
        self.fpc |= outcome.flags;
        if let Some(cc) = outcome.cc {
            self.psw.cc = cc;
        }
        if let Some(dxc) = outcome.dxc {
            self.data_exception_code.set(dxc);
            return Err(exc(P::Data));
        }
        Ok(())
    }

    /// The format that the low digit of an operation code's second
    /// part has for most of the instructions: X'0x' short, X'1x' long,
    /// X'4x' extended.
    const fn bfp_format(code: u8) -> Format {
        match code >> 4 {
            0 => Format::Short,
            1 => Format::Long,
            _ => Format::Extended,
        }
    }

    /// The register pair of an extended operand: a specification
    /// exception unless `r` is a pair's lower-numbered register.
    fn bfp_registers<const N: usize>(&self, operands: [(usize, Format); N]) -> Exec {
        self.fp_registers(operands.map(|(r, format)| {
            (
                r,
                match format {
                    Format::Extended => float::Format::Extended,
                    _ => float::Format::Long,
                },
            )
        }))
    }

    /// The five instructions of the floating-point-control register
    /// (pp. 19-34, 19-37, 19-44, 19-45): EXTRACT FPC (EFPC, X'B38C')
    /// and SET FPC (SFPC, X'B384') with the general register in bits
    /// 24-27; LOAD FPC (LFPC, X'B29D'), STORE FPC (STFPC, X'B29C') and
    /// SET ROUNDING MODE (SRNM, X'B299') with a second operand of base
    /// and displacement. The condition code stays. The floating-point
    /// extension has a sixth, SET BFP ROUNDING MODE with a mode of
    /// three bits (SRNMB, X'B2B8'; SA22-7832-12, p. 9-47).
    pub(crate) fn fpc_instruction(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let r1 = usize::from(insn[3] >> 4);
        let address = self.effective(
            0,
            usize::from(insn[2] >> 4),
            u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]),
        );
        match (insn[0], insn[1]) {
            // EFPC.
            (0xB3, 0x8C) => self.gpr[r1] = self.fpc,
            // SFPC, LFPC: "bits corresponding to unassigned bit
            // positions in the FPC register must be zero; otherwise, a
            // specification exception is recognized".
            (0xB3, _) => self.set_fpc(self.gpr[r1])?,
            (_, 0x9D) => {
                let word = self.fetch_be::<4>(mem, address)? as u32;
                self.set_fpc(word)?;
            }
            // STFPC: "all 32 bits of the FPC register are stored".
            (_, 0x9C) => self.store_be::<4>(mem, address, u64::from(self.fpc))?,
            // SRNMB: "bits 29-31 of the FPC register are set to bits
            // 61-63, respectively, of the address. Bits 0-55 of the
            // second-operand address are ignored, bits 56-60 must be
            // zero, and bits 61-63 must designate a valid rounding
            // mode; otherwise, a specification exception is
            // recognized." The address's last byte is bits 56-63.
            (_, 0xB8) => {
                let mode = address & fpc::ROUNDING_EXTENDED;
                if address & 0xF8 != 0 || matches!(mode, 4..=6) {
                    return Err(exc(P::Specification));
                }
                self.fpc = self.fpc & !fpc::ROUNDING_EXTENDED | mode;
            }
            // SRNM: "the rounding-mode bits in the FPC register are set
            // with bits 30 and 31 of the address. Bits other than 30
            // and 31 of the second-operand address are ignored." And
            // "when the floating-point extension facility is
            // installed, bit 29 of the FPC register is set to zero",
            // which without it is zero always.
            _ => self.fpc = self.fpc & !fpc::ROUNDING_EXTENDED | address & fpc::ROUNDING,
        }
        Ok(())
    }

    /// The register gets a word whose bits it has: with the
    /// floating-point extension the quantum mask and flag and the mode
    /// of three bits too, the modes 4 to 6 being none
    /// ([`fpc::valid`]).
    fn set_fpc(&mut self, word: u32) -> Exec {
        if !fpc::valid(word, self.fp_extension()) {
            return Err(exc(P::Specification));
        }
        self.fpc = word;
        Ok(())
    }

    /// z/Architecture's IEEE-exception simulation (SA22-7832-12, pp.
    /// 9-32 and 9-48): LOAD FPC AND SIGNAL (LFAS, X'B2BD'), whose
    /// source is a second operand of four bytes by base and
    /// displacement, and SET FPC AND SIGNAL (SFASR, X'B385'), whose
    /// source is the general register in bits 24-27. The register gets
    /// the source with the flags that it had ORed in, and a flag that
    /// it had whose mask the source has ends the instruction with a
    /// data exception ([`bfp::signal`]): "a data-exception program
    /// interruption occurs at completion of the instruction execution".
    /// The code goes into the register's byte 2 as every data
    /// exception's does ([`Cpu::interrupt`]).
    ///
    /// Without the AFP-register-control bit the two are a data
    /// exception with the code 3, before the operand is reached; a
    /// source with a one in a bit that the register does not assign is
    /// a specification exception, and nothing is changed. The condition
    /// code stays.
    pub(crate) fn fpc_and_signal(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        if self.cr[0] & CR0_AFP_REGISTER_CONTROL == 0 {
            self.data_exception_code.set(DXC_DFP_INSTRUCTION);
            return Err(exc(P::Data));
        }
        let source = match insn[0] {
            0xB3 => self.gpr[usize::from(insn[3] >> 4)],
            _ => {
                let address = self.effective(
                    0,
                    usize::from(insn[2] >> 4),
                    u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]),
                );
                self.fetch_be::<4>(mem, address)? as u32
            }
        };
        if !fpc::valid(source, self.fp_extension()) {
            return Err(exc(P::Specification));
        }
        let (register, code) = bfp::signal(self.fpc, source);
        self.fpc = register;
        if let Some(code) = code {
            self.data_exception_code.set(code);
            return Err(exc(P::Data));
        }
        Ok(())
    }

    /// The instructions of X'B3' that do not round: LOAD POSITIVE,
    /// LOAD NEGATIVE, LOAD AND TEST and LOAD COMPLEMENT (X'B300' to
    /// X'B303', X'B310' to X'B313', X'B340' to X'B343'), LOAD
    /// LENGTHENED (LDEBR X'B304', LXDBR X'B305', LXEBR X'B306'),
    /// COMPARE AND SIGNAL and COMPARE (KEBR X'B308', CEBR X'B309',
    /// KDBR X'B318', CDBR X'B319', KXBR X'B348', CXBR X'B349'). R1 is
    /// in bits 24-27 and R2 in bits 28-31; bits 16-23 are ignored.
    pub(crate) fn bfp_exact_rr(&mut self, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        let code = insn[1];
        match code {
            0x04..=0x06 => {
                let (from, to) = Self::lengthened(code);
                self.bfp_registers([(r1, to), (r2, from)])?;
                let outcome = bfp::load_lengthened(self.bfp_operand(r2, from), from, to, self.fpc);
                if let Some(bits) = outcome.result {
                    self.set_bfp_operand(r1, to, bits);
                }
                self.bfp_end(&outcome)
            }
            _ => {
                let format = Self::bfp_format(code);
                self.bfp_registers([(r1, format), (r2, format)])?;
                let second = self.bfp_operand(r2, format);
                match code & 0xF {
                    0x8 | 0x9 => {
                        let first = self.bfp_operand(r1, format);
                        let outcome =
                            bfp::compare(first, second, format, code & 0xF == 0x8, self.fpc);
                        self.bfp_end(&outcome)
                    }
                    0x2 => {
                        let outcome = bfp::load_and_test(second, format, self.fpc);
                        if let Some(bits) = outcome.result {
                            self.set_bfp_operand(r1, format, bits);
                        }
                        self.bfp_end(&outcome)
                    }
                    low => {
                        let (bits, cc) = match low {
                            0x0 => bfp::load_positive(second, format),
                            0x1 => bfp::load_negative(second, format),
                            _ => bfp::load_complement(second, format),
                        };
                        self.set_bfp_operand(r1, format, bits);
                        self.psw.cc = cc;
                        Ok(())
                    }
                }
            }
        }
    }

    /// LOAD LENGTHENED's formats by the last digit of its code: 4 short
    /// to long, 5 long to extended, 6 short to extended.
    const fn lengthened(code: u8) -> (Format, Format) {
        match code & 0xF {
            0x4 => (Format::Short, Format::Long),
            0x5 => (Format::Long, Format::Extended),
            _ => (Format::Short, Format::Extended),
        }
    }

    /// The instructions of X'ED' that do not round: LOAD LENGTHENED
    /// (LDEB X'ED04', LXDB X'ED05', LXEB X'ED06'), COMPARE AND SIGNAL
    /// and COMPARE (KEB X'ED08', CEB X'ED09', KDB X'ED18', CDB
    /// X'ED19') with the second operand in storage, and TEST DATA
    /// CLASS (TCEB X'ED10', TCDB X'ED11', TCXB X'ED12'), whose second
    /// operand is the address itself. The storage operand needs no
    /// boundary; bits 32-39 are ignored.
    pub(crate) fn bfp_exact_rx(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let r1 = usize::from(insn[1] >> 4);
        let code = insn[5];
        let address = self.effective(
            usize::from(insn[1] & 0xF),
            usize::from(insn[2] >> 4),
            u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]),
        );
        let fetch = |cpu: &Self, format: Format| -> Exec<u128> {
            Ok(u128::from(match format {
                Format::Short => cpu.fetch_be::<4>(mem, address)?,
                _ => cpu.fetch_be::<8>(mem, address)?,
            }))
        };
        match code {
            0x04..=0x06 => {
                let (from, to) = Self::lengthened(code);
                self.bfp_registers([(r1, to)])?;
                let outcome = bfp::load_lengthened(fetch(self, from)?, from, to, self.fpc);
                if let Some(bits) = outcome.result {
                    self.set_bfp_operand(r1, to, bits);
                }
                self.bfp_end(&outcome)
            }
            0x10..=0x12 => {
                let format = match code {
                    0x10 => Format::Short,
                    0x11 => Format::Long,
                    _ => Format::Extended,
                };
                self.bfp_registers([(r1, format)])?;
                self.psw.cc = bfp::test_data_class(self.bfp_operand(r1, format), format, address);
                Ok(())
            }
            _ => {
                let format = Self::bfp_format(code);
                let second = fetch(self, format)?;
                let first = self.bfp_operand(r1, format);
                let outcome = bfp::compare(first, second, format, code & 0xF == 0x8, self.fpc);
                self.bfp_end(&outcome)
            }
        }
    }
}

/// What an instruction with two operands of one format computes.
#[derive(Clone, Copy)]
enum Operation {
    Add,
    Subtract,
    Multiply,
    Divide,
    SquareRoot,
}

/// The operation, the operands' format and the result's by the second
/// part of the operation code, which X'B3' and X'ED' share: ADD X'xA',
/// SUBTRACT X'xB', MULTIPLY X'17', X'1C' and X'4C' and to the next
/// wider format X'0C' and X'07', DIVIDE X'xD', SQUARE ROOT X'14' to
/// X'16'.
const fn operation(code: u8) -> (Operation, Format, Format) {
    use Format::{Extended as X, Long as D, Short as E};
    match code {
        0x07 => (Operation::Multiply, D, X),
        0x0C => (Operation::Multiply, E, D),
        0x14 => (Operation::SquareRoot, E, E),
        0x15 => (Operation::SquareRoot, D, D),
        0x16 => (Operation::SquareRoot, X, X),
        0x17 => (Operation::Multiply, E, E),
        _ => {
            let format = Cpu::bfp_format(code);
            let operation = match code & 0xF {
                0xA => Operation::Add,
                0xB => Operation::Subtract,
                0xC => Operation::Multiply,
                _ => Operation::Divide,
            };
            (operation, format, format)
        }
    }
}

impl Cpu {
    /// The second operand of a form with storage: X2, B2 and D2 as an
    /// RX instruction has them; four bytes for a short number, eight
    /// for a long one, on no boundary.
    fn bfp_storage(&self, mem: &MainStorage, insn: &[u8; 6], format: Format) -> Exec<u128> {
        let address = self.effective(
            usize::from(insn[1] & 0xF),
            usize::from(insn[2] >> 4),
            u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]),
        );
        Ok(u128::from(match format {
            Format::Short => self.fetch_be::<4>(mem, address)?,
            _ => self.fetch_be::<8>(mem, address)?,
        }))
    }

    /// Places an instruction's result of `format` in R1, if it has one,
    /// and ends the instruction by its outcome.
    fn bfp_place(&mut self, r1: usize, format: Format, outcome: &Outcome<u128>) -> Exec {
        if let Some(bits) = outcome.result {
            self.set_bfp_operand(r1, format, bits);
        }
        self.bfp_end(outcome)
    }

    /// ADD, SUBTRACT, MULTIPLY, DIVIDE and SQUARE ROOT ([`operation`]),
    /// with two registers (X'B3'; R1 in bits 24-27, R2 in bits 28-31)
    /// or with the second operand in storage (X'ED', the code in the
    /// sixth byte): the first operand, of the operands' format, and the
    /// result are in R1.
    pub(crate) fn bfp_arithmetic(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let storage = insn[0] == 0xED;
        let (operation, from, to) = operation(if storage { insn[5] } else { insn[1] });
        let (r1, second) = if storage {
            let r1 = usize::from(insn[1] >> 4);
            self.bfp_registers([(r1, to)])?;
            (r1, self.bfp_storage(mem, insn, from)?)
        } else {
            let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
            self.bfp_registers([(r1, to), (r2, from)])?;
            (r1, self.bfp_operand(r2, from))
        };
        let first = self.bfp_operand(r1, from);
        let outcome = match operation {
            Operation::Add => bfp::add(first, second, from, self.fpc, false),
            Operation::Subtract => bfp::add(first, second, from, self.fpc, true),
            Operation::Multiply => bfp::multiply(first, second, from, to, self.fpc),
            Operation::Divide => bfp::divide(first, second, from, self.fpc),
            Operation::SquareRoot => bfp::square_root(second, from, self.fpc),
        };
        self.bfp_place(r1, to, &outcome)
    }

    /// MULTIPLY AND ADD and MULTIPLY AND SUBTRACT: MAEBR (X'B30E'),
    /// MSEBR (X'B30F'), MADBR (X'B31E'), MSDBR (X'B31F') with R1 in bits
    /// 16-19, R3 in bits 24-27 and R2 in bits 28-31; MAEB (X'ED0E'),
    /// MSEB (X'ED0F'), MADB (X'ED1E'), MSDB (X'ED1F') with R3 in bits
    /// 8-11, the second operand in storage and R1 in bits 32-35.
    pub(crate) fn bfp_multiply_add(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let storage = insn[0] == 0xED;
        let code = if storage { insn[5] } else { insn[1] };
        let format = Self::bfp_format(code);
        let (r1, r3, second) = if storage {
            let (r1, r3) = (usize::from(insn[4] >> 4), usize::from(insn[1] >> 4));
            (r1, r3, self.bfp_storage(mem, insn, format)?)
        } else {
            let (r1, r3, r2) = (
                usize::from(insn[2] >> 4),
                usize::from(insn[3] >> 4),
                usize::from(insn[3] & 0xF),
            );
            (r1, r3, self.bfp_operand(r2, format))
        };
        let outcome = bfp::multiply_add(
            self.bfp_operand(r1, format),
            second,
            self.bfp_operand(r3, format),
            format,
            self.fpc,
            code & 1 != 0,
        );
        self.bfp_place(r1, format, &outcome)
    }

    /// LOAD ROUNDED: LEDBR (X'B344') long to short, LDXBR (X'B345')
    /// extended to long, LEXBR (X'B346') extended to short. "The R1
    /// field for LDXBR and LEXBR must designate a valid
    /// floating-point-register pair since in certain cases the result
    /// is in the extended format": a wrapped result has the source's
    /// format and length. With the floating-point extension the
    /// instruction has a rounding modifier in bits 16-19 and the
    /// IEEE-inexact-exception control ([`Cpu::bfp_method`]).
    pub(crate) fn bfp_load_rounded(&mut self, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        let (from, to) = match insn[1] {
            0x44 => (Format::Long, Format::Short),
            0x45 => (Format::Extended, Format::Long),
            _ => (Format::Extended, Format::Short),
        };
        let method = self.bfp_method(insn, false)?;
        self.bfp_registers([(r1, from), (r2, from)])?;
        let outcome = bfp::load_rounded(self.bfp_operand(r2, from), from, to, method, self.fpc);
        let format = if outcome.wrapped() { from } else { to };
        self.bfp_place(r1, format, &outcome)
    }

    /// The instructions between a number and an integer. LOAD FP
    /// INTEGER: FIEBR (X'B357'), FIDBR (X'B35F'), FIXBR (X'B347'), and
    /// CONVERT TO FIXED: CFEBR (X'B398'), CFDBR (X'B399'), CFXBR
    /// (X'B39A'), with a rounding modifier M3 in bits 16-19: "the M3
    /// field must designate a valid modifier; otherwise, a
    /// specification exception is recognized". CONVERT FROM FIXED:
    /// CEFBR (X'B394'), CDFBR (X'B395'), CXFBR (X'B396'). Bits 20-23,
    /// and for CONVERT FROM FIXED bits 16-23, are ignored.
    ///
    /// The floating-point extension gives CONVERT FROM FIXED the
    /// modifier too, all of them the IEEE-inexact-exception control in
    /// bit 21 ([`Cpu::bfp_method`]), and has the same for an unsigned
    /// integer of 32 bits (SA22-7832-12, pp. 19-21 and 19-25): CONVERT
    /// FROM LOGICAL, CELFBR (X'B390'), CDLFBR (X'B391'), CXLFBR
    /// (X'B392'), and CONVERT TO LOGICAL, CLFEBR (X'B39C'), CLFDBR
    /// (X'B39D'), CLFXBR (X'B39E').
    pub(crate) fn bfp_integer(&mut self, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        // The format by the code's last two bits, but for LOAD FP
        // INTEGER.
        let format = match insn[1] {
            0x57 => Format::Short,
            0x5F => Format::Long,
            0x47 => Format::Extended,
            code => match code & 3 {
                0 => Format::Short,
                1 => Format::Long,
                _ => Format::Extended,
            },
        };
        match insn[1] {
            0x90..=0x92 | 0x94..=0x96 => {
                // CONVERT FROM FIXED has its modifier with the
                // extension only, and CONVERT FROM LOGICAL is there
                // with the extension only.
                let logical = insn[1] < 0x94;
                let method = self.bfp_method(insn, false)?;
                self.bfp_registers([(r1, format)])?;
                let outcome = if logical {
                    bfp::convert_from_logical(self.gpr[r2], format, method, self.fpc)
                } else {
                    bfp::convert_from_fixed(self.gpr[r2] as i32, format, method, self.fpc)
                };
                self.bfp_place(r1, format, &outcome)
            }
            0x98..=0x9A => {
                let method = self.bfp_method(insn, true)?;
                self.bfp_registers([(r2, format)])?;
                let operand = self.bfp_operand(r2, format);
                let outcome = bfp::convert_to_fixed(operand, format, method, self.fpc);
                if let Some(n) = outcome.result {
                    self.gpr[r1] = n as u32;
                }
                self.bfp_end(&outcome)
            }
            0x9C..=0x9E => {
                let method = self.bfp_method(insn, true)?;
                self.bfp_registers([(r2, format)])?;
                let operand = self.bfp_operand(r2, format);
                let outcome = bfp::convert_to_logical(operand, format, method, self.fpc);
                if let Some(n) = outcome.result {
                    self.gpr[r1] = n;
                }
                self.bfp_end(&outcome)
            }
            _ => {
                let method = self.bfp_method(insn, true)?;
                self.bfp_registers([(r1, format), (r2, format)])?;
                let operand = self.bfp_operand(r2, format);
                let outcome = bfp::load_fp_integer(operand, format, method, self.fpc);
                self.bfp_place(r1, format, &outcome)
            }
        }
    }

    /// DIVIDE TO INTEGER: DIEBR (X'B353') and DIDBR (X'B35B'), with R3
    /// in bits 16-19, the modifier M4 in bits 20-23, R1 in bits 24-27
    /// and R2 in bits 28-31. The remainder replaces the dividend in R1,
    /// the quotient is placed in R3. "The M4 field must designate a
    /// valid modifier, and the R1, R2, and R3 fields must designate
    /// different registers; otherwise, a specification exception is
    /// recognized."
    pub(crate) fn bfp_divide_to_integer(&mut self, insn: &[u8; 6]) -> Exec {
        self.bfp_instruction()?;
        let (r3, r1, r2) = (
            usize::from(insn[2] >> 4),
            usize::from(insn[3] >> 4),
            usize::from(insn[3] & 0xF),
        );
        let format = if insn[1] == 0x53 {
            Format::Short
        } else {
            Format::Long
        };
        // With the floating-point extension the modifier 3 is one.
        let rounding = Rounding::of_modifier(insn[2] & 0xF, self.fpc, self.fp_extension());
        let rounding = rounding.ok_or(exc(P::Specification))?;
        if r1 == r2 || r1 == r3 || r2 == r3 {
            return Err(exc(P::Specification));
        }
        self.bfp_registers([(r1, format), (r2, format), (r3, format)])?;
        let (first, second) = (self.bfp_operand(r1, format), self.bfp_operand(r2, format));
        let outcome = bfp::divide_to_integer(first, second, format, rounding, self.fpc);
        if let Some((remainder, quotient)) = outcome.result {
            self.set_bfp_operand(r1, format, remainder);
            self.set_bfp_operand(r3, format, quotient);
        }
        self.bfp_end(&outcome)
    }
}
