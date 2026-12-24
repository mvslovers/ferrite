//! Wire format of the oracle protocol, version 1.
//!
//! All integers are big-endian. Every message is framed as
//! `u32 length | u16 type | u16 reserved | payload`, where `length` counts the
//! bytes after the length field.

use std::fmt;

/// Protocol version implemented by this crate.
pub const VERSION: u16 = 1;

/// Maximum accepted message length (bytes after the length field).
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// Maximum length of a single READ_STORAGE request.
pub const MAX_READ: u32 = 1024 * 1024;

/// Size of the state block in bytes.
pub const STATE_SIZE: usize = 512;

/// Message types.
#[allow(missing_docs)]
pub mod msg {
    pub const HELLO: u16 = 0x0001;
    pub const BYE: u16 = 0x0002;
    pub const RESET: u16 = 0x0010;
    pub const LOAD: u16 = 0x0011;
    pub const SET_KEYS: u16 = 0x0012;
    pub const READ_KEYS: u16 = 0x0013;
    pub const READ_STORAGE: u16 = 0x0014;
    pub const CHANGED_PAGES: u16 = 0x0015;
    pub const SET_STATE: u16 = 0x0020;
    pub const GET_STATE: u16 = 0x0021;
    pub const STEP: u16 = 0x0030;
    pub const REPLY: u16 = 0x8000;
    pub const ERROR: u16 = 0xFFFF;
}

/// Architecture mode of the oracle CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    /// System/370.
    S370 = 0,
    /// ESA/390.
    Esa390 = 1,
    /// z/Architecture.
    Z = 2,
}

impl Arch {
    /// Decodes the wire value.
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::S370),
            1 => Some(Self::Esa390),
            2 => Some(Self::Z),
            _ => None,
        }
    }
}

/// Why a STEP request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// The requested number of instructions was executed.
    CountReached = 0,
    /// The CPU entered a wait state.
    WaitState = 1,
    /// The CPU stopped for another reason (check-stop, operator stop).
    Stopped = 2,
    /// The request timed out.
    Timeout = 3,
}

impl StopReason {
    /// Decodes the wire value.
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::CountReached),
            1 => Some(Self::WaitState),
            2 => Some(Self::Stopped),
            3 => Some(Self::Timeout),
            _ => None,
        }
    }
}

/// Architected CPU state exchanged with the oracle (state block, 512 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpuState {
    /// Architecture mode.
    pub arch: Arch,
    /// CPU address.
    pub cpu_address: u16,
    /// PSW in architected format (8 bytes plus 8 zero bytes before z).
    pub psw: [u8; 16],
    /// General registers (high word zero on 32-bit architectures).
    pub gpr: [u64; 16],
    /// Control registers.
    pub cr: [u64; 16],
    /// Access registers.
    pub ar: [u32; 16],
    /// Floating-point registers.
    pub fpr: [u64; 16],
    /// Floating-point control register.
    pub fpc: u32,
    /// Prefix register.
    pub prefix: u64,
    /// CPU timer.
    pub cpu_timer: u64,
    /// Clock comparator.
    pub clock_comparator: u64,
}

impl CpuState {
    /// A zeroed state for the given architecture.
    pub fn new(arch: Arch) -> Self {
        Self {
            arch,
            cpu_address: 0,
            psw: [0; 16],
            gpr: [0; 16],
            cr: [0; 16],
            ar: [0; 16],
            fpr: [0; 16],
            fpc: 0,
            prefix: 0,
            cpu_timer: 0,
            clock_comparator: 0,
        }
    }

    /// Encodes the state block.
    pub fn encode(&self) -> [u8; STATE_SIZE] {
        let mut b = [0u8; STATE_SIZE];
        b[0] = self.arch as u8;
        b[2..4].copy_from_slice(&self.cpu_address.to_be_bytes());
        b[8..24].copy_from_slice(&self.psw);
        for i in 0..16 {
            put_u64(&mut b, 24 + 8 * i, self.gpr[i]);
            put_u64(&mut b, 152 + 8 * i, self.cr[i]);
            b[280 + 4 * i..284 + 4 * i].copy_from_slice(&self.ar[i].to_be_bytes());
            put_u64(&mut b, 344 + 8 * i, self.fpr[i]);
        }
        b[472..476].copy_from_slice(&self.fpc.to_be_bytes());
        put_u64(&mut b, 480, self.prefix);
        put_u64(&mut b, 488, self.cpu_timer);
        put_u64(&mut b, 496, self.clock_comparator);
        b
    }

    /// Decodes a state block.
    pub fn decode(b: &[u8]) -> Result<Self, ProtocolError> {
        if b.len() != STATE_SIZE {
            return Err(ProtocolError::Malformed("state block has wrong size"));
        }
        let arch = Arch::from_u8(b[0]).ok_or(ProtocolError::Malformed("unknown architecture"))?;
        let mut s = Self::new(arch);
        s.cpu_address = u16::from_be_bytes([b[2], b[3]]);
        s.psw.copy_from_slice(&b[8..24]);
        for i in 0..16 {
            s.gpr[i] = get_u64(b, 24 + 8 * i);
            s.cr[i] = get_u64(b, 152 + 8 * i);
            s.ar[i] = u32::from_be_bytes(b[280 + 4 * i..284 + 4 * i].try_into().unwrap());
            s.fpr[i] = get_u64(b, 344 + 8 * i);
        }
        s.fpc = u32::from_be_bytes(b[472..476].try_into().unwrap());
        s.prefix = get_u64(b, 480);
        s.cpu_timer = get_u64(b, 488);
        s.clock_comparator = get_u64(b, 496);
        Ok(s)
    }
}

impl CpuState {
    /// Whether the PSW is an enabled wait state: the wait bit, and a mask
    /// for I/O or external interruptions (in the BC mode of S/370 any bit
    /// of the system mask, otherwise bits 6 and 7).
    pub fn enabled_wait(&self) -> bool {
        let wait = self.psw[1] & 0x02 != 0;
        let bc = self.arch == Arch::S370 && self.psw[1] & 0x08 == 0;
        let masks = if bc { self.psw[0] } else { self.psw[0] & 0x03 };
        wait && masks != 0
    }
}

/// How every fault of the oracle begins when it is printed
/// ([`ProtocolError::Fault`]): what a harness, and who reads its
/// output, tell from a difference of the emulator by.
pub const ORACLE_FAULT: &str = "ORACLE FAULT";

/// Errors on the protocol level.
#[derive(Debug)]
pub enum ProtocolError {
    /// Transport failure.
    Io(std::io::Error),
    /// The peer sent something that does not follow the protocol.
    Malformed(&'static str),
    /// A reply that is well formed and breaks a rule of the protocol:
    /// the oracle's fault, and no difference of the emulator that is
    /// compared with it. The text begins with [`ORACLE_FAULT`], so that
    /// it reads the same however the error is printed.
    Fault(&'static str),
    /// A replayed run that does not fit its recording (D120): it sent
    /// another request than the recording has, or has other settings.
    /// No difference of the emulator and no fault of the oracle; the
    /// recording is to be made again against the live oracle. The text
    /// begins with [`crate::record::MISFIT`].
    Misfit(String),
    /// The peer answered with an ERROR message.
    Remote {
        /// Error code.
        code: u16,
        /// Message text sent by the peer.
        message: String,
    },
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "oracle I/O error: {e}"),
            Self::Malformed(what) => write!(f, "malformed oracle message: {what}"),
            Self::Fault(what) => write!(f, "{what}"),
            Self::Misfit(what) => write!(f, "{what}"),
            Self::Remote { code, message } => write!(f, "oracle error {code}: {message}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

impl From<std::io::Error> for ProtocolError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Builds a complete framed message.
pub fn frame(msg_type: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&((4 + payload.len()) as u32).to_be_bytes());
    out.extend_from_slice(&msg_type.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(payload);
    out
}

/// Writes a big-endian `u64` into `b` at `off`.
pub(crate) fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_be_bytes());
}

/// Reads a big-endian `u64` from `b` at `off`.
pub(crate) fn get_u64(b: &[u8], off: usize) -> u64 {
    u64::from_be_bytes(b[off..off + 8].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_block_round_trip() {
        let mut s = CpuState::new(Arch::S370);
        s.psw[..8].copy_from_slice(&[0x00, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00]);
        for i in 0..16 {
            s.gpr[i] = 0x1111_0000 + i as u64;
            s.cr[i] = 0x2222_0000 + i as u64;
            s.ar[i] = 0x3333_0000 + i as u32;
            s.fpr[i] = 0x4444_0000_0000_0000 + i as u64;
        }
        s.prefix = 0x2000;
        let b = s.encode();
        assert_eq!(b.len(), STATE_SIZE);
        assert_eq!(&b[24..32], &0x1111_0000u64.to_be_bytes());
        assert_eq!(CpuState::decode(&b).unwrap(), s);
    }

    /// An enabled wait by the PSW's mode: in the BC mode any mask of
    /// the system mask counts, in the EC mode the two of I/O and
    /// external interruptions.
    #[test]
    fn enabled_and_disabled_waits() {
        let wait = |arch, psw: [u8; 2]| {
            let mut s = CpuState::new(arch);
            s.psw[..2].copy_from_slice(&psw);
            s.enabled_wait()
        };
        // BC mode: a channel's mask, the external mask, none.
        assert!(wait(Arch::S370, [0x20, 0x02]));
        assert!(wait(Arch::S370, [0x01, 0x02]));
        assert!(!wait(Arch::S370, [0x00, 0x02]));
        // Not waiting.
        assert!(!wait(Arch::S370, [0x20, 0x00]));
        // EC mode: I/O, external, and PER or DAT alone.
        assert!(wait(Arch::S370, [0x02, 0x0A]));
        assert!(wait(Arch::S370, [0x01, 0x0A]));
        assert!(!wait(Arch::S370, [0x44, 0x0A]));
        assert!(!wait(Arch::S370, [0x03, 0x08]));
        // The later architectures have the EC mode's masks, whatever
        // bit 12 is.
        assert!(wait(Arch::Esa390, [0x02, 0x0A]));
        assert!(!wait(Arch::Z, [0x44, 0x02]));
        assert!(wait(Arch::Z, [0x01, 0x02]));
    }

    #[test]
    fn a_fault_is_printed_as_one() {
        let fault = ProtocolError::Fault("ORACLE FAULT: it broke a rule");
        assert_eq!(fault.to_string(), "ORACLE FAULT: it broke a rule");
        assert!(format!("{fault:?}").contains(ORACLE_FAULT));
    }

    #[test]
    fn frame_layout() {
        let f = frame(msg::HELLO, &[0, 1, 0, 0]);
        assert_eq!(f, [0, 0, 0, 8, 0x00, 0x01, 0, 0, 0, 1, 0, 0]);
    }

    #[test]
    fn rejects_unknown_architecture() {
        let mut b = CpuState::new(Arch::Z).encode();
        b[0] = 7;
        assert!(CpuState::decode(&b).is_err());
    }
}
