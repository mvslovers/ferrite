//! The S/370 program-status word (GA22-7000-10, "Program-Status Word",
//! pp. 4-3 to 4-7).
//!
//! S/370 has two PSW formats, selected by bit 12: the basic-control (BC)
//! mode, compatible with System/360, and the extended-control (EC) mode.

/// Bits that must be zero in an EC-mode PSW: 0, 2-4, 17 and 24-39
/// (GA22-7000-10, "Program-Status-Word Format in EC Mode", p. 4-7).
const EC_MUST_BE_ZERO: u64 = 0xB800_40FF_FF00_0000;

/// A decoded S/370 PSW.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Psw {
    /// Bits 0-7. BC mode: channel masks 0-5, I/O mask for channels 6 and
    /// up (bit 6), external mask (bit 7). EC mode: PER mask (bit 1), DAT
    /// mode (bit 5), I/O mask (bit 6), external mask (bit 7).
    pub system_mask: u8,
    /// Bits 8-11: PSW key.
    pub key: u8,
    /// Bit 12: extended-control mode.
    pub ec: bool,
    /// Bit 13: machine-check mask.
    pub machine_check: bool,
    /// Bit 14: wait state.
    pub wait: bool,
    /// Bit 15: problem state.
    pub problem: bool,
    /// EC mode bit 16: address-space control (dual-address-space facility).
    pub space_control: bool,
    /// BC mode bits 16-31: interruption code.
    pub interruption_code: u16,
    /// BC mode bits 32-33: instruction-length code (0-3, in halfwords).
    pub ilc: u8,
    /// Condition code (BC bits 34-35, EC bits 18-19).
    pub cc: u8,
    /// Program mask (BC bits 36-39, EC bits 20-23): fixed-point overflow,
    /// decimal overflow, exponent underflow, significance.
    pub program_mask: u8,
    /// Bits 40-63: instruction address.
    pub address: u32,
    /// EC mode: the must-be-zero bits as loaded. An invalid PSW is stored
    /// unchanged by the interruption it causes, so they are kept.
    pub reserved: u64,
}

impl Psw {
    /// Program-mask bit for fixed-point overflow.
    pub const FIXED_POINT_OVERFLOW: u8 = 0x8;

    /// Program-mask bit for decimal overflow.
    pub const DECIMAL_OVERFLOW: u8 = 0x4;

    /// Program-mask bit for exponent underflow.
    pub const EXPONENT_UNDERFLOW: u8 = 0x2;

    /// Program-mask bit for significance.
    pub const SIGNIFICANCE: u8 = 0x1;

    /// EC mode system-mask bit for DAT mode.
    pub const EC_DAT: u8 = 0x04;

    /// Decodes a PSW from its eight bytes.
    pub fn from_bytes(b: [u8; 8]) -> Self {
        let ec = b[1] & 0x08 != 0;
        let address = u32::from_be_bytes([0, b[5], b[6], b[7]]);
        let mut psw = Self {
            system_mask: b[0],
            key: b[1] >> 4,
            ec,
            machine_check: b[1] & 0x04 != 0,
            wait: b[1] & 0x02 != 0,
            problem: b[1] & 0x01 != 0,
            address,
            ..Self::default()
        };
        if ec {
            psw.space_control = b[2] & 0x80 != 0;
            psw.cc = (b[2] >> 4) & 0x3;
            psw.program_mask = b[2] & 0xF;
            psw.reserved = u64::from_be_bytes(b) & EC_MUST_BE_ZERO;
        } else {
            psw.interruption_code = u16::from_be_bytes([b[2], b[3]]);
            psw.ilc = b[4] >> 6;
            psw.cc = (b[4] >> 4) & 0x3;
            psw.program_mask = b[4] & 0xF;
        }
        psw
    }

    /// Encodes the PSW as it is stored by an interruption.
    pub fn to_bytes(&self) -> [u8; 8] {
        let mut b = [0u8; 8];
        b[0] = self.system_mask;
        b[1] = (self.key << 4)
            | (u8::from(self.ec) << 3)
            | (u8::from(self.machine_check) << 2)
            | (u8::from(self.wait) << 1)
            | u8::from(self.problem);
        if self.ec {
            b[2] = (u8::from(self.space_control) << 7) | (self.cc << 4) | self.program_mask;
        } else {
            b[2..4].copy_from_slice(&self.interruption_code.to_be_bytes());
            b[4] = (self.ilc << 6) | (self.cc << 4) | self.program_mask;
        }
        b[5..8].copy_from_slice(&self.address.to_be_bytes()[1..]);
        if self.ec {
            b = (u64::from_be_bytes(b) | self.reserved).to_be_bytes();
        }
        b
    }

    /// Whether the PSW is free of early exceptions: in EC mode all
    /// must-be-zero bits are zero (GA22-7000-10, "Exceptions Associated
    /// with the PSW", p. 6-9). The translation facility is assumed to be
    /// installed. Bit 16 is the CPU's to judge, which knows whether it has
    /// the dual-address-space facility (`Cpu::accepts`).
    pub fn is_valid(&self) -> bool {
        !self.ec || self.reserved == 0
    }

    /// Replaces the system mask (bits 0-7). In EC mode, bits 0 and 2-4 must
    /// be zero; they are kept, so that [`Self::is_valid`] reports them.
    pub fn set_system_mask(&mut self, mask: u8) {
        self.system_mask = mask;
        if self.ec {
            const BITS: u64 = 0xB8u64 << 56;
            self.reserved = (self.reserved & !BITS) | (u64::from(mask) << 56 & BITS);
        }
    }

    /// Whether dynamic address translation is on (EC mode only).
    pub fn dat(&self) -> bool {
        self.ec && self.system_mask & Self::EC_DAT != 0
    }

    /// Whether the CPU is enabled for external interruptions and for
    /// I/O interruptions: the external mask (bit 7) is one, and so is
    /// the I/O mask (EC mode, bit 6) or the mask of at least one channel
    /// (BC mode, bits 0-6).
    pub fn enabled(&self) -> bool {
        let io = if self.ec { 0x02 } else { 0xFE };
        self.system_mask & 0x01 != 0 && self.system_mask & io != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bc_mode_round_trip() {
        let bytes = [0xFF, 0x52, 0x00, 0x2A, 0x9C, 0x12, 0x34, 0x56];
        let psw = Psw::from_bytes(bytes);
        assert!(!psw.ec);
        assert_eq!(psw.key, 5);
        assert!(psw.wait);
        assert_eq!(psw.interruption_code, 0x2A);
        assert_eq!(psw.ilc, 2);
        assert_eq!(psw.cc, 1);
        assert_eq!(psw.program_mask, 0xC);
        assert_eq!(psw.address, 0x12_3456);
        assert!(psw.is_valid());
        assert_eq!(psw.to_bytes(), bytes);
    }

    #[test]
    fn ec_mode_fields() {
        let bytes = [0x07, 0x08, 0xAF, 0x00, 0x00, 0x00, 0x20, 0x00];
        let psw = Psw::from_bytes(bytes);
        assert!(psw.ec);
        assert!(psw.dat());
        assert!(psw.space_control);
        assert_eq!(psw.cc, 2);
        assert_eq!(psw.program_mask, 0xF);
        assert_eq!(psw.address, 0x2000);
        assert!(psw.is_valid());
        assert_eq!(psw.to_bytes(), bytes);
    }

    /// Enabled means the external mask and an I/O mask: in EC mode bit
    /// 6, in BC mode the mask of any channel (bits 0-6, where bit 5 is
    /// a channel's mask and not the DAT bit).
    #[test]
    fn enabled_for_io_and_external_interruptions() {
        let ec = |mask: u8| Psw::from_bytes([mask, 0x08, 0, 0, 0, 0, 0, 0]).enabled();
        assert!(ec(0x03) && ec(0x07));
        assert!(!ec(0x02) && !ec(0x01) && !ec(0x05) && !ec(0x00));
        let bc = |mask: u8| Psw::from_bytes([mask, 0, 0, 0, 0, 0, 0, 0]).enabled();
        assert!(bc(0x03) && bc(0x81) && bc(0x05) && bc(0xFF));
        assert!(!bc(0x01) && !bc(0xFE) && !bc(0x00));
    }

    #[test]
    fn ec_mode_must_be_zero_bits_are_kept() {
        // Bits 0, 17 and 39 set.
        let bytes = [0x80, 0x08, 0x40, 0x00, 0x01, 0x00, 0x10, 0x00];
        let psw = Psw::from_bytes(bytes);
        assert!(!psw.is_valid());
        assert_eq!(psw.to_bytes(), bytes);
    }
}
