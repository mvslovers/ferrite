//! The meaning of the instructions of z/Architecture's
//! extended-translation facility 3 and of its parsing-enhancement
//! facility (D101): the four conversions between UTF-8, UTF-16 and
//! UTF-32, SEARCH STRING UNICODE, TRANSLATE AND TEST REVERSE, and
//! TRANSLATE AND TEST EXTENDED with its reverse form.
//!
//! No CPU type, as in [`crate::strings`], whose storage and operands
//! these functions use: the CPU of a family decodes the instruction,
//! checks what it specifies, and places the results in its registers.
//! How much one execution processes before it ends with condition code
//! 3 is the CPU's to determine: the functions take it as `limit`. An
//! access that fails ends a function with the family's fault, and what
//! a conversion has stored by then stays stored.
//!
//! The conversions are those of a model without the ETF3-enhancement
//! facility: the M3 field is ignored, and only what the facility itself
//! calls invalid is (SA22-7832-12, pp. 7-232 and 7-248: "the M3 field is
//! ignored"). Of the two behaviours that the manual offers for a low
//! surrogate alone, X'DC00' to X'DFFF', they have the first: it is
//! converted as any other character ("on some models", in each of the
//! three definitions that have one).
//!
//! Source: SA22-7832-12 (z/Architecture Principles of Operation),
//! chapter 7: CU24 pp. 7-230 to 7-233, CU42 pp. 7-237 to 7-240, CU41
//! pp. 7-240 to 7-243, CU14 pp. 7-247 to 7-251, SRSTU pp. 7-374 and
//! 7-375, TRTE and TRTRE pp. 7-410 to 7-414, TRTR p. 7-415.

use crate::general::AddressingMode;
use crate::strings::{LongEnd, Operand, Storage, StringEnd, append, fetch_two, front, next, skip};

/// Which of the four conversions of extended-translation facility 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    /// CONVERT UTF-16 TO UTF-32 (CU24).
    Utf16ToUtf32,
    /// CONVERT UTF-32 TO UTF-16 (CU42).
    Utf32ToUtf16,
    /// CONVERT UTF-32 TO UTF-8 (CU41).
    Utf32ToUtf8,
    /// CONVERT UTF-8 TO UTF-32 (CU14).
    Utf8ToUtf32,
}

/// What a look at the second operand's next character gives: the
/// condition code that ends the instruction before it, or the
/// character's bytes for the first operand, their number, and the bytes
/// of the second operand that it takes.
type Character = Result<([u8; 4], usize, usize), u8>;

/// A UTF-32 character that no conversion takes: a high surrogate, or a
/// value beyond X'10FFFF' ("the character is invalid, and condition
/// code 2 is set", pp. 7-238 and 7-241).
const fn invalid_utf32(c: u32) -> bool {
    matches!(c, 0xD800..=0xDBFF) || c > 0x10_FFFF
}

impl Conversion {
    /// The second operand's next character. The second operand is
    /// looked at before the first operand's room: "condition code 1 is
    /// set, except that condition code 0 is set if the second-operand
    /// location also is exhausted", and "when the conditions for setting
    /// condition codes 1 and 2 are both met, condition code 2 is set".
    fn character<S: Storage>(
        self,
        s: &mut S,
        room: u64,
        b: Operand,
        mode: AddressingMode,
    ) -> Result<Character, S::Fault> {
        Ok(match self {
            // A character of two bytes is zero-extended; a surrogate
            // pair 110110ab cdefghij, 110111kl mnopqrst is
            // 000uvwxy efghijkl mnopqrst with uvwxy = abcd + 1. The
            // first six bits of the pair's second character are
            // ignored. The second operand is exhausted when it has not
            // two bytes left, or not four when the first two are a high
            // surrogate.
            Self::Utf16ToUtf32 => {
                if b.length < 2 {
                    return Ok(Err(0));
                }
                // With four bytes left the second operand is not
                // exhausted, whatever they are.
                if room < 4 && b.length >= 4 {
                    return Ok(Err(1));
                }
                let unit = u32::from(u16::from_be_bytes(front(s, b, mode)?));
                let pair = matches!(unit, 0xD800..=0xDBFF);
                if pair && b.length < 4 {
                    return Ok(Err(0));
                }
                if room < 4 {
                    return Ok(Err(1));
                }
                if pair {
                    let four: [u8; 4] = front(s, b, mode)?;
                    let low = u32::from(u16::from_be_bytes([four[2], four[3]]));
                    let uvwxy = ((unit >> 6) & 0xF) + 1;
                    let value = (uvwxy << 16) | ((unit & 0x3F) << 10) | (low & 0x3FF);
                    Ok((value.to_be_bytes(), 4, 4))
                } else {
                    Ok((unit.to_be_bytes(), 4, 2))
                }
            }
            // A character up to X'FFFF' is its low two bytes; one from
            // X'10000' to X'10FFFF', 000uvwxy efghijkl mnopqrst, is the
            // surrogate pair 110110ab cdefghij, 110111kl mnopqrst with
            // zabcd = uvwxy - 1.
            Self::Utf32ToUtf16 => {
                if b.length < 4 {
                    return Ok(Err(0));
                }
                let c = u32::from_be_bytes(front(s, b, mode)?);
                if invalid_utf32(c) {
                    return Ok(Err(2));
                }
                let (bytes, n) = if c < 0x1_0000 {
                    ([(c >> 8) as u8, c as u8, 0, 0], 2)
                } else {
                    let abcd = ((c >> 16) - 1) & 0xF;
                    let high = (0xD800 | (abcd << 6) | ((c >> 10) & 0x3F)) as u16;
                    let low = (0xDC00 | (c & 0x3FF)) as u16;
                    let ([h0, h1], [l0, l1]) = (high.to_be_bytes(), low.to_be_bytes());
                    ([h0, h1, l0, l1], 4)
                };
                if room < n as u64 {
                    return Ok(Err(1));
                }
                Ok((bytes, n, 4))
            }
            // One byte up to X'7F', two up to X'7FF', three up to
            // X'FFFF', four up to X'10FFFF': the character's bits in
            // order, six to each byte after the first.
            Self::Utf32ToUtf8 => {
                if b.length < 4 {
                    return Ok(Err(0));
                }
                let c = u32::from_be_bytes(front(s, b, mode)?);
                if invalid_utf32(c) {
                    return Ok(Err(2));
                }
                let six = |shift: u32| 0x80 | ((c >> shift) & 0x3F) as u8;
                let (bytes, n) = match c {
                    0..=0x7F => ([c as u8, 0, 0, 0], 1),
                    0x80..=0x7FF => ([0xC0 | (c >> 6) as u8, six(0), 0, 0], 2),
                    0x800..=0xFFFF => ([0xE0 | (c >> 12) as u8, six(6), six(0), 0], 3),
                    _ => ([0xF0 | (c >> 18) as u8, six(12), six(6), six(0)], 4),
                };
                if room < n as u64 {
                    return Ok(Err(1));
                }
                Ok((bytes, n, 4))
            }
            // The first byte tells the character's bytes: one up to
            // X'7F', two from X'C0', three from X'E0', four from X'F0'
            // to X'F7'; any other first byte is invalid. Of the bytes
            // after the first only the low six bits are used ("the
            // first two bits ... are ignored"), and nothing else is
            // checked, so a first byte of X'F5' to X'F7' gives a value
            // beyond X'10FFFF'. The second operand is exhausted when it
            // has not the bytes that its next first byte asks for.
            Self::Utf8ToUtf32 => {
                if b.length == 0 {
                    return Ok(Err(0));
                }
                let [lead]: [u8; 1] = front(s, b, mode)?;
                let n = match lead {
                    0x00..=0x7F => 1,
                    0xC0..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    0xF0..=0xF7 => 4,
                    _ => return Ok(Err(2)),
                };
                if b.length < n as u64 {
                    return Ok(Err(0));
                }
                if room < 4 {
                    return Ok(Err(1));
                }
                let mut c = [lead, 0, 0, 0];
                let mut at = b;
                for byte in c.iter_mut().take(n).skip(1) {
                    at.step(mode);
                    *byte = s.fetch(at.address)?;
                }
                let six = |x: u8| u32::from(x & 0x3F);
                let value = match n {
                    1 => u32::from(lead),
                    2 => (u32::from(lead & 0x1F) << 6) | six(c[1]),
                    3 => (u32::from(lead & 0x0F) << 12) | (six(c[1]) << 6) | six(c[2]),
                    _ => {
                        (u32::from(lead & 0x07) << 18)
                            | (six(c[1]) << 12)
                            | (six(c[2]) << 6)
                            | six(c[3])
                    }
                };
                Ok((value.to_be_bytes(), 4, n))
            }
        })
    }
}

/// CONVERT UTF-16 TO UTF-32, UTF-32 TO UTF-16, UTF-32 TO UTF-8 and
/// UTF-8 TO UTF-32: the characters of the second operand are converted
/// and placed at the first, until the second operand has no whole
/// character left (condition code 0), the first has no room for the
/// next one (1), the next one is invalid (2, the second operand left at
/// it), or at least `limit` bytes of the second operand are processed
/// (3, also when the second operand ends with them). A character is
/// fetched whole before it is stored.
pub fn convert_utf<S: Storage>(
    s: &mut S,
    kind: Conversion,
    first: Operand,
    second: Operand,
    limit: u64,
    mode: AddressingMode,
) -> Result<LongEnd, S::Fault> {
    let (mut a, mut b) = (first.in_mode(mode), second.in_mode(mode));
    let all = b.length;
    loop {
        let cc = if all - b.length >= limit {
            3
        } else {
            match kind.character(s, a.length, b, mode)? {
                Ok((bytes, n, taken)) => {
                    append(s, &mut a, &bytes[..n], mode)?;
                    skip(&mut b, taken, mode);
                    continue;
                }
                Err(cc) => cc,
            }
        };
        return Ok(LongEnd {
            cc,
            first: a,
            other: b,
        });
    }
}

/// SEARCH STRING UNICODE: the second operand, which begins at `start`,
/// is searched for a character of two bytes, in steps of two bytes,
/// until `limit` characters are examined. `end` is what the first
/// operand's register has: the address of the first character after the
/// operand when it is even or odd as `start` is, and one less than that
/// address when not. Condition code 1: the character is found, and the
/// first operand's register gets its address; 2: `end` is `start`, and
/// nothing is examined, or the next character's address is that of the
/// first character after the operand; 3: the limit is reached, and the
/// second operand's register gets the address of the next character.
///
/// Where both apply the condition code is 2: "condition code 3 is set,
/// except that condition code 2 is set if the conditions for setting it
/// also apply" (p. 7-375). SEARCH STRING's text is another: there "it is
/// unpredictable whether condition code 2 or 3 is set" (p. 7-373), and
/// [`crate::strings::search_string`] sets 3. The first character is
/// examined whenever `end` is not `start` ("excluding the first two-byte
/// character"), so with `end` one less than `start` the operand is all
/// of storage.
pub fn search_string_unicode<S: Storage>(
    s: &mut S,
    end: u64,
    start: u64,
    character: u16,
    limit: u64,
    mode: AddressingMode,
) -> Result<StringEnd, S::Fault> {
    let (end, mut a) = (end & mode.mask(), start & mode.mask());
    let ends = |cc, first, second| Ok(StringEnd { cc, first, second });
    if a == end {
        return ends(2, None, None);
    }
    let after = if (end ^ a) & 1 == 0 {
        end
    } else {
        next(end, mode)
    };
    for _ in 0..limit {
        if u16::from_be_bytes(fetch_two(s, a, mode)?) == character {
            return ends(1, Some(a), None);
        }
        a = next(next(a, mode), mode);
        if a == after {
            return ends(2, None, None);
        }
    }
    ends(3, None, Some(a))
}

/// What TRANSLATE AND TEST REVERSE ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestEnd {
    /// The condition code.
    pub cc: u8,
    /// The address of the argument byte that selected a function byte
    /// that is not zero, and that function byte.
    pub found: Option<(u64, u8)>,
}

/// TRANSLATE AND TEST REVERSE: the `length` bytes of the first operand,
/// whose rightmost byte is at `first`, select function bytes from the
/// table at `table`, from right to left, until one is not zero.
/// Condition code 0: all were zero; 1: one was not, and argument bytes
/// remain; 2: the leftmost byte's was not. The function byte's address
/// is the table's plus the argument, by address arithmetic (p. 7-415).
pub fn translate_and_test_reverse<S: Storage>(
    s: &mut S,
    first: u64,
    length: u64,
    table: u64,
    mode: AddressingMode,
) -> Result<TestEnd, S::Fault> {
    let mut a = first & mode.mask();
    for i in 0..length {
        let argument = s.fetch(a)?;
        let function = s.fetch(table.wrapping_add(u64::from(argument)) & mode.mask())?;
        if function != 0 {
            return Ok(TestEnd {
                cc: if i + 1 == length { 2 } else { 1 },
                found: Some((a, function)),
            });
        }
        a = a.wrapping_sub(1) & mode.mask();
    }
    Ok(TestEnd { cc: 0, found: None })
}

/// The form of TRANSLATE AND TEST EXTENDED and its reverse: the bits of
/// the M3 field, and the direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parsing {
    /// The A bit: the argument characters have two bytes, not one.
    pub two_byte_arguments: bool,
    /// The F bit: the function codes have two bytes, not one.
    pub two_byte_codes: bool,
    /// The L bit: an argument character above 255 has the function code
    /// zero and does not select one. Ignored without the A bit.
    pub limit_arguments: bool,
    /// TRANSLATE AND TEST REVERSE EXTENDED: from right to left.
    pub reverse: bool,
}

impl Parsing {
    /// The bytes of an argument character.
    pub const fn argument_bytes(self) -> u64 {
        if self.two_byte_arguments { 2 } else { 1 }
    }

    /// The bytes of a function code.
    pub const fn code_bytes(self) -> u64 {
        if self.two_byte_codes { 2 } else { 1 }
    }

    /// Whether an argument character above 255 selects no function
    /// code.
    pub const fn limited(self) -> bool {
        self.two_byte_arguments && self.limit_arguments
    }

    /// The bytes of the function-code table (Figure 7-366): a code for
    /// each argument that selects one.
    pub const fn table_bytes(self) -> u64 {
        let arguments = if self.two_byte_arguments && !self.limit_arguments {
            0x1_0000
        } else {
            0x100
        };
        arguments * self.code_bytes()
    }
}

/// What TRANSLATE AND TEST EXTENDED and its reverse end with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsingEnd {
    /// The condition code.
    pub cc: u8,
    /// What is left of the first operand: the address of the next
    /// argument character, for condition code 1 the one that selected
    /// the function code, and the bytes not processed.
    pub operand: Operand,
    /// The function code that is not zero, for condition code 1; zero
    /// otherwise.
    pub code: u16,
}

/// TRANSLATE AND TEST EXTENDED and TRANSLATE AND TEST REVERSE EXTENDED:
/// the argument characters of the first operand select function codes
/// from the table at `table`, from the character at the operand's
/// address on, to the right or to the left, until a function code is
/// not zero, the operand is exhausted, or `limit` characters are
/// processed. Condition code 0: exhausted, the operand's address past
/// its last character; 1: a function code is not zero, and the operand
/// is left at its argument character; 3: the limit is reached before
/// the operand ends. The function code's address is the table's plus
/// the argument character, twice that for codes of two bytes, by
/// address arithmetic. The length is a whole number of argument
/// characters (pp. 7-410 to 7-414).
pub fn translate_and_test_extended<S: Storage>(
    s: &mut S,
    kind: Parsing,
    operand: Operand,
    table: u64,
    limit: u64,
    mode: AddressingMode,
) -> Result<ParsingEnd, S::Fault> {
    let mut o = operand.in_mode(mode);
    let size = kind.argument_bytes();
    let mut count = 0;
    let ends = |cc, operand, code| Ok(ParsingEnd { cc, operand, code });
    loop {
        if o.length < size {
            return ends(0, o, 0);
        }
        if count == limit {
            return ends(3, o, 0);
        }
        let argument = if kind.two_byte_arguments {
            u16::from_be_bytes(fetch_two(s, o.address, mode)?)
        } else {
            u16::from(s.fetch(o.address)?)
        };
        let code = if kind.limited() && argument > 255 {
            0
        } else {
            let entry = table.wrapping_add(u64::from(argument) * kind.code_bytes()) & mode.mask();
            if kind.two_byte_codes {
                u16::from_be_bytes(fetch_two(s, entry, mode)?)
            } else {
                u16::from(s.fetch(entry)?)
            }
        };
        if code != 0 {
            return ends(1, o, code);
        }
        o.address = if kind.reverse {
            o.address.wrapping_sub(size)
        } else {
            o.address.wrapping_add(size)
        } & mode.mask();
        o.length -= size;
        count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::Conversion::{Utf8ToUtf32, Utf16ToUtf32, Utf32ToUtf8, Utf32ToUtf16};
    use super::*;
    use AddressingMode::Bits24;

    /// Storage of a few bytes from address 0, where an access at or
    /// beyond `fence` fails with the address.
    struct Bytes {
        bytes: Vec<u8>,
        fence: u64,
    }

    impl Storage for Bytes {
        type Fault = u64;

        fn fetch(&mut self, address: u64) -> Result<u8, u64> {
            if address >= self.fence {
                return Err(address);
            }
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

    /// The second operand at X'100', the first at 0 with `room` bytes of
    /// X'EE': the condition code, the bytes placed, and the bytes of the
    /// second operand that are left.
    fn convert(kind: Conversion, source: &[u8], room: u64) -> (u8, Vec<u8>, u64) {
        convert_to(kind, source, room, u64::MAX)
    }

    fn convert_to(kind: Conversion, source: &[u8], room: u64, limit: u64) -> (u8, Vec<u8>, u64) {
        let mut bytes = vec![0xEE; 0x100];
        bytes.extend_from_slice(source);
        let mut s = Bytes {
            fence: bytes.len() as u64,
            bytes,
        };
        let first = Operand {
            address: 0,
            length: room,
        };
        let second = Operand {
            address: 0x100,
            length: source.len() as u64,
        };
        let e = convert_utf(&mut s, kind, first, second, limit, Bits24).unwrap();
        let placed = (room - e.first.length) as usize;
        assert_eq!(e.first.address, placed as u64);
        assert_eq!(
            e.other.address + e.other.length,
            0x100 + source.len() as u64
        );
        assert!(s.bytes[placed..0x100].iter().all(|b| *b == 0xEE));
        (e.cc, s.bytes[..placed].to_vec(), e.other.length)
    }

    fn words(w: &[u32]) -> Vec<u8> {
        w.iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    fn halves(h: &[u16]) -> Vec<u8> {
        h.iter().flat_map(|h| h.to_be_bytes()).collect()
    }

    #[test]
    fn utf16_becomes_utf32() {
        let cu24 = |source: &[u16], room| convert(Utf16ToUtf32, &halves(source), room);
        assert_eq!(
            cu24(&[0x0041, 0xD7FF, 0xE000, 0xFFFF], 64),
            (0, words(&[0x41, 0xD7FF, 0xE000, 0xFFFF]), 0)
        );
        // A surrogate pair: uvwxy = abcd + 1.
        assert_eq!(
            cu24(&[0xD800, 0xDC00, 0xDBFF, 0xDFFF], 64),
            (0, words(&[0x1_0000, 0x10_FFFF]), 0)
        );
        assert_eq!(cu24(&[0xD83D, 0xDE00], 64), (0, words(&[0x1_F600]), 0));
        assert_eq!(cu24(&[0xD912, 0xDD34], 64), (0, words(&[0x5_4934]), 0));
        // The first six bits of the pair's second character are ignored.
        assert_eq!(
            cu24(&[0xD800, 0x0041, 0x0042], 64),
            (0, words(&[0x1_0041, 0x42]), 0)
        );
        assert_eq!(cu24(&[0xDBC1, 0xE345], 64), (0, words(&[0x10_0745]), 0));
        // A low surrogate alone is a character as any other.
        assert_eq!(
            cu24(&[0x0041, 0xDC00, 0xDFFF], 64),
            (0, words(&[0x41, 0xDC00, 0xDFFF]), 0)
        );
        // The second operand is exhausted with half a pair, or one byte.
        assert_eq!(cu24(&[0x0041, 0xD800], 64), (0, words(&[0x41]), 2));
        assert_eq!(
            convert(Utf16ToUtf32, &[0x00, 0x41, 0x00], 64),
            (0, words(&[0x41]), 1)
        );
        assert_eq!(convert(Utf16ToUtf32, &[0xD8, 0x00, 0xDC], 64).0, 0);
        // The first operand is full: with room for less than a character.
        assert_eq!(cu24(&[0x0041, 0x0042], 7), (1, words(&[0x41]), 2));
        assert_eq!(cu24(&[0x0041, 0x0042], 3), (1, vec![], 4));
        assert_eq!(cu24(&[0xD800, 0xDC00], 3), (1, vec![], 4));
        // Full, and the second operand exhausted too: 0.
        assert_eq!(cu24(&[0xD800], 3), (0, vec![], 2));
        assert_eq!(cu24(&[0xD800], 0), (0, vec![], 2));
        assert_eq!(cu24(&[0x0041], 0), (1, vec![], 2));
        assert_eq!(convert(Utf16ToUtf32, &[0x00], 0), (0, vec![], 1));
    }

    #[test]
    fn a_full_first_operand_ends_utf16_without_a_look_at_four_bytes_left() {
        // Four bytes are left: whatever they are, the second operand is
        // not exhausted, and they are not fetched.
        let mut s = Bytes {
            bytes: vec![0; 8],
            fence: 0,
        };
        let first = Operand {
            address: 0,
            length: 3,
        };
        let second = Operand {
            address: 4,
            length: 4,
        };
        let e = convert_utf(&mut s, Utf16ToUtf32, first, second, u64::MAX, Bits24);
        assert_eq!(e.map(|e| e.cc), Ok(1));
        // Two are left: the character tells whether it is exhausted.
        let second = Operand {
            address: 4,
            length: 2,
        };
        let e = convert_utf(&mut s, Utf16ToUtf32, first, second, u64::MAX, Bits24);
        assert_eq!(e, Err(4));
    }

    #[test]
    fn utf32_becomes_utf16() {
        let cu42 = |source: &[u32], room| convert(Utf32ToUtf16, &words(source), room);
        assert_eq!(
            cu42(&[0x41, 0xD7FF, 0xE000, 0xFFFF], 64),
            (0, halves(&[0x0041, 0xD7FF, 0xE000, 0xFFFF]), 0)
        );
        // zabcd = uvwxy - 1.
        assert_eq!(
            cu42(&[0x1_0000, 0x10_FFFF, 0x2_F123], 64),
            (
                0,
                halves(&[0xD800, 0xDC00, 0xDBFF, 0xDFFF, 0xD87C, 0xDD23]),
                0
            )
        );
        // A low surrogate is converted as it is.
        assert_eq!(
            cu42(&[0xDC00, 0xDFFF], 64),
            (0, halves(&[0xDC00, 0xDFFF]), 0)
        );
        // Invalid: a high surrogate, and what is beyond X'10FFFF'.
        for c in [0xD800, 0xDBFF, 0x11_0000, 0x0100_0041, 0xFFFF_FFFF] {
            assert_eq!(cu42(&[0x41, c, 0x42], 64), (2, halves(&[0x41]), 8), "{c:X}");
        }
        // Three bytes are no character.
        assert_eq!(
            convert(Utf32ToUtf16, &[0, 0, 0, 0x41, 0, 0, 0], 64),
            (0, halves(&[0x41]), 3)
        );
        // Room: two bytes, or four for a pair.
        assert_eq!(cu42(&[0x41, 0x1_0000], 5), (1, halves(&[0x41]), 4));
        assert_eq!(
            cu42(&[0x41, 0x1_0000], 6),
            (0, halves(&[0x41, 0xD800, 0xDC00]), 0)
        );
        assert_eq!(cu42(&[0x41], 1), (1, vec![], 4));
        // Full and invalid: 2. Full and exhausted: 0.
        assert_eq!(cu42(&[0xD800], 0), (2, vec![], 4));
        assert_eq!(cu42(&[0xD800], 1), (2, vec![], 4));
        assert_eq!(convert(Utf32ToUtf16, &[0, 0, 0], 0), (0, vec![], 3));
    }

    #[test]
    fn utf32_becomes_utf8() {
        let cu41 = |source: &[u32], room| convert(Utf32ToUtf8, &words(source), room);
        assert_eq!(
            cu41(&[0x00, 0x7F, 0x80, 0x7FF, 0x800], 64),
            (
                0,
                vec![0x00, 0x7F, 0xC2, 0x80, 0xDF, 0xBF, 0xE0, 0xA0, 0x80],
                0
            )
        );
        assert_eq!(cu41(&[0x100], 64), (0, vec![0xC4, 0x80], 0));
        assert_eq!(cu41(&[0x555], 64), (0, vec![0xD5, 0x95], 0));
        assert_eq!(
            cu41(&[0xD7FF, 0xE000, 0xFFFF], 64),
            (
                0,
                vec![0xED, 0x9F, 0xBF, 0xEE, 0x80, 0x80, 0xEF, 0xBF, 0xBF],
                0
            )
        );
        assert_eq!(
            cu41(&[0x1_0000, 0x10_FFFF, 0x2_F123], 64),
            (
                0,
                vec![
                    0xF0, 0x90, 0x80, 0x80, 0xF4, 0x8F, 0xBF, 0xBF, 0xF0, 0xAF, 0x84, 0xA3
                ],
                0
            )
        );
        // A low surrogate is converted to three bytes.
        assert_eq!(
            cu41(&[0xDC00, 0xDCFF, 0xDFFF], 64),
            (
                0,
                vec![0xED, 0xB0, 0x80, 0xED, 0xB3, 0xBF, 0xED, 0xBF, 0xBF],
                0
            )
        );
        for c in [0xD800, 0xDBFF, 0x11_0000, 0xFFFF_FFFF] {
            assert_eq!(cu41(&[0x41, c, 0x42], 64), (2, vec![0x41], 8), "{c:X}");
        }
        // Room for the character's bytes, no more.
        for (c, n) in [(0x41, 1), (0x80, 2), (0x800, 3), (0x1_0000, 4)] {
            assert_eq!(cu41(&[c], n - 1), (1, vec![], 4), "{c:X}");
            assert_eq!(cu41(&[c], n).0, 0, "{c:X}");
        }
        assert_eq!(cu41(&[0x11_0000], 0), (2, vec![], 4));
        assert_eq!(convert(Utf32ToUtf8, &[0, 0, 0], 0), (0, vec![], 3));
    }

    #[test]
    fn utf8_becomes_utf32() {
        let cu14 = |source: &[u8], room| convert(Utf8ToUtf32, source, room);
        assert_eq!(
            cu14(
                &[0x41, 0xC3, 0xA4, 0xE2, 0x82, 0xAC, 0xF0, 0x9F, 0x98, 0x80],
                64
            ),
            (0, words(&[0x41, 0xE4, 0x20AC, 0x1_F600]), 0)
        );
        // Nothing but the first byte is checked: of the others the low
        // six bits are used.
        assert_eq!(cu14(&[0xC0, 0x80], 64), (0, words(&[0]), 0));
        assert_eq!(cu14(&[0xC1, 0xBF], 64), (0, words(&[0x7F]), 0));
        assert_eq!(cu14(&[0xC2, 0x00], 64), (0, words(&[0x80]), 0));
        assert_eq!(cu14(&[0xDF, 0xBF], 64), (0, words(&[0x7FF]), 0));
        assert_eq!(cu14(&[0xE0, 0x80, 0x80], 64), (0, words(&[0]), 0));
        assert_eq!(cu14(&[0xE1, 0x80, 0x00], 64), (0, words(&[0x1000]), 0));
        assert_eq!(cu14(&[0xED, 0xA0, 0x80], 64), (0, words(&[0xD800]), 0));
        assert_eq!(
            cu14(&[0xF1, 0x80, 0x80, 0x40], 64),
            (0, words(&[0x4_0000]), 0)
        );
        assert_eq!(
            cu14(&[0xF4, 0x90, 0x80, 0x80], 64),
            (0, words(&[0x11_0000]), 0)
        );
        assert_eq!(
            cu14(&[0xF7, 0xBF, 0xBF, 0xBF], 64),
            (0, words(&[0x1F_FFFF]), 0)
        );
        // A first byte that begins no character.
        for lead in [0x80, 0xBF, 0xF8, 0xFF] {
            assert_eq!(
                cu14(&[0x41, lead, 0x42], 64),
                (2, words(&[0x41]), 2),
                "{lead:X}"
            );
        }
        // A character cut off by the operand's end: exhausted.
        assert_eq!(cu14(&[0x41, 0xC3], 64), (0, words(&[0x41]), 1));
        assert_eq!(cu14(&[0x41, 0xE2, 0x82], 64), (0, words(&[0x41]), 2));
        assert_eq!(cu14(&[0x41, 0xF0, 0x9F, 0x98], 64), (0, words(&[0x41]), 3));
        // Room for four bytes.
        assert_eq!(cu14(&[0x41, 0x42], 7), (1, words(&[0x41]), 1));
        assert_eq!(cu14(&[0x41], 3), (1, vec![], 1));
        // Full and invalid: 2. Full and cut off: 0.
        assert_eq!(cu14(&[0x80], 0), (2, vec![], 1));
        assert_eq!(cu14(&[0xE2, 0x82], 3), (0, vec![], 2));
    }

    #[test]
    fn a_conversion_ends_when_the_limit_of_bytes_is_processed() {
        // Three bytes each: past the limit of four with the second.
        let euro = [0xE2, 0x82, 0xAC].repeat(4);
        assert_eq!(
            convert_to(Utf8ToUtf32, &euro, 64, 4),
            (3, words(&[0x20AC, 0x20AC]), 6)
        );
        // Also when the second operand ends with them, or an invalid
        // character follows.
        assert_eq!(convert_to(Utf8ToUtf32, &[0x41, 0x42], 64, 2).0, 3);
        assert_eq!(convert_to(Utf8ToUtf32, &[0x41, 0x80], 64, 1).0, 3);
        assert_eq!(convert_to(Utf8ToUtf32, &[0x41, 0x42], 64, 3).0, 0);
        assert_eq!(
            convert_to(Utf16ToUtf32, &halves(&[0x41, 0xD83D, 0xDE00, 0x42]), 64, 4),
            (3, words(&[0x41, 0x1_F600]), 2)
        );
        assert_eq!(
            convert_to(Utf32ToUtf8, &words(&[0x41, 0x42]), 64, 1),
            (3, vec![0x41], 4)
        );
    }

    #[test]
    fn a_conversion_ends_with_the_fault_of_an_access_that_fails() {
        // The second operand's second character is beyond the fence.
        let mut s = Bytes {
            bytes: vec![0xEE, 0xEE, 0xEE, 0xEE, 0x41, 0xC3],
            fence: 6,
        };
        let first = Operand {
            address: 0,
            length: 64,
        };
        let second = Operand {
            address: 4,
            length: 3,
        };
        let e = convert_utf(&mut s, Utf8ToUtf32, first, second, u64::MAX, Bits24);
        assert_eq!(e, Err(6));
        // What was converted before is stored.
        assert_eq!(s.bytes[..4], [0, 0, 0, 0x41]);
        // A first operand that reaches beyond the fence: nothing of the
        // character is stored.
        let mut s = Bytes {
            bytes: vec![0xEE, 0xEE, 0xEE, 0xEE, 0x41, 0xEE, 0xEE],
            fence: 7,
        };
        let first = Operand {
            address: 5,
            length: 4,
        };
        let second = Operand {
            address: 4,
            length: 1,
        };
        let e = convert_utf(&mut s, Utf8ToUtf32, first, second, u64::MAX, Bits24);
        assert_eq!(e, Err(7));
        assert_eq!(s.bytes, [0xEE, 0xEE, 0xEE, 0xEE, 0x41, 0xEE, 0xEE]);
    }

    fn search(text: &[u8], end: u64, start: u64, c: u16, limit: u64) -> Result<StringEnd, u64> {
        let mut s = Bytes {
            bytes: text.to_vec(),
            fence: text.len() as u64,
        };
        search_string_unicode(&mut s, end, start, c, limit, Bits24)
    }

    fn string(cc: u8, first: Option<u64>, second: Option<u64>) -> Result<StringEnd, u64> {
        Ok(StringEnd { cc, first, second })
    }

    #[test]
    fn a_unicode_string_is_searched_in_steps_of_two_bytes() {
        let text = halves(&[0x41, 0x42, 0x43, 0x44, 0x45]);
        assert_eq!(search(&text, 10, 0, 0x43, 256), string(1, Some(4), None));
        assert_eq!(search(&text, 10, 0, 0x41, 256), string(1, Some(0), None));
        assert_eq!(search(&text, 10, 0, 0x45, 256), string(1, Some(8), None));
        assert_eq!(search(&text, 10, 0, 0x46, 256), string(2, None, None));
        // The operand ends before the character.
        assert_eq!(search(&text, 8, 0, 0x45, 256), string(2, None, None));
        // Not on the characters' boundaries: not found.
        assert_eq!(search(&text, 10, 0, 0x4100, 256), string(2, None, None));
        // An odd end with an even start is one less than the address of
        // the first character after the operand.
        assert_eq!(search(&text, 9, 0, 0x45, 256), string(1, Some(8), None));
        assert_eq!(search(&text, 7, 0, 0x45, 256), string(2, None, None));
        assert_eq!(search(&text, 9, 1, 0x4200, 256), string(1, Some(3), None));
        assert_eq!(search(&text, 8, 1, 0x4500, 256), string(2, None, None));
        // One character with the end one beyond the start.
        assert_eq!(search(&text, 1, 0, 0x41, 256), string(1, Some(0), None));
        assert_eq!(search(&text, 1, 0, 0x46, 256), string(2, None, None));
        // The end is the start: nothing is examined, nor accessed.
        assert_eq!(
            search(&text, 0x100, 0x100, 0x41, 256),
            string(2, None, None)
        );
        assert_eq!(
            search(&text, 0x0100_0000, 0, 0x41, 256),
            string(2, None, None)
        );
        // The end one less than the start: the first character is
        // examined, and the operand is all of storage.
        assert_eq!(search(&text, 3, 4, 0x43, 256), string(1, Some(4), None));
        assert_eq!(search(&text, 3, 4, 0x46, 256), Err(10));
        // An operand that runs out of the storage.
        assert_eq!(search(&text, 0x20, 0, 0x46, 256), Err(10));
    }

    #[test]
    fn a_unicode_search_ends_at_its_limit_unless_the_operand_ends_there() {
        let text = halves(&[0x41, 0x42, 0x43, 0x44, 0x45]);
        assert_eq!(search(&text, 10, 0, 0x45, 2), string(3, None, Some(4)));
        assert_eq!(search(&text, 10, 0, 0x45, 4), string(3, None, Some(8)));
        // The last character examined is the limit's: found, 1.
        assert_eq!(search(&text, 10, 0, 0x44, 4), string(1, Some(6), None));
        // The limit's last character is the operand's last: 2, not 3.
        assert_eq!(search(&text, 10, 0, 0x46, 5), string(2, None, None));
        assert_eq!(search(&text, 8, 0, 0x46, 4), string(2, None, None));
    }

    #[test]
    fn a_reverse_test_goes_from_the_rightmost_byte_to_the_left() {
        // The operand at 0x100 to 0x10F, the table at 0.
        let run = |hits: &[(u8, u8)], first: u64, length: u64| {
            let mut bytes = vec![0u8; 0x100];
            for (argument, function) in hits {
                bytes[usize::from(*argument)] = *function;
            }
            bytes.extend(0x30..0x40u8);
            let mut s = Bytes {
                fence: bytes.len() as u64,
                bytes,
            };
            translate_and_test_reverse(&mut s, first, length, 0, Bits24)
        };
        let end = |cc, found| Ok(TestEnd { cc, found });
        assert_eq!(run(&[], 0x10F, 16), end(0, None));
        assert_eq!(run(&[(0x3F, 0x11)], 0x10F, 16), end(1, Some((0x10F, 0x11))));
        assert_eq!(run(&[(0x38, 0x22)], 0x10F, 16), end(1, Some((0x108, 0x22))));
        // The rightmost of two.
        assert_eq!(
            run(&[(0x33, 0x33), (0x3A, 0x44)], 0x10F, 16),
            end(1, Some((0x10A, 0x44)))
        );
        // The leftmost byte: 2.
        assert_eq!(run(&[(0x30, 0x55)], 0x10F, 16), end(2, Some((0x100, 0x55))));
        assert_eq!(run(&[(0x31, 0x77)], 0x10F, 15), end(2, Some((0x101, 0x77))));
        // Left of the operand: not looked at.
        assert_eq!(run(&[(0x30, 0x66)], 0x10F, 15), end(0, None));
        assert_eq!(run(&[(0x3F, 0xAA)], 0x10F, 1), end(2, Some((0x10F, 0xAA))));
        // Below location 0 the operand wraps to the top of storage.
        assert_eq!(run(&[], 2, 4), Err(0x00FF_FFFF));
        // The table's address and the argument wrap too.
        let mut s = Bytes {
            bytes: vec![0x00, 0x77, 0x02],
            fence: 3,
        };
        let e = translate_and_test_reverse(&mut s, 2, 1, 0x00FF_FFFF, Bits24);
        assert_eq!(e, end(2, Some((2, 0x77))));
    }

    /// The table at 0 with these function codes, of one byte or two;
    /// the text at X'20000'.
    fn parse(
        kind: Parsing,
        text: &[u8],
        codes: &[(u64, u16)],
        operand: (u64, u64),
        limit: u64,
    ) -> Result<(u8, i64, u64, u16), u64> {
        let mut bytes = vec![0u8; 0x2_0000];
        for (argument, code) in codes {
            let at = (*argument * kind.code_bytes()) as usize;
            if kind.two_byte_codes {
                bytes[at..at + 2].copy_from_slice(&code.to_be_bytes());
            } else {
                bytes[at] = *code as u8;
            }
        }
        bytes.extend_from_slice(text);
        let mut s = Bytes {
            fence: bytes.len() as u64,
            bytes,
        };
        let operand = Operand {
            address: 0x2_0000 + operand.0,
            length: operand.1,
        };
        translate_and_test_extended(&mut s, kind, operand, 0, limit, Bits24).map(|e| {
            (
                e.cc,
                e.operand.address as i64 - 0x2_0000,
                e.operand.length,
                e.code,
            )
        })
    }

    const BYTES: Parsing = Parsing {
        two_byte_arguments: false,
        two_byte_codes: false,
        limit_arguments: false,
        reverse: false,
    };

    #[test]
    fn an_extended_test_selects_function_codes_from_left_to_right() {
        let text: Vec<u8> = (0x30..0x40).collect();
        let all = u64::MAX;
        assert_eq!(parse(BYTES, &text, &[], (0, 16), all), Ok((0, 16, 0, 0)));
        assert_eq!(
            parse(BYTES, &text, &[(0x38, 0x22)], (0, 16), all),
            Ok((1, 8, 8, 0x22))
        );
        assert_eq!(
            parse(BYTES, &text, &[(0x33, 0x33), (0x3A, 0x44)], (0, 16), all),
            Ok((1, 3, 13, 0x33))
        );
        assert_eq!(
            parse(BYTES, &text, &[(0x30, 0x55)], (0, 16), all),
            Ok((1, 0, 16, 0x55))
        );
        assert_eq!(
            parse(BYTES, &text, &[(0x3F, 0x66)], (0, 16), all),
            Ok((1, 15, 1, 0x66))
        );
        // Beyond the operand's length: not looked at.
        assert_eq!(
            parse(BYTES, &text, &[(0x3F, 0x66)], (0, 15), all),
            Ok((0, 15, 0, 0))
        );
        // A length of zero: nothing is accessed.
        assert_eq!(
            parse(BYTES, &text, &[], (0x100, 0), all),
            Ok((0, 0x100, 0, 0))
        );
        // Function codes of two bytes: either byte makes one.
        let f = Parsing {
            two_byte_codes: true,
            ..BYTES
        };
        assert_eq!(
            parse(f, &text, &[(0x38, 0x1234)], (0, 16), all),
            Ok((1, 8, 8, 0x1234))
        );
        assert_eq!(
            parse(f, &text, &[(0x38, 0x1200)], (0, 16), all),
            Ok((1, 8, 8, 0x1200))
        );
        assert_eq!(
            parse(f, &text, &[(0x38, 0x0034)], (0, 16), all),
            Ok((1, 8, 8, 0x0034))
        );
        assert_eq!(parse(f, &text, &[], (0, 16), all), Ok((0, 16, 0, 0)));
    }

    #[test]
    fn an_extended_test_takes_characters_of_two_bytes() {
        let text: Vec<u8> = (0x30..0x40).collect();
        let all = u64::MAX;
        let a = Parsing {
            two_byte_arguments: true,
            ..BYTES
        };
        assert_eq!(
            parse(a, &text, &[(0x3839, 0x22)], (0, 16), all),
            Ok((1, 8, 8, 0x22))
        );
        // Not the bytes the other way, nor two halves of two characters.
        assert_eq!(
            parse(a, &text, &[(0x3938, 0x23)], (0, 16), all),
            Ok((0, 16, 0, 0))
        );
        assert_eq!(
            parse(a, &text, &[(0x393A, 0x24)], (0, 16), all),
            Ok((0, 16, 0, 0))
        );
        assert_eq!(
            parse(a, &text, &[(0x393A, 0x24)], (1, 14), all),
            Ok((1, 9, 6, 0x24))
        );
        let af = Parsing {
            two_byte_codes: true,
            ..a
        };
        assert_eq!(
            parse(af, &text, &[(0x3839, 0x1234)], (0, 16), all),
            Ok((1, 8, 8, 0x1234))
        );
        // With the L bit a character above 255 has no function code,
        // and the table is not looked at for it.
        let wide = [0x00, 0x41, 0x01, 0x42, 0x00, 0x43, 0xFF, 0x44, 0x00, 0x45];
        let codes = [(0x0142, 0x31), (0xFF44, 0x32), (0x42, 0x33), (0x44, 0x34)];
        let al = Parsing {
            limit_arguments: true,
            ..a
        };
        assert_eq!(parse(al, &wide, &codes, (0, 10), all), Ok((0, 10, 0, 0)));
        assert_eq!(parse(a, &wide, &codes, (0, 10), all), Ok((1, 2, 8, 0x31)));
        assert_eq!(
            parse(al, &wide, &[(0x43, 0x35)], (0, 10), all),
            Ok((1, 4, 6, 0x35))
        );
        // 255 is the last character with a function code, 256 the first
        // without.
        let edge = [0x00, 0xFF, 0x01, 0x00];
        assert_eq!(
            parse(al, &edge, &[(0xFF, 0x36)], (0, 4), all),
            Ok((1, 0, 4, 0x36))
        );
        assert_eq!(
            parse(al, &edge, &[(0x100, 0x37)], (0, 4), all),
            Ok((0, 4, 0, 0))
        );
        assert_eq!(
            parse(a, &edge, &[(0x100, 0x37)], (0, 4), all),
            Ok((1, 2, 2, 0x37))
        );
        // Without the A bit the L bit is ignored.
        let l = Parsing {
            limit_arguments: true,
            ..BYTES
        };
        assert_eq!(
            parse(l, &text, &[(0x38, 0x22)], (0, 16), all),
            Ok((1, 8, 8, 0x22))
        );
        assert!(!l.limited() && al.limited());
    }

    #[test]
    fn the_function_code_table_has_a_code_for_each_argument() {
        let kind = |a, f, l| Parsing {
            two_byte_arguments: a,
            two_byte_codes: f,
            limit_arguments: l,
            reverse: false,
        };
        // Figure 7-366.
        assert_eq!(kind(false, false, false).table_bytes(), 256);
        assert_eq!(kind(false, true, false).table_bytes(), 512);
        assert_eq!(kind(true, false, false).table_bytes(), 65_536);
        assert_eq!(kind(true, true, false).table_bytes(), 131_072);
        assert_eq!(kind(true, false, true).table_bytes(), 256);
        assert_eq!(kind(true, true, true).table_bytes(), 512);
        assert_eq!(kind(false, false, true).table_bytes(), 256);
        assert_eq!(kind(false, true, true).table_bytes(), 512);
    }

    #[test]
    fn a_reverse_extended_test_goes_from_the_rightmost_character_to_the_left() {
        let text: Vec<u8> = (0x30..0x40).collect();
        let all = u64::MAX;
        let r = Parsing {
            reverse: true,
            ..BYTES
        };
        // The operand's address is its rightmost character's; at the end
        // it is one character to the left of the leftmost.
        assert_eq!(parse(r, &text, &[], (15, 16), all), Ok((0, -1, 0, 0)));
        assert_eq!(
            parse(r, &text, &[(0x38, 0x22)], (15, 16), all),
            Ok((1, 8, 9, 0x22))
        );
        assert_eq!(
            parse(r, &text, &[(0x33, 0x33), (0x3A, 0x44)], (15, 16), all),
            Ok((1, 10, 11, 0x44))
        );
        assert_eq!(
            parse(r, &text, &[(0x30, 0x55)], (15, 16), all),
            Ok((1, 0, 1, 0x55))
        );
        assert_eq!(
            parse(r, &text, &[(0x3F, 0x66)], (15, 16), all),
            Ok((1, 15, 16, 0x66))
        );
        // A character of two bytes is designated by its left byte.
        let ra = Parsing {
            two_byte_arguments: true,
            ..r
        };
        assert_eq!(
            parse(ra, &text, &[(0x3839, 0x22)], (14, 16), all),
            Ok((1, 8, 10, 0x22))
        );
        assert_eq!(
            parse(ra, &text, &[(0x3E3F, 0x26)], (14, 16), all),
            Ok((1, 14, 16, 0x26))
        );
        assert_eq!(
            parse(ra, &text, &[(0x3031, 0x25)], (14, 16), all),
            Ok((1, 0, 2, 0x25))
        );
        assert_eq!(
            parse(ra, &text, &[(0x393A, 0x24)], (13, 14), all),
            Ok((1, 9, 10, 0x24))
        );
    }

    #[test]
    fn an_extended_test_ends_at_its_limit_unless_the_operand_ends_there() {
        let text: Vec<u8> = (0x30..0x40).collect();
        assert_eq!(
            parse(BYTES, &text, &[(0x38, 0x22)], (0, 16), 4),
            Ok((3, 4, 12, 0))
        );
        // The character behind the limit is not looked at.
        assert_eq!(
            parse(BYTES, &text, &[(0x34, 0x22)], (0, 16), 4),
            Ok((3, 4, 12, 0))
        );
        assert_eq!(
            parse(BYTES, &text, &[(0x33, 0x22)], (0, 16), 4),
            Ok((1, 3, 13, 0x22))
        );
        // Exhausted with the limit: 0.
        assert_eq!(parse(BYTES, &text, &[], (0, 4), 4), Ok((0, 4, 0, 0)));
        let ra = Parsing {
            two_byte_arguments: true,
            reverse: true,
            ..BYTES
        };
        assert_eq!(parse(ra, &text, &[], (14, 16), 3), Ok((3, 8, 10, 0)));
        // An access that fails is the function's end: nothing is placed.
        assert_eq!(parse(BYTES, &text, &[], (8, 16), u64::MAX), Err(0x2_0010));
    }
}
