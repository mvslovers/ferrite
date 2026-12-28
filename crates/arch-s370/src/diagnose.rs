//! DIAGNOSE (GA22-7000-10, p. 10-5): privileged, its functions and
//! exceptions model-dependent. Ferrite's model has one function, X'008',
//! with the facility `diag8` (D71): Ferrite's operator commands from the
//! program, by VM's register convention for its virtual console function
//! (VM/SP System Programmer's Guide SC19-6203-3, pp. 279-284), as Hercules
//! offers its own commands (User Reference V4.00, 5.27). Without the
//! facility, and for every other code, DIAGNOSE is a specification
//! exception (as Hercules' `DIAG8CMD DISABLE`).
//!
//! The Principles of Operation define only the operation code (p. 10-5).
//! VM's instruction is `83 Rx Ry code`, the code the halfword of bytes
//! 2-3, with no base register and no address arithmetic (SC19-6203-3
//! p. 279; GC20-1807-7 p. 182; SY20-0886-1 p. 1-49). With the facility and
//! the code X'0008':
//!
//! - Rx holds the real address of the command text, EBCDIC, several
//!   commands separated by X'15'.
//! - Ry's bits 8-31 hold its length, at most 240 bytes (VM/SP's; VM/370
//!   R6 took 132). Ry zero is no operation (SC19-6203-3 p. 283); so is,
//!   by model choice, any zero length. Bit 1 (X'40' in the high byte)
//!   asks for the response in a buffer: then Rx+1 holds its real address
//!   and Ry+1 its length, at most 8192; Rx and Ry may not be consecutive
//!   registers, nor the same one, nor R15. Bit 0 (X'80', VM's "reject a
//!   password") has no effect: Ferrite's commands take none. The other
//!   six bits, which VM does not define, are ignored (model choice).
//! - The instruction asks the service element to carry out the commands
//!   ([`Stop::Service`]; DIAGNOSE is executed by steps only, never in a
//!   run of instructions, so the stop leaves through the step's
//!   conclusion): it has changed nothing yet, the PSW is the one before
//!   it, and the CPU does not run until the answer comes ([`Cpu::answer`]),
//!   which completes it: the CPU goes on after it. No interruption comes
//!   between the request and the completion, so the commands run once
//!   (an execution again, after an interruption had come between, could
//!   be on another CPU, which would ask again: seen with MVP on MVS/CE
//!   with two CPUs).
//! - It completes with Ry the return code (0, or the number of the
//!   message of the command that failed). With a response buffer, the
//!   response's whole lines that fit are stored (each ended by X'15'), the
//!   rest of the buffer is unchanged: condition code 0 when all fit, Ry+1
//!   the response's length; condition code 1 when not, Ry+1 the bytes that
//!   did not fit (SC19-6203-3's form). Without one, the condition code is
//!   unchanged.
//!
//! The operands are real addresses, as VM's are real to the virtual
//! machine (SC19-6203-3 p. 279; a virtual-storage guest translates them
//! by LRA first, GC20-1807-7 pp. 185-186, as TK5's BSPHRCMD does, seen on
//! Ferrite). An address beyond storage is an addressing exception, as for
//! VM's DIAGNOSE X'4C' (GC20-1807-7 pp. 198-199). Model choices where the
//! manuals are silent: the operands are accessed with the PSW key
//! (key-controlled and fetch protection), the buffer under low-address
//! protection as a store to real locations 0-511; the text and the whole
//! buffer are checked before the commands run, so that an access exception
//! comes before them, and the response is stored when the answer comes;
//! the stores into the buffer are not PER events.

use ferrite_mem::MainStorage;

use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, Stop, exc};

/// The index of `diag8` in the facility catalogue.
static DIAG8: std::sync::LazyLock<Option<u8>> = std::sync::LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "diag8")
        .map(|f| f.index)
});

/// The code of the virtual console function (SC19-6203-3 p. 279).
const CONSOLE_FUNCTION: u32 = 0x008;
/// Ry's high byte: a response buffer is given.
const RESPONSE: u32 = 0x4000_0000;
/// The longest command text, VM/SP's (SC19-6203-3, p. 280).
pub const MAX_TEXT: u32 = 240;
/// The longest response buffer (SC19-6203-3, p. 280).
pub const MAX_RESPONSE: u32 = 8192;
/// EBCDIC new line: between commands, and at the end of each line of the
/// response.
pub const NEW_LINE: u8 = 0x15;
/// Storage is checked a 2K block at a time: the access checks of a
/// block's first byte hold for all its bytes.
const BLOCK: u32 = 2048;

/// What DIAGNOSE X'008' asks the service element for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnose8 {
    /// The request's number on its CPU, which the answer names
    /// ([`Cpu::answer`]).
    pub id: u64,
    /// The command text, EBCDIC, as the program gave it: commands
    /// separated by X'15'.
    pub text: Vec<u8>,
    /// The length of the response buffer, if the program gave one.
    pub buffer: Option<u32>,
}

/// The service element's answer to DIAGNOSE X'008'.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The return code, for Ry: 0, or the number of the message of the
    /// command that failed.
    pub code: u32,
    /// The response, EBCDIC, each line ended by X'15'; for a buffer only.
    pub response: Vec<u8>,
}

/// What completes a DIAGNOSE X'008' that waits: the instruction address
/// after it and its ILC, the number of Ry, and the response buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    next: u32,
    ilc: u8,
    ry: usize,
    buffer: Option<(u32, u32)>,
}

/// DIAGNOSE X'008' between its request and its completion.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Service {
    state: State,
    /// The requests made, for their numbers.
    requests: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum State {
    /// Nothing asked.
    #[default]
    Idle,
    /// Asked: what completes the instruction, which waits for the answer,
    /// the request's number, and the request until the caller of the step
    /// takes it.
    Asked(Pending, u64, Option<Diagnose8>),
}

impl Cpu {
    /// DIAGNOSE (p. 10-5): its Rx and Ry fields and its code.
    pub(crate) fn diagnose(&mut self, mem: &MainStorage, rx: usize, ry: usize, code: u32) -> Exec {
        let installed = DIAG8.is_some_and(|i| self.facilities.contains(i));
        if !installed || code != CONSOLE_FUNCTION {
            return Err(exc(P::Specification));
        }
        let control = self.gpr[ry];
        let length = control & 0x00FF_FFFF;
        if length == 0 {
            return Ok(());
        }
        if length > MAX_TEXT {
            return Err(exc(P::Specification));
        }
        let buffer = if control & RESPONSE != 0 {
            let consecutive = rx + 1 == ry || ry + 1 == rx;
            if rx == 15 || ry == 15 || rx == ry || consecutive {
                return Err(exc(P::Specification));
            }
            let size = self.gpr[ry + 1];
            if size > MAX_RESPONSE {
                return Err(exc(P::Specification));
            }
            Some((self.gpr[rx + 1] & ADDR_MASK, size))
        } else {
            None
        };
        let text = self.fetch_real_operand(mem, self.gpr[rx] & ADDR_MASK, length)?;
        if let Some((at, size)) = buffer {
            self.check_real_store(mem, at, size)?;
        }
        self.service.requests += 1;
        let id = self.service.requests;
        let request = Diagnose8 {
            id,
            text,
            buffer: buffer.map(|(_, size)| size),
        };
        let pending = Pending {
            next: self.psw.address,
            ilc: self.psw.ilc,
            ry,
            buffer,
        };
        self.service.state = State::Asked(pending, id, Some(request));
        Err(Stop::Service)
    }

    /// The end of DIAGNOSE X'008' with the service element's answer.
    fn complete_diagnose(
        &mut self,
        mem: &MainStorage,
        ry: usize,
        buffer: Option<(u32, u32)>,
        answer: &Answer,
    ) {
        if let Some((at, size)) = buffer {
            let response = &answer.response;
            let mut fits = 0;
            for line in response.split_inclusive(|b| *b == NEW_LINE) {
                if fits + line.len() > size as usize {
                    break;
                }
                fits += line.len();
            }
            self.store_real_checked(mem, at, &response[..fits]);
            let all = fits == response.len();
            self.psw.cc = if all { 0 } else { 1 };
            self.gpr[ry + 1] = if all { fits } else { response.len() - fits } as u32;
        }
        self.gpr[ry] = answer.code;
    }

    /// The bytes of an operand at a real address, with the PSW key.
    fn fetch_real_operand(&self, mem: &MainStorage, at: u32, length: u32) -> Exec<Vec<u8>> {
        let mut text = Vec::with_capacity(length as usize);
        let mut done = 0;
        while done < length {
            let a = at.wrapping_add(done) & ADDR_MASK;
            let n = (BLOCK - a % BLOCK).min(length - done);
            let abs = self.access_real(mem, a, false, self.psw.key, false)?;
            let mut part = vec![0; n as usize];
            let _ = mem.read(abs, &mut part);
            let _ = mem.mark(abs, false);
            self.real_referenced(abs, n as usize, crate::compare::Used::Fetch);
            text.extend_from_slice(&part);
            done += n;
        }
        Ok(text)
    }

    /// Checks that `length` bytes at a real address may be stored with
    /// the PSW key.
    fn check_real_store(&self, mem: &MainStorage, at: u32, length: u32) -> Exec {
        let mut done = 0;
        while done < length {
            let a = at.wrapping_add(done) & ADDR_MASK;
            let n = (BLOCK - a % BLOCK).min(length - done);
            self.access_real(mem, a, true, self.psw.key, true)?;
            done += n;
        }
        Ok(())
    }

    /// Stores at a real address checked by [`Self::check_real_store`].
    fn store_real_checked(&self, mem: &MainStorage, at: u32, data: &[u8]) {
        let mut done = 0;
        while done < data.len() {
            let a = at.wrapping_add(done as u32) & ADDR_MASK;
            let n = ((BLOCK - a % BLOCK) as usize).min(data.len() - done);
            let abs = self.absolute(a);
            let _ = mem.write(abs, &data[done..done + n]);
            let _ = mem.mark(abs, true);
            self.real_referenced(abs, n, crate::compare::Used::Store);
            done += n;
        }
    }

    /// The request of the DIAGNOSE X'008' that ended the last step
    /// ([`crate::Step::Service`]); the instruction waits for the answer.
    pub(crate) fn take_service_request(&mut self) -> Diagnose8 {
        match &mut self.service.state {
            State::Asked(_, _, request) => request.take().expect("a request not taken"),
            _ => unreachable!("a step ends with Service only after a request"),
        }
    }

    /// Whether a DIAGNOSE X'008' waits for the service element's answer:
    /// the CPU must not run until [`Self::answer`].
    pub fn awaits_answer(&self) -> bool {
        matches!(self.service.state, State::Asked(..))
    }

    /// The service element's answer to the request numbered `id`: the
    /// DIAGNOSE X'008' that waits completes with it, and the CPU goes on
    /// after it. An answer to a request that no longer waits (a reset came
    /// between) is dropped.
    pub fn answer(&mut self, mem: &MainStorage, id: u64, answer: &Answer) {
        if let State::Asked(pending, asked, _) = self.service.state
            && asked == id
        {
            self.service.state = State::Idle;
            self.complete_diagnose(mem, pending.ry, pending.buffer, answer);
            self.psw.address = pending.next;
            self.psw.ilc = pending.ilc;
            // It was the instruction of a step: the CPU stops after the
            // pending interruptions (GA22-7000-10 p. 12-4; D218 Q6).
            if std::mem::take(&mut self.tests.stepping) {
                self.stop_pending = true;
            }
            self.publish();
        }
    }

    /// A reset forgets the DIAGNOSE X'008' in progress.
    pub(crate) fn forget_service(&mut self) {
        self.service.state = State::Idle;
    }
}
