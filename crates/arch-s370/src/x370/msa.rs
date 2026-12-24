//! The message-security assist on an S/370: the decoding, the function
//! codes that the installed facilities give, the registers and how much
//! one execution processes. What the functions do is in
//! `ferrite_arch::msa`.
//!
//! - `message-security-assist`: CIPHER MESSAGE (KM, X'B92E'), CIPHER
//!   MESSAGE WITH CHAINING (KMC, X'B92F'), COMPUTE MESSAGE
//!   AUTHENTICATION CODE (KMAC, X'B91E'), COMPUTE INTERMEDIATE MESSAGE
//!   DIGEST (KIMD, X'B93E') and COMPUTE LAST MESSAGE DIGEST (KLMD,
//!   X'B93F'), with the five queries (the function code 0) and SHA-1
//!   (the code 1 of KIMD and KLMD), as ESA/390 defines them
//!   (SA22-7201-08, pp. 7-26 to 7-35 and 7-55 to 7-66).
//! - `msa-dea`: the DEA facility's nine functions, DEA, TDEA-128 and
//!   TDEA-192 (the codes 1 to 3) of KM, KMC and KMAC.
//! - `msa-extension-1`: AES-128 of KM and KMC (the code 18), KMC's
//!   pseudo-random-number generator (67), and SHA-256 of KIMD and KLMD
//!   (2), as z/Architecture defines them (SA22-7832-12).
//! - `msa-extension-2`: AES-192 and AES-256 of KM and KMC (the codes 19
//!   and 20), and SHA-512 of KIMD and KLMD (3), likewise.
//! - `msa-extension-3`: the functions with an encrypted key, DEA and TDEA
//!   (the codes 9 to 11) of KM, KMC and KMAC and AES (26 to 28) of KM and
//!   KMC, and PERFORM CRYPTOGRAPHIC KEY MANAGEMENT OPERATION (PCKMO,
//!   X'B928'), privileged, which wraps a clear key under the
//!   configuration's wrapping key (the codes 1 to 3 and 18 to 20).
//!   z/Architecture defines them and does not mark them "also defined in
//!   the ESA/390 architectural mode"; Ferrite has them on an S/370, as
//!   the oracle does (N21).
//!
//! **Model choices, as on the oracle**. The manual leaves to the CPU how
//! much one execution processes: here, as on Hercules, 16K bytes of the
//! second operand; KLMD pads the bytes after its whole blocks in the
//! same execution when fewer than 64 are left, but in an execution of
//! its own when the condition code is 3 before it, as when a program
//! branches back to it. The accesses come in Hercules' order, the
//! parameter block whole first and then block by block the second
//! operand and the first. None of these instructions is interruptible:
//! an access exception that nullifies or suppresses after blocks were
//! processed ends the execution before the block with condition code 3,
//! and the exception is recognized when the block is the first of an
//! execution (H58); one that terminates is taken at once with the
//! registers and the chaining value after the blocks before it, and the
//! condition code as it was.
//!
//! Where the oracle differs from the manual, Ferrite follows the manual:
//! bits 0-7 of the address registers are set to zeros, a KLMD whose
//! second operand ends with its whole blocks pads in the same execution,
//! and a storage-alteration event of PER for the first operand ends the
//! execution with the block in which it is recognized.

use std::sync::LazyLock;

use ferrite_arch::msa::{self, Digest, End, Function, Mode};
use ferrite_arch::strings::{Operand, Stopped};
use ferrite_mem::MainStorage;

use super::MODE;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, Stop, exc};

/// The index in the facility catalogue of the facility `id`.
fn index(id: &str) -> Option<u8> {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == id)
        .map(|f| f.index)
}

/// The index of `msa-dea` in the facility catalogue.
static DEA: LazyLock<Option<u8>> = LazyLock::new(|| index("msa-dea"));

/// The index of `msa-extension-1` in the facility catalogue.
static EXTENSION_1: LazyLock<Option<u8>> = LazyLock::new(|| index("msa-extension-1"));

/// The index of `msa-extension-2` in the facility catalogue.
static EXTENSION_2: LazyLock<Option<u8>> = LazyLock::new(|| index("msa-extension-2"));

/// The index of `msa-extension-3` in the facility catalogue.
static EXTENSION_3: LazyLock<Option<u8>> = LazyLock::new(|| index("msa-extension-3"));

/// The index of `msa-extension-4` in the facility catalogue.
static EXTENSION_4: LazyLock<Option<u8>> = LazyLock::new(|| index("msa-extension-4"));

/// The indexes of `msa-extension-5` and `msa-extension-7`.
static EXTENSION_5: LazyLock<Option<u8>> = LazyLock::new(|| index("msa-extension-5"));
static EXTENSION_7: LazyLock<Option<u8>> = LazyLock::new(|| index("msa-extension-7"));

/// PRNO-TRNG-Query-Raw-to-Conditioned-Ratio's two words: 192 bytes of raw
/// entropy to 32 of conditioned, as on the oracle (the manual leaves the
/// ratio to the model, "constant across all processors of the same
/// model type", programming note 4.e).
const RAW_TO_CONDITIONED: (u32, u32) = (192, 32);

/// The most bytes of an operand that PRNO checks for its access before
/// it stores them, the generate's window of 64 blocks (TRNG's units are
/// smaller): "access exceptions are not recognized ... for locations
/// more than 4K bytes from the current location being processed"
/// (SA22-7832-12, pp. 7-362, 7-363).
const WINDOW: u32 = 4096;

/// How much of the second operand one execution processes.
const AMOUNT: u64 = 0x4000;

/// The instructions, by the second byte of their operation codes: the
/// base's five and extension 4's KMF, KMO, PCC and KMCTR.
const KMAC: u8 = 0x1E;
const KMF: u8 = 0x2A;
const KMO: u8 = 0x2B;
const PCC: u8 = 0x2C;
const KMCTR: u8 = 0x2D;
const KM: u8 = 0x2E;
const KMC: u8 = 0x2F;
const KIMD: u8 = 0x3E;
const KLMD: u8 = 0x3F;

/// The modifier bit of general register 0: decipher, for KM and KMC.
const MODIFIER: u32 = 0x80;

/// The CPU's storage as the assist's functions access it: logical
/// addresses in the operand space, with the PSW key.
struct Operands<'a> {
    cpu: &'a Cpu,
    mem: &'a MainStorage,
}

impl msa::Storage for Operands<'_> {
    type Fault = Stop;

    fn fetch(&mut self, address: u64, buf: &mut [u8]) -> Exec {
        self.cpu.fetch(self.mem, address as u32, buf)
    }

    fn store(&mut self, address: u64, bytes: &[u8]) -> Exec {
        self.cpu.store(self.mem, address as u32, bytes)
    }

    fn check_store(&mut self, address: u64, length: u64) -> Exec {
        self.cpu
            .check_update(self.mem, address as u32, length as u32)
    }

    fn store_unchanged(&mut self, address: u64, length: u64) -> Exec {
        self.cpu
            .store_unchanged(self.mem, address as u32, length as u32)
    }

    fn ends_execution(&self) -> bool {
        self.cpu.per_store_area.get()
    }
}

impl Cpu {
    /// The function codes of the instruction `op` that the installed
    /// facilities give, as the query's status word has them: bit n, from
    /// the left, for the code n.
    fn msa_functions(&self, op: u8) -> u128 {
        let code = |n: u32| 1u128 << (127 - n);
        let dea = DEA.is_some_and(|i| self.facilities.contains(i));
        let extension_1 = EXTENSION_1.is_some_and(|i| self.facilities.contains(i));
        let extension_2 = EXTENSION_2.is_some_and(|i| self.facilities.contains(i));
        let mut codes = code(0);
        if dea && matches!(op, KM | KMC | KMAC) {
            codes |= code(1) | code(2) | code(3);
        }
        if matches!(op, KIMD | KLMD) {
            codes |= code(1);
        }
        if extension_1 {
            codes |= match op {
                KM => code(18),
                KMC => code(18) | code(67),
                KIMD | KLMD => code(2),
                _ => 0,
            };
        }
        if extension_2 {
            codes |= match op {
                KM | KMC => code(19) | code(20),
                KIMD | KLMD => code(3),
                _ => 0,
            };
        }
        if self.extension_3() {
            let dea = code(9) | code(10) | code(11);
            codes |= match op {
                KM | KMC => dea | code(26) | code(27) | code(28),
                KMAC => dea,
                _ => 0,
            };
        }
        if EXTENSION_4.is_some_and(|i| self.facilities.contains(i)) {
            let ciphers = [1, 2, 3, 9, 10, 11, 18, 19, 20, 26, 27, 28]
                .into_iter()
                .fold(0, |a, n| a | code(n));
            let xts = code(50) | code(52) | code(58) | code(60);
            codes |= match op {
                KM => xts,
                KMAC => code(18) | code(19) | code(20) | code(26) | code(27) | code(28),
                KIMD => code(65),
                KMF | KMO | KMCTR => ciphers,
                PCC => ciphers | xts,
                _ => 0,
            };
        }
        codes
    }

    /// Whether `msa-extension-3` is installed.
    fn extension_3(&self) -> bool {
        EXTENSION_3.is_some_and(|i| self.facilities.contains(i))
    }

    /// KM, KMC, KMAC, KIMD and KLMD, in the RRE format. The function code
    /// is bits 25-31 of general register 0, the parameter block's address
    /// bits 8-31 of general register 1. R2 is an even register, not 0,
    /// with the second operand's address, and R2 + 1 its length; KM's and
    /// KMC's R1 the same with the first operand's address, which KMAC,
    /// KIMD and KLMD ignore. The checks of the special conditions come
    /// before any access, the query's too.
    pub(crate) fn message_security(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let op = insn[1];
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        // KMCTR's R3, in bits 16-19 (the format RRF).
        let r3 = usize::from(insn[2] >> 4);
        let cipher = matches!(op, KM | KMC | KMF | KMO | KMCTR);
        let gr0 = self.gpr[0];
        let code = gr0 & 0x7F;
        if (!cipher && gr0 & MODIFIER != 0)
            || self.msa_functions(op) & 1 << (127 - code) == 0
            || r2 == 0
            || r2 & 1 != 0
            || (cipher && (r1 == 0 || r1 & 1 != 0))
            || (op == KMCTR && (r3 == 0 || r3 & 1 != 0))
        {
            return Err(exc(P::Specification));
        }
        // The addresses are bits 8-31 of the registers: what the storage
        // makes of them, and `ferrite_arch::msa` in the 24-bit mode.
        let parameters = u64::from(self.gpr[1]);
        if code == 0 {
            // The query: the status word, condition code 0.
            let status = self.msa_functions(op).to_be_bytes();
            self.store(mem, parameters as u32, &status)?;
            self.psw.cc = 0;
            return Ok(());
        }
        let second = Operand {
            address: u64::from(self.gpr[r2]),
            length: u64::from(self.gpr[r2 + 1]),
        };
        let function = match code {
            1 | 9 => Function::Dea,
            2 | 10 => Function::Tdea128,
            3 | 11 => Function::Tdea192,
            18 | 26 | 50 | 58 => Function::Aes128,
            19 | 27 => Function::Aes192,
            20 | 28 | 52 | 60 => Function::Aes256,
            _ => Function::Prng,
        };
        // The functions with an encrypted key (extension 3) unwrap it with
        // the configuration's wrapping keys.
        let keys = (!matches!(op, KIMD | KLMD) && matches!(code, 9..=11 | 26..=28 | 58 | 60))
            .then(|| self.config.wrapping_keys());
        let digest = match code {
            1 => Digest::Sha1,
            2 => Digest::Sha256,
            _ => Digest::Sha512,
        };
        // KMF's segment, the LCFB: bits 32-39 of z/Architecture's general
        // register 0, its bits 0-7 here; 1 to the block's bytes.
        let segment = u64::from(gr0 >> 24);
        if op == KMF && (segment == 0 || segment > function.block_bytes()) {
            return Err(exc(P::Specification));
        }
        let block = match op {
            KIMD if code == 65 => 16,
            KIMD | KLMD => digest.block_bytes(),
            KMF => segment,
            _ => function.block_bytes(),
        };
        if op != KLMD && !second.length.is_multiple_of(block) {
            return Err(exc(P::Specification));
        }
        let first = u64::from(self.gpr[r1]);
        let third = u64::from(self.gpr[r3]);
        let chain = match op {
            KMC => Mode::Cbc,
            KMF => Mode::Cfb(segment),
            KMO => Mode::Ofb,
            KMCTR => Mode::Ctr(third),
            _ if matches!(code, 50 | 52 | 58 | 60) => Mode::Xts,
            _ => Mode::Ecb,
        };
        let decipher = gr0 & MODIFIER != 0;
        // KLMD pads the bytes after whole blocks in an execution of its
        // own when the condition code is 3 before it, as on the oracle.
        let alone = self.psw.cc == 3;
        let mut s = Operands { cpu: self, mem };
        let result = match op {
            KM | KMC | KMF | KMO | KMCTR => msa::cipher(
                &mut s,
                function,
                chain,
                keys.as_ref(),
                decipher,
                parameters,
                first,
                second,
                AMOUNT,
                MODE,
            ),
            KMAC => msa::compute_mac(
                &mut s,
                function,
                keys.as_ref(),
                parameters,
                second,
                AMOUNT,
                MODE,
            ),
            KIMD if code == 65 => msa::ghash(&mut s, parameters, second, AMOUNT, MODE),
            KIMD => msa::intermediate_digest(&mut s, digest, parameters, second, AMOUNT, MODE),
            _ => msa::last_digest(&mut s, digest, parameters, second, AMOUNT, alone, MODE),
        };
        // The addresses advance with zeros in bits 0-7, and the length
        // goes down, by the bytes processed; with none, the registers
        // stay (SA22-7201-08, pp. 7-27, 7-56, 7-62).
        let place = |cpu: &mut Self, e: End| {
            if e.processed != 0 {
                let n = e.processed as u32;
                if cipher {
                    cpu.gpr[r1] = (first as u32).wrapping_add(n) & ADDR_MASK;
                }
                if op == KMCTR {
                    cpu.gpr[r3] = (third as u32).wrapping_add(n) & ADDR_MASK;
                }
                cpu.gpr[r2] = (second.address as u32).wrapping_add(n) & ADDR_MASK;
                cpu.gpr[r2 + 1] = (second.length as u32).wrapping_sub(n);
            }
        };
        match result {
            Ok(e) => {
                place(self, e);
                self.psw.cc = e.cc;
                Ok(())
            }
            // An access failed after blocks were processed: an exception
            // that terminates the operation is taken at once, after
            // them; another ends the execution before the block.
            Err(Stopped {
                fault,
                before: Some(e),
            }) => {
                place(self, e);
                if self.access_terminates(fault) {
                    return Err(fault);
                }
                self.psw.cc = e.cc;
                Ok(())
            }
            Err(stopped) => Err(stopped.fault),
        }
    }

    /// PERFORM CRYPTOGRAPHIC COMPUTATION (PCC, X'B92C', the format RRE
    /// with bits 16-31 ignored; SA22-7832-12, pp. 7-318 to 7-334) of the
    /// message-security-assist extension 4. The function code is bits
    /// 25-31 of general register 0, bit 24 must be zero, the query's too
    /// (the oracle stores the query's status word with it one: H96); the
    /// parameter block's address is bits 8-31 of general register 1. The
    /// query stores the status word; the codes 1-3, 9-11, 18-20 and 26-28
    /// compute the last block's CMAC, the codes 50, 52, 58 and 60 the XTS
    /// parameter. The condition code is 0, 1 (the pattern of an encrypted
    /// key not the machine's) or 2 (the message length or the bit index
    /// out of range); no register changes.
    pub(crate) fn pcc(&mut self, mem: &MainStorage) -> Exec {
        let gr0 = self.gpr[0];
        let code = gr0 & 0x7F;
        if gr0 & MODIFIER != 0 || self.msa_functions(PCC) & 1 << (127 - code) == 0 {
            return Err(exc(P::Specification));
        }
        let parameters = u64::from(self.gpr[1]);
        if code == 0 {
            let status = self.msa_functions(PCC).to_be_bytes();
            self.store(mem, parameters as u32, &status)?;
            self.psw.cc = 0;
            return Ok(());
        }
        let function = match code {
            1 | 9 => Function::Dea,
            2 | 10 => Function::Tdea128,
            3 | 11 => Function::Tdea192,
            18 | 26 | 50 | 58 => Function::Aes128,
            19 | 27 => Function::Aes192,
            _ => Function::Aes256,
        };
        let keys = matches!(code, 9..=11 | 26..=28 | 58 | 60).then(|| self.config.wrapping_keys());
        let mut s = Operands { cpu: self, mem };
        let cc = if code >= 50 {
            msa::xts_parameter(&mut s, function, keys.as_ref(), parameters, MODE)
        } else {
            msa::last_block_cmac(&mut s, function, keys.as_ref(), parameters, MODE)
        }?;
        self.psw.cc = cc;
        Ok(())
    }

    /// The function codes of PRNO that the installed facilities give, as
    /// its query's status word has them: the query and SHA-512-DRNG (0, 3)
    /// with extension 5, the TRNG functions (112, 114) with extension 7.
    fn prno_functions(&self) -> u128 {
        let code = |n: u32| 1u128 << (127 - n);
        let mut codes = 0;
        if EXTENSION_5.is_some_and(|i| self.facilities.contains(i)) {
            codes |= code(0) | code(3);
        }
        if EXTENSION_7.is_some_and(|i| self.facilities.contains(i)) {
            codes |= code(112) | code(114);
        }
        codes
    }

    /// The store of a window of an operand, all of it or nothing: it
    /// checks every 2K block before it stores into one ([`Cpu::store`]),
    /// and on an access exception PER's record of the store area is as it
    /// was, for no byte was stored.
    fn store_window(&self, mem: &MainStorage, address: u32, bytes: &[u8]) -> Exec {
        let seen = self.per_store_area.get();
        self.store(mem, address, bytes)
            .inspect_err(|_| self.per_store_area.set(seen))
    }

    /// PERFORM RANDOM NUMBER OPERATION (PRNO, formerly PPNO, X'B93C', the
    /// format RRE with bits 16-23 reserved: ignored, as on the oracle;
    /// SA22-7832-12, pp. 7-352 to 7-365) of the message-security-assist
    /// extensions 5 and 7. The function code is bits 25-31 of general
    /// register 0, bit 24 the modifier of SHA-512-DRNG (one: seed, zero:
    /// generate), bits 0-23 ignored; general register 1 the parameter
    /// block's address. R1 and R2 are even registers, not 0, for every
    /// function, the query's too ("This exception is recognized regardless
    /// of the function code"). The query stores the status word; the code
    /// 112 the ratio; the code 3 seeds or generates by
    /// `ferrite_arch::msa::drng`; the code 114 fills the first operand
    /// (raw entropy) and the second (conditioned) from the configuration's
    /// source ([`crate::mp::Configuration::entropy`]).
    ///
    /// Model choices (the manual has no priority figure for PRNO; as on
    /// the oracle where it has an answer): the specification exceptions,
    /// then the parameter block's access, then the generate's data
    /// exception, then the operands' accesses; one execution does the
    /// whole operands, but a PER storage-alteration event ends it after
    /// the window in which it is recognized, with condition code 3 when
    /// bytes are left; an operand is checked for its store a window of at
    /// most 4K bytes at a time before the window is stored; an access
    /// exception after windows were stored leaves the registers (and the
    /// generate's stream bytes) past them; the parameter block is stored
    /// whole.
    pub(crate) fn prno(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        let gr0 = self.gpr[0];
        let code = gr0 & 0x7F;
        let seed = gr0 & MODIFIER != 0;
        if self.prno_functions() & 1 << (127 - code) == 0
            || r1 == 0
            || r1 & 1 != 0
            || r2 == 0
            || r2 & 1 != 0
            || (code == 3 && seed && self.gpr[r2 + 1] > 512)
        {
            return Err(exc(P::Specification));
        }
        let parameters = self.gpr[1];
        match code {
            0 => {
                let status = self.prno_functions().to_be_bytes();
                self.store(mem, parameters, &status)?;
            }
            112 => {
                let (raw, conditioned) = RAW_TO_CONDITIONED;
                let mut ratio = [0u8; 8];
                ratio[..4].copy_from_slice(&raw.to_be_bytes());
                ratio[4..].copy_from_slice(&conditioned.to_be_bytes());
                self.store(mem, parameters, &ratio)?;
            }
            3 => return self.drng(mem, r1, r2, seed),
            _ => return self.trng(mem, r1, r2),
        }
        self.psw.cc = 0;
        Ok(())
    }

    /// PRNO-SHA-512-DRNG: the parameter block fetched, then checked for
    /// its store (a model choice, as on the oracle: a block whose first
    /// part is in a protected segment and whose last in an invalid page
    /// is a page-translation exception), then the seed or the generate
    /// operation.
    fn drng(&mut self, mem: &MainStorage, r1: usize, r2: usize, seed: bool) -> Exec {
        use msa::drng::{BLOCK_BYTES, OUTPUT_BYTES, State};
        let parameters = self.gpr[1];
        let mut block = [0u8; BLOCK_BYTES];
        self.fetch(mem, parameters, &mut block)?;
        self.check_update(mem, parameters, BLOCK_BYTES as u32)?;
        let mut state = State::from_block(&block);
        if seed {
            // The second operand only when its length is nonzero (p.
            // 7-353: "The storage location corresponding to an operand is
            // only accessed when the length of the corresponding operand
            // is nonzero").
            let mut material = vec![0u8; self.gpr[r2 + 1] as usize];
            if !material.is_empty() {
                self.fetch(mem, self.gpr[r2], &mut material)?;
            }
            state.seed(&material);
            state.to_block(&mut block);
            self.store(mem, parameters, &block)?;
            self.psw.cc = 0;
            return Ok(());
        }
        if state.counter == 0 {
            // "a general-operand data exception is recognized and the
            // operation is suppressed" (p. 7-359), DXC 0: the code is zero
            // unless an instruction sets another, and every program
            // interruption makes it zero again.
            return Err(exc(P::Data));
        }
        // The first operand right to left, in windows of at most 64
        // blocks of 64 bytes (4K bytes), the rightmost partial block in
        // the first: block k is SHA-512(V + k).
        let window = WINDOW / OUTPUT_BYTES as u32;
        let first = self.gpr[r1];
        let mut left = self.gpr[r1 + 1];
        let mut fault = None;
        while left != 0 {
            let blocks = left.div_ceil(OUTPUT_BYTES as u32);
            let low = blocks.saturating_sub(window) * OUTPUT_BYTES as u32;
            let mut bytes = vec![0u8; (left - low) as usize];
            for (i, chunk) in bytes.chunks_mut(OUTPUT_BYTES).enumerate() {
                let out = state.output(u64::from(low) / OUTPUT_BYTES as u64 + i as u64);
                chunk.copy_from_slice(&out[..chunk.len()]);
            }
            if let Err(f) = self.store_window(mem, first.wrapping_add(low), &bytes) {
                fault = Some(f);
                break;
            }
            state.stream = state.stream.wrapping_add(u64::from(left - low));
            left = low;
            if self.per_store_area.get() {
                break;
            }
        }
        let done = self.gpr[r1 + 1] - left;
        if let Some(f) = fault
            && done == 0
        {
            // Nothing stored: neither the parameter block nor R1 + 1.
            return Err(f);
        }
        if left == 0 {
            // Normal completion: V, the reseed counter, condition code 0.
            state.finish();
        }
        state.to_block(&mut block);
        self.store(mem, parameters, &block)?;
        self.gpr[r1 + 1] = left;
        match fault {
            Some(f) if self.access_terminates(f) => Err(f),
            _ => {
                self.psw.cc = if left == 0 { 0 } else { 3 };
                Ok(())
            }
        }
    }

    /// PRNO-TRNG: the first operand (raw entropy) and the second
    /// (conditioned) left to right, in units of 192 and 32 bytes, the
    /// raw-to-conditioned ratio, fewer at the end; when one is done, the
    /// other alone (p. 7-363). The address registers' bits 0-7 stay ("may
    /// be set to zero or may remain unchanged", as on the oracle).
    fn trng(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        let (raw, conditioned) = RAW_TO_CONDITIONED;
        let start = [self.gpr[r1 + 1], self.gpr[r2 + 1]];
        let mut left = start;
        let mut fault = None;
        'units: while left != [0, 0] {
            for (n, (r, unit)) in [(r1, raw), (r2, conditioned)].into_iter().enumerate() {
                let len = left[n].min(unit);
                if len == 0 {
                    continue;
                }
                let at = self.gpr[r].wrapping_add(start[n] - left[n]);
                let mut bytes = vec![0u8; len as usize];
                self.config.entropy(&mut bytes);
                if let Err(f) = self.store_window(mem, at, &bytes) {
                    fault = Some(f);
                    break 'units;
                }
                left[n] -= len;
            }
            if self.per_store_area.get() {
                break;
            }
        }
        let done = [start[0] - left[0], start[1] - left[1]];
        if let Some(f) = fault
            && done == [0, 0]
        {
            // Nothing stored: the registers are not written (no PER
            // general-register-alteration event).
            return Err(f);
        }
        for (n, r) in [(0, r1), (1, r2)] {
            self.gpr[r] = self.gpr[r] & !ADDR_MASK | self.gpr[r].wrapping_add(done[n]) & ADDR_MASK;
            self.gpr[r + 1] = left[n];
        }
        match fault {
            Some(f) if self.access_terminates(f) => Err(f),
            _ => {
                self.psw.cc = if left == [0, 0] { 0 } else { 3 };
                Ok(())
            }
        }
    }

    /// The function codes of PCKMO that the installed facilities give, as
    /// its query's status word has them: the query, the DEA keys (1 to 3)
    /// and the AES keys (18 to 20). Neither set is disabled: the manual's
    /// "external means" to disable one (SA22-7832-12, PCKMO's programming note) Ferrite
    /// has not.
    fn pckmo_functions(&self) -> u128 {
        let code = |n: u32| 1u128 << (127 - n);
        [0, 1, 2, 3, 18, 19, 20]
            .into_iter()
            .map(code)
            .fold(0, |a, c| a | c)
    }

    /// PERFORM CRYPTOGRAPHIC KEY MANAGEMENT OPERATION (PCKMO, X'B928',
    /// the format RRE with bits 16-31 ignored; SA22-7832-12, pp. 10-75 to
    /// 10-79), privileged (the catalogue's mark). The function code is bits 25-31 of general
    /// register 0, bit 24 must be zero; the parameter block's address is
    /// bits 8-31 of general register 1. The query stores the status word;
    /// the code 1, 2 or 3 wraps the DEA or TDEA key of 8, 16 or 24 bytes at
    /// the block's start in place under the DEA wrapping key and stores
    /// the DEA wrapping key's verification pattern of 24 bytes behind it,
    /// the code 18, 19 or 20 the AES key of 16, 24 or 32 bytes likewise
    /// with the AES wrapping key and its pattern of 32 bytes. The
    /// condition code is unchanged.
    ///
    /// A model choice, as on the oracle: the whole block is checked for
    /// its store before it is fetched, and stored whole, so an access
    /// exception leaves it unchanged; the manual says nothing of the
    /// order.
    pub(crate) fn pckmo(&mut self, mem: &MainStorage) -> Exec {
        let gr0 = self.gpr[0];
        let code = gr0 & 0x7F;
        if gr0 & 0x80 != 0 || self.pckmo_functions() & 1 << (127 - code) == 0 {
            return Err(exc(P::Specification));
        }
        // The address is bits 8-31 of the register: what the storage makes
        // of it.
        let parameters = self.gpr[1];
        if code == 0 {
            let status = self.pckmo_functions().to_be_bytes();
            return self.store(mem, parameters, &status);
        }
        let w = self.config.wrapping_keys();
        let (key, pattern): (usize, &[u8]) = match code {
            1 => (8, &w.dea_pattern),
            2 => (16, &w.dea_pattern),
            3 => (24, &w.dea_pattern),
            18 => (16, &w.aes_pattern),
            19 => (24, &w.aes_pattern),
            _ => (32, &w.aes_pattern),
        };
        let mut block = [0u8; 64];
        let block = &mut block[..key + pattern.len()];
        // An update of the block: the store's exceptions in a store's
        // order before the fetch ([`Cpu::check_update`]): a protected
        // segment whose page has a frame outside the storage is a
        // protection exception, as on the oracle, not addressing.
        self.check_update(mem, parameters, block.len() as u32)?;
        self.fetch(mem, parameters, &mut block[..key])?;
        if code < 18 {
            msa::wrap::wrap_dea(&w.dea, &mut block[..key]);
        } else {
            msa::wrap::wrap_aes(&w.aes, &mut block[..key]);
        }
        block[key..].copy_from_slice(pattern);
        self.store(mem, parameters, block)
    }
}
