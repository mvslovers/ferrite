//! The meaning of general instructions that more than one architecture
//! family has, as functions of their operands, the register width, the
//! addressing mode and the condition code (D101).
//!
//! No CPU type: the CPU of a family decodes the instruction, reads the
//! operands, calls these functions and stores what they return. An
//! S/370 with Hercules' instruction extension uses them with registers
//! of 32 bits and the 24-bit addressing mode; a later family uses them
//! with its own.
//!
//! Sources: SA22-7832-12 (z/Architecture Principles of Operation),
//! chapters 5 and 7, for the instructions of ESA/390's immediate-and-
//! relative-instruction facility and for TEST ADDRESSING MODE;
//! SA22-7085-1 (370-XA) for INSERT PROGRAM MASK, BRANCH AND SET MODE and
//! BRANCH AND SAVE AND SET MODE; SA22-7201-08 (ESA/390), chapters 5 and
//! 7, for the instructions that z/Architecture added to ESA/390 (N3):
//! the logical arithmetic with carry and borrow, MULTIPLY LOGICAL,
//! DIVIDE LOGICAL, LOAD and STORE REVERSED, ROTATE LEFT SINGLE LOGICAL
//! and the relative addresses of 32 bits.

/// The addressing mode: how many bits of an address are used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressingMode {
    /// 24 bits, the only mode of an S/370.
    Bits24,
    /// 31 bits (370-XA and later).
    Bits31,
    /// 64 bits (z/Architecture).
    Bits64,
}

impl AddressingMode {
    /// The bits of an address in this mode.
    pub const fn mask(self) -> u64 {
        match self {
            Self::Bits24 => 0x00FF_FFFF,
            Self::Bits31 => 0x7FFF_FFFF,
            Self::Bits64 => u64::MAX,
        }
    }
}

/// The branch address of a relative-branch instruction: the address of
/// the instruction, or of EXECUTE's target when EXECUTE executes it, plus
/// the number of halfwords `i2`, in the addressing mode; a carry out of
/// the address is ignored (SA22-7832-12, "Branch-Address Generation",
/// p. 5-12). The address is not used to access storage as part of the
/// branch.
pub const fn relative_address(instruction: u64, i2: i16, mode: AddressingMode) -> u64 {
    instruction.wrapping_add((i2 as i64 * 2) as u64) & mode.mask()
}

/// The link information of BRANCH RELATIVE AND SAVE in the low 32 bits
/// of the first operand: the updated instruction address, in the 31-bit
/// mode with a one in bit 0, in the 24-bit mode with zeros in bits 0-7
/// (SA22-7832-12, p. 7-45; as BRANCH AND SAVE). `None` in the 64-bit
/// mode, where the address takes the whole register.
pub const fn link_32(next: u64, mode: AddressingMode) -> Option<u32> {
    match mode {
        AddressingMode::Bits24 => Some((next & 0x00FF_FFFF) as u32),
        AddressingMode::Bits31 => Some((next & 0x7FFF_FFFF) as u32 | 0x8000_0000),
        AddressingMode::Bits64 => None,
    }
}

/// The branch address of an instruction that takes it from a register:
/// the register's contents under the addressing mode, the bits left of
/// the address ignored (SA22-7832-12, p. 5-12). For BRANCH AND SET MODE
/// and BRANCH AND SAVE AND SET MODE the mode is the new one (SA22-7085-1,
/// pp. 7-11, 7-12).
pub const fn branch_address(register: u64, mode: AddressingMode) -> u64 {
    register & mode.mask()
}

/// TEST ADDRESSING MODE: condition code 0 in the 24-bit mode, 1 in the
/// 31-bit mode, 3 in the 64-bit mode (SA22-7832-12, p. 7-399).
pub const fn test_addressing_mode(mode: AddressingMode) -> u8 {
    match mode {
        AddressingMode::Bits24 => 0,
        AddressingMode::Bits31 => 1,
        AddressingMode::Bits64 => 3,
    }
}

/// BRANCH AND SET MODE's first operand in the 24-bit and 31-bit modes:
/// the addressing mode's bit, PSW bit 32, in bit 0 of the register's low
/// 32 bits; bits 1-31 stay (SA22-7085-1, p. 7-12). `None` in the 64-bit
/// mode, which marks another bit.
pub const fn insert_addressing_mode(register: u32, mode: AddressingMode) -> Option<u32> {
    match mode {
        AddressingMode::Bits24 => Some(register & 0x7FFF_FFFF),
        AddressingMode::Bits31 => Some(register | 0x8000_0000),
        AddressingMode::Bits64 => None,
    }
}

/// The result of a signed addition of 32 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sum {
    /// The sum, without the carry out of the sign position.
    pub value: u32,
    /// The condition code: 0 zero, 1 less than zero, 2 greater than zero,
    /// 3 overflow.
    pub cc: u8,
}

impl Sum {
    /// Whether the sum overflowed: a fixed-point-overflow exception when
    /// the PSW's mask is one.
    pub const fn overflow(self) -> bool {
        self.cc == 3
    }
}

/// ADD HALFWORD IMMEDIATE and the other signed additions of 32 bits: on
/// an overflow the sum is what the carry into the sign position left, and
/// the condition code is 3 (SA22-7832-12, p. 7-28).
pub const fn add_signed_32(a: u32, b: i32) -> Sum {
    let (sum, overflow) = (a as i32).overflowing_add(b);
    let cc = if overflow {
        3
    } else if sum == 0 {
        0
    } else if sum < 0 {
        1
    } else {
        2
    };
    Sum {
        value: sum as u32,
        cc,
    }
}

/// COMPARE HALFWORD IMMEDIATE and the other signed comparisons of 32
/// bits: condition code 0 equal, 1 first operand low, 2 first operand
/// high (SA22-7832-12, p. 7-149).
pub const fn compare_signed_32(a: u32, b: i32) -> u8 {
    let a = a as i32;
    if a == b {
        0
    } else if a < b {
        1
    } else {
        2
    }
}

/// MULTIPLY HALFWORD IMMEDIATE and MULTIPLY SINGLE: the rightmost 32 bits
/// of the signed product. An overflow is not indicated and the condition
/// code does not change (SA22-7832-12, pp. 7-305, 7-307).
pub const fn multiply_single_32(a: u32, b: i32) -> u32 {
    (a as i32).wrapping_mul(b) as u32
}

/// TEST UNDER MASK HIGH and LOW: the sixteen bits `bits` of the first
/// operand under `mask`. Condition code 0: the selected bits are all
/// zeros, or the mask is; 1: zeros and ones, the leftmost selected bit
/// zero; 2: zeros and ones, the leftmost one; 3: all ones (SA22-7832-12,
/// p. 7-400).
pub const fn test_under_mask_16(bits: u16, mask: u16) -> u8 {
    let selected = bits & mask;
    if selected == 0 {
        0
    } else if selected == mask {
        3
    } else if selected & (0x8000 >> mask.leading_zeros()) != 0 {
        2
    } else {
        1
    }
}

/// BRANCH RELATIVE ON COUNT and BRANCH ON COUNT with a count of 32 bits:
/// the count less one, an overflow ignored, and whether to branch: when
/// the result is not zero (SA22-7832-12, p. 7-47).
pub const fn count_32(count: u32) -> (u32, bool) {
    let count = count.wrapping_sub(1);
    (count, count != 0)
}

/// BRANCH (RELATIVE) ON INDEX HIGH and LOW OR EQUAL with operands of 32
/// bits: the first operand plus the increment, an overflow ignored, and
/// whether the sum is high against the compare value, all signed. The
/// caller reads the increment and the compare value before it stores the
/// sum, since the first operand's register may be one of them
/// (SA22-7832-12, pp. 7-47, 7-48).
pub const fn index_32(value: u32, increment: u32, compare: u32) -> (u32, bool) {
    let sum = (value as i32).wrapping_add(increment as i32);
    (sum as u32, sum > compare as i32)
}

/// INSERT PROGRAM MASK: the condition code goes to bits 2-3 and the
/// program mask to bits 4-7 of the register's low 32 bits, bits 0-1
/// become zeros, bits 8-31 stay (SA22-7085-1, p. 7-27).
pub const fn insert_program_mask(register: u32, cc: u8, program_mask: u8) -> u32 {
    (register & 0x00FF_FFFF) | ((cc as u32 & 3) << 28) | ((program_mask as u32 & 0xF) << 24)
}

/// The address that a relative instruction with an immediate field of 32
/// bits designates (LARL, BRCL, BRASL): the number of halfwords `i2`
/// from the instruction's address, or from EXECUTE's target when EXECUTE
/// executes it; a carry out of the address is ignored, and in the 24-bit
/// mode bits 0-7 of the sum too (SA22-7201-08, pp. 5-8 and 5-9).
pub const fn relative_long_address(instruction: u64, i2: i32, mode: AddressingMode) -> u64 {
    instruction.wrapping_add((i2 as i64 * 2) as u64) & mode.mask()
}

/// What the logical arithmetic with carry or borrow returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Logical {
    /// The sum or the difference.
    pub value: u32,
    /// The condition code: its right bit a result that is not zero, its
    /// left bit a carry out of bit 0, which for a subtraction means no
    /// borrow.
    pub cc: u8,
}

/// The carry that ADD LOGICAL WITH CARRY adds, and the absence of the
/// borrow that SUBTRACT LOGICAL WITH BORROW subtracts: the left bit of
/// the two-bit condition code (SA22-7201-08, pp. 7-13 and 7-128,
/// programming note 1 of each).
pub const fn carry(cc: u8) -> bool {
    cc & 2 != 0
}

/// ADD LOGICAL WITH CARRY (ALC, ALCR): the sum of two unsigned integers
/// of 32 bits and the carry; condition code 0 zero and no carry, 1 not
/// zero and no carry, 2 zero and carry, 3 not zero and carry
/// (SA22-7201-08, p. 7-13).
pub const fn add_logical_with_carry_32(a: u32, b: u32, carry: bool) -> Logical {
    let sum = a as u64 + b as u64 + carry as u64;
    let value = sum as u32;
    Logical {
        value,
        cc: ((sum >> 32) as u8) << 1 | (value != 0) as u8,
    }
}

/// SUBTRACT LOGICAL WITH BORROW (SLB, SLBR): the one's complement of the
/// second operand and the left bit of the condition code are added to
/// the first; condition code 0 zero and borrow, 1 not zero and borrow,
/// 2 zero and no borrow, 3 not zero and no borrow (SA22-7201-08,
/// p. 7-128, programming note 2).
pub const fn subtract_logical_with_borrow_32(a: u32, b: u32, carry: bool) -> Logical {
    add_logical_with_carry_32(a, !b, carry)
}

/// MULTIPLY LOGICAL (ML, MLR): the unsigned product of 64 bits; there is
/// no overflow (SA22-7201-08, p. 7-99).
pub const fn multiply_logical_32(multiplicand: u32, multiplier: u32) -> u64 {
    multiplicand as u64 * multiplier as u64
}

/// DIVIDE LOGICAL (DL, DLR): the remainder and the quotient of an
/// unsigned dividend of 64 bits by an unsigned divisor of 32. `None` is
/// a fixed-point-divide exception: the divisor is zero, zero by zero
/// included, or the quotient has more than 32 bits (SA22-7201-08,
/// p. 7-73).
pub const fn divide_logical_32(dividend: u64, divisor: u32) -> Option<(u32, u32)> {
    if divisor == 0 {
        return None;
    }
    let quotient = dividend / divisor as u64;
    if quotient > u32::MAX as u64 {
        return None;
    }
    Some(((dividend % divisor as u64) as u32, quotient as u32))
}

/// LOAD REVERSED and STORE REVERSED of four bytes (LRV, LRVR, STRV):
/// the left-to-right sequence of the bytes reversed (SA22-7201-08,
/// pp. 7-81 and 7-126).
pub const fn reverse_32(value: u32) -> u32 {
    value.swap_bytes()
}

/// LOAD REVERSED and STORE REVERSED of two bytes (LRVH, STRVH).
pub const fn reverse_16(value: u16) -> u16 {
    value.swap_bytes()
}

/// ROTATE LEFT SINGLE LOGICAL (RLL): the rightmost six bits of the
/// second-operand address are the number of positions; a bit that
/// leaves on the left enters on the right, so 32 to 63 positions are 0
/// to 31 (SA22-7201-08, p. 7-116).
pub const fn rotate_left_32(value: u32, address: u64) -> u32 {
    value.rotate_left((address & 0x3F) as u32 % 32)
}

/// The half of a register of 32 bits that an immediate operand of 16
/// bits works on: its bits 0-15 or 16-31, which are bits 32-47 and
/// 48-63 of z/Architecture's register of 64 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    /// Bits 0-15 of the 32 (IILH, NILH, OILH, LLILH).
    High,
    /// Bits 16-31 of the 32 (IILL, NILL, OILL, LLILL).
    Low,
}

impl Half {
    /// The positions that the half is left of the register's right end.
    const fn shift(self) -> u32 {
        match self {
            Self::High => 16,
            Self::Low => 0,
        }
    }

    /// The half of `register`.
    const fn of(self, register: u32) -> u16 {
        (register >> self.shift()) as u16
    }
}

/// INSERT IMMEDIATE (IILH, IILL): the operand replaces the half, and
/// the rest of the register remains. The condition code does not change
/// (SA22-7832-12, p. 7-262).
pub const fn insert_immediate_16(register: u32, half: Half, i2: u16) -> u32 {
    register & !(0xFFFF << half.shift()) | (i2 as u32) << half.shift()
}

/// AND IMMEDIATE (NILH, NILL): the operand is ANDed with the half, and
/// the rest of the register remains. Condition code 0: the sixteen bits
/// of the result are zeros; 1: they are not. The other half does not
/// count (SA22-7832-12, p. 7-34, and its programming note).
pub const fn and_immediate_16(register: u32, half: Half, i2: u16) -> Logical {
    let bits = half.of(register) & i2;
    Logical {
        value: insert_immediate_16(register, half, bits),
        cc: (bits != 0) as u8,
    }
}

/// OR IMMEDIATE (OILH, OILL): as [`and_immediate_16`], ORed
/// (SA22-7832-12, p. 7-313).
pub const fn or_immediate_16(register: u32, half: Half, i2: u16) -> Logical {
    let bits = half.of(register) | i2;
    Logical {
        value: insert_immediate_16(register, half, bits),
        cc: (bits != 0) as u8,
    }
}

/// LOAD LOGICAL IMMEDIATE (LLILH, LLILL): the operand in the half, and
/// zeros in the rest of the register. The condition code does not
/// change (SA22-7832-12, p. 7-280).
pub const fn load_logical_immediate_16(half: Half, i2: u16) -> u32 {
    (i2 as u32) << half.shift()
}

/// LOAD BYTE (LB): the byte as a signed binary integer of eight bits,
/// extended with its sign to 32. The condition code does not change
/// (SA22-7832-12, chapter 7, LOAD BYTE).
pub const fn load_byte_32(byte: u8) -> u32 {
    byte as i8 as i32 as u32
}

/// ADD LOGICAL IMMEDIATE (ALFI) and the other logical additions of 32
/// bits: the sum of two unsigned integers; condition code 0 zero and no
/// carry, 1 not zero and no carry, 2 zero and carry, 3 not zero and
/// carry (SA22-7832-12, p. 7-29).
pub const fn add_logical_32(a: u32, b: u32) -> Logical {
    add_logical_with_carry_32(a, b, false)
}

/// SUBTRACT LOGICAL IMMEDIATE (SLFI) and the other logical subtractions
/// of 32 bits: the one's complement of the second operand and a one are
/// added to the first. Condition code 1 not zero and borrow, 2 zero and
/// no borrow, 3 not zero and no borrow; 0 cannot be, as a difference of
/// zero comes with a carry (SA22-7832-12, p. 7-397, programming notes 1
/// and 3).
pub const fn subtract_logical_32(a: u32, b: u32) -> Logical {
    add_logical_with_carry_32(a, !b, true)
}

/// COMPARE LOGICAL IMMEDIATE (CLFI) and the other logical comparisons of
/// 32 bits: the operands as unsigned integers; condition code 0 equal,
/// 1 first operand low, 2 first operand high (SA22-7832-12, p. 7-152).
pub const fn compare_logical_32(a: u32, b: u32) -> u8 {
    if a == b {
        0
    } else if a < b {
        1
    } else {
        2
    }
}

/// What AND, OR and EXCLUSIVE OR of 32 bits return: the result, and
/// condition code 0 when it is zero and 1 when it is not.
const fn bits_32(value: u32) -> Logical {
    Logical {
        value,
        cc: (value != 0) as u8,
    }
}

/// AND IMMEDIATE (NILF) and the other ANDs of 32 bits (SA22-7832-12,
/// p. 7-34).
pub const fn and_32(a: u32, b: u32) -> Logical {
    bits_32(a & b)
}

/// OR IMMEDIATE (OILF) and the other ORs of 32 bits (SA22-7832-12,
/// p. 7-313).
pub const fn or_32(a: u32, b: u32) -> Logical {
    bits_32(a | b)
}

/// EXCLUSIVE OR IMMEDIATE (XILF) and the other EXCLUSIVE ORs of 32 bits:
/// "The condition code is set based on the result of the 32-bit
/// EXCLUSIVE OR operation" (SA22-7832-12, p. 7-255).
pub const fn exclusive_or_32(a: u32, b: u32) -> Logical {
    bits_32(a ^ b)
}

/// LOAD AND TEST (LT) of 32 bits: the condition code for the sign and
/// magnitude of the operand as a signed binary integer, 0 zero, 1 less
/// than zero, 2 greater than zero. The operand itself is placed
/// unchanged (SA22-7832-12, p. 7-269).
pub const fn test_32(value: u32) -> u8 {
    if value == 0 {
        0
    } else if value >> 31 != 0 {
        1
    } else {
        2
    }
}

/// LOAD HALFWORD (LHR): the halfword as a signed binary integer of 16
/// bits, extended with its sign to 32. The condition code does not
/// change (SA22-7832-12, p. 7-275).
pub const fn load_halfword_32(half: u16) -> u32 {
    half as i16 as i32 as u32
}

/// LOAD LOGICAL CHARACTER (LLC, LLCR): the byte in bits 24-31 and zeros
/// in bits 0-23. The condition code does not change (SA22-7832-12,
/// p. 7-278).
pub const fn load_logical_character_32(byte: u8) -> u32 {
    byte as u32
}

/// LOAD LOGICAL HALFWORD (LLH, LLHR): the halfword in bits 16-31 and
/// zeros in bits 0-15. The condition code does not change
/// (SA22-7832-12, p. 7-279).
pub const fn load_logical_halfword_32(half: u16) -> u32 {
    half as u32
}

/// Whether the mask M3 of a compare-and-branch or compare-and-trap
/// instruction selects the comparison's result `cc` (0 equal, 1 first
/// operand low, 2 first operand high): bit 0 of the mask is for equal,
/// bit 1 for low, bit 2 for high. Bit 3 "is reserved and should be
/// zero" and is not looked at (SA22-7832-12, p. 7-134).
pub const fn comparison_selected(m3: u8, cc: u8) -> bool {
    m3 & (0x8 >> cc) & 0xE != 0
}

/// A signed comparison of 64 bits (CGHSI, whose first operand is a
/// doubleword of storage): condition code 0 equal, 1 first operand low,
/// 2 first operand high (SA22-7832-12, p. 7-149).
pub const fn compare_signed_64(a: u64, b: i64) -> u8 {
    let a = a as i64;
    if a == b {
        0
    } else if a < b {
        1
    } else {
        2
    }
}

/// A logical comparison of 64 bits (CLGHSI): the operands as unsigned
/// integers (SA22-7832-12, p. 7-151).
pub const fn compare_logical_64(a: u64, b: u64) -> u8 {
    if a == b {
        0
    } else if a < b {
        1
    } else {
        2
    }
}

/// The result of an addition of 64 bits, signed or logical: the sum
/// and the condition code, as [`Sum`] and [`Logical`] have them for 32
/// bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sum64 {
    /// The sum, without the carry out of bit 0.
    pub value: u64,
    /// The condition code.
    pub cc: u8,
}

/// ADD IMMEDIATE to a doubleword of storage (AGSI): a signed sum of 64
/// bits; on an overflow the sum is what the carry into the sign
/// position left, and the condition code is 3 (SA22-7832-12, p. 7-26).
pub const fn add_signed_64(a: u64, b: i64) -> Sum64 {
    let (sum, overflow) = (a as i64).overflowing_add(b);
    let cc = if overflow {
        3
    } else if sum == 0 {
        0
    } else if sum < 0 {
        1
    } else {
        2
    };
    Sum64 {
        value: sum as u64,
        cc,
    }
}

/// ADD LOGICAL WITH SIGNED IMMEDIATE to a doubleword of storage (ALGSI),
/// the immediate operand extended with its sign: the sum of two unsigned
/// integers of 64 bits; condition code 0 zero and no carry, 1 not zero
/// and no carry, 2 zero and carry, 3 not zero and carry. For a negative
/// operand that is the code of a logical subtraction, and never 0
/// (SA22-7832-12, p. 7-31).
pub const fn add_logical_64(a: u64, b: u64) -> Sum64 {
    let (value, carry) = a.overflowing_add(b);
    Sum64 {
        value,
        cc: (carry as u8) << 1 | (value != 0) as u8,
    }
}

/// SUBTRACT (SRK) and the other signed subtractions of 32 bits: the
/// second number is subtracted from the first; on an overflow the
/// difference is what the carry into the sign position left, and the
/// condition code is 3 (SA22-7832-12, p. 7-395).
pub const fn subtract_signed_32(a: u32, b: i32) -> Sum {
    let (difference, overflow) = (a as i32).overflowing_sub(b);
    let cc = if overflow {
        3
    } else if difference == 0 {
        0
    } else if difference < 0 {
        1
    } else {
        2
    };
    Sum {
        value: difference as u32,
        cc,
    }
}

/// The number of bit positions of a shift: the rightmost six bits of
/// the second-operand address; "the remainder of the address is
/// ignored" (SA22-7832-12, p. 7-379).
const fn shift_amount(address: u64) -> u32 {
    (address & 0x3F) as u32
}

/// SHIFT LEFT SINGLE (SLAK) of 32 bits: the 31 numeric bits are shifted
/// left, zeros enter on the right, and the sign stays. "If one or more
/// bits unlike the sign bit are shifted out", that is an overflow:
/// condition code 3, with the shifted number as the result. 31 to 63
/// positions leave no numeric bit: the result is zero or the maximum
/// negative number (SA22-7832-12, pp. 7-379 and 7-380, with programming
/// note 3).
pub const fn shift_left_single_32(value: u32, address: u64) -> Sum {
    let n = shift_amount(address);
    let sign = value & 0x8000_0000;
    let numeric = value & 0x7FFF_FFFF;
    // The bits that leave, and whether each of them is like the sign.
    let (shifted, out) = if n >= 31 {
        (0, numeric)
    } else {
        ((numeric << n) & 0x7FFF_FFFF, numeric >> (31 - n))
    };
    let like_sign = if sign == 0 {
        0
    } else if n >= 31 {
        0x7FFF_FFFF
    } else {
        (1 << n) - 1
    };
    let result = sign | shifted;
    let cc = if out != like_sign {
        3
    } else if result == 0 {
        0
    } else if sign != 0 {
        1
    } else {
        2
    };
    Sum { value: result, cc }
}

/// SHIFT RIGHT SINGLE (SRAK) of 32 bits: the 31 numeric bits are
/// shifted right, and "bits equal to the sign are supplied to the
/// vacated bit positions on the left"; what leaves on the right is
/// lost. Condition code 0 zero, 1 less than zero, 2 greater than zero;
/// there is no overflow. 31 to 63 positions leave -1 or zero
/// (SA22-7832-12, pp. 7-382 and 7-383, with programming note 2).
pub const fn shift_right_single_32(value: u32, address: u64) -> Sum {
    let n = shift_amount(address);
    let result = (value as i32) >> (if n > 31 { 31 } else { n });
    let cc = if result == 0 {
        0
    } else if result < 0 {
        1
    } else {
        2
    };
    Sum {
        value: result as u32,
        cc,
    }
}

/// SHIFT LEFT SINGLE LOGICAL (SLLK) of 32 bits: all 32 bits are shifted
/// left and zeros enter on the right; 32 to 63 positions leave zero.
/// The condition code stays (SA22-7832-12, pp. 7-380 and 7-381).
pub const fn shift_left_single_logical_32(value: u32, address: u64) -> u32 {
    let n = shift_amount(address);
    if n > 31 { 0 } else { value << n }
}

/// SHIFT RIGHT SINGLE LOGICAL (SRLK) of 32 bits: all 32 bits are
/// shifted right and zeros enter on the left; 32 to 63 positions leave
/// zero. The condition code stays (SA22-7832-12, p. 7-383).
pub const fn shift_right_single_logical_32(value: u32, address: u64) -> u32 {
    let n = shift_amount(address);
    if n > 31 { 0 } else { value >> n }
}

/// LOAD ON CONDITION and STORE ON CONDITION: whether the mask M3
/// selects the condition code. "The four condition codes (0, 1, 2, and
/// 3) correspond, left to right, with the four bits of the mask", with
/// the values 8, 4, 2 and 1, as BRANCH ON CONDITION has them; the
/// operation is performed when the selected bit is one (SA22-7832-12,
/// pp. 7-283 and 7-392).
pub const fn condition_met(m3: u8, cc: u8) -> bool {
    m3 & (0x8 >> (cc & 3)) != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use AddressingMode::{Bits24, Bits31, Bits64};

    #[test]
    fn a_relative_address_counts_halfwords_and_wraps_in_the_mode() {
        assert_eq!(relative_address(0x1000, 4, Bits24), 0x1008);
        assert_eq!(relative_address(0x1000, -4, Bits24), 0x0FF8);
        assert_eq!(relative_address(0x1000, 0, Bits24), 0x1000);
        // The largest distances: 2 * 32767 forward, 2 * 32768 back.
        assert_eq!(relative_address(0x2_0000, i16::MAX, Bits24), 0x2_FFFE);
        assert_eq!(relative_address(0x2_0000, i16::MIN, Bits24), 0x1_0000);
        // A carry out of the address is ignored, in both directions.
        assert_eq!(relative_address(0x00FF_FFFE, 2, Bits24), 0x0000_0002);
        assert_eq!(relative_address(0x0000_0002, -2, Bits24), 0x00FF_FFFE);
        assert_eq!(relative_address(0x7FFF_FFFE, 2, Bits31), 0x0000_0002);
        assert_eq!(relative_address(0x0000_0002, -2, Bits31), 0x7FFF_FFFE);
        assert_eq!(relative_address(u64::MAX - 1, 2, Bits64), 2);
        assert_eq!(relative_address(2, -2, Bits64), u64::MAX - 1);
        // An address of 25 bits keeps only 24 in the 24-bit mode.
        assert_eq!(relative_address(0x0100_0000, 1, Bits24), 2);
        assert_eq!(relative_address(0x0100_0000, 1, Bits31), 0x0100_0002);
    }

    #[test]
    fn a_branch_address_from_a_register_and_the_mode_instructions() {
        assert_eq!(branch_address(0xFF12_3456, Bits24), 0x0012_3456);
        assert_eq!(branch_address(0xFF12_3456, Bits31), 0x7F12_3456);
        assert_eq!(branch_address(0x8000_0000, Bits24), 0);
        assert_eq!(branch_address(0x1_FF12_3456, Bits64), 0x1_FF12_3456);
        assert_eq!(
            [Bits24, Bits31, Bits64].map(test_addressing_mode),
            [0, 1, 3]
        );
        // Only bit 0 of the register changes.
        assert_eq!(
            insert_addressing_mode(0xFFFF_FFFF, Bits24),
            Some(0x7FFF_FFFF)
        );
        assert_eq!(
            insert_addressing_mode(0x0000_0001, Bits24),
            Some(0x0000_0001)
        );
        assert_eq!(
            insert_addressing_mode(0x0012_3456, Bits31),
            Some(0x8012_3456)
        );
        assert_eq!(
            insert_addressing_mode(0xFFFF_FFFF, Bits31),
            Some(0xFFFF_FFFF)
        );
        assert_eq!(insert_addressing_mode(0, Bits64), None);
    }

    #[test]
    fn the_link_information_by_addressing_mode() {
        assert_eq!(link_32(0x0012_3456, Bits24), Some(0x0012_3456));
        assert_eq!(link_32(0xFF12_3456, Bits24), Some(0x0012_3456));
        assert_eq!(link_32(0x0012_3456, Bits31), Some(0x8012_3456));
        assert_eq!(link_32(0xFFFF_FFFF, Bits31), Some(0xFFFF_FFFF));
        assert_eq!(link_32(0x0012_3456, Bits64), None);
    }

    #[test]
    fn signed_addition_sets_the_condition_code() {
        let s = |a: u32, b: i32| {
            let r = add_signed_32(a, b);
            (r.value, r.cc, r.overflow())
        };
        assert_eq!(s(5, -5), (0, 0, false));
        assert_eq!(s(5, -6), (0xFFFF_FFFF, 1, false));
        assert_eq!(s(5, 6), (11, 2, false));
        assert_eq!(s(0xFFFF_FFF0, 0x10), (0, 0, false));
        // Overflow in both directions: the sum is what the carry left.
        assert_eq!(s(0x7FFF_FFFF, 1), (0x8000_0000, 3, true));
        assert_eq!(s(0x8000_0000, -1), (0x7FFF_FFFF, 3, true));
        assert_eq!(s(0x7FFF_FFFF, 0), (0x7FFF_FFFF, 2, false));
        assert_eq!(s(0x8000_0000, 0), (0x8000_0000, 1, false));
        // The limits of a halfword immediate.
        assert_eq!(s(0x7FFF_8000, 0x7FFF), (0x7FFF_FFFF, 2, false));
        assert_eq!(s(0x7FFF_8001, 0x7FFF), (0x8000_0000, 3, true));
        assert_eq!(s(0x8000_8000, -0x8000), (0x8000_0000, 1, false));
        assert_eq!(s(0x8000_7FFF, -0x8000), (0x7FFF_FFFF, 3, true));
    }

    #[test]
    fn signed_comparison() {
        assert_eq!(compare_signed_32(7, 7), 0);
        assert_eq!(compare_signed_32(6, 7), 1);
        assert_eq!(compare_signed_32(8, 7), 2);
        // Signed, not logical.
        assert_eq!(compare_signed_32(0xFFFF_FFFF, 0), 1);
        assert_eq!(compare_signed_32(0, -1), 2);
        assert_eq!(compare_signed_32(0xFFFF_FFFF, -1), 0);
        assert_eq!(compare_signed_32(0x8000_0000, i32::MIN), 0);
        assert_eq!(compare_signed_32(0x8000_0000, 0x7FFF), 1);
        assert_eq!(compare_signed_32(0x7FFF_FFFF, -0x8000), 2);
    }

    #[test]
    fn a_single_product_keeps_32_bits() {
        assert_eq!(multiply_single_32(6, 7), 42);
        assert_eq!(multiply_single_32(6, -7), (-42i32) as u32);
        assert_eq!(multiply_single_32((-6i32) as u32, -7), 42);
        assert_eq!(multiply_single_32(0x1234_5678, 0), 0);
        // No overflow is indicated: the rightmost 32 bits of the product.
        assert_eq!(multiply_single_32(0x0001_0000, 0x0001_0000), 0);
        assert_eq!(multiply_single_32(0x7FFF_FFFF, 2), 0xFFFF_FFFE);
        assert_eq!(multiply_single_32(0x8000_0000, -1), 0x8000_0000);
        assert_eq!(multiply_single_32(0x0001_0001, 0x7FFF), 0x7FFF_7FFF);
    }

    #[test]
    fn test_under_mask() {
        // All selected bits zero, or no bit selected.
        assert_eq!(test_under_mask_16(0x0F0F, 0xF0F0), 0);
        assert_eq!(test_under_mask_16(0xFFFF, 0), 0);
        assert_eq!(test_under_mask_16(0, 0), 0);
        // All ones.
        assert_eq!(test_under_mask_16(0xF0F0, 0xF0F0), 3);
        assert_eq!(test_under_mask_16(0xFFFF, 0x8001), 3);
        assert_eq!(test_under_mask_16(0x0001, 0x0001), 3);
        // Mixed: the leftmost selected bit decides.
        assert_eq!(test_under_mask_16(0x8000, 0xC000), 2);
        assert_eq!(test_under_mask_16(0x4000, 0xC000), 1);
        assert_eq!(test_under_mask_16(0x0010, 0x0011), 2);
        assert_eq!(test_under_mask_16(0x0001, 0x0011), 1);
        assert_eq!(test_under_mask_16(0x8001, 0x7FFF), 1);
        assert_eq!(test_under_mask_16(0x4000, 0x7FFF), 2);
        // A bit left of the mask's leftmost is not the leftmost selected.
        assert_eq!(test_under_mask_16(0x8001, 0x0003), 1);
        assert_eq!(test_under_mask_16(0x0002, 0x0003), 2);
    }

    #[test]
    fn a_count_branches_until_it_is_zero() {
        assert_eq!(count_32(2), (1, true));
        assert_eq!(count_32(1), (0, false));
        // An overflow is ignored: from zero the count is 2^32 - 1.
        assert_eq!(count_32(0), (0xFFFF_FFFF, true));
        assert_eq!(count_32(0x8000_0000), (0x7FFF_FFFF, true));
    }

    #[test]
    fn an_index_is_compared_signed() {
        assert_eq!(index_32(1, 2, 3), (3, false));
        assert_eq!(index_32(2, 2, 3), (4, true));
        assert_eq!(index_32(5, (-2i32) as u32, 3), (3, false));
        assert_eq!(index_32(0, (-1i32) as u32, 0), (0xFFFF_FFFF, false));
        assert_eq!(index_32(0xFFFF_FFFF, 1, (-1i32) as u32), (0, true));
        // An overflow of the sum is ignored.
        assert_eq!(index_32(0x7FFF_FFFF, 1, 0), (0x8000_0000, false));
        assert_eq!(
            index_32(0x8000_0000, (-1i32) as u32, 0),
            (0x7FFF_FFFF, true)
        );
    }

    #[test]
    fn the_program_mask_goes_to_the_leftmost_byte() {
        assert_eq!(insert_program_mask(0xFFFF_FFFF, 0, 0), 0x00FF_FFFF);
        assert_eq!(insert_program_mask(0, 3, 0xF), 0x3F00_0000);
        assert_eq!(insert_program_mask(0xC012_3456, 2, 0x5), 0x2512_3456);
        assert_eq!(insert_program_mask(0x1234_5678, 1, 0x8), 0x1834_5678);
        // Only two bits of the code and four of the mask are taken.
        assert_eq!(insert_program_mask(0, 0xFF, 0xFF), 0x3F00_0000);
    }

    #[test]
    fn relative_long_addresses_wrap_in_the_mode() {
        let m = AddressingMode::Bits24;
        assert_eq!(relative_long_address(0x1000, 0x800, m), 0x2000);
        assert_eq!(relative_long_address(0x1000, -2, m), 0xFFC);
        // Beyond 24 bits and below zero: bits 0-7 of the sum are ignored.
        assert_eq!(relative_long_address(0x1000, 0x0080_0000, m), 0x1000);
        assert_eq!(relative_long_address(0x1000, 0x4000_0000, m), 0x1000);
        assert_eq!(relative_long_address(0x1000, -0x1000, m), 0xFF_F000);
        assert_eq!(relative_long_address(0x1000, i32::MIN, m), 0x1000);
        assert_eq!(
            relative_long_address(0x1000, 0x0080_0000, AddressingMode::Bits31),
            0x0100_1000
        );
    }

    #[test]
    fn logical_arithmetic_with_carry_and_borrow() {
        let l = |value, cc| Logical { value, cc };
        // The carry is the left bit of the condition code.
        assert_eq!(
            [carry(0), carry(1), carry(2), carry(3)],
            [false, false, true, true]
        );
        assert_eq!(add_logical_with_carry_32(5, 7, false), l(12, 1));
        assert_eq!(add_logical_with_carry_32(5, 7, true), l(13, 1));
        assert_eq!(add_logical_with_carry_32(0, 0, false), l(0, 0));
        assert_eq!(add_logical_with_carry_32(0xFFFF_FFFF, 0, true), l(0, 2));
        assert_eq!(
            add_logical_with_carry_32(0xFFFF_FFFF, 0xFFFF_FFFF, true),
            l(0xFFFF_FFFF, 3)
        );
        assert_eq!(
            add_logical_with_carry_32(0x8000_0000, 0x8000_0000, false),
            l(0, 2)
        );
        // No borrow in: as SUBTRACT LOGICAL. A borrow in: one less.
        assert_eq!(subtract_logical_with_borrow_32(7, 5, true), l(2, 3));
        assert_eq!(subtract_logical_with_borrow_32(7, 5, false), l(1, 3));
        assert_eq!(subtract_logical_with_borrow_32(5, 5, true), l(0, 2));
        assert_eq!(
            subtract_logical_with_borrow_32(5, 7, true),
            l(0xFFFF_FFFE, 1)
        );
        assert_eq!(
            subtract_logical_with_borrow_32(5, 5, false),
            l(0xFFFF_FFFF, 1)
        );
        // Zero with a borrow: the largest number from zero with a borrow
        // in (p. 7-128, programming note 3).
        assert_eq!(
            subtract_logical_with_borrow_32(0, 0xFFFF_FFFF, false),
            l(0, 0)
        );
        assert_eq!(
            subtract_logical_with_borrow_32(0, 0, false),
            l(0xFFFF_FFFF, 1)
        );
    }

    #[test]
    fn multiply_and_divide_logical() {
        assert_eq!(
            multiply_logical_32(0xFFFF_FFFF, 0xFFFF_FFFF),
            0xFFFF_FFFE_0000_0001
        );
        assert_eq!(multiply_logical_32(0x8000_0000, 2), 0x1_0000_0000);
        assert_eq!(multiply_logical_32(0, 0xFFFF_FFFF), 0);
        assert_eq!(
            divide_logical_32(0xFFFF_FFFF, 0x1122_3344),
            Some((0x1021_3247, 14))
        );
        assert_eq!(
            divide_logical_32(0xFFFF_FFFE_0000_0001, 0xFFFF_FFFF),
            Some((0, 0xFFFF_FFFF))
        );
        assert_eq!(
            divide_logical_32(0xFFFF_FFFE_FFFF_FFFF, 0xFFFF_FFFF),
            Some((0xFFFF_FFFE, 0xFFFF_FFFF))
        );
        assert_eq!(divide_logical_32(7, 0x8000_0000), Some((7, 0)));
        // The quotient does not fit: the left word is not below the divisor.
        assert_eq!(divide_logical_32(0x1_0000_0000, 1), None);
        assert_eq!(divide_logical_32(0xFFFF_FFFF_0000_0000, 0xFFFF_FFFF), None);
        assert_eq!(divide_logical_32(5, 0), None);
        assert_eq!(divide_logical_32(0, 0), None);
    }

    #[test]
    fn an_immediate_operand_works_on_one_half_of_the_register() {
        use Half::{High, Low};
        let r = 0x1234_5678;
        assert_eq!(insert_immediate_16(r, High, 0xFF00), 0xFF00_5678);
        assert_eq!(insert_immediate_16(r, Low, 0xFF00), 0x1234_FF00);
        assert_eq!(insert_immediate_16(r, Low, 0), 0x1234_0000);
        let logical = |value, cc| Logical { value, cc };
        assert_eq!(and_immediate_16(r, High, 0xFF00), logical(0x1200_5678, 1));
        assert_eq!(and_immediate_16(r, Low, 0xFF00), logical(0x1234_5600, 1));
        // The condition code is of the sixteen bits alone: the other
        // half is not zero.
        assert_eq!(and_immediate_16(r, High, 0x0C00), logical(0x0000_5678, 0));
        assert_eq!(and_immediate_16(r, Low, 0x8101), logical(0x1234_0000, 0));
        assert_eq!(or_immediate_16(r, High, 0xFF00), logical(0xFF34_5678, 1));
        assert_eq!(or_immediate_16(r, Low, 0xFF00), logical(0x1234_FF78, 1));
        assert_eq!(
            or_immediate_16(0x1234_0000, Low, 0),
            logical(0x1234_0000, 0)
        );
        assert_eq!(
            or_immediate_16(0x0000_5678, High, 0),
            logical(0x0000_5678, 0)
        );
        assert_eq!(load_logical_immediate_16(High, 0xFF00), 0xFF00_0000);
        assert_eq!(load_logical_immediate_16(Low, 0xFF00), 0x0000_FF00);
    }

    #[test]
    fn logical_arithmetic_of_32_bits() {
        // ADD LOGICAL: the four condition codes.
        assert_eq!(add_logical_32(0, 0), Logical { value: 0, cc: 0 });
        assert_eq!(add_logical_32(0x1234_5678, 0x8000_0001).value, 0x9234_5679);
        assert_eq!(add_logical_32(0x1234_5678, 0x8000_0001).cc, 1);
        assert_eq!(
            add_logical_32(0x8000_0000, 0x8000_0000),
            Logical { value: 0, cc: 2 }
        );
        assert_eq!(add_logical_32(0xFFFF_FFFF, 2), Logical { value: 1, cc: 3 });
        // SUBTRACT LOGICAL: a borrow, zero, no borrow; never 0.
        let low = subtract_logical_32(0x1234_5678, 0x8000_0001);
        assert_eq!(
            low,
            Logical {
                value: 0x9234_5677,
                cc: 1
            }
        );
        let same = subtract_logical_32(0x1234_5678, 0x1234_5678);
        assert_eq!(same, Logical { value: 0, cc: 2 });
        let nothing = subtract_logical_32(0x1234_5678, 0);
        assert_eq!(
            nothing,
            Logical {
                value: 0x1234_5678,
                cc: 3
            }
        );
        assert_eq!(subtract_logical_32(0, 0), Logical { value: 0, cc: 2 });
        assert_eq!(
            subtract_logical_32(0, 1),
            Logical {
                value: 0xFFFF_FFFF,
                cc: 1
            }
        );
        // COMPARE LOGICAL: unsigned.
        assert_eq!(compare_logical_32(5, 5), 0);
        assert_eq!(compare_logical_32(0x7FFF_FFFF, 0x8000_0000), 1);
        assert_eq!(compare_logical_32(0x8000_0000, 0x7FFF_FFFF), 2);
        assert_eq!(compare_logical_32(0, 0xFFFF_FFFF), 1);
    }

    #[test]
    fn and_or_and_exclusive_or_of_32_bits() {
        assert_eq!(
            and_32(0x1234_5678, 0xFF00_FF0F),
            Logical {
                value: 0x1200_5608,
                cc: 1
            }
        );
        assert_eq!(
            and_32(0x1234_5678, 0xEDCB_A987),
            Logical { value: 0, cc: 0 }
        );
        assert_eq!(
            or_32(0x1234_5678, 0xFF00_FF0F),
            Logical {
                value: 0xFF34_FF7F,
                cc: 1
            }
        );
        assert_eq!(or_32(0, 0), Logical { value: 0, cc: 0 });
        let different = exclusive_or_32(0x1234_5678, 0xFF00_FF0F);
        assert_eq!(
            different,
            Logical {
                value: 0xED34_A977,
                cc: 1
            }
        );
        assert_eq!(
            exclusive_or_32(0x1234_5678, 0x1234_5678),
            Logical { value: 0, cc: 0 }
        );
    }

    #[test]
    fn a_load_tests_and_extends() {
        assert_eq!(test_32(0), 0);
        assert_eq!(test_32(0x8000_0000), 1);
        assert_eq!(test_32(0xFFFF_FFFF), 1);
        assert_eq!(test_32(1), 2);
        assert_eq!(test_32(0x7FFF_FFFF), 2);
        assert_eq!(load_halfword_32(0x80F1), 0xFFFF_80F1);
        assert_eq!(load_halfword_32(0x7FFF), 0x0000_7FFF);
        assert_eq!(load_logical_character_32(0xF1), 0x0000_00F1);
        assert_eq!(load_logical_halfword_32(0x80F1), 0x0000_80F1);
    }

    #[test]
    fn a_mask_selects_results_of_a_comparison() {
        // Equal, low, high: bits 0, 1 and 2 of the mask.
        for (m3, selected) in [
            (0x8, [true, false, false]),
            (0x4, [false, true, false]),
            (0x2, [false, false, true]),
            (0x6, [false, true, true]),
            (0xE, [true, true, true]),
            (0x0, [false, false, false]),
            // Bit 3 is not looked at.
            (0x1, [false, false, false]),
            (0x9, [true, false, false]),
            (0xF, [true, true, true]),
        ] {
            for cc in 0..3u8 {
                assert_eq!(
                    comparison_selected(m3, cc),
                    selected[usize::from(cc)],
                    "{m3:X} {cc}"
                );
            }
        }
    }

    #[test]
    fn comparisons_and_sums_of_64_bits() {
        assert_eq!(compare_signed_64(5, 5), 0);
        assert_eq!(compare_signed_64(0x8000_0000_0000_0000, 1), 1);
        assert_eq!(compare_signed_64(1, -1), 2);
        assert_eq!(compare_signed_64(0xFFFF_FFFF_FFFF_FFFF, -1), 0);
        assert_eq!(compare_logical_64(5, 5), 0);
        assert_eq!(compare_logical_64(0x8000_0000_0000_0000, 1), 2);
        assert_eq!(compare_logical_64(1, 0xFFFF), 1);
        // A signed sum: zero, less, greater, overflow.
        let sum = |a: u64, b: i64| add_signed_64(a, b);
        assert_eq!(sum(5, -5), Sum64 { value: 0, cc: 0 });
        assert_eq!(sum(5, -6).cc, 1);
        assert_eq!(sum(5, -6).value, 0xFFFF_FFFF_FFFF_FFFF);
        assert_eq!(
            sum(0x1_0000_0000, 1),
            Sum64 {
                value: 0x1_0000_0001,
                cc: 2
            }
        );
        let over = sum(0x7FFF_FFFF_FFFF_FFFF, 1);
        assert_eq!(
            over,
            Sum64 {
                value: 0x8000_0000_0000_0000,
                cc: 3
            }
        );
        assert_eq!(sum(0x8000_0000_0000_0000, -1).cc, 3);
        // A logical sum: the four condition codes; a negative operand
        // extended with its sign never gives 0.
        let logical = |a: u64, b: i8| add_logical_64(a, b as i64 as u64);
        assert_eq!(logical(0, 0), Sum64 { value: 0, cc: 0 });
        assert_eq!(logical(0x9191_9191_9191_9191, 5).cc, 1);
        assert_eq!(logical(1, -1), Sum64 { value: 0, cc: 2 });
        let less = logical(0x9191_9191_9191_9191, -1);
        assert_eq!(
            less,
            Sum64 {
                value: 0x9191_9191_9191_9190,
                cc: 3
            }
        );
        assert_eq!(
            logical(0, -1),
            Sum64 {
                value: 0xFFFF_FFFF_FFFF_FFFF,
                cc: 1
            }
        );
        assert_eq!(logical(0xFFFF_FFFF_FFFF_FFFF, 1), Sum64 { value: 0, cc: 2 });
    }

    #[test]
    fn a_byte_is_loaded_with_its_sign() {
        assert_eq!(load_byte_32(0x7F), 0x0000_007F);
        assert_eq!(load_byte_32(0x80), 0xFFFF_FF80);
        assert_eq!(load_byte_32(0xFF), 0xFFFF_FFFF);
        assert_eq!(load_byte_32(0), 0);
    }

    #[test]
    fn reversed_and_rotated() {
        assert_eq!(reverse_32(0x1122_3344), 0x4433_2211);
        assert_eq!(reverse_16(0x1122), 0x2211);
        assert_eq!(rotate_left_32(0x8000_0001, 4), 0x18);
        assert_eq!(rotate_left_32(0x8000_0001, 0), 0x8000_0001);
        assert_eq!(rotate_left_32(0x8000_0001, 31), 0xC000_0000);
        // Six bits of the address: 32 is 0, 63 is 31, 64 is 0.
        assert_eq!(rotate_left_32(0x8000_0001, 32), 0x8000_0001);
        assert_eq!(rotate_left_32(0x8000_0001, 63), 0xC000_0000);
        assert_eq!(rotate_left_32(0x8000_0001, 0x00FF_F044), 0x18);
    }

    #[test]
    fn a_signed_subtraction_of_32_bits() {
        let d = |a: u32, b: i32| {
            let r = subtract_signed_32(a, b);
            (r.value, r.cc, r.overflow())
        };
        assert_eq!(d(5, 5), (0, 0, false));
        assert_eq!(d(5, 7), (0xFFFF_FFFE, 1, false));
        assert_eq!(d(7, 5), (2, 2, false));
        // The first operand is the minuend.
        assert_eq!(d(0x8000_0008, 1), (0x8000_0007, 1, false));
        assert_eq!(d(1, -1), (2, 2, false));
        // Overflow at both ends: the difference without the carry out
        // of the sign position.
        assert_eq!(d(0x8000_0000, 1), (0x7FFF_FFFF, 3, true));
        assert_eq!(d(0x7FFF_FFFF, -1), (0x8000_0000, 3, true));
        assert_eq!(d(0, i32::MIN), (0x8000_0000, 3, true));
        // The largest differences that fit.
        assert_eq!(d(0x8000_0000, 0), (0x8000_0000, 1, false));
        assert_eq!(d(0xFFFF_FFFF, i32::MIN), (0x7FFF_FFFF, 2, false));
        assert_eq!(d(0x8000_0000, i32::MIN), (0, 0, false));
    }

    #[test]
    fn a_shift_left_single_keeps_the_sign_and_tells_an_overflow() {
        let s = |v: u32, n: u64| {
            let r = shift_left_single_32(v, n);
            (r.value, r.cc)
        };
        assert_eq!(s(0x0000_0001, 4), (0x0000_0010, 2));
        assert_eq!(s(0x1234_5678, 0), (0x1234_5678, 2));
        assert_eq!(s(0, 17), (0, 0));
        // A bit unlike the sign leaves: overflow, the sign stays.
        assert_eq!(s(0x1234_5678, 4), (0x2345_6780, 3));
        assert_eq!(s(0x4000_0000, 1), (0, 3));
        assert_eq!(s(0x3FFF_FFFF, 1), (0x7FFF_FFFE, 2));
        // A negative number: ones leave without an overflow.
        assert_eq!(s(0xFFFF_FFFF, 4), (0xFFFF_FFF0, 1));
        assert_eq!(s(0xC000_0000, 1), (0x8000_0000, 1));
        assert_eq!(s(0xBFFF_FFFF, 1), (0xFFFF_FFFE, 3));
        assert_eq!(s(0x8000_0008, 4), (0x8000_0080, 3));
        // 30 positions keep one numeric bit.
        assert_eq!(s(0x0000_0001, 30), (0x4000_0000, 2));
        assert_eq!(s(0x0000_0002, 30), (0, 3));
        assert_eq!(s(0xFFFF_FFFF, 30), (0xC000_0000, 1));
        // 31 to 63 positions: zero or the maximum negative number.
        for n in [31, 32, 33, 47, 62, 63] {
            assert_eq!(s(0x1234_5678, n), (0, 3), "{n}");
            assert_eq!(s(0x0000_0001, n), (0, 3), "{n}");
            assert_eq!(s(0, n), (0, 0), "{n}");
            assert_eq!(s(0xFFFF_FFFF, n), (0x8000_0000, 1), "{n}");
            assert_eq!(s(0xFFFF_FFFE, n), (0x8000_0000, 3), "{n}");
            assert_eq!(s(0x8000_0000, n), (0x8000_0000, 3), "{n}");
        }
        // Only six bits of the address count.
        assert_eq!(s(0x0000_0001, 64), (0x0000_0001, 2));
        assert_eq!(s(0x0000_0001, 68), (0x0000_0010, 2));
        assert_eq!(s(0x0000_0001, 0xFFFF_FFC1), (0x0000_0002, 2));
    }

    #[test]
    fn a_shift_right_single_fills_with_the_sign() {
        let s = |v: u32, n: u64| {
            let r = shift_right_single_32(v, n);
            (r.value, r.cc)
        };
        assert_eq!(s(0x1234_5678, 4), (0x0123_4567, 2));
        assert_eq!(s(0x8000_0008, 4), (0xF800_0000, 1));
        assert_eq!(s(0x0000_0008, 4), (0, 0));
        assert_eq!(s(0x8000_0008, 0), (0x8000_0008, 1));
        assert_eq!(s(0x7FFF_FFFF, 30), (1, 2));
        assert_eq!(s(0x8000_0000, 30), (0xFFFF_FFFE, 1));
        // 31 to 63 positions: -1 or zero.
        for n in [31, 32, 33, 62, 63] {
            assert_eq!(s(0x7FFF_FFFF, n), (0, 0), "{n}");
            assert_eq!(s(0x8000_0000, n), (0xFFFF_FFFF, 1), "{n}");
        }
        assert_eq!(s(0x8000_0008, 64), (0x8000_0008, 1));
        assert_eq!(s(0x8000_0008, 68), (0xF800_0000, 1));
    }

    #[test]
    fn the_logical_shifts_of_32_bits() {
        assert_eq!(shift_left_single_logical_32(0x1234_5678, 4), 0x2345_6780);
        assert_eq!(shift_left_single_logical_32(0xFFFF_FFFF, 31), 0x8000_0000);
        assert_eq!(shift_right_single_logical_32(0x1234_5678, 4), 0x0123_4567);
        assert_eq!(shift_right_single_logical_32(0xFFFF_FFFF, 31), 1);
        for v in [0x1234_5678, 0xFFFF_FFFF] {
            assert_eq!(shift_left_single_logical_32(v, 0), v);
            assert_eq!(shift_right_single_logical_32(v, 0), v);
            // 32 to 63 positions leave nothing; 64 are none.
            for n in [32, 33, 63] {
                assert_eq!(shift_left_single_logical_32(v, n), 0, "{n}");
                assert_eq!(shift_right_single_logical_32(v, n), 0, "{n}");
            }
            assert_eq!(shift_left_single_logical_32(v, 64), v);
            assert_eq!(shift_right_single_logical_32(v, 64), v);
            assert_eq!(shift_left_single_logical_32(v, 68), v << 4);
            assert_eq!(shift_right_single_logical_32(v, 68), v >> 4);
        }
    }

    #[test]
    fn a_mask_selects_a_condition_code_as_a_branch_does() {
        for cc in 0..4u8 {
            for m3 in 0..16u8 {
                let bit = [8, 4, 2, 1][usize::from(cc)];
                assert_eq!(condition_met(m3, cc), m3 & bit != 0, "{m3} {cc}");
            }
        }
        // All zeros is never, all ones always.
        assert!(!condition_met(0, 0) && !condition_met(0, 3));
        assert!(condition_met(15, 0) && condition_met(15, 3));
        // The mask's other bits do not count.
        assert!(!condition_met(0xF0, 0));
    }
}
