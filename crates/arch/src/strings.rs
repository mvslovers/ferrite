//! The meaning of the general instructions that work through storage
//! operands of any length, left to right and a byte at a time, and end
//! with a condition code when the CPU chooses to (D101): the string
//! instructions, COMPARE LOGICAL LONG EXTENDED and MOVE LONG EXTENDED,
//! CHECKSUM, TRANSLATE EXTENDED and the two conversions between Unicode
//! and UTF-8; and of extended-translation facility 2 the four translates
//! between characters of one and two bytes, COMPARE LOGICAL LONG UNICODE
//! and MOVE LONG UNICODE; and COMPARE UNTIL SUBSTRING EQUAL, which is
//! interruptible and returns with a fault how far its units of
//! operation came ([`SubstringStop`]).
//!
//! No CPU type: the CPU of a family decodes the instruction, checks what
//! it specifies, passes its storage as a [`Storage`] and the operands'
//! addresses and lengths, and places the results in its registers. How
//! much one execution processes before it ends with condition code 3 is
//! the CPU's to determine: the functions take it as `limit`. An access
//! that fails ends a function with the family's fault, and what it has
//! stored by then stays stored: the caller keeps its registers as they
//! were, as the functions return nothing then. The functions of
//! extended-translation facility 2 that store as they go return with
//! the fault where the instruction stands before the character whose
//! access failed ([`Stopped`]): none of these instructions is
//! interruptible, so a fault that nullifies or suppresses must leave
//! nothing changed, which the CPU achieves by ending the execution
//! there with condition code 3 instead (SA22-7201-08, pp. 5-17, 5-19).
//!
//! Sources: SA22-7832-12 (z/Architecture Principles of Operation),
//! chapter 7, for CKSM, CLCLE, CLST, MVCLE, MVST, SRST and TRE;
//! SA22-7201-06 (ESA/390 Principles of Operation), chapter 7, for CUUTF
//! and CUTFU, which ESA/390 defines without z/Architecture's M3 field;
//! SA22-7201-08, chapter 7, for TROO, TROT, TRTO, TRTT, CLCLU, MVCLU and
//! CUSE.

use crate::general::AddressingMode;

/// Storage as an instruction's operands see it: bytes at logical
/// addresses, each access checked as the family checks it.
pub trait Storage {
    /// What an access ends with when it is not allowed: the family's
    /// access exception.
    type Fault;

    /// The byte at an address.
    fn fetch(&mut self, address: u64) -> Result<u8, Self::Fault>;

    /// Stores bytes from an address on, or none of them when the access
    /// to one of them is not allowed.
    fn store(&mut self, address: u64, bytes: &[u8]) -> Result<(), Self::Fault>;
}

/// A storage operand that a pair of registers designates: the address of
/// its next byte and the number of bytes left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Operand {
    /// The address of the leftmost byte.
    pub address: u64,
    /// The length in bytes, an unsigned number.
    pub length: u64,
}

impl Operand {
    /// The operand with its address in the addressing mode.
    pub(crate) const fn in_mode(self, mode: AddressingMode) -> Self {
        Self {
            address: self.address & mode.mask(),
            length: self.length,
        }
    }

    /// One byte further, if a byte is left; the address wraps in the mode.
    pub(crate) const fn step(&mut self, mode: AddressingMode) {
        if self.length != 0 {
            self.address = next(self.address, mode);
            self.length -= 1;
        }
    }
}

/// The address after `address` in the mode: it wraps from the top of
/// storage to location 0.
pub(crate) const fn next(address: u64, mode: AddressingMode) -> u64 {
    address.wrapping_add(1) & mode.mask()
}

/// What a string instruction ends with: the condition code, and the
/// addresses that it places in the registers of its first and second
/// operands; `None` where the register remains unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StringEnd {
    /// The condition code.
    pub cc: u8,
    /// The address for the first operand's register.
    pub first: Option<u64>,
    /// The address for the second operand's register.
    pub second: Option<u64>,
}

/// COMPARE LOGICAL STRING: the operands are compared byte by byte until
/// an ending character or an inequality, or until `limit` bytes are
/// compared. Condition code 0: both operands end with the same byte, and
/// the registers remain unchanged; 1 and 2: the first operand is low or
/// high, where an operand that ends before the other is low, and the
/// registers get the addresses of the last bytes processed; 3: the limit
/// is reached, and the registers get the addresses of the next bytes
/// (SA22-7832-12, pp. 7-165, 7-166).
pub fn compare_logical_string<S: Storage>(
    s: &mut S,
    first: u64,
    second: u64,
    end: u8,
    limit: u64,
    mode: AddressingMode,
) -> Result<StringEnd, S::Fault> {
    let (mut a, mut b) = (first & mode.mask(), second & mode.mask());
    for _ in 0..limit {
        let (x, y) = (s.fetch(a)?, s.fetch(b)?);
        let cc = match (x == end, y == end) {
            (true, true) => {
                return Ok(StringEnd {
                    cc: 0,
                    first: None,
                    second: None,
                });
            }
            (true, false) => 1,
            (false, true) => 2,
            (false, false) if x < y => 1,
            (false, false) if x > y => 2,
            (false, false) => {
                (a, b) = (next(a, mode), next(b, mode));
                continue;
            }
        };
        return Ok(StringEnd {
            cc,
            first: Some(a),
            second: Some(b),
        });
    }
    Ok(StringEnd {
        cc: 3,
        first: Some(a),
        second: Some(b),
    })
}

/// MOVE STRING: the second operand is moved to the first byte by byte,
/// until the ending character has been moved or `limit` bytes have.
/// Condition code 1: the ending character is moved, the first operand's
/// register gets its address in the first operand, and the second's
/// remains unchanged; 3: the limit is reached, and both get the addresses
/// of the next bytes. An overlap is not looked for: a byte that was
/// stored is fetched as it is then (SA22-7832-12, pp. 7-301, 7-302).
pub fn move_string<S: Storage>(
    s: &mut S,
    first: u64,
    second: u64,
    end: u8,
    limit: u64,
    mode: AddressingMode,
) -> Result<StringEnd, S::Fault> {
    let (mut a, mut b) = (first & mode.mask(), second & mode.mask());
    for _ in 0..limit {
        let x = s.fetch(b)?;
        s.store(a, &[x])?;
        if x == end {
            return Ok(StringEnd {
                cc: 1,
                first: Some(a),
                second: None,
            });
        }
        (a, b) = (next(a, mode), next(b, mode));
    }
    Ok(StringEnd {
        cc: 3,
        first: Some(a),
        second: Some(b),
    })
}

/// SEARCH STRING: the second operand, which begins at `start` and ends
/// before `end`, is searched for a character, until `limit` bytes are
/// examined. Condition code 1: the character is found, and the first
/// operand's register gets its address; 2: the next byte's address is
/// `end`, and the registers remain unchanged; 3: the limit is reached,
/// also when the next byte's address is `end` then, and the second
/// operand's register gets the address of the next byte. With `end`
/// below `start` the operand wraps from the top of storage (SA22-7832-12,
/// pp. 7-372, 7-373).
pub fn search_string<S: Storage>(
    s: &mut S,
    end: u64,
    start: u64,
    character: u8,
    limit: u64,
    mode: AddressingMode,
) -> Result<StringEnd, S::Fault> {
    let (end, mut a) = (end & mode.mask(), start & mode.mask());
    for _ in 0..limit {
        if a == end {
            return Ok(StringEnd {
                cc: 2,
                first: None,
                second: None,
            });
        }
        if s.fetch(a)? == character {
            return Ok(StringEnd {
                cc: 1,
                first: Some(a),
                second: None,
            });
        }
        a = next(a, mode);
    }
    Ok(StringEnd {
        cc: 3,
        first: None,
        second: Some(a),
    })
}

/// What an instruction with two operands of address and length ends
/// with: the condition code and what is left of the two operands, the
/// addresses of their next bytes and the lengths that remain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LongEnd {
    /// The condition code.
    pub cc: u8,
    /// What is left of the first operand.
    pub first: Operand,
    /// What is left of the other operand.
    pub other: Operand,
}

/// COMPARE LOGICAL LONG EXTENDED: the first and third operands are
/// compared byte by byte, the shorter extended with the padding byte,
/// until an inequality, the end of the longer, or `limit` bytes.
/// Condition code 0: equal, or both of length zero; 1 and 2: the first
/// operand is low or high, and the operands are left at the unequal
/// bytes, a shorter one that was exhausted with length zero; 3: the limit
/// is reached, also when the operands end with it (SA22-7832-12,
/// pp. 7-159 to 7-162).
pub fn compare_logical_long_extended<S: Storage>(
    s: &mut S,
    first: Operand,
    third: Operand,
    pad: u8,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, S::Fault> {
    let (mut a, mut b) = (first.in_mode(mode), third.in_mode(mode));
    let mut count = 0;
    while a.length != 0 || b.length != 0 {
        let x = if a.length != 0 {
            s.fetch(a.address)?
        } else {
            pad
        };
        let y = if b.length != 0 {
            s.fetch(b.address)?
        } else {
            pad
        };
        if x != y {
            return Ok(LongEnd {
                cc: if x < y { 1 } else { 2 },
                first: a,
                other: b,
            });
        }
        a.step(mode);
        b.step(mode);
        count += 1;
        if count == limit {
            return Ok(LongEnd {
                cc: 3,
                first: a,
                other: b,
            });
        }
    }
    Ok(LongEnd {
        cc: 0,
        first: a,
        other: b,
    })
}

/// MOVE LONG EXTENDED: the third operand is moved to the first byte by
/// byte, and the padding byte when the third is exhausted, until the
/// first operand is full or `limit` bytes are stored. At the end of the
/// first operand condition code 0: the lengths were equal; 1: the first
/// operand was shorter; 2: longer. 3: the limit is reached. A first
/// operand of length zero moves nothing. An overlap is not looked for: a
/// byte that was stored is fetched as it is then (SA22-7832-12, pp. 7-293
/// to 7-296).
pub fn move_long_extended<S: Storage>(
    s: &mut S,
    first: Operand,
    third: Operand,
    pad: u8,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, S::Fault> {
    let (mut a, mut b) = (first.in_mode(mode), third.in_mode(mode));
    let cc = match a.length.cmp(&b.length) {
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Less => 1,
        std::cmp::Ordering::Greater => 2,
    };
    let mut count = 0;
    while a.length != 0 {
        if count == limit {
            return Ok(LongEnd {
                cc: 3,
                first: a,
                other: b,
            });
        }
        let x = if b.length != 0 {
            s.fetch(b.address)?
        } else {
            pad
        };
        s.store(a.address, &[x])?;
        a.step(mode);
        b.step(mode);
        count += 1;
    }
    Ok(LongEnd {
        cc,
        first: a,
        other: b,
    })
}

/// A four-byte element added to a checksum of 32 bits: a carry out of
/// bit 0 is added to bit 31 (SA22-7832-12, p. 7-49).
pub const fn checksum_add(sum: u32, element: u32) -> u32 {
    let (sum, carry) = sum.overflowing_add(element);
    sum.wrapping_add(carry as u32)
}

/// What CHECKSUM ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChecksumEnd {
    /// The condition code.
    pub cc: u8,
    /// The checksum.
    pub sum: u32,
    /// What is left of the second operand.
    pub operand: Operand,
}

/// CHECKSUM: four-byte elements of the second operand are added to the
/// checksum, as [`checksum_add`] does. At most `limit` bytes of whole
/// elements are added in one execution, at least one element; a last
/// element of one, two or three bytes, with zeros appended on its right,
/// is added by an execution that finds no whole element. Condition code
/// 0: the operand is exhausted; 3: it is not (SA22-7832-12, pp. 7-49,
/// 7-50).
pub fn checksum<S: Storage>(
    s: &mut S,
    sum: u32,
    operand: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<ChecksumEnd, S::Fault> {
    let mut o = operand.in_mode(mode);
    let mut sum = sum;
    let elements = if o.length < 4 {
        1
    } else {
        (o.length / 4).min((limit / 4).max(1))
    };
    for _ in 0..elements {
        let mut element = 0u32;
        for _ in 0..4 {
            let byte = if o.length != 0 {
                s.fetch(o.address)?
            } else {
                0
            };
            element = (element << 8) | u32::from(byte);
            o.step(mode);
        }
        sum = checksum_add(sum, element);
    }
    Ok(ChecksumEnd {
        cc: if o.length == 0 { 0 } else { 3 },
        sum,
        operand: o,
    })
}

/// What TRANSLATE EXTENDED ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranslateEnd {
    /// The condition code.
    pub cc: u8,
    /// What is left of the first operand.
    pub operand: Operand,
}

/// TRANSLATE EXTENDED: each byte of the first operand is replaced by the
/// byte of the table that it selects, until a byte equals the test byte,
/// the operand is exhausted, or `limit` bytes are translated. Condition
/// code 0: exhausted; 1: the operand is left at a byte equal to the test
/// byte, which is not translated; 3: the limit is reached. The table is
/// the caller's copy of the 256 bytes of the second operand: a first
/// operand that overlaps them does not change it (SA22-7832-12, pp. 7-415
/// to 7-417).
pub fn translate_extended<S: Storage>(
    s: &mut S,
    operand: Operand,
    table: &[u8; 256],
    test: u8,
    limit: u64,
    mode: AddressingMode,
) -> Result<TranslateEnd, S::Fault> {
    let mut o = operand.in_mode(mode);
    let mut count = 0;
    while o.length != 0 {
        if count == limit {
            return Ok(TranslateEnd { cc: 3, operand: o });
        }
        let x = s.fetch(o.address)?;
        if x == test {
            return Ok(TranslateEnd { cc: 1, operand: o });
        }
        s.store(o.address, &[table[usize::from(x)]])?;
        o.step(mode);
        count += 1;
    }
    Ok(TranslateEnd { cc: 0, operand: o })
}

/// An access of COMPARE UNTIL SUBSTRING EQUAL that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubstringStop<F> {
    /// The family's fault.
    pub fault: F,
    /// The bytes of each operand that the execution compared before the
    /// byte whose access failed.
    pub compared: u64,
    /// What is left of the first operand after the unequal bytes
    /// compared: where an interruption leaves the instruction to resume.
    pub first: Operand,
    /// What is left of the second operand.
    pub second: Operand,
}

/// COMPARE UNTIL SUBSTRING EQUAL: the first and second operands are
/// compared byte by byte, the shorter extended with the padding byte,
/// until `substring` bytes in sequence are equal in both, the end of
/// the longer operand, or `limit` bytes with the last ones unequal.
///
/// Condition code 0: equal substrings are found, or `substring` is
/// zero; 1: the longer operand ended with equal bytes, fewer than
/// `substring`; 2: it ended with unequal bytes, or both lengths are
/// zero; 3: the limit is reached. The operands are left after the
/// unequal bytes compared, equal bytes before an unequal one among
/// them: with condition code 0 and 1 at the equal bytes' first, with 2
/// at their ends, with 3 after the last byte compared. A shorter
/// operand is not left beyond its end: when the equal bytes begin in
/// the padding, its length is zero and its address after its last
/// byte. An operand of length zero is not accessed (SA22-7201-08,
/// pp. 7-51 to 7-54).
pub fn compare_until_substring_equal<S: Storage>(
    s: &mut S,
    first: Operand,
    second: Operand,
    substring: u8,
    pad: u8,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, SubstringStop<S::Fault>> {
    let (mut a, mut b) = (first.in_mode(mode), second.in_mode(mode));
    // The operands after the last unequal bytes, and the equal bytes
    // compared since.
    let (mut unequal_a, mut unequal_b) = (a, b);
    let mut equal = 0u8;
    let end = |cc, first, other| Ok(LongEnd { cc, first, other });
    if substring == 0 {
        return end(0, a, b);
    }
    let mut count = 0;
    while a.length != 0 || b.length != 0 {
        if equal == 0 && count >= limit {
            return end(3, a, b);
        }
        let mut byte = |o: Operand| {
            if o.length == 0 {
                return Ok(pad);
            }
            s.fetch(o.address).map_err(|fault| SubstringStop {
                fault,
                compared: count,
                first: unequal_a,
                second: unequal_b,
            })
        };
        let (x, y) = (byte(a)?, byte(b)?);
        a.step(mode);
        b.step(mode);
        count += 1;
        if x == y {
            equal += 1;
            if equal == substring {
                return end(0, unequal_a, unequal_b);
            }
        } else {
            equal = 0;
            (unequal_a, unequal_b) = (a, b);
        }
    }
    end(if equal == 0 { 2 } else { 1 }, unequal_a, unequal_b)
}

/// An access that failed after part of an execution's processing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stopped<F, E> {
    /// The family's fault.
    pub fault: F,
    /// Where the instruction stands before the character whose access
    /// failed, as if it had ended there with condition code 3; `None`
    /// when that is the first character of the execution, and nothing
    /// was stored.
    pub before: Option<E>,
}

/// A character of two bytes at an address, the second byte at the
/// address after it in the mode.
pub(crate) fn fetch_two<S: Storage>(
    s: &mut S,
    address: u64,
    mode: AddressingMode,
) -> Result<[u8; 2], S::Fault> {
    Ok([s.fetch(address)?, s.fetch(next(address, mode))?])
}

/// COMPARE LOGICAL LONG UNICODE: the first and third operands are
/// compared by characters of two bytes, the shorter extended with the
/// padding character, until an inequality, the end of the longer, or
/// `limit` characters. The lengths are even numbers of bytes. Condition
/// code 0: equal, or both of length zero; 1 and 2: the first operand is
/// low or high, and the operands are left at the unequal characters, a
/// shorter one that was exhausted with length zero; 3: the limit is
/// reached before the operands end (SA22-7201-08, pp. 7-47 to 7-50).
pub fn compare_logical_long_unicode<S: Storage>(
    s: &mut S,
    first: Operand,
    third: Operand,
    pad: u16,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, S::Fault> {
    let (mut a, mut b) = (first.in_mode(mode), third.in_mode(mode));
    let pad = pad.to_be_bytes();
    let mut count = 0;
    while a.length != 0 || b.length != 0 {
        if count == limit {
            return Ok(LongEnd {
                cc: 3,
                first: a,
                other: b,
            });
        }
        let x = if a.length != 0 {
            fetch_two(s, a.address, mode)?
        } else {
            pad
        };
        let y = if b.length != 0 {
            fetch_two(s, b.address, mode)?
        } else {
            pad
        };
        if x != y {
            return Ok(LongEnd {
                cc: if x < y { 1 } else { 2 },
                first: a,
                other: b,
            });
        }
        for _ in 0..2 {
            a.step(mode);
            b.step(mode);
        }
        count += 1;
    }
    Ok(LongEnd {
        cc: 0,
        first: a,
        other: b,
    })
}

/// MOVE LONG UNICODE: the third operand is moved to the first by
/// characters of two bytes, and the padding character when the third is
/// exhausted, until the first operand is full or `limit` characters are
/// stored. The lengths are even numbers of bytes. At the end of the
/// first operand condition code 0: the lengths were equal; 1: the first
/// operand was shorter; 2: longer. 3: the limit is reached. A first
/// operand of length zero moves nothing. An overlap is not looked for.
/// An access that fails ends it with the fault and where it stands
/// before that character (SA22-7201-08, pp. 7-90 to 7-92).
pub fn move_long_unicode<S: Storage>(
    s: &mut S,
    first: Operand,
    third: Operand,
    pad: u16,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, Stopped<S::Fault, LongEnd>> {
    let (mut a, mut b) = (first.in_mode(mode), third.in_mode(mode));
    let cc = match a.length.cmp(&b.length) {
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Less => 1,
        std::cmp::Ordering::Greater => 2,
    };
    let mut count = 0;
    while a.length != 0 {
        let here = LongEnd {
            cc: 3,
            first: a,
            other: b,
        };
        if count == limit {
            return Ok(here);
        }
        let stopped = |fault| Stopped {
            fault,
            before: (count != 0).then_some(here),
        };
        let x = if b.length != 0 {
            fetch_two(s, b.address, mode).map_err(stopped)?
        } else {
            pad.to_be_bytes()
        };
        s.store(a.address, &x).map_err(stopped)?;
        for _ in 0..2 {
            a.step(mode);
            b.step(mode);
        }
        count += 1;
    }
    Ok(LongEnd {
        cc,
        first: a,
        other: b,
    })
}

/// Which of the four translates of extended-translation facility 2:
/// the sizes of the characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translation {
    /// The second operand's characters, the arguments, have two bytes
    /// (TRTO, TRTT), not one (TROO, TROT).
    pub from_two: bool,
    /// The function characters of the table, the first operand's
    /// characters and the test character have two bytes (TROT, TRTT),
    /// not one (TROO, TRTO).
    pub to_two: bool,
}

impl Translation {
    /// The bytes of a second-operand character.
    pub const fn argument_bytes(self) -> u64 {
        if self.from_two { 2 } else { 1 }
    }

    /// The bytes of a function character.
    pub const fn function_bytes(self) -> u64 {
        if self.to_two { 2 } else { 1 }
    }
}

/// What one of the four translates ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranslationEnd {
    /// The condition code.
    pub cc: u8,
    /// The address of the first operand's next character.
    pub first: u64,
    /// What is left of the second operand.
    pub second: Operand,
    /// The characters that were translated and stored.
    pub characters: u64,
}

/// TRANSLATE ONE TO ONE, ONE TO TWO, TWO TO ONE and TWO TO TWO: each
/// character of the second operand selects a function character from
/// the table at `table`, which is stored at the first operand, until a
/// function character equals the test character, the second operand is
/// exhausted, or `limit` characters are stored. An argument is added to
/// the table's address, twice when the function characters have two
/// bytes. Condition code 0: exhausted; 1: the second operand is left at
/// the character that selected the test character, which is not stored;
/// 3: the limit is reached before the second operand ends. Without a
/// test character, as z/Architecture's ETF2-enhancement facility allows,
/// no comparison is made. The second operand's length is a whole number
/// of its characters. An access that fails ends it with the fault and
/// where it stands before that character (SA22-7201-08, pp. 7-134 to
/// 7-138; SA22-7832-12, pp. 7-418 to 7-422).
#[allow(clippy::too_many_arguments)]
pub fn translate_characters<S: Storage>(
    s: &mut S,
    kind: Translation,
    first: u64,
    second: Operand,
    table: u64,
    test: Option<u16>,
    limit: u64,
    mode: AddressingMode,
) -> Result<TranslationEnd, Stopped<S::Fault, TranslationEnd>> {
    let mut a = first & mode.mask();
    let mut o = second.in_mode(mode);
    let mut count = 0;
    while o.length != 0 {
        let here = |cc| TranslationEnd {
            cc,
            first: a,
            second: o,
            characters: count,
        };
        if count == limit {
            return Ok(here(3));
        }
        match translate_character(s, kind, a, o.address, table, test, mode) {
            Ok(true) => {}
            Ok(false) => return Ok(here(1)),
            Err(fault) => {
                return Err(Stopped {
                    fault,
                    before: (count != 0).then(|| here(3)),
                });
            }
        }
        for _ in 0..kind.function_bytes() {
            a = next(a, mode);
        }
        for _ in 0..kind.argument_bytes() {
            o.step(mode);
        }
        count += 1;
    }
    Ok(TranslationEnd {
        cc: 0,
        first: a,
        second: o,
        characters: count,
    })
}

/// One character of [`translate_characters`]: the argument at `second`
/// selects its function character, which is stored at `first`; `false`
/// when it equals the test character, and nothing is stored.
fn translate_character<S: Storage>(
    s: &mut S,
    kind: Translation,
    first: u64,
    second: u64,
    table: u64,
    test: Option<u16>,
    mode: AddressingMode,
) -> Result<bool, S::Fault> {
    let argument = if kind.from_two {
        u64::from(u16::from_be_bytes(fetch_two(s, second, mode)?))
    } else {
        u64::from(s.fetch(second)?)
    };
    let entry = table.wrapping_add(argument * kind.function_bytes()) & mode.mask();
    if kind.to_two {
        let function = fetch_two(s, entry, mode)?;
        if test == Some(u16::from_be_bytes(function)) {
            return Ok(false);
        }
        s.store(first, &function)?;
    } else {
        let function = s.fetch(entry)?;
        if test == Some(u16::from(function)) {
            return Ok(false);
        }
        s.store(first, &[function])?;
    }
    Ok(true)
}

/// Fetches `N` bytes from the front of an operand that has them, without
/// moving the operand.
pub(crate) fn front<S: Storage, const N: usize>(
    s: &mut S,
    operand: Operand,
    mode: AddressingMode,
) -> Result<[u8; N], S::Fault> {
    let mut bytes = [0u8; N];
    let mut address = operand.address;
    for b in &mut bytes {
        *b = s.fetch(address)?;
        address = next(address, mode);
    }
    Ok(bytes)
}

/// Stores a character at the front of an operand that has room for it,
/// whole or not at all, and moves the operand past it.
pub(crate) fn append<S: Storage>(
    s: &mut S,
    operand: &mut Operand,
    bytes: &[u8],
    mode: AddressingMode,
) -> Result<(), S::Fault> {
    s.store(operand.address, bytes)?;
    skip(operand, bytes.len(), mode);
    Ok(())
}

/// Moves an operand past `n` bytes that it has.
pub(crate) const fn skip(operand: &mut Operand, n: usize, mode: AddressingMode) {
    let mut i = 0;
    while i < n {
        operand.step(mode);
        i += 1;
    }
}

/// The UTF-8 character of one Unicode character of two bytes, or of a
/// surrogate pair: one, two, three or four bytes and their number. The
/// first six bits of a pair's second character are ignored
/// (SA22-7201-06, p. 7-40).
const fn utf8_of(unit: u16, low: u16) -> ([u8; 4], usize) {
    match unit {
        0x0000..=0x007F => ([unit as u8, 0, 0, 0], 1),
        0x0080..=0x07FF => (
            [0xC0 | (unit >> 6) as u8, 0x80 | (unit & 0x3F) as u8, 0, 0],
            2,
        ),
        0xD800..=0xDBFF => {
            // 110110ab cdefghij, 110111kl mnopqrst: uvwxy = abcd + 1.
            let uvwxy = ((unit >> 6) & 0xF) + 1;
            let efghij = unit & 0x3F;
            let rest = low & 0x3FF;
            (
                [
                    0xF0 | (uvwxy >> 2) as u8,
                    0x80 | ((uvwxy & 0x3) << 4) as u8 | (efghij >> 2) as u8,
                    0x80 | ((efghij & 0x3) << 4) as u8 | (rest >> 6) as u8,
                    0x80 | (rest & 0x3F) as u8,
                ],
                4,
            )
        }
        _ => (
            [
                0xE0 | (unit >> 12) as u8,
                0x80 | ((unit >> 6) & 0x3F) as u8,
                0x80 | (unit & 0x3F) as u8,
                0,
            ],
            3,
        ),
    }
}

/// CONVERT UNICODE TO UTF-8 (CUUTF; CU21 in z/Architecture): the
/// two-byte Unicode characters of the second operand are converted to
/// UTF-8 characters of one to four bytes in the first, until the second
/// operand has no whole character left (condition code 0), the first has
/// no room for the next one (1), or `limit` characters are converted (3).
/// A surrogate pair is one character of four bytes; its second half is
/// not checked, and a low surrogate alone is converted as any other
/// character (SA22-7201-06, pp. 7-40, 7-41).
pub fn convert_unicode_to_utf8<S: Storage>(
    s: &mut S,
    first: Operand,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, S::Fault> {
    let (mut a, mut b) = (first.in_mode(mode), second.in_mode(mode));
    let end = |cc, a, b| {
        Ok(LongEnd {
            cc,
            first: a,
            other: b,
        })
    };
    let mut count = 0;
    loop {
        if count == limit {
            return end(3, a, b);
        }
        if b.length < 2 {
            return end(0, a, b);
        }
        let unit = u16::from_be_bytes(front(s, b, mode)?);
        let pair = matches!(unit, 0xD800..=0xDBFF);
        let low = if !pair {
            0
        } else if b.length < 4 {
            return end(0, a, b);
        } else {
            let four: [u8; 4] = front(s, b, mode)?;
            u16::from_be_bytes([four[2], four[3]])
        };
        let (bytes, n) = utf8_of(unit, low);
        if a.length < n as u64 {
            return end(1, a, b);
        }
        append(s, &mut a, &bytes[..n], mode)?;
        skip(&mut b, if pair { 4 } else { 2 }, mode);
        count += 1;
    }
}

/// CONVERT UTF-8 TO UNICODE (CUTFU; CU12 in z/Architecture): the UTF-8
/// characters of the second operand are converted to two-byte Unicode
/// characters in the first, a character of four bytes to a surrogate
/// pair, until the second operand has no whole character left (condition
/// code 0), the first has no room for the next one (1), a character
/// begins with a byte of X'80' to X'BF' or X'F8' to X'FF' (2, the second
/// operand left at it), or `limit` characters are converted (3). Of the
/// bytes after the first only the low six bits are used, and nothing
/// else is checked (SA22-7201-06, pp. 7-42 to 7-44).
pub fn convert_utf8_to_unicode<S: Storage>(
    s: &mut S,
    first: Operand,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, S::Fault> {
    let (mut a, mut b) = (first.in_mode(mode), second.in_mode(mode));
    let end = |cc, a, b| {
        Ok(LongEnd {
            cc,
            first: a,
            other: b,
        })
    };
    let mut count = 0;
    loop {
        if count == limit {
            return end(3, a, b);
        }
        if b.length == 0 {
            return end(0, a, b);
        }
        let [lead]: [u8; 1] = front(s, b, mode)?;
        let n = match lead {
            0x00..=0x7F => 1,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => return end(2, a, b),
        };
        if b.length < n as u64 {
            return end(0, a, b);
        }
        let c: [u8; 4] = match n {
            1 => [lead, 0, 0, 0],
            2 => {
                let [x, y]: [u8; 2] = front(s, b, mode)?;
                [x, y, 0, 0]
            }
            3 => {
                let [x, y, z]: [u8; 3] = front(s, b, mode)?;
                [x, y, z, 0]
            }
            _ => front(s, b, mode)?,
        };
        let six = |x: u8| u16::from(x & 0x3F);
        let (units, m): ([u16; 2], usize) = match n {
            1 => ([u16::from(lead), 0], 1),
            2 => ([(u16::from(lead & 0x1F) << 6) | six(c[1]), 0], 1),
            3 => (
                [
                    (u16::from(lead & 0x0F) << 12) | (six(c[1]) << 6) | six(c[2]),
                    0,
                ],
                1,
            ),
            _ => {
                // 11110uvw 10xyefgh 10ijklmn 10opqrst: zabcd = uvwxy - 1,
                // of which z is ignored.
                let uvwxy = (u16::from(lead & 0x7) << 2) | (six(c[1]) >> 4);
                let abcd = uvwxy.wrapping_sub(1) & 0xF;
                (
                    [
                        0xD800 | (abcd << 6) | ((six(c[1]) & 0xF) << 2) | (six(c[2]) >> 4),
                        0xDC00 | ((six(c[2]) & 0xF) << 6) | six(c[3]),
                    ],
                    2,
                )
            }
        };
        if a.length < 2 * m as u64 {
            return end(1, a, b);
        }
        let [h, l] = units.map(u16::to_be_bytes);
        append(s, &mut a, &[h[0], h[1], l[0], l[1]][..2 * m], mode)?;
        skip(&mut b, n, mode);
        count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AddressingMode::{Bits24, Bits31};

    /// Storage of a few bytes from address 0, where an access at or
    /// beyond `fence` fails with the address.
    struct Bytes {
        bytes: Vec<u8>,
        fence: u64,
        fetched: Vec<u64>,
    }

    impl Bytes {
        fn new(bytes: &[u8]) -> Self {
            Self {
                bytes: bytes.to_vec(),
                fence: bytes.len() as u64,
                fetched: Vec::new(),
            }
        }
    }

    impl Storage for Bytes {
        type Fault = u64;

        fn fetch(&mut self, address: u64) -> Result<u8, u64> {
            if address >= self.fence {
                return Err(address);
            }
            self.fetched.push(address);
            Ok(self.bytes[address as usize])
        }

        fn store(&mut self, address: u64, bytes: &[u8]) -> Result<(), u64> {
            let end = address + bytes.len() as u64;
            if end > self.fence {
                return Err(address.max(self.fence));
            }
            self.bytes[address as usize..end as usize].copy_from_slice(bytes);
            Ok(())
        }
    }

    fn string(cc: u8, first: Option<u64>, second: Option<u64>) -> Result<StringEnd, u64> {
        Ok(StringEnd { cc, first, second })
    }

    fn operand(address: u64, length: u64) -> Operand {
        Operand { address, length }
    }

    fn long<E>(cc: u8, first: (u64, u64), other: (u64, u64)) -> Result<LongEnd, E> {
        Ok(LongEnd {
            cc,
            first: operand(first.0, first.1),
            other: operand(other.0, other.1),
        })
    }

    #[test]
    fn strings_are_compared_to_an_end_or_an_inequality() {
        //                      0    1    2    3    4    5    6    7
        let mut s = Bytes::new(b"ABC\0ABD\0AB\0\0\0\0\0\0");
        let clst = |s: &mut Bytes, a, b, limit| compare_logical_string(s, a, b, 0, limit, Bits24);
        // Unequal bytes: the registers get their addresses.
        assert_eq!(clst(&mut s, 0, 4, 99), string(1, Some(2), Some(6)));
        assert_eq!(clst(&mut s, 4, 0, 99), string(2, Some(6), Some(2)));
        // Both end with the same byte: equal, the registers stay; and an
        // operand against itself.
        assert_eq!(clst(&mut s, 0, 0, 99), string(0, None, None));
        assert_eq!(clst(&mut s, 3, 7, 99), string(0, None, None));
        // The operand that ends first is low, whatever the other's byte.
        assert_eq!(clst(&mut s, 8, 0, 99), string(1, Some(10), Some(2)));
        assert_eq!(clst(&mut s, 0, 8, 99), string(2, Some(2), Some(10)));
        // The limit: the next bytes' addresses, also when the next bytes
        // would end the comparison.
        assert_eq!(clst(&mut s, 0, 4, 2), string(3, Some(2), Some(6)));
        assert_eq!(clst(&mut s, 0, 0, 3), string(3, Some(3), Some(3)));
        assert_eq!(clst(&mut s, 0, 4, 0), string(3, Some(0), Some(4)));
        // An ending character that is higher than the other's byte: low
        // all the same.
        let mut s = Bytes::new(&[0xFF, 0x01]);
        assert_eq!(
            compare_logical_string(&mut s, 0, 1, 0xFF, 9, Bits24),
            string(1, Some(0), Some(1))
        );
        // Only what is examined is accessed; a failing access ends it.
        let mut s = Bytes::new(b"AB\0AC\0");
        s.fence = 5;
        assert_eq!(clst(&mut s, 0, 3, 99), string(1, Some(1), Some(4)));
        assert_eq!(s.fetched, [0, 3, 1, 4]);
        assert_eq!(clst(&mut s, 3, 3, 99), Err(5));
        // The addresses are taken in the mode and wrap in it.
        let mut s = Bytes::new(b"AB\0");
        assert_eq!(
            compare_logical_string(&mut s, 0xFF00_0000, 0x0100_0001, 0, 9, Bits24),
            string(1, Some(0), Some(1))
        );
        assert_eq!(next(0x00FF_FFFF, Bits24), 0);
        assert_eq!(next(0x00FF_FFFF, Bits31), 0x0100_0000);
        assert_eq!(next(0x7FFF_FFFF, Bits31), 0);
    }

    #[test]
    fn a_string_is_moved_with_its_end() {
        let mut s = Bytes::new(b"HELLO\0......xxxx");
        assert_eq!(
            move_string(&mut s, 6, 0, 0, 99, Bits24),
            string(1, Some(11), None)
        );
        assert_eq!(&s.bytes, b"HELLO\0HELLO\0xxxx");
        // The ending character first: it alone is moved.
        assert_eq!(
            move_string(&mut s, 12, 5, 0, 99, Bits24),
            string(1, Some(12), None)
        );
        assert_eq!(&s.bytes, b"HELLO\0HELLO\0\0xxx");
        // The limit, also when the next byte is the ending character.
        assert_eq!(
            move_string(&mut s, 13, 0, 0, 3, Bits24),
            string(3, Some(16), Some(3))
        );
        assert_eq!(&s.bytes, b"HELLO\0HELLO\0\0HEL");
        // An overlap is not looked for: the byte just stored is moved on.
        let mut s = Bytes::new(b"AB\0.....");
        assert_eq!(
            move_string(&mut s, 1, 0, 0, 5, Bits24),
            string(3, Some(6), Some(5))
        );
        assert_eq!(&s.bytes, b"AAAAAA..");
        // A store that fails: what was moved stays.
        let mut s = Bytes::new(b"XY\0..");
        s.fence = 4;
        assert_eq!(move_string(&mut s, 3, 0, 0, 9, Bits24), Err(4));
        assert_eq!(&s.bytes, b"XY\0X.");
    }

    #[test]
    fn a_string_is_searched_to_its_end_address() {
        let mut s = Bytes::new(b"ABCDEFAB");
        let srst =
            |s: &mut Bytes, end, start, c, limit| search_string(s, end, start, c, limit, Bits24);
        assert_eq!(srst(&mut s, 8, 0, b'D', 99), string(1, Some(3), None));
        assert_eq!(srst(&mut s, 8, 1, b'A', 99), string(1, Some(6), None));
        // Not found before the end; the end address itself is not
        // examined.
        assert_eq!(srst(&mut s, 3, 0, b'D', 99), string(2, None, None));
        // The end at once: nothing is accessed.
        s.fetched.clear();
        assert_eq!(srst(&mut s, 5, 5, b'F', 99), string(2, None, None));
        assert_eq!(
            srst(&mut s, 0x0100_0005, 5, b'F', 99),
            string(2, None, None)
        );
        assert!(s.fetched.is_empty());
        // The limit, also with the end address next.
        assert_eq!(srst(&mut s, 8, 0, b'Z', 4), string(3, None, Some(4)));
        assert_eq!(srst(&mut s, 4, 0, b'Z', 4), string(3, None, Some(4)));
        assert_eq!(srst(&mut s, 4, 0, b'D', 4), string(1, Some(3), None));
        // An end below the start is reached only around the top of
        // storage.
        assert_eq!(srst(&mut s, 2, 6, b'Z', 99), Err(8));
    }

    #[test]
    fn long_operands_are_compared_with_padding() {
        let mut s = Bytes::new(b"ABCDEF  ABCDXF  ABC ");
        let clcle = |s: &mut Bytes, a: (u64, u64), b: (u64, u64), limit| {
            compare_logical_long_extended(
                s,
                operand(a.0, a.1),
                operand(b.0, b.1),
                b' ',
                limit,
                Bits24,
            )
        };
        // Equal: the lengths are zero, the addresses past the operands.
        assert_eq!(clcle(&mut s, (0, 4), (8, 4), 99), long(0, (4, 0), (12, 0)));
        // Unequal: at the unequal bytes.
        assert_eq!(clcle(&mut s, (0, 6), (8, 6), 99), long(1, (4, 2), (12, 2)));
        assert_eq!(clcle(&mut s, (8, 6), (0, 6), 99), long(2, (12, 2), (4, 2)));
        // The shorter operand is padded: equal with the blanks.
        assert_eq!(
            clcle(&mut s, (16, 4), (16, 3), 99),
            long(0, (20, 0), (19, 0))
        );
        assert_eq!(
            clcle(&mut s, (16, 3), (16, 4), 99),
            long(0, (19, 0), (20, 0))
        );
        // Unequal with the padding byte: the shorter one's length is zero.
        assert_eq!(clcle(&mut s, (0, 6), (0, 3), 99), long(2, (3, 3), (3, 0)));
        assert_eq!(clcle(&mut s, (0, 3), (0, 6), 99), long(1, (3, 0), (3, 3)));
        // Both of length zero: equal, and nothing is accessed.
        s.fetched.clear();
        assert_eq!(clcle(&mut s, (0, 0), (99, 0), 99), long(0, (0, 0), (99, 0)));
        // An operand of length zero is not accessed.
        assert_eq!(clcle(&mut s, (99, 0), (6, 2), 99), long(0, (99, 0), (8, 0)));
        assert_eq!(s.fetched, [6, 7]);
        // The limit, also when the operands end with it.
        assert_eq!(clcle(&mut s, (0, 4), (8, 4), 3), long(3, (3, 1), (11, 1)));
        assert_eq!(clcle(&mut s, (0, 4), (8, 4), 4), long(3, (4, 0), (12, 0)));
        assert_eq!(clcle(&mut s, (0, 4), (8, 4), 5), long(0, (4, 0), (12, 0)));
        // The lengths are unsigned numbers of the caller's width.
        assert_eq!(
            clcle(&mut s, (0, u64::from(u32::MAX)), (8, 4), 2),
            long(3, (2, u64::from(u32::MAX) - 2), (10, 2))
        );
        assert_eq!(clcle(&mut s, (18, 5), (18, 5), 99), Err(20));
    }

    #[test]
    fn long_operands_are_moved_with_padding() {
        let mvcle = |s: &mut Bytes, a: (u64, u64), b: (u64, u64), limit| {
            move_long_extended(s, operand(a.0, a.1), operand(b.0, b.1), b'*', limit, Bits24)
        };
        let mut s = Bytes::new(b"ABCDEF..........");
        // Equal lengths.
        assert_eq!(mvcle(&mut s, (6, 4), (0, 4), 99), long(0, (10, 0), (4, 0)));
        assert_eq!(&s.bytes, b"ABCDEFABCD......");
        // The first operand shorter: the rest of the third stays.
        assert_eq!(mvcle(&mut s, (10, 2), (2, 4), 99), long(1, (12, 0), (4, 2)));
        assert_eq!(&s.bytes, b"ABCDEFABCDCD....");
        // The first operand longer: padding.
        assert_eq!(mvcle(&mut s, (12, 4), (0, 1), 99), long(2, (16, 0), (1, 0)));
        assert_eq!(&s.bytes, b"ABCDEFABCDCDA***");
        // A first operand of length zero: nothing moves, the lengths are
        // compared.
        assert_eq!(mvcle(&mut s, (0, 0), (4, 0), 99), long(0, (0, 0), (4, 0)));
        assert_eq!(mvcle(&mut s, (0, 0), (4, 2), 99), long(1, (0, 0), (4, 2)));
        // The limit; with it at the end of the first operand, the end.
        assert_eq!(mvcle(&mut s, (12, 4), (0, 4), 3), long(3, (15, 1), (3, 1)));
        assert_eq!(mvcle(&mut s, (12, 4), (0, 4), 4), long(0, (16, 0), (4, 0)));
        assert_eq!(mvcle(&mut s, (12, 4), (0, 0), 2), long(3, (14, 2), (0, 0)));
        assert_eq!(&s.bytes, b"ABCDEFABCDCD**CD");
        // An overlap is not looked for.
        let mut s = Bytes::new(b"12345678");
        assert_eq!(mvcle(&mut s, (1, 6), (0, 6), 99), long(0, (7, 0), (6, 0)));
        assert_eq!(&s.bytes, b"11111118");
        // A third operand beyond the first's length is not accessed.
        let mut s = Bytes::new(b"..ABCD");
        assert_eq!(mvcle(&mut s, (0, 2), (4, 9), 99), long(1, (2, 0), (6, 7)));
        assert_eq!(mvcle(&mut s, (0, 3), (4, 9), 99), Err(6));
        assert_eq!(&s.bytes, b"CDABCD");
    }

    #[test]
    fn long_operands_of_two_byte_characters_are_compared_with_padding() {
        let clclu = |s: &mut Bytes, a: (u64, u64), b: (u64, u64), pad, limit| {
            compare_logical_long_unicode(
                s,
                operand(a.0, a.1),
                operand(b.0, b.1),
                pad,
                limit,
                Bits24,
            )
        };
        let mut s = Bytes::new(b"ABCDEFABCDEX  ");
        // Equal, and both of length zero.
        assert_eq!(
            clclu(&mut s, (0, 4), (6, 4), 0, 99),
            long(0, (4, 0), (10, 0))
        );
        assert_eq!(
            clclu(&mut s, (0, 0), (6, 0), 0, 99),
            long(0, (0, 0), (6, 0))
        );
        // Unequal in the second byte of the third character: the
        // operands are left at that character.
        assert_eq!(
            clclu(&mut s, (0, 6), (6, 6), 0, 99),
            long(1, (4, 2), (10, 2))
        );
        assert_eq!(
            clclu(&mut s, (6, 6), (0, 6), 0, 99),
            long(2, (10, 2), (4, 2))
        );
        // The shorter operand is extended with the padding character,
        // which has two bytes: equal to "  ", low or high against it.
        assert_eq!(
            clclu(&mut s, (0, 4), (0, 2), 0x4344, 99),
            long(0, (4, 0), (2, 0))
        );
        assert_eq!(
            clclu(&mut s, (12, 2), (0, 0), 0x2020, 99),
            long(0, (14, 0), (0, 0))
        );
        assert_eq!(
            clclu(&mut s, (0, 4), (0, 2), 0x4345, 99),
            long(1, (2, 2), (2, 0))
        );
        assert_eq!(
            clclu(&mut s, (0, 2), (0, 4), 0x4343, 99),
            long(1, (2, 0), (2, 2))
        );
        assert_eq!(
            clclu(&mut s, (0, 2), (0, 4), 0x4345, 99),
            long(2, (2, 0), (2, 2))
        );
        // The limit counts characters; where the operands end with it,
        // they have ended.
        assert_eq!(
            clclu(&mut s, (0, 6), (6, 4), 0x4546, 2),
            long(3, (4, 2), (10, 0))
        );
        assert_eq!(
            clclu(&mut s, (0, 4), (6, 4), 0, 2),
            long(0, (4, 0), (10, 0))
        );
        assert_eq!(clclu(&mut s, (0, 4), (6, 4), 0, 1), long(3, (2, 2), (8, 2)));
        // An operand of length zero is not accessed; a character that
        // the storage's end divides fails.
        assert_eq!(
            clclu(&mut s, (99, 0), (12, 2), 0x2020, 99),
            long(0, (99, 0), (14, 0))
        );
        assert_eq!(clclu(&mut s, (13, 2), (0, 2), 0, 99), Err(14));
        // The addresses wrap in the mode.
        assert_eq!(
            clclu(&mut s, (0x0100_0000, 4), (6, 4), 0, 99),
            long(0, (4, 0), (10, 0))
        );
        // A character whose second byte is at location 0: the last
        // address of the mode and the first.
        let mut s = Bytes::new(&vec![0; 1 << 24]);
        s.bytes[0x00FF_FFFF] = 0x12;
        s.bytes[..5].copy_from_slice(&[0x34, 0x56, 0, 0x12, 0x34]);
        assert_eq!(
            clclu(&mut s, (0x00FF_FFFF, 2), (3, 2), 0, 99),
            long(0, (1, 0), (5, 0))
        );
        assert_eq!(
            clclu(&mut s, (0x00FF_FFFF, 4), (3, 2), 0x5600, 99),
            long(0, (3, 0), (5, 0))
        );
    }

    #[test]
    fn long_operands_of_two_byte_characters_are_moved_with_padding() {
        let mvclu = |s: &mut Bytes, a: (u64, u64), b: (u64, u64), limit| {
            move_long_unicode(
                s,
                operand(a.0, a.1),
                operand(b.0, b.1),
                0x2A2B,
                limit,
                Bits24,
            )
        };
        let mut s = Bytes::new(b"ABCDEF..........");
        // Equal lengths.
        assert_eq!(mvclu(&mut s, (6, 4), (0, 4), 99), long(0, (10, 0), (4, 0)));
        assert_eq!(&s.bytes, b"ABCDEFABCD......");
        // The first operand shorter: the rest of the third stays.
        assert_eq!(mvclu(&mut s, (10, 2), (2, 4), 99), long(1, (12, 0), (4, 2)));
        assert_eq!(&s.bytes, b"ABCDEFABCDCD....");
        // The first operand longer: the padding character, both bytes.
        assert_eq!(mvclu(&mut s, (12, 4), (4, 2), 99), long(2, (16, 0), (6, 0)));
        assert_eq!(&s.bytes, b"ABCDEFABCDCDEF*+");
        // A first operand of length zero: nothing moves.
        assert_eq!(mvclu(&mut s, (0, 0), (4, 0), 99), long(0, (0, 0), (4, 0)));
        assert_eq!(mvclu(&mut s, (0, 0), (4, 2), 99), long(1, (0, 0), (4, 2)));
        // The limit counts characters; with it at the end of the first
        // operand, the end.
        assert_eq!(mvclu(&mut s, (8, 8), (0, 8), 3), long(3, (14, 2), (6, 2)));
        assert_eq!(&s.bytes, b"ABCDEFABABCDEF*+");
        assert_eq!(mvclu(&mut s, (12, 4), (0, 4), 2), long(0, (16, 0), (4, 0)));
        assert_eq!(mvclu(&mut s, (12, 4), (0, 0), 1), long(3, (14, 2), (0, 0)));
        assert_eq!(&s.bytes, b"ABCDEFABABCD*+CD");
        // A character is stored whole or not at all, and a third operand
        // beyond the first's length is not accessed.
        let mut s = Bytes::new(b"..ABCD");
        assert_eq!(mvclu(&mut s, (0, 2), (4, 8), 99), long(1, (2, 0), (6, 6)));
        let stopped = |before| Err(Stopped { fault: 6, before });
        assert_eq!(mvclu(&mut s, (5, 2), (0, 2), 99), stopped(None));
        // An access that fails after a character was moved: where the
        // operands stand before the character that failed.
        assert_eq!(
            mvclu(&mut s, (0, 4), (4, 8), 99),
            stopped(long::<u64>(3, (2, 2), (6, 6)).ok())
        );
        assert_eq!(&s.bytes, b"CDABCD");
    }

    #[test]
    fn characters_are_translated_by_a_table_to_one_or_two_bytes() {
        let kind = |from_two, to_two| Translation { from_two, to_two };
        let end = |cc, first, second: (u64, u64), characters| {
            Ok(TranslationEnd {
                cc,
                first,
                second: operand(second.0, second.1),
                characters,
            })
        };
        // The table at 16: the function character of an argument is the
        // argument with X'80' added.
        let mut bytes = vec![0u8; 16];
        bytes.extend((0..=255u8).map(|b| b.wrapping_add(0x80)));
        bytes.extend([0u8; 32]);
        bytes[..4].copy_from_slice(&[1, 2, 3, 4]);
        let mut s = Bytes::new(&bytes);
        // TROO: one byte to one byte, to the end of the second operand.
        let troo = kind(false, false);
        assert_eq!(
            translate_characters(&mut s, troo, 8, operand(0, 4), 16, Some(0x7F), 99, Bits24),
            end(0, 12, (4, 0), 4)
        );
        assert_eq!(s.bytes[8..12], [0x81, 0x82, 0x83, 0x84]);
        // The test character ends it at the argument that selects it,
        // which is not stored.
        s.bytes[8..12].fill(0);
        assert_eq!(
            translate_characters(&mut s, troo, 8, operand(0, 4), 16, Some(0x83), 99, Bits24),
            end(1, 10, (2, 2), 2)
        );
        assert_eq!(s.bytes[8..12], [0x81, 0x82, 0, 0]);
        // Without a test character no comparison is made.
        assert_eq!(
            translate_characters(&mut s, troo, 8, operand(0, 4), 16, None, 99, Bits24),
            end(0, 12, (4, 0), 4)
        );
        // The limit; where the second operand ends with it, the end.
        assert_eq!(
            translate_characters(&mut s, troo, 8, operand(0, 4), 16, Some(0x7F), 3, Bits24),
            end(3, 11, (3, 1), 3)
        );
        assert_eq!(
            translate_characters(&mut s, troo, 8, operand(0, 4), 16, Some(0x7F), 4, Bits24),
            end(0, 12, (4, 0), 4)
        );
        // A test character of two bytes is none of a one-byte function.
        assert_eq!(
            translate_characters(&mut s, troo, 8, operand(0, 1), 16, Some(0x0181), 99, Bits24),
            end(0, 9, (1, 0), 1)
        );
        // An access that fails ends it with the fault and where it
        // stands before the character that failed; what was stored
        // stays.
        let last = bytes.len() as u64 - 2;
        assert_eq!(
            translate_characters(
                &mut s,
                troo,
                last,
                operand(0, 4),
                16,
                Some(0x7F),
                99,
                Bits24
            ),
            Err(Stopped {
                fault: last + 2,
                before: end(3, last + 2, (2, 2), 2).ok(),
            })
        );
        assert_eq!(s.bytes[last as usize..], [0x81, 0x82]);
        // At the first character: nothing before it. The argument, the
        // table's entry or the store may fail.
        for (first, second, table) in [(8, 400, 16), (8, 0, 400), (400, 0, 16)] {
            assert_eq!(
                translate_characters(
                    &mut s,
                    troo,
                    first,
                    operand(second, 4),
                    table,
                    Some(0x7F),
                    99,
                    Bits24
                )
                .map_err(|stopped| stopped.before),
                Err(None)
            );
        }

        // TROT: one byte to two; the argument is doubled. The table at
        // 16 has the pairs (X'80', X'81'), (X'82', X'83'), ...
        let trot = kind(false, true);
        let mut s = Bytes::new(&bytes);
        assert_eq!(
            translate_characters(&mut s, trot, 8, operand(0, 3), 16, Some(0x8687), 99, Bits24),
            end(1, 12, (2, 1), 2)
        );
        assert_eq!(s.bytes[8..14], [0x82, 0x83, 0x84, 0x85, 0, 0]);
        // A test character that equals one byte alone of a function
        // character is not found.
        assert_eq!(
            translate_characters(&mut s, trot, 8, operand(2, 1), 16, Some(0x0086), 99, Bits24),
            end(0, 10, (3, 0), 1)
        );

        // TRTO: two bytes to one. The arguments X'0001' and X'0002'.
        let trto = kind(true, false);
        let mut s = Bytes::new(&bytes);
        s.bytes[..4].copy_from_slice(&[0, 1, 0, 2]);
        assert_eq!(
            translate_characters(&mut s, trto, 8, operand(0, 4), 16, Some(0x7F), 99, Bits24),
            end(0, 10, (4, 0), 2)
        );
        assert_eq!(s.bytes[8..11], [0x81, 0x82, 0]);
        assert_eq!(
            translate_characters(&mut s, trto, 8, operand(0, 4), 16, Some(0x82), 99, Bits24),
            end(1, 9, (2, 2), 1)
        );
        // The limit counts characters.
        assert_eq!(
            translate_characters(&mut s, trto, 8, operand(0, 4), 16, Some(0x7F), 1, Bits24),
            end(3, 9, (2, 2), 1)
        );

        // TRTT: two bytes to two; the argument X'0003' selects the bytes
        // at 16 + 6.
        let trtt = kind(true, true);
        let mut s = Bytes::new(&bytes);
        s.bytes[..4].copy_from_slice(&[0, 3, 0, 1]);
        assert_eq!(
            translate_characters(&mut s, trtt, 8, operand(0, 4), 16, Some(0x7F7F), 99, Bits24),
            end(0, 12, (4, 0), 2)
        );
        assert_eq!(s.bytes[8..12], [0x86, 0x87, 0x82, 0x83]);
        assert_eq!(
            translate_characters(&mut s, trtt, 8, operand(0, 4), 16, Some(0x8283), 99, Bits24),
            end(1, 10, (2, 2), 1)
        );
        // A second operand of length zero: nothing is accessed.
        s.fetched.clear();
        assert_eq!(
            translate_characters(&mut s, trtt, 8, operand(0, 0), 16, Some(0), 99, Bits24),
            end(0, 8, (0, 0), 0)
        );
        assert!(s.fetched.is_empty());
        // Only the table's entries that the arguments select are
        // fetched, after each argument.
        translate_characters(&mut s, trtt, 8, operand(0, 2), 16, Some(0), 99, Bits24).unwrap();
        assert_eq!(s.fetched, [0, 1, 22, 23]);
        // The address of an entry wraps in the mode: the argument X'10'
        // of a table at X'FFFFF8' selects location 8.
        let mut s = Bytes::new(&vec![0; 1 << 24]);
        s.bytes[8] = 0xAB;
        s.bytes[0x100] = 0x10;
        assert_eq!(
            translate_characters(
                &mut s,
                troo,
                0x200,
                operand(0x100, 1),
                0x00FF_FFF8,
                Some(0x7F),
                99,
                Bits24
            ),
            end(0, 0x201, (0x101, 0), 1)
        );
        assert_eq!(s.bytes[0x200], 0xAB);
    }

    /// CUSE of two operands in one storage, the first from 0 and the
    /// second from `at`, with the padding byte X'40' and no limit.
    fn cuse(
        bytes: &[u8],
        first: u64,
        (at, second): (u64, u64),
        substring: u8,
    ) -> Result<LongEnd, SubstringStop<u64>> {
        let mut s = Bytes::new(bytes);
        compare_until_substring_equal(
            &mut s,
            operand(0, first),
            operand(at, second),
            substring,
            0x40,
            u64::MAX,
            Bits24,
        )
    }

    #[test]
    fn operands_are_compared_until_a_substring_is_equal() {
        // Equal substrings of three bytes at offset 3; a single equal
        // byte before them counts with the unequal ones.
        let text = b"AxBCDE..XxYCDE..";
        assert_eq!(cuse(text, 6, (8, 6), 3), long(0, (3, 3), (11, 3)));
        assert_eq!(cuse(text, 6, (8, 6), 1), long(0, (1, 5), (9, 5)));
        // No four bytes in sequence are equal: the operands end with
        // three equal ones, where they are left.
        assert_eq!(cuse(text, 6, (8, 6), 4), long(1, (3, 3), (11, 3)));
        assert_eq!(cuse(text, 5, (8, 5), 4), long(1, (3, 2), (11, 2)));
        // The last bytes compared are unequal: the operands' ends.
        let text = b"AxBCDE..XxYCDf..";
        assert_eq!(cuse(text, 6, (8, 6), 3), long(2, (6, 0), (14, 0)));
        // Equal from their first bytes on.
        assert_eq!(cuse(b"ABCDABCD", 4, (4, 4), 4), long(0, (0, 4), (4, 4)));
        assert_eq!(cuse(b"ABCDABCD", 4, (4, 4), 5), long(1, (0, 4), (4, 4)));
        // A substring length of zero: found, and nothing is accessed.
        assert_eq!(cuse(b"", 6, (8, 6), 0), long(0, (0, 6), (8, 6)));
        // Both lengths zero: unequal, and nothing is accessed.
        assert_eq!(cuse(b"", 0, (8, 0), 3), long(2, (0, 0), (8, 0)));
        // 255 equal bytes are the longest substring.
        let mut both = vec![0x11; 0x200];
        both[0] = 0x22;
        let mut s = Bytes::new(&both);
        assert_eq!(
            compare_until_substring_equal(
                &mut s,
                operand(0, 0x100),
                operand(0x100, 0x100),
                255,
                0x40,
                u64::MAX,
                Bits24
            ),
            long(0, (1, 0xFF), (0x101, 0xFF))
        );
    }

    #[test]
    fn the_shorter_operand_of_a_substring_comparison_is_padded() {
        // The second operand has four bytes; the first's "CD@@" equals
        // "CD" with two padding bytes. The second is left where the
        // equal bytes begin in it; and the same the other way round.
        let text = b"ABCD@@..XXCD....";
        assert_eq!(cuse(text, 6, (8, 4), 4), long(0, (2, 4), (10, 2)));
        assert_eq!(cuse(text, 6, (8, 4), 5), long(1, (2, 4), (10, 2)));
        let text = b"XXCD....ABCD@@..";
        assert_eq!(cuse(text, 4, (8, 6), 4), long(0, (2, 2), (10, 4)));
        // A byte of the longer operand that is not the padding byte.
        let text = b"XXCD....ABCD@...";
        assert_eq!(cuse(text, 4, (8, 6), 4), long(2, (4, 0), (14, 0)));
        // The equal bytes begin in the padding: the shorter operand is
        // left at its end with length zero, whichever it is.
        let text = b"ABCD@@@.WXYZ....";
        assert_eq!(cuse(text, 7, (8, 4), 3), long(0, (4, 3), (12, 0)));
        let text = b"WXYZ....ABCD@@@.";
        assert_eq!(cuse(text, 4, (8, 7), 3), long(0, (4, 0), (12, 3)));
        // Nothing equal: both at their ends, of which only the longer
        // operand's is accessed beyond the shorter's length.
        let text = b"ABCDEF..WXYZ";
        assert_eq!(cuse(text, 6, (8, 4), 2), long(2, (6, 0), (12, 0)));
        // An operand of length zero is all padding and is not accessed:
        // its address is beyond the storage here.
        assert_eq!(
            cuse(b"AB@@@", 5, (0x1000, 0), 3),
            long(0, (2, 3), (0x1000, 0))
        );
        assert_eq!(
            cuse(b"AB@@@", 5, (0x1000, 0), 4),
            long(1, (2, 3), (0x1000, 0))
        );
        // The addresses wrap in the mode: the first operand's last two
        // bytes are at locations 0 and 1.
        let mut storage = vec![0u8; 1 << 24];
        storage[..2].copy_from_slice(b"CD");
        storage[0x100..0x104].copy_from_slice(b"XYCD");
        storage[0x00FF_FFFE..].copy_from_slice(b"AB");
        let mut s = Bytes::new(&storage);
        assert_eq!(
            compare_until_substring_equal(
                &mut s,
                operand(0x01FF_FFFE, 4),
                operand(0x100, 4),
                2,
                0x40,
                u64::MAX,
                Bits24
            ),
            long(0, (0, 2), (0x102, 2))
        );
        // An operand that has ended stays at its end, in the mode.
        let mut s = Bytes::new(b"ABCD");
        assert_eq!(
            compare_until_substring_equal(
                &mut s,
                operand(0x01FF_FFFF, 0),
                operand(0x0100_0000, 4),
                2,
                0x40,
                u64::MAX,
                Bits24
            ),
            long(2, (0x00FF_FFFF, 0), (4, 0))
        );
    }

    #[test]
    fn a_substring_comparison_ends_at_the_limit_after_unequal_bytes() {
        let limited = |bytes: &[u8], length, limit| {
            let mut s = Bytes::new(bytes);
            compare_until_substring_equal(
                &mut s,
                operand(0, length),
                operand(8, length),
                3,
                0x40,
                limit,
                Bits24,
            )
        };
        // Four bytes compared, the last unequal: condition code 3 at
        // the fifth.
        let text = b"ABCDEFGHabcdefgh";
        assert_eq!(limited(text, 8, 4), long(3, (4, 4), (12, 4)));
        // The limit is not the end while the last bytes compared are
        // equal: two more, then an unequal one.
        let text = b"ABCDEFGHabcDEfgh";
        assert_eq!(limited(text, 8, 4), long(3, (6, 2), (14, 2)));
        // Equal substrings beyond the limit are found.
        let text = b"ABCDEFGHabcDEFgh";
        assert_eq!(limited(text, 8, 4), long(0, (3, 5), (11, 5)));
        // The operands' end comes before the limit.
        let text = b"ABCDEFGHabcdefgh";
        assert_eq!(limited(text, 4, 4), long(2, (4, 0), (12, 0)));
    }

    #[test]
    fn a_failed_access_of_a_substring_comparison_tells_how_far_it_came() {
        let stopped = |bytes: &[u8], fence, first: u64, second: u64| {
            let mut s = Bytes::new(bytes);
            s.fence = fence;
            compare_until_substring_equal(
                &mut s,
                operand(0, first),
                operand(8, second),
                3,
                0x40,
                u64::MAX,
                Bits24,
            )
        };
        let stop = |fault, compared, first: (u64, u64), second: (u64, u64)| {
            Err(SubstringStop {
                fault,
                compared,
                first: operand(first.0, first.1),
                second: operand(second.0, second.1),
            })
        };
        // The second operand cannot be accessed from its fifth byte on:
        // four unequal bytes were compared.
        let text = b"ABCDEFGHabcdefgh";
        assert_eq!(stopped(text, 12, 8, 8), stop(12, 4, (4, 4), (12, 4)));
        // Two equal bytes before it: they are not among the unequal
        // ones, so the comparison resumes at them.
        let text = b"ABCDEFGHabCDefgh";
        assert_eq!(stopped(text, 12, 8, 8), stop(12, 4, (2, 6), (10, 6)));
        // The first byte of the first operand: nothing was compared.
        assert_eq!(stopped(text, 0, 8, 8), stop(0, 0, (0, 8), (8, 8)));
        // The shorter operand has ended and is not accessed any more:
        // the longer runs on to the fence.
        let text = b"AB......abcdefgh";
        assert_eq!(stopped(text, 14, 2, 8), stop(14, 6, (2, 0), (14, 2)));
    }

    #[test]
    fn a_checksum_adds_elements_with_an_end_around_carry() {
        assert_eq!(checksum_add(0, 0), 0);
        assert_eq!(checksum_add(0xFFFF_FFFF, 1), 1);
        assert_eq!(checksum_add(0xFFFF_FFFF, 0xFFFF_FFFF), 0xFFFF_FFFF);
        assert_eq!(checksum_add(0x8000_0000, 0x8000_0000), 1);
        assert_eq!(checksum_add(0x1234_5678, 0x1111_1111), 0x2345_6789);
        let cksm = |s: &mut Bytes, sum, o: (u64, u64), limit| {
            checksum(s, sum, operand(o.0, o.1), limit, Bits24).map(|e| (e.cc, e.sum, e.operand))
        };
        let mut s = Bytes::new(&[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 2, 0x12, 0x34, 0x56]);
        // FFFFFFFF + 00000002 carries around.
        assert_eq!(cksm(&mut s, 0, (0, 8), 99), Ok((0, 2, operand(8, 0))));
        // The first operand's bits take part.
        assert_eq!(cksm(&mut s, 5, (4, 4), 99), Ok((0, 7, operand(8, 0))));
        // A last element of fewer than four bytes gets zeros on its
        // right, in an execution of its own.
        assert_eq!(cksm(&mut s, 0, (4, 7), 99), Ok((3, 2, operand(8, 3))));
        assert_eq!(
            cksm(&mut s, 2, (8, 3), 99),
            Ok((0, 0x1234_5602, operand(11, 0)))
        );
        assert_eq!(
            cksm(&mut s, 0, (8, 1), 99),
            Ok((0, 0x1200_0000, operand(9, 0)))
        );
        assert_eq!(
            cksm(&mut s, 0, (8, 2), 0),
            Ok((0, 0x1234_0000, operand(10, 0)))
        );
        // Length zero: nothing is added or accessed.
        assert_eq!(cksm(&mut s, 9, (99, 0), 99), Ok((0, 9, operand(99, 0))));
        // The limit counts bytes of whole elements, and is at least one
        // element.
        assert_eq!(
            cksm(&mut s, 0, (0, 8), 4),
            Ok((3, 0xFFFF_FFFF, operand(4, 4)))
        );
        assert_eq!(
            cksm(&mut s, 0, (0, 8), 7),
            Ok((3, 0xFFFF_FFFF, operand(4, 4)))
        );
        assert_eq!(
            cksm(&mut s, 0, (0, 8), 0),
            Ok((3, 0xFFFF_FFFF, operand(4, 4)))
        );
        assert_eq!(cksm(&mut s, 0, (0, 8), 8), Ok((0, 2, operand(8, 0))));
        assert_eq!(cksm(&mut s, 0, (8, 4), 99), Err(11));
        // The manual's use of it: a sum of 16 bits from the sum of 32
        // (programming note 2: the halves added, and the carry again).
        let mut s = Bytes::new(&[0xAB, 0xCD, 0xEF, 0x01, 0xFF, 0xFF, 0x00, 0x02]);
        let (_, sum, _) = cksm(&mut s, 0, (0, 8), 99).unwrap();
        assert_eq!(sum, 0xABCC_EF04);
        let folded = (sum >> 16) + (sum & 0xFFFF);
        assert_eq!((folded >> 16) + (folded & 0xFFFF), 0x9AD1);
    }

    #[test]
    fn bytes_are_translated_up_to_the_test_byte() {
        let mut table = [0u8; 256];
        for (i, t) in table.iter_mut().enumerate() {
            *t = (i as u8).to_ascii_uppercase();
        }
        let tre = |s: &mut Bytes, o: (u64, u64), test, limit| {
            translate_extended(s, operand(o.0, o.1), &table, test, limit, Bits24)
                .map(|e| (e.cc, e.operand))
        };
        let mut s = Bytes::new(b"hello, world.");
        assert_eq!(tre(&mut s, (0, 13), b'.', 99), Ok((1, operand(12, 1))));
        assert_eq!(&s.bytes, b"HELLO, WORLD.");
        // Exhausted.
        let mut s = Bytes::new(b"abc");
        assert_eq!(tre(&mut s, (0, 3), b'.', 99), Ok((0, operand(3, 0))));
        assert_eq!(&s.bytes, b"ABC");
        // The test byte is compared before the translation, so a byte
        // that only becomes the test byte does not stop it; the test
        // byte first stops at once.
        let mut s = Bytes::new(b"aAb");
        assert_eq!(tre(&mut s, (0, 3), b'A', 99), Ok((1, operand(1, 2))));
        assert_eq!(&s.bytes, b"AAb");
        assert_eq!(tre(&mut s, (0, 3), b'A', 99), Ok((1, operand(0, 3))));
        // The limit; with it at the end of the operand, the end; length
        // zero accesses nothing.
        let mut s = Bytes::new(b"abcd");
        assert_eq!(tre(&mut s, (0, 4), b'.', 3), Ok((3, operand(3, 1))));
        assert_eq!(tre(&mut s, (3, 1), b'.', 1), Ok((0, operand(4, 0))));
        assert_eq!(&s.bytes, b"ABCD");
        assert_eq!(tre(&mut s, (99, 0), b'.', 99), Ok((0, operand(99, 0))));
        assert_eq!(tre(&mut s, (3, 2), b'.', 99), Err(4));
    }

    fn cuutf(src: &[u8], room: u64, limit: u64) -> (u8, Vec<u8>, u64) {
        let mut bytes = src.to_vec();
        bytes.extend_from_slice(&[0xEE; 16]);
        let mut s = Bytes::new(&bytes);
        let n = src.len() as u64;
        let e = convert_unicode_to_utf8(&mut s, operand(n, room), operand(0, n), limit, Bits24)
            .unwrap();
        let stored = (e.first.address - n) as usize;
        assert_eq!(e.first.length, room - stored as u64);
        assert_eq!(e.other.address + e.other.length, n);
        let out = s.bytes[src.len()..src.len() + stored].to_vec();
        assert!(s.bytes[src.len() + stored..].iter().all(|&b| b == 0xEE));
        (e.cc, out, e.other.length)
    }

    #[test]
    fn unicode_is_converted_to_utf8() {
        // One, two and three bytes, at the limits of each.
        assert_eq!(cuutf(&[0x00, 0x41], 16, 99), (0, vec![0x41], 0));
        assert_eq!(
            cuutf(&[0x00, 0x00, 0x00, 0x7F], 16, 99),
            (0, vec![0x00, 0x7F], 0)
        );
        assert_eq!(cuutf(&[0x00, 0x80], 16, 99), (0, vec![0xC2, 0x80], 0));
        assert_eq!(cuutf(&[0x07, 0xFF], 16, 99), (0, vec![0xDF, 0xBF], 0));
        assert_eq!(cuutf(&[0x08, 0x00], 16, 99), (0, vec![0xE0, 0xA0, 0x80], 0));
        assert_eq!(cuutf(&[0xD7, 0xFF], 16, 99), (0, vec![0xED, 0x9F, 0xBF], 0));
        assert_eq!(cuutf(&[0xFF, 0xFF], 16, 99), (0, vec![0xEF, 0xBF, 0xBF], 0));
        assert_eq!(cuutf(&[0x20, 0xAC], 16, 99), (0, vec![0xE2, 0x82, 0xAC], 0));
        // A low surrogate alone is a character of three bytes.
        assert_eq!(cuutf(&[0xDC, 0x00], 16, 99), (0, vec![0xED, 0xB0, 0x80], 0));
        // A surrogate pair: U+10000, U+1F600, U+10FFFF.
        assert_eq!(
            cuutf(&[0xD8, 0x00, 0xDC, 0x00], 16, 99),
            (0, vec![0xF0, 0x90, 0x80, 0x80], 0)
        );
        assert_eq!(
            cuutf(&[0xD8, 0x3D, 0xDE, 0x00], 16, 99),
            (0, vec![0xF0, 0x9F, 0x98, 0x80], 0)
        );
        assert_eq!(
            cuutf(&[0xDB, 0xFF, 0xDF, 0xFF], 16, 99),
            (0, vec![0xF4, 0x8F, 0xBF, 0xBF], 0)
        );
        // The second half's first six bits are ignored.
        assert_eq!(
            cuutf(&[0xD8, 0x00, 0x00, 0x41], 16, 99),
            (0, vec![0xF0, 0x90, 0x81, 0x81], 0)
        );
        // The second operand without a whole character left: an odd
        // byte, half a pair.
        assert_eq!(cuutf(&[0x00, 0x41, 0x00], 16, 99), (0, vec![0x41], 1));
        assert_eq!(cuutf(&[0x00, 0x41, 0xD8, 0x00], 16, 99), (0, vec![0x41], 2));
        assert_eq!(
            cuutf(&[0x00, 0x41, 0xD8, 0x00, 0xDC], 16, 99),
            (0, vec![0x41], 3)
        );
        assert_eq!(cuutf(&[], 16, 99), (0, vec![], 0));
        // The first operand without room for the next character.
        assert_eq!(cuutf(&[0x00, 0x41, 0x00, 0x42], 1, 99), (1, vec![0x41], 2));
        assert_eq!(cuutf(&[0x00, 0x41, 0x20, 0xAC], 3, 99), (1, vec![0x41], 2));
        assert_eq!(cuutf(&[0xD8, 0x00, 0xDC, 0x00], 3, 99), (1, vec![], 4));
        assert_eq!(cuutf(&[0x00, 0x41], 0, 99), (1, vec![], 2));
        // Both exhausted: condition code 0.
        assert_eq!(cuutf(&[0x00, 0x41], 1, 99), (0, vec![0x41], 0));
        assert_eq!(cuutf(&[0x00, 0x41, 0x00], 1, 99), (0, vec![0x41], 1));
        // The limit counts characters.
        assert_eq!(cuutf(&[0x00, 0x41, 0x00, 0x42], 16, 1), (3, vec![0x41], 2));
        assert_eq!(
            cuutf(&[0xD8, 0x00, 0xDC, 0x00, 0x00, 0x42], 16, 1),
            (3, vec![0xF0, 0x90, 0x80, 0x80], 2)
        );
    }

    fn cutfu(src: &[u8], room: u64, limit: u64) -> (u8, Vec<u8>, u64) {
        let mut bytes = src.to_vec();
        bytes.extend_from_slice(&[0xEE; 16]);
        let mut s = Bytes::new(&bytes);
        let n = src.len() as u64;
        let e = convert_utf8_to_unicode(&mut s, operand(n, room), operand(0, n), limit, Bits24)
            .unwrap();
        let stored = (e.first.address - n) as usize;
        assert_eq!(e.first.length, room - stored as u64);
        assert_eq!(e.other.address + e.other.length, n);
        let out = s.bytes[src.len()..src.len() + stored].to_vec();
        assert!(s.bytes[src.len() + stored..].iter().all(|&b| b == 0xEE));
        (e.cc, out, e.other.length)
    }

    #[test]
    fn utf8_is_converted_to_unicode() {
        assert_eq!(cutfu(&[0x41, 0x7F], 16, 99), (0, vec![0, 0x41, 0, 0x7F], 0));
        assert_eq!(cutfu(&[0xC2, 0x80], 16, 99), (0, vec![0x00, 0x80], 0));
        assert_eq!(cutfu(&[0xDF, 0xBF], 16, 99), (0, vec![0x07, 0xFF], 0));
        assert_eq!(cutfu(&[0xE2, 0x82, 0xAC], 16, 99), (0, vec![0x20, 0xAC], 0));
        assert_eq!(cutfu(&[0xEF, 0xBF, 0xBF], 16, 99), (0, vec![0xFF, 0xFF], 0));
        // Four bytes give a surrogate pair: U+10000, U+1F600, U+10FFFF.
        assert_eq!(
            cutfu(&[0xF0, 0x90, 0x80, 0x80], 16, 99),
            (0, vec![0xD8, 0x00, 0xDC, 0x00], 0)
        );
        assert_eq!(
            cutfu(&[0xF0, 0x9F, 0x98, 0x80], 16, 99),
            (0, vec![0xD8, 0x3D, 0xDE, 0x00], 0)
        );
        assert_eq!(
            cutfu(&[0xF4, 0x8F, 0xBF, 0xBF], 16, 99),
            (0, vec![0xDB, 0xFF, 0xDF, 0xFF], 0)
        );
        // Nothing is checked beyond the first byte: the first two bits
        // of the later bytes are ignored, C0 and C1 are taken, three
        // bytes may give a surrogate, and uvwxy of zero wraps to 1111.
        assert_eq!(cutfu(&[0xC2, 0x00], 16, 99), (0, vec![0x00, 0x80], 0));
        assert_eq!(cutfu(&[0xC0, 0x81], 16, 99), (0, vec![0x00, 0x01], 0));
        assert_eq!(cutfu(&[0xED, 0xA0, 0x80], 16, 99), (0, vec![0xD8, 0x00], 0));
        assert_eq!(
            cutfu(&[0xF0, 0x80, 0x80, 0x80], 16, 99),
            (0, vec![0xDB, 0xC0, 0xDC, 0x00], 0)
        );
        assert_eq!(
            cutfu(&[0xF7, 0xBF, 0xFF, 0x3F], 16, 99),
            (0, vec![0xDB, 0xBF, 0xDF, 0xFF], 0)
        );
        // An invalid first byte: condition code 2, the second operand
        // left at it.
        for lead in [0x80, 0xBF, 0xF8, 0xFF] {
            assert_eq!(cutfu(&[0x41, lead, 0x42], 16, 99), (2, vec![0, 0x41], 2));
        }
        // The second operand without the whole character.
        assert_eq!(cutfu(&[0x41, 0xC2], 16, 99), (0, vec![0, 0x41], 1));
        assert_eq!(cutfu(&[0xE2, 0x82], 16, 99), (0, vec![], 2));
        assert_eq!(cutfu(&[0xF0, 0x90, 0x80], 16, 99), (0, vec![], 3));
        assert_eq!(cutfu(&[], 16, 99), (0, vec![], 0));
        // The first operand without room: two bytes, or four for a pair.
        assert_eq!(cutfu(&[0x41, 0x42], 3, 99), (1, vec![0, 0x41], 1));
        assert_eq!(cutfu(&[0xF0, 0x90, 0x80, 0x80], 3, 99), (1, vec![], 4));
        assert_eq!(cutfu(&[0x41], 0, 99), (1, vec![], 1));
        // Both exhausted: condition code 0. An invalid byte before the
        // room is looked at: condition code 2.
        assert_eq!(cutfu(&[0x41], 2, 99), (0, vec![0, 0x41], 0));
        assert_eq!(cutfu(&[0x80], 0, 99), (2, vec![], 1));
        // The limit counts characters.
        assert_eq!(cutfu(&[0x41, 0x42], 16, 1), (3, vec![0, 0x41], 1));
        // A character is stored whole or not at all.
        let mut s = Bytes::new(&[0x41, 0xF0, 0x9F, 0x98, 0x80, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE]);
        s.fence = 9;
        assert_eq!(
            convert_utf8_to_unicode(&mut s, operand(5, 8), operand(0, 5), 99, Bits24),
            Err(9)
        );
        assert_eq!(&s.bytes[5..], [0x00, 0x41, 0xEE, 0xEE, 0xEE]);
        let mut s = Bytes::new(&[0x20, 0xAC, 0xEE, 0xEE, 0xEE]);
        s.fence = 4;
        assert_eq!(
            convert_unicode_to_utf8(&mut s, operand(2, 3), operand(0, 2), 99, Bits24),
            Err(4)
        );
        assert_eq!(&s.bytes[2..], [0xEE, 0xEE, 0xEE]);
    }
}
