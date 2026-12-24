//! X'75', the TCP/IP instruction of Hercules (D68): one socket call of a
//! guest's socket library in two executions, the request and the result,
//! on the host's sockets ([`SocketCalls`]). No IBM manual exists; the
//! interface is Hercules' (`x75.c`, `tcpip.c`, read as the specification
//! by the maintainer's leave), kept for libc370's socket provider:
//!
//! - RX format; the R1 field is not used; the condition code is
//!   unchanged. The facility `tcpip` installs it, for the supervisor and
//!   the problem state.
//! - GR0 is 0 at each call; the instruction sets it to 1 once its first
//!   step is done, so that a re-execution after an access exception does
//!   not repeat it. GR3 0 is the request, GR3 1 the result.
//! - The request: a conversation is opened for GR1 bytes; GR14 is its
//!   handle, GR2 the slot of its request buffer. The GR1 bytes at the
//!   second operand are fetched into it, in pieces of up to 256 bytes,
//!   each advancing the base register and the operand address and
//!   counting GR1 down; then the call is made: the function in GR7, its
//!   arguments in GR8 and GR9.
//! - The result: GR1 is set to the result's length, GR2 to the slot of
//!   its buffer, GR4 to the call's result; the bytes are stored at the
//!   second operand as the request's were fetched; the conversation is
//!   closed and GR14 set to 0.
//! - GR15 is 0 at the end; -1 when a handle or a slot is not the
//!   conversation's, a request too long or the table full (the guest's
//!   library then skips the result).
//!
//! Better than Hercules, without changing the interface: the handle
//! (GR14) and the slot (GR2) are checked against this side's table and
//! never used as host addresses; a re-execution after an access exception
//! goes on at the right place of the buffer (hyperion#885); one lock over the
//! table, for every CPU.

use std::collections::BTreeMap;
use std::sync::Mutex;

use ferrite_mem::MainStorage;

use crate::cpu::{ADDR_MASK, Cpu, Exec};

/// The host side: the socket calls of the interface's function codes.
pub trait SocketCalls: Send + Sync {
    /// One call: the function code (GR7), its arguments (GR8, GR9) and
    /// the request's bytes: the result (GR4) and the result's bytes.
    fn call(&self, function: u32, aux1: u32, aux2: u32, request: &[u8]) -> (u32, Vec<u8>);
    /// A system reset: every socket closed.
    fn reset(&self);
}

/// The longest request: a longer one gets GR15 -1.
pub const MAX_REQUEST: u32 = 1 << 20;

/// The conversations open at once; a new one replaces the oldest beyond.
pub const MAX_CONVERSATIONS: usize = 1024;

/// The largest piece moved at once.
const PIECE: u32 = 256;

/// GR15 when the call failed.
const FAILED: u32 = u32::MAX;

/// One socket call between its request and its result.
struct Conversation {
    request: Vec<u8>,
    result: Vec<u8>,
    answer: u32,
    /// When it was opened, for replacing the oldest.
    born: u64,
}

#[derive(Default)]
struct Conversations {
    open: BTreeMap<u32, Conversation>,
    /// The next handle tried.
    next: u32,
    born: u64,
}

impl Conversations {
    fn open(&mut self, length: usize) -> u32 {
        if self.open.len() >= MAX_CONVERSATIONS
            && let Some((&oldest, _)) = self.open.iter().min_by_key(|(_, c)| c.born)
        {
            self.open.remove(&oldest);
        }
        let handle = loop {
            self.next = self.next.wrapping_add(1) & HANDLE_MASK;
            if self.next != 0 && !self.open.contains_key(&self.next) {
                break self.next;
            }
        };
        self.born += 1;
        self.open.insert(
            handle,
            Conversation {
                request: vec![0; length],
                result: Vec::new(),
                answer: 0,
                born: self.born,
            },
        );
        handle
    }
}

/// Handles fit 30 bits: a slot is the handle twice, and once more for
/// the result.
const HANDLE_MASK: u32 = 0x3FFF_FFFF;

/// The slot of a conversation's buffer, as GR2 has it.
fn slot(handle: u32, result: bool) -> u32 {
    handle << 1 | u32::from(result)
}

/// X'75' of a configuration: its conversations and the host's sockets.
pub struct Tcpip {
    host: Box<dyn SocketCalls>,
    conversations: Mutex<Conversations>,
}

impl std::fmt::Debug for Tcpip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.conversations.lock().unwrap().open.len();
        f.debug_struct("Tcpip").field("conversations", &n).finish()
    }
}

impl Tcpip {
    /// X'75' on these host sockets.
    pub fn new(host: Box<dyn SocketCalls>) -> Self {
        Self {
            host,
            conversations: Mutex::default(),
        }
    }

    /// A system reset: the conversations and the sockets are gone.
    pub fn reset(&self) {
        *self.conversations.lock().unwrap() = Conversations::default();
        self.host.reset();
    }

    /// The conversations open, for tests.
    pub fn open(&self) -> usize {
        self.conversations.lock().unwrap().open.len()
    }

    /// The length of a conversation's buffer, if `slot` is its slot.
    fn length(&self, handle: u32, slot_given: u32, result: bool) -> Option<usize> {
        if slot_given != slot(handle, result) {
            return None;
        }
        let c = self.conversations.lock().unwrap();
        let conversation = c.open.get(&handle)?;
        Some(if result {
            conversation.result.len()
        } else {
            conversation.request.len()
        })
    }
}

impl Cpu {
    /// X'75' (see the module): `x2`, `b2`, `d2` the second operand.
    pub(crate) fn tcpip(&mut self, mem: &MainStorage, x2: usize, b2: usize, d2: u32) -> Exec {
        // A call of the host's sockets may take long by the host's
        // clock: no CPU waits for this one meanwhile, until its next
        // run begins (`lead.rs`).
        self.lead_off();
        let Some(tcpip) = self.config.tcpip() else {
            self.gpr[15] = FAILED;
            return Ok(());
        };
        let result = self.gpr[3] != 0;
        // The first step, once per call.
        if self.gpr[0] == 0 {
            let mut c = tcpip.conversations.lock().unwrap();
            if result {
                let Some(conversation) = c.open.get(&self.gpr[14]) else {
                    self.gpr[15] = FAILED;
                    return Ok(());
                };
                self.gpr[1] = conversation.result.len() as u32;
                self.gpr[4] = conversation.answer;
                self.gpr[2] = slot(self.gpr[14], true);
            } else {
                if self.gpr[1] > MAX_REQUEST {
                    self.gpr[15] = FAILED;
                    return Ok(());
                }
                let handle = c.open(self.gpr[1] as usize);
                self.gpr[14] = handle;
                self.gpr[2] = slot(handle, false);
            }
            self.gpr[0] = 1;
        }
        // The bytes, piece by piece; each piece's progress is kept in
        // GR1 and the base register, so that a re-execution after an
        // access exception goes on where it stopped.
        let mut address = self.effective(x2, b2, d2);
        while self.gpr[1] != 0 {
            let handle = self.gpr[14];
            let Some(length) = tcpip.length(handle, self.gpr[2], result) else {
                self.gpr[15] = FAILED;
                return Ok(());
            };
            let left = self.gpr[1] as usize;
            if left > length {
                self.gpr[15] = FAILED;
                return Ok(());
            }
            let at = length - left;
            let n = self.gpr[1].min(PIECE) as usize;
            if result {
                let piece = {
                    let c = tcpip.conversations.lock().unwrap();
                    c.open[&handle].result[at..at + n].to_vec()
                };
                self.store(mem, address, &piece)?;
            } else {
                let mut piece = vec![0u8; n];
                self.fetch(mem, address, &mut piece)?;
                let mut c = tcpip.conversations.lock().unwrap();
                if let Some(conversation) = c.open.get_mut(&handle) {
                    conversation.request[at..at + n].copy_from_slice(&piece);
                }
            }
            address = address.wrapping_add(n as u32) & ADDR_MASK;
            if b2 != 0 {
                self.gpr[b2] = self.gpr[b2].wrapping_add(n as u32);
            }
            self.gpr[1] -= n as u32;
        }
        // The second step: the call, or the end of the conversation.
        let handle = self.gpr[14];
        if result {
            if tcpip
                .conversations
                .lock()
                .unwrap()
                .open
                .remove(&handle)
                .is_none()
            {
                self.gpr[15] = FAILED;
                return Ok(());
            }
            self.gpr[14] = 0;
        } else {
            let request = {
                let c = tcpip.conversations.lock().unwrap();
                match c.open.get(&handle) {
                    Some(conversation) => conversation.request.clone(),
                    None => {
                        self.gpr[15] = FAILED;
                        return Ok(());
                    }
                }
            };
            // Without the table's lock: a resolver call may wait.
            let (answer, bytes) = tcpip
                .host
                .call(self.gpr[7], self.gpr[8], self.gpr[9], &request);
            let mut c = tcpip.conversations.lock().unwrap();
            if let Some(conversation) = c.open.get_mut(&handle) {
                conversation.answer = answer;
                conversation.result = bytes;
            }
        }
        self.gpr[15] = 0;
        Ok(())
    }
}
