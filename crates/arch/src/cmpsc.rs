//! COMPRESSION CALL: its expansion and compression processes as
//! functions of the dictionaries' bytes and the operands, without the
//! CPU's type, by ESA/390's definition (SA22-7208-01, "Enterprise
//! Systems Architecture/390 Data Compression": 1.1, the introduction,
//! 1.2.1, the instruction, and chapter 2, the dictionary formats; the
//! base as SA22-7832-12's Appendix D has it, without its later options).
//! The checks of general register 0, the registers and what an
//! exception does to the instruction are the CPU's.
//!
//! Part 1 has the expansion process ([`expand`]). An index symbol below
//! 256 is its own character, without a reference to the dictionary
//! (1.1.3.1); one of 256 or more designates an expansion-dictionary
//! entry: an unpreceded entry (PSL 0) holds the whole character symbol,
//! a preceded one (PSL 1 to 5) its rightmost characters, the offset of
//! the first one, and a predecessor pointer to the entry with the
//! characters on their left.
//!
//! Model choices, as on the oracle where the text leaves the choice
//! (D113):
//! - the end of the first operand: when no byte of it is left, condition
//!   code 1 before the next symbol's entry is examined; otherwise the
//!   first entry gives the symbol's length (method 1: the CSL, or the PSL
//!   and the offset of a preceded entry), and condition code 1 when it
//!   does not fit (note 3 lets the next symbol be processed first);
//! - every preceded entry's characters go to its own offset, an
//!   unpreceded entry's to the symbol's origin (method 1), in the order of
//!   the chain, a later entry's over an earlier one's, also beyond the
//!   symbol's length or the first operand ("it may be attempted", 1.1.3.1);
//! - a predecessor pointer below 256 designates its entry (item 4's
//!   first choice); one beyond the dictionary (checked before the room
//!   and before the entry's characters are stored), a PSL of 6 or 7 and a
//!   CSL of 0 are a data exception; bits 3-4 of an unpreceded entry are
//!   ignored; an entry after the first is examined only when the symbol
//!   fits;
//! - the entries of one symbol are counted, a data exception when a 128th
//!   is to be read ("can reach at least 127");
//! - the dictionary is accessed only at the entries that are used.
//!
//! Part 2 has the compression process with sibling descriptors of format
//! 0 ([`compress`], Figure 1-3): from the alphabet entry of the next
//! character, the children's characters in the parent (child
//! characters) and in the sibling descriptors that follow its children
//! (sibling characters) are compared with the next character, and a
//! child whose additional extension characters also match becomes the
//! parent; the index of the last entry matched is the index symbol.
//! Model choices, as on the oracle (D113):
//! - an examine-child bit of zero takes the child on its character alone
//!   (the "preferred path" of Figure 1-3); a parent's sixth and seventh
//!   siblings of its first descriptor have their bits in the parent (YY),
//!   those of later descriptors are examined;
//! - a child whose extension characters do not match ends the matching
//!   with the parent's index, except among identical child characters
//!   from the first on, where the next is tried (1.1.2.4);
//! - an alphabet entry's ACT or D is not compared but places its child
//!   characters (Note 1's second choice); an ACT of 5 compares five
//!   extension characters (bytes 3-7), of 6 or 7 is a data exception, and
//!   so is a CCT of 7 with D zero, of 6 or 7 with D one, and a child
//!   character after byte 7; a child or sibling descriptor beyond the
//!   dictionary (13-bit pointers, as 7208-01 has them) is a data
//!   exception;
//! - 260 characters a symbol and 260 children compared under one parent
//!   ("can reach at least 260"), a data exception after them;
//! - the bits left of the first CBN stay, the rest of the last partial
//!   byte becomes zeros; the second operand's characters are fetched as
//!   they are compared, so that a symbol is stored only when it is the
//!   one that would result without an access exception (1.2.1).
//!
//! Part 3 has sibling descriptors of format 1 (F1) and symbol translation
//! (ST), 1.2.1:
//! - a format-1 descriptor has fourteen siblings, six in its entry and
//!   eight in the expansion dictionary's entry of the same index, the
//!   expansion dictionary right after the compression dictionary;
//!   examine-child bits for the first twelve, the parent's YY for the
//!   first descriptor's 13th and 14th, the others examined; an SCT of 15,
//!   and of 0 as on the oracle (D113), is fourteen and another
//!   descriptor; the second half is fetched when a sibling after the
//!   sixth is compared;
//! - with symbol translation the index symbol locates a two-byte entry of
//!   the table at the offset in general register 1, the interchange
//!   symbol its rightmost bits; the left bits, which must be zeros, are
//!   not looked at (the oracle ORs some into the bits before the symbol,
//!   H115); the compression dictionary reaches to the table, by the text
//!   (the oracle takes its size from the CDSS, H114).

use crate::general::AddressingMode;

/// The storage as COMPRESSION CALL accesses it.
pub trait Storage {
    /// What an access ends with when it is not allowed: the family's
    /// access exception.
    type Fault;

    /// The bytes from an address on, all of them or none.
    fn fetch(&mut self, address: u64, buf: &mut [u8]) -> Result<(), Self::Fault>;

    /// Stores bytes from an address on, or none of them when the access
    /// to one of them is not allowed.
    fn store(&mut self, address: u64, bytes: &[u8]) -> Result<(), Self::Fault>;
}

/// The operands and general register 1's parts, as an execution
/// advances them: after each index symbol, so that they stand after the
/// last one done when the execution ends otherwise than at an end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Operands {
    /// The dictionary's origin (the expansion dictionary's in an
    /// expansion), on a 4K boundary.
    pub dictionary: u64,
    /// The compressed-data symbol size, 1 to 5: symbols of 9 to 13 bits,
    /// dictionaries of 512 to 8K entries.
    pub cdss: u32,
    /// The first operand's address and length.
    pub first: u64,
    /// The first operand's length in bytes.
    pub first_length: u64,
    /// The second operand's address.
    pub second: u64,
    /// The second operand's length in bytes.
    pub second_length: u64,
    /// The compressed-data bit number: the first bit of the compressed
    /// data in its first byte, 0 to 7.
    pub cbn: u32,
    /// The addressing mode.
    pub mode: AddressingMode,
    /// In a compression with symbol translation (ST): the offset of the
    /// symbol-translation table from the dictionary's origin in bytes
    /// (general register 1's bits 20-28 with seven zeros appended), to
    /// which the compression dictionary then reaches (1.2.1).
    pub translation: Option<u64>,
    /// In a compression: sibling descriptors of format 1 (F1), their
    /// second halves in the expansion dictionary that follows the
    /// compression dictionary (1.2.1).
    pub format_1: bool,
}

impl Operands {
    /// The bits of a symbol in the compressed data.
    pub const fn width(&self) -> u32 {
        8 + self.cdss
    }

    /// The entries of a dictionary: by the CDSS, or with symbol
    /// translation those before the symbol-translation table.
    pub const fn entries(&self) -> u64 {
        match self.translation {
            Some(offset) => offset / 8,
            None => 1 << (8 + self.cdss),
        }
    }

    /// The address `n` bytes after `address`.
    const fn at(&self, address: u64, n: u64) -> u64 {
        address.wrapping_add(n) & self.mode.mask()
    }
}

/// How an execution ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End<F> {
    /// Condition code 0, the end of the second operand, or 1, the end of
    /// the first operand.
    Cc(u8),
    /// A data exception: an error in a dictionary.
    Data,
    /// An access exception.
    Fault(F),
}

/// The most entries that one index symbol's expansion reads: "If the
/// dictionary entries representing characters of the symbol are
/// counted, the count can reach at least 127 without the exception
/// being recognized" (1.2.1, Special Conditions), as on the oracle.
pub const MAX_ENTRIES: u32 = 127;

/// The expansion of the second operand's index symbols into the first
/// operand, from the CBN of the second operand's first byte, to the end
/// of either operand (1.2.1): the second's when the next symbol does not
/// lie wholly within it (condition code 0, before the first's), the
/// first's when the next symbol's characters do not fit (condition code
/// 1). The operands advance after each symbol.
pub fn expand<S: Storage>(s: &mut S, op: &mut Operands) -> End<S::Fault> {
    loop {
        let width = op.width();
        let bits = op.second_length * 8;
        if bits < u64::from(op.cbn + width) {
            return End::Cc(0);
        }
        let mut raw = [0u8; 3];
        let n = (op.cbn + width).div_ceil(8) as usize;
        if let Err(f) = s.fetch(op.second, &mut raw[..n]) {
            return End::Fault(f);
        }
        let symbol = u32::from_be_bytes([0, raw[0], raw[1], raw[2]]) >> (24 - op.cbn - width)
            & ((1 << width) - 1);
        if op.first_length == 0 {
            return End::Cc(1);
        }
        let advance = if symbol < 256 {
            if let Err(f) = s.store(op.first, &[symbol as u8]) {
                return End::Fault(f);
            }
            1
        } else {
            match expand_symbol(s, op, u64::from(symbol)) {
                Ok(Some(n)) => n,
                Ok(None) => return End::Cc(1),
                Err(end) => return end,
            }
        };
        op.first = op.at(op.first, advance);
        op.first_length -= advance;
        let used = op.cbn + width;
        op.second = op.at(op.second, u64::from(used / 8));
        op.second_length -= u64::from(used / 8);
        op.cbn = used % 8;
    }
}

/// The characters of the index symbol `symbol`, 256 or more, at the
/// first operand's address: the bytes by which the address advances, or
/// `None` when the symbol does not fit.
fn expand_symbol<S: Storage>(
    s: &mut S,
    op: &Operands,
    symbol: u64,
) -> Result<Option<u64>, End<S::Fault>> {
    let mut index = symbol;
    let mut length = None;
    for _ in 0..MAX_ENTRIES {
        let mut e = [0u8; 8];
        s.fetch(op.at(op.dictionary, index * 8), &mut e)
            .map_err(End::Fault)?;
        let psl = usize::from(e[0] >> 5);
        let (offset, chars, next) = match psl {
            0 => {
                let csl = usize::from(e[0] & 7);
                if csl == 0 {
                    return Err(End::Data);
                }
                (0, &e[1..1 + csl], None)
            }
            1..=5 => {
                let pptr = u64::from(e[0] & 0x1F) << 8 | u64::from(e[1]);
                (u64::from(e[7]), &e[2..2 + psl], Some(pptr))
            }
            _ => return Err(End::Data),
        };
        // A predecessor beyond the dictionary is a data exception before
        // the room is checked and before the entry's characters are
        // stored, as on the oracle (a symbol designates no entry beyond
        // it).
        if next.is_some_and(|p| p >= op.entries()) {
            return Err(End::Data);
        }
        if length.is_none() {
            let n = offset + chars.len() as u64;
            if n > op.first_length {
                return Ok(None);
            }
            length = Some(n);
        }
        s.store(op.at(op.first, offset), chars)
            .map_err(End::Fault)?;
        match next {
            Some(p) => index = p,
            None => return Ok(length),
        }
    }
    Err(End::Data)
}

/// The most characters of a compressed symbol, and the most children
/// whose characters one parent's matching compares: "The count can
/// reach at least 260 without the exception being recognized" (1.2.1,
/// Special Conditions); the oracle has 260 for the characters.
pub const MAX_CHARACTERS: u32 = 260;
/// See [`MAX_CHARACTERS`]: "a parent must not have more than 260
/// children; otherwise, a data exception may be recognized".
pub const MAX_CHILDREN: u32 = 260;

/// The compression of the second operand's characters into index
/// symbols in the first operand, from its CBN on (1.1, 1.2.1, Figure
/// 1-3), with sibling descriptors of format 0 or 1 and with symbol
/// translation or without (1.2.1), to the end of either
/// operand: the second's when no character is left (condition code 0),
/// the first's when no room for a symbol is left (condition code 1). The
/// operands advance after each symbol.
pub fn compress<S: Storage>(s: &mut S, op: &mut Operands) -> End<S::Fault> {
    let width = op.width();
    loop {
        if op.second_length == 0 {
            return End::Cc(0);
        }
        if op.first_length * 8 < u64::from(op.cbn + width) {
            return End::Cc(1);
        }
        let (mut symbol, used) = match match_symbol(s, op) {
            Ok(m) => m,
            Err(end) => return end,
        };
        // With symbol translation the index symbol locates a two-byte
        // entry of the table, the interchange symbol its rightmost bits
        // (its left bits, which must be zeros, are not looked at: H115).
        if let Some(offset) = op.translation {
            let mut entry = [0u8; 2];
            let at = op.at(op.dictionary, offset + 2 * symbol);
            if let Err(f) = s.fetch(at, &mut entry) {
                return End::Fault(f);
            }
            symbol = u64::from(u16::from_be_bytes(entry)) & ((1 << width) - 1);
        }
        // The bits left of the CBN are kept: the byte is fetched, the
        // first operand's first or the one the last symbol stored. (A fetch
        // that fails would fail as the store.)
        let mut left = [0u8];
        if op.cbn != 0
            && let Err(f) = s.fetch(op.first, &mut left)
        {
            return End::Fault(f);
        }
        let bits = op.cbn + width;
        let n = bits.div_ceil(8) as usize;
        let value =
            u32::from(left[0]) << 16 & !(0x00FF_FFFF >> op.cbn) | (symbol as u32) << (24 - bits);
        let bytes = value.to_be_bytes();
        if let Err(f) = s.store(op.first, &bytes[1..1 + n]) {
            return End::Fault(f);
        }
        op.second = op.at(op.second, used);
        op.second_length -= used;
        op.first = op.at(op.first, u64::from(bits / 8));
        op.first_length -= u64::from(bits / 8);
        op.cbn = bits % 8;
    }
}

/// A parent's children: its child characters, whether a sibling
/// descriptor follows them, the index of the first child, the
/// examine-child bits of the child characters (0x10 for the first) and
/// YY (2 the sixth sibling's, 1 the seventh's).
struct Children<'a> {
    ccs: &'a [u8],
    more: bool,
    first: u64,
    x: u8,
    yy: u8,
}

/// The children of an entry with a CCT of 1 or more that
/// [`checked_entry`] accepted.
fn children(e: &[u8; 8]) -> Children<'_> {
    let cct = usize::from(e[0] >> 5);
    let first = u64::from(e[1] & 0x1F) << 8 | u64::from(e[2]);
    if cct == 1 {
        let act = usize::from(e[1] >> 5);
        return Children {
            ccs: &e[3 + act..4 + act],
            more: false,
            first,
            x: e[0] & 0x10,
            yy: 0,
        };
    }
    let d = e[1] & 0x20 != 0;
    let (n, more) = match (d, cct) {
        (false, 6) => (5, true),
        (true, 5) => (4, true),
        _ => (cct, false),
    };
    let start = if d { 4 } else { 3 };
    Children {
        ccs: &e[start..start + n],
        more,
        first,
        x: e[0] & 0x1F,
        yy: e[1] >> 6,
    }
}

/// What becomes of a child whose character matched.
enum Child {
    /// Its examine-child bit is zero: it is the symbol, on its
    /// character alone.
    Taken(u64),
    /// It matched, with its extension characters: the next parent, its
    /// entry and the second operand's bytes matched with it.
    Parent(u64, [u8; 8], u64, u32),
    /// Its extension characters do not match, or the second operand ends
    /// before them.
    No,
}

/// The second operand's byte `i`.
fn byte<S: Storage>(s: &mut S, op: &Operands, i: u64) -> Result<u8, End<S::Fault>> {
    let mut b = [0u8];
    s.fetch(op.at(op.second, i), &mut b).map_err(End::Fault)?;
    Ok(b[0])
}

/// The second half of the format-1 sibling descriptor `index`: the
/// expansion dictionary's entry of that index, the expansion dictionary
/// right after the compression dictionary (1.2.1).
fn second_half<S: Storage>(s: &mut S, op: &Operands, index: u64) -> Result<[u8; 8], End<S::Fault>> {
    let mut e = [0u8; 8];
    let at = op.at(op.dictionary, (op.entries() + index) * 8);
    s.fetch(at, &mut e).map_err(End::Fault)?;
    Ok(e)
}

/// A compression-dictionary entry.
fn entry<S: Storage>(s: &mut S, op: &Operands, index: u64) -> Result<[u8; 8], End<S::Fault>> {
    if index >= op.entries() {
        return Err(End::Data);
    }
    let mut e = [0u8; 8];
    s.fetch(op.at(op.dictionary, index * 8), &mut e)
        .map_err(End::Fault)?;
    Ok(e)
}

/// A character entry, an alphabet entry or a child examined, checked when
/// it is fetched, as on the oracle, whatever follows in the second operand
/// (the probe's parts `n`, `o` and `p`): with a CCT of 0 an ACT of 6 or 7,
/// with 1 an ACT of 5 or more (no room for the child character), with 7
/// and D zero, or 6 or 7 and D one, too many child characters, and with
/// children a child pointer beyond the dictionary are a data exception.
fn checked_entry<S: Storage>(
    s: &mut S,
    op: &Operands,
    index: u64,
) -> Result<[u8; 8], End<S::Fault>> {
    let e = entry(s, op, index)?;
    let cct = e[0] >> 5;
    let act = e[1] >> 5;
    let bad = match cct {
        0 => act >= 6,
        1 => act >= 5,
        _ if e[1] & 0x20 == 0 => cct == 7,
        _ => cct >= 6,
    };
    if bad || cct != 0 && (u64::from(e[1] & 0x1F) << 8 | u64::from(e[2])) >= op.entries() {
        return Err(End::Data);
    }
    Ok(e)
}

/// The child `index`, whose character matched at the second operand's
/// byte `at - 1`, with `chars` characters matched before it.
fn child<S: Storage>(
    s: &mut S,
    op: &Operands,
    index: u64,
    examine: bool,
    at: u64,
    chars: u32,
) -> Result<Child, End<S::Fault>> {
    if index >= op.entries() {
        return Err(End::Data);
    }
    if !examine {
        if chars + 1 > MAX_CHARACTERS {
            return Err(End::Data);
        }
        return Ok(Child::Taken(index));
    }
    let e = checked_entry(s, op, index)?;
    let n = if e[0] >> 5 <= 1 {
        u64::from(e[1] >> 5)
    } else {
        u64::from(e[1] >> 5 & 1)
    };
    let chars = chars + 1 + n as u32;
    if chars > MAX_CHARACTERS {
        return Err(End::Data);
    }
    if at + n > op.second_length {
        return Ok(Child::No);
    }
    for k in 0..n {
        if byte(s, op, at + k)? != e[3 + k as usize] {
            return Ok(Child::No);
        }
    }
    Ok(Child::Parent(index, e, at + n, chars))
}

/// The longest match from the second operand's first character on: the
/// index symbol and the bytes it represents.
fn match_symbol<S: Storage>(s: &mut S, op: &Operands) -> Result<(u64, u64), End<S::Fault>> {
    let mut parent = u64::from(byte(s, op, 0)?);
    let mut e = checked_entry(s, op, parent)?;
    let mut used = 1;
    let mut chars = 1;
    loop {
        if e[0] >> 5 == 0 || used >= op.second_length {
            return Ok((parent, used));
        }
        let c = children(&e);
        let next = byte(s, op, used)?;
        let mut leading = true;
        let mut outcome = None;
        for (i, &cc) in c.ccs.iter().enumerate() {
            if next != cc {
                leading = false;
                continue;
            }
            // A mismatch among identical leading child characters goes on
            // with the next child; after the parent's last child character
            // it ends the matching, as on the oracle (the probe's part q).
            match child(
                s,
                op,
                c.first + i as u64,
                c.x & 0x10 >> i != 0,
                used + 1,
                chars,
            )? {
                Child::No if leading && i + 1 < c.ccs.len() => continue,
                found => {
                    outcome = Some(found);
                    break;
                }
            }
        }
        if outcome.is_none() && c.more {
            outcome = Some(siblings(s, op, &c, next, used, chars)?);
        }
        match outcome {
            Some(Child::Taken(index)) => return Ok((index, used + 1)),
            Some(Child::Parent(index, entry, at, n)) => {
                (parent, e, used, chars) = (index, entry, at, n);
            }
            Some(Child::No) | None => return Ok((parent, used)),
        }
    }
}

/// The sibling descriptors of format 0 or 1 after a parent's child
/// characters, the children counted from those in the parent on.
fn siblings<S: Storage>(
    s: &mut S,
    op: &Operands,
    c: &Children<'_>,
    next: u8,
    used: u64,
    chars: u32,
) -> Result<Child, End<S::Fault>> {
    let mut sd = c.first + c.ccs.len() as u64;
    let mut count = c.ccs.len() as u32;
    let mut first = true;
    // A descriptor's most siblings and the examine-child bits it has for
    // them: format 0 seven in its entry and bits for five; format 1
    // fourteen, six in its entry and eight in the expansion dictionary's
    // entry of the same index, and bits for twelve. The parent's YY are
    // for the two after them in the first descriptor; in the others they
    // are examined.
    let (most, bits) = if op.format_1 { (14, 12) } else { (7, 5) };
    loop {
        let d = entry(s, op, sd)?;
        let (sct, y) = if op.format_1 {
            (d[0] >> 4, u32::from(d[0] & 0x0F) << 8 | u32::from(d[1]))
        } else {
            (d[0] >> 5, u32::from(d[0] & 0x1F))
        };
        // An SCT of 0 is the most siblings and another descriptor after
        // them; so is format 1's 15 (and its 0 as 15, D113, as on the
        // oracle).
        let (n, more) = if sct == 0 || sct == 15 {
            (most, true)
        } else {
            (usize::from(sct), false)
        };
        let mut second = None;
        for j in 0..n {
            count += 1;
            if count > MAX_CHILDREN {
                return Err(End::Data);
            }
            let sc = if !op.format_1 {
                d[1 + j]
            } else if j < 6 {
                d[2 + j]
            } else {
                let half = match second {
                    Some(half) => half,
                    None => *second.insert(second_half(s, op, sd)?),
                };
                half[j - 6]
            };
            if sc != next {
                continue;
            }
            let examine = match j {
                _ if j < bits => y >> (bits - 1 - j) & 1 != 0,
                _ if first => c.yy & 2 >> (j - bits) != 0,
                _ => true,
            };
            return child(s, op, sd + 1 + j as u64, examine, used + 1, chars);
        }
        if !more {
            return Ok(Child::No);
        }
        sd += n as u64 + 1;
        first = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Storage of 64K bytes, accessible everywhere but from `fence` on.
    struct Mem {
        bytes: Vec<u8>,
        fence: u64,
    }

    impl Storage for Mem {
        type Fault = u64;
        fn fetch(&mut self, address: u64, buf: &mut [u8]) -> Result<(), u64> {
            if address + buf.len() as u64 > self.fence {
                return Err(address);
            }
            let a = address as usize;
            buf.copy_from_slice(&self.bytes[a..a + buf.len()]);
            Ok(())
        }
        fn store(&mut self, address: u64, bytes: &[u8]) -> Result<(), u64> {
            if address + bytes.len() as u64 > self.fence {
                return Err(address);
            }
            let a = address as usize;
            self.bytes[a..a + bytes.len()].copy_from_slice(bytes);
            Ok(())
        }
    }

    const DICT: u64 = 0x1000;
    const OP1: u64 = 0x8000;
    const OP2: u64 = 0xC000;

    fn mem() -> Mem {
        Mem {
            bytes: vec![0xAA; 0x10000],
            fence: 0x10000,
        }
    }

    fn operands(cdss: u32, len1: u64, len2: u64, cbn: u32) -> Operands {
        Operands {
            dictionary: DICT,
            cdss,
            first: OP1,
            first_length: len1,
            second: OP2,
            second_length: len2,
            cbn,
            mode: AddressingMode::Bits24,
            translation: None,
            format_1: false,
        }
    }

    /// Symbols of `width` bits from bit `cbn` on, the rest zeros.
    fn pack(symbols: &[u32], width: u32, cbn: u32) -> Vec<u8> {
        let bits = cbn + width * symbols.len() as u32;
        let mut out = vec![0u8; bits.div_ceil(8) as usize];
        let mut at = cbn;
        for &s in symbols {
            for i in 0..width {
                if s >> (width - 1 - i) & 1 != 0 {
                    out[(at / 8) as usize] |= 0x80 >> (at % 8);
                }
                at += 1;
            }
        }
        out
    }

    fn unpreceded(m: &mut Mem, index: u64, chars: &[u8]) {
        let a = (DICT + index * 8) as usize;
        m.bytes[a] = chars.len() as u8;
        m.bytes[a + 1..a + 1 + chars.len()].copy_from_slice(chars);
    }

    fn preceded(m: &mut Mem, index: u64, pptr: u16, chars: &[u8], offset: u8) {
        let a = (DICT + index * 8) as usize;
        m.bytes[a] = (chars.len() as u8) << 5 | (pptr >> 8) as u8;
        m.bytes[a + 1] = pptr as u8;
        m.bytes[a + 2..a + 2 + chars.len()].copy_from_slice(chars);
        m.bytes[a + 7] = offset;
    }

    fn put(m: &mut Mem, address: u64, bytes: &[u8]) {
        m.bytes[address as usize..address as usize + bytes.len()].copy_from_slice(bytes);
    }

    #[test]
    fn programming_note_5() {
        // The CDSS 2 (10-bit symbols), the CBN 7, X'0081FF9FF8': the
        // symbols 103, 3FC and 3FF, 14 characters; the registers after it
        // as the note shows them, the final CBN 5.
        let mut m = mem();
        unpreceded(&mut m, 0x103, b"ABCDE");
        unpreceded(&mut m, 0x3FC, b"FGHI");
        unpreceded(&mut m, 0x3FF, b"JKLMN");
        put(&mut m, OP2, &[0x00, 0x81, 0xFF, 0x9F, 0xF8]);
        let mut op = operands(2, 0x40, 5, 7);
        assert_eq!(expand(&mut m, &mut op), End::Cc(0));
        assert_eq!(
            (
                op.first,
                op.first_length,
                op.second,
                op.second_length,
                op.cbn
            ),
            (OP1 + 14, 0x32, OP2 + 4, 1, 5)
        );
        assert_eq!(
            &m.bytes[OP1 as usize..OP1 as usize + 15],
            b"ABCDEFGHIJKLMN\xAA"
        );
    }

    #[test]
    fn symbols_below_256_and_chains() {
        // A symbol below 256 is its character, without the dictionary
        // (here beyond the storage); a chain of preceded entries, each at
        // its offset, the unpreceded one at the origin.
        let mut m = mem();
        unpreceded(&mut m, 256, b"AB");
        preceded(&mut m, 257, 256, b"CDE", 2);
        preceded(&mut m, 258, 257, b"Z", 5);
        put(&mut m, OP2, &pack(&[0x48, 0x49, 258, 257], 9, 0));
        let mut op = operands(1, 64, 5, 0);
        assert_eq!(expand(&mut m, &mut op), End::Cc(0));
        assert_eq!(&m.bytes[OP1 as usize..OP1 as usize + 13], b"HIABCDEZABCDE");
        assert_eq!((op.first_length, op.second_length, op.cbn), (64 - 13, 1, 4));
        let mut m = mem();
        m.fence = 0xF000;
        put(&mut m, OP2, &pack(&[0x41, 0x42], 9, 3));
        let mut op = operands(1, 64, 3, 3);
        op.dictionary = 0xF000;
        assert_eq!(expand(&mut m, &mut op), End::Cc(0));
        assert_eq!(&m.bytes[OP1 as usize..OP1 as usize + 2], b"AB");
        assert_eq!((op.second, op.second_length, op.cbn), (OP2 + 2, 1, 5));
    }

    #[test]
    fn the_first_operands_end() {
        // Five characters each: 4 bytes are too few (nothing stored), 5
        // take one, 9 too few for the second; with no byte left the next
        // entry is not examined (a bad one there).
        let mut m = mem();
        preceded(&mut m, 257, 256, b"CDE", 2);
        unpreceded(&mut m, 256, b"AB");
        m.bytes[(DICT + 300 * 8) as usize] = 0xE0;
        put(&mut m, OP2, &pack(&[257, 257], 9, 0));
        for (len1, cc, done) in [(4, 1, 0), (5, 1, 5), (9, 1, 5), (10, 0, 10)] {
            let mut op = operands(1, len1, 3, 0);
            assert_eq!(expand(&mut m, &mut op), End::Cc(cc), "{len1}");
            assert_eq!(op.first, OP1 + done, "{len1}");
        }
        put(&mut m, OP2, &pack(&[256, 300], 9, 0));
        let mut op = operands(1, 2, 3, 0);
        assert_eq!(expand(&mut m, &mut op), End::Cc(1));
        let mut op = operands(1, 3, 3, 0);
        assert_eq!(expand(&mut m, &mut op), End::Data);
        assert_eq!((op.first, op.second, op.cbn), (OP1 + 2, OP2 + 1, 1));
        // The first operand's length zero: the symbol is still fetched.
        let mut op = operands(1, 0, 3, 0);
        op.second = 0x10000;
        assert_eq!(expand(&mut m, &mut op), End::Fault(0x10000));
        // The second operand's end: 40 bits hold four 9-bit symbols.
        let mut op = operands(1, 64, 5, 0);
        put(&mut m, OP2, &pack(&[0x41; 5], 9, 0));
        assert_eq!(expand(&mut m, &mut op), End::Cc(0));
        assert_eq!((op.first_length, op.second_length, op.cbn), (60, 1, 4));
    }

    #[test]
    fn method_1_and_the_dictionarys_errors() {
        let mut m = mem();
        unpreceded(&mut m, 256, b"AB");
        // An offset too small, too large; an entry beyond the symbol's
        // length and past the first operand; a later entry over an earlier.
        preceded(&mut m, 300, 256, b"XY", 1);
        preceded(&mut m, 301, 256, b"XY", 4);
        preceded(&mut m, 320, 321, b"pq", 2);
        preceded(&mut m, 321, 256, b"rs", 5);
        preceded(&mut m, 322, 323, b"pq", 3);
        unpreceded(&mut m, 323, b"WXYZ");
        for (sym, len1, want, cc) in [
            (300, 64, &b"ABYA"[..], 0),
            (301, 64, b"AB\xAA\xAAXYA", 0),
            (320, 64, b"ABpqArs", 0),
            (320, 4, b"ABpq\xAArs", 1),
            (322, 64, b"WXYZqA", 0),
        ] {
            let mut m = Mem {
                bytes: m.bytes.clone(),
                fence: m.fence,
            };
            put(&mut m, OP2, &pack(&[sym, 0x41], 9, 0));
            let mut op = operands(1, len1, 3, 0);
            assert_eq!(expand(&mut m, &mut op), End::Cc(cc), "{sym}");
            assert_eq!(
                &m.bytes[OP1 as usize..OP1 as usize + want.len()],
                want,
                "{sym}"
            );
        }
        // A PSL of 6 or 7, a CSL of 0, a pointer beyond the dictionary: a
        // data exception; bits 3-4 of an unpreceded entry are ignored; a
        // pointer below 256 designates its entry.
        m.bytes[(DICT + 400 * 8) as usize] = 0xC1;
        m.bytes[(DICT + 401 * 8) as usize] = 0xE1;
        m.bytes[(DICT + 402 * 8) as usize] = 0x00;
        preceded(&mut m, 403, 1000, b"pq", 3);
        put(&mut m, DICT + 404 * 8, &[0x18 | 2, b'a', b'b']);
        preceded(&mut m, 405, 0x30, b"z", 3);
        preceded(&mut m, 0x30, 256, b"0", 2);
        for (sym, end) in [
            (400, End::Data),
            (401, End::Data),
            (402, End::Data),
            (403, End::Data),
            (404, End::Cc(0)),
            (405, End::Cc(0)),
        ] {
            put(&mut m, OP2, &pack(&[sym], 9, 0));
            let mut op = operands(1, 64, 2, 0);
            assert_eq!(expand(&mut m, &mut op), end, "{sym}");
        }
        assert_eq!(&m.bytes[OP1 as usize..OP1 as usize + 4], b"AB0z");
        // The pointer beyond the dictionary: nothing of its entry stored,
        // before the room is checked; a bad entry after it only when the
        // symbol fits.
        let mut m = mem();
        preceded(&mut m, 403, 1000, b"pq", 3);
        preceded(&mut m, 406, 407, b"XYZ", 2);
        m.bytes[(DICT + 407 * 8) as usize] = 0xE0;
        for (sym, len1, end) in [
            (403, 64, End::Data),
            (403, 1, End::Data),
            (406, 4, End::Cc(1)),
            (406, 5, End::Data),
        ] {
            put(&mut m, OP2, &pack(&[sym], 9, 0));
            let mut op = operands(1, len1, 2, 0);
            assert_eq!(expand(&mut m, &mut op), end, "{sym} {len1}");
        }
        assert_eq!(&m.bytes[OP1 as usize..OP1 as usize + 5], b"\xAA\xAAXYZ");
    }

    #[test]
    fn the_entries_and_pointers_at_their_limits() {
        // The last entry of a dictionary that ends with the storage: eight
        // bytes fetched, no more.
        let mut m = mem();
        let at = 0xF000 + 511 * 8;
        put(&mut m, at, &[2, b'z', b'y', 0, 0, 0, 0, 0]);
        put(&mut m, OP2, &pack(&[511], 9, 0));
        let mut op = operands(1, 64, 2, 0);
        op.dictionary = 0xF000;
        assert_eq!(expand(&mut m, &mut op), End::Cc(0));
        assert_eq!(&m.bytes[OP1 as usize..OP1 as usize + 2], b"zy");
        // A predecessor pointer of the dictionary's size (512) is beyond it,
        // whatever lies there.
        let mut m = mem();
        unpreceded(&mut m, 512, b"X");
        preceded(&mut m, 300, 512, b"pq", 1);
        put(&mut m, OP2, &pack(&[300], 9, 0));
        let mut op = operands(1, 64, 2, 0);
        assert_eq!(expand(&mut m, &mut op), End::Data);
        assert_eq!(&m.bytes[OP1 as usize..OP1 as usize + 3], [0xAA; 3]);
        // A predecessor pointer of 13 bits: the entry 5000 of 8K (the CDSS
        // 5) from the entry 300.
        let mut m = Mem {
            bytes: vec![0xAA; 0x30000],
            fence: 0x30000,
        };
        put(&mut m, 0x10000 + 5000 * 8, &[2, b'H', b'i', 0, 0, 0, 0, 0]);
        put(
            &mut m,
            0x10000 + 300 * 8,
            &[
                1 << 5 | (5000 >> 8) as u8,
                5000u16 as u8,
                b'!',
                0,
                0,
                0,
                0,
                2,
            ],
        );
        put(&mut m, OP2, &pack(&[300], 13, 0));
        let mut op = operands(5, 64, 2, 0);
        op.dictionary = 0x10000;
        assert_eq!(expand(&mut m, &mut op), End::Cc(0));
        assert_eq!(&m.bytes[OP1 as usize..OP1 as usize + 3], b"Hi!");
    }

    /// Compression-dictionary entries, as the probe writes them: CCT 0
    /// with ECs; CCT 1 with X, ECs, CPTR and the child character; CCT
    /// above 1 with XXXXX, YY, D's EC, CPTR and the child characters; a
    /// format-0 sibling descriptor.
    fn c0(m: &mut Mem, at: u64, ecs: &[u8]) {
        let mut e = [0u8; 8];
        e[1] = (ecs.len() as u8) << 5;
        e[3..3 + ecs.len()].copy_from_slice(ecs);
        put(m, DICT + at * 8, &e);
    }
    fn c1(m: &mut Mem, at: u64, x: bool, ecs: &[u8], cptr: u16, cc: u8) {
        let mut e = [0u8; 8];
        e[0] = 1 << 5 | u8::from(x) << 4;
        e[1] = (ecs.len() as u8) << 5 | (cptr >> 8) as u8;
        e[2] = cptr as u8;
        e[3..3 + ecs.len()].copy_from_slice(ecs);
        e[3 + ecs.len()] = cc;
        put(m, DICT + at * 8, &e);
    }
    // The entry's fields in their order in the format.
    #[allow(clippy::too_many_arguments)]
    fn cn(m: &mut Mem, at: u64, cct: u8, x: u8, yy: u8, ec: Option<u8>, cptr: u16, ccs: &[u8]) {
        let mut e = [0u8; 8];
        e[0] = cct << 5 | x;
        e[1] = yy << 6 | u8::from(ec.is_some()) << 5 | (cptr >> 8) as u8;
        e[2] = cptr as u8;
        let k = if let Some(c) = ec {
            e[3] = c;
            4
        } else {
            3
        };
        e[k..k + ccs.len()].copy_from_slice(ccs);
        put(m, DICT + at * 8, &e);
    }
    /// A format-1 sibling descriptor: its first half in the compression
    /// dictionary, its second in the expansion dictionary after it (CDSS
    /// 1).
    fn sd1(m: &mut Mem, at: u64, sct: u8, y: u16, scs: &[u8]) {
        let mut e = [0u8; 16];
        e[0] = sct << 4 | (y >> 8) as u8 & 0x0F;
        e[1] = y as u8;
        e[2..2 + scs.len()].copy_from_slice(scs);
        put(m, DICT + at * 8, &e[..8]);
        put(m, DICT + (512 + at) * 8, &e[8..]);
    }
    fn sd0(m: &mut Mem, at: u64, sct: u8, y: u8, scs: &[u8]) {
        let mut e = [0u8; 8];
        e[0] = sct << 5 | y;
        e[1..1 + scs.len()].copy_from_slice(scs);
        put(m, DICT + at * 8, &e);
    }

    /// The probe's dictionary (CDSS 1): A-B (256) -C with DE (257); T with
    /// H (258) and O (259); X with a to e (260-264), a descriptor (265)
    /// with f and g (266, 267); Q with R (268), its EC S and child U (269).
    fn dict1() -> Mem {
        let mut m = Mem {
            bytes: vec![0; 0x10000],
            fence: 0x10000,
        };
        c1(&mut m, 0x41, true, &[], 256, b'B');
        c1(&mut m, 256, true, &[], 257, b'C');
        c0(&mut m, 257, b"DE");
        cn(&mut m, 0x54, 2, 0, 0, None, 258, b"HO");
        cn(&mut m, 0x58, 6, 0, 0, None, 260, b"abcde");
        sd0(&mut m, 265, 2, 0, b"fg");
        c1(&mut m, 0x51, true, &[], 268, b'R');
        c1(&mut m, 268, true, b"S", 269, b'U');
        m
    }

    /// Compresses `text` with the first operand of `len1` bytes (X'AA'
    /// before) from the CBN `cbn`: the end, the operands, the first
    /// operand's first bytes.
    fn comp(m: &mut Mem, text: &[u8], len1: u64, cbn: u32) -> (End<u64>, Operands, Vec<u8>) {
        m.bytes[OP1 as usize..OP1 as usize + 64].fill(0xAA);
        put(m, OP2, text);
        let mut op = operands(1, len1, text.len() as u64, cbn);
        let end = compress(m, &mut op);
        (end, op, m.bytes[OP1 as usize..OP1 as usize + 16].to_vec())
    }

    /// [`comp`] with format-1 descriptors or symbol translation.
    fn comp_with(
        m: &mut Mem,
        text: &[u8],
        format_1: bool,
        translation: Option<u64>,
    ) -> (End<u64>, Operands, Vec<u8>) {
        m.bytes[OP1 as usize..OP1 as usize + 64].fill(0xAA);
        put(m, OP2, text);
        let mut op = operands(1, 64, text.len() as u64, 0);
        op.format_1 = format_1;
        op.translation = translation;
        let end = compress(m, &mut op);
        (end, op, m.bytes[OP1 as usize..OP1 as usize + 16].to_vec())
    }

    fn h(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn compression_as_on_the_oracle() {
        // The probe's part c: the output, the complete bytes and the CBN,
        // the rest of the last byte zeros.
        let mut m = dict1();
        for (text, out, cbn) in [
            (&b"ABCDE"[..], "8080", 1),
            (b"ABCDEABCX", "80C0086580", 4),
            (b"ABAB", "804000", 2),
            (b"THTOTX", "8140CA8580", 4),
            (b"XaXbXeXfXgXh", "82416110A85960D0", 7),
            (b"QRSUQRSQRX", "86C30A2522C0", 5),
            (b"A", "2080", 1),
            (b"AB", "8000", 1),
            (b"ABC", "8010C0", 2),
            (b"ABCD", "8010C880", 3),
        ] {
            let (end, op, bytes) = comp(&mut m, text, 64, 0);
            let want = h(out);
            assert_eq!(end, End::Cc(0), "{text:?}");
            assert_eq!(bytes[..want.len()], want, "{text:?}");
            assert_eq!((op.cbn, op.second_length), (cbn, 0), "{text:?}");
            assert_eq!(
                op.first,
                OP1 + (want.len() as u64 - u64::from(cbn != 0)),
                "{text:?}"
            );
        }
        // The first operand's end: 9 bits a symbol.
        for (len1, out, done) in [
            (1, "AA", 0),
            (2, "2400", 1),
            (3, "241140", 2),
            (4, "24114980", 3),
        ] {
            let (end, op, bytes) = comp(&mut m, b"HELLOW", len1, 0);
            let want = h(out);
            assert_eq!(end, End::Cc(1), "{len1}");
            assert_eq!(bytes[..want.len()], want, "{len1}");
            assert_eq!(op.second_length, 6 - done, "{len1}");
        }
        // From the CBN 5: the five bits before it stay.
        let (end, op, bytes) = comp(&mut m, b"HELLOW", 64, 5);
        assert_eq!((end, op.cbn), (End::Cc(0), 3));
        assert_eq!(bytes[..8], h("A9208A4C2613CAE0"));
        // The second operand's length zero: condition code 0 before the
        // first operand's (of zero).
        let mut op = operands(1, 0, 0, 0);
        assert_eq!(compress(&mut m, &mut op), End::Cc(0));
    }

    #[test]
    fn the_dictionarys_freedoms() {
        // The probe's part e: ACT 4 and 5 compare four and five ECs, 6 and
        // 7 are a data exception.
        for (act, text, out) in [
            (4, &b"KLMNOPQR"[..], "87144A40"),
            (5, b"KLMNOPQR", "871480"),
            (5, b"KLMNOPX", "259309A4E27940B0"),
        ] {
            let mut m = dict1();
            c1(&mut m, 0x4B, true, &[], 270, b'L');
            put(
                &mut m,
                DICT + 270 * 8,
                &[0, act << 5, 0, b'M', b'N', b'O', b'P', b'Q'],
            );
            let (end, _, bytes) = comp(&mut m, text, 64, 0);
            assert_eq!(end, End::Cc(0), "{act}");
            assert_eq!(bytes[..h(out).len()], h(out), "{act}");
        }
        for act in [6, 7] {
            let mut m = dict1();
            c1(&mut m, 0x4B, true, &[], 270, b'L');
            put(
                &mut m,
                DICT + 270 * 8,
                &[0, act << 5, 0, b'M', b'N', b'O', b'P', b'Q'],
            );
            assert_eq!(comp(&mut m, b"KLMNOPQR", 64, 0).0, End::Data, "{act}");
        }
        // CCT 6 with D zero: five and a descriptor; 7 a data exception; D
        // one: CCT 5 four and a descriptor, 6 and 7 a data exception (K an
        // alphabet entry, its EC not compared).
        for (cct, d, text, end, out) in [
            (6, false, &b"KzKa"[..], End::Cc(0), "8A4380"),
            (7, false, b"KzKa", End::Data, ""),
            (5, true, b"KkzKka", End::Cc(0), "259ACF44B35984"),
            (6, true, b"KkzKka", End::Data, ""),
            (7, true, b"KkzKka", End::Data, ""),
        ] {
            let mut m = dict1();
            let ccs: &[u8] = if d { b"abcd" } else { b"abcde" };
            cn(&mut m, 0x4B, cct, 0, 0, d.then_some(b'k'), 270, ccs);
            sd0(&mut m, 270 + ccs.len() as u64, 1, 0, b"z");
            let (e, _, bytes) = comp(&mut m, text, 64, 0);
            assert_eq!(e, end, "{cct} {d}");
            assert_eq!(bytes[..h(out).len()], h(out), "{cct} {d}");
        }
        // An alphabet entry's ACT and D: not compared; D places the child
        // characters.
        let mut m = dict1();
        c0(&mut m, 0x5A, b"zz");
        assert_eq!(comp(&mut m, b"Zzz", 64, 0).2[..4], h("2D1E8F40"));
        let mut m = dict1();
        cn(&mut m, 0x5A, 2, 0, 0, Some(b'y'), 270, b"ab");
        assert_eq!(comp(&mut m, b"Zya", 64, 0).2[..4], h("2D1E4C20"));
        assert_eq!(comp(&mut m, b"Zb", 64, 0).2[..2], h("8780"));
        // X zero: the child taken on its character (B, 256), not its
        // children.
        let mut m = dict1();
        c1(&mut m, 0x41, false, &[], 256, b'B');
        assert_eq!(comp(&mut m, b"ABCDE", 64, 0).2[..5], h("8010C88450"));
        // Identical leading child characters: the next tried; not leading:
        // the matching ends.
        let mut m = dict1();
        cn(&mut m, 0x4B, 2, 0x18, 0, None, 270, b"LL");
        c0(&mut m, 270, b"MN");
        assert_eq!(comp(&mut m, b"KLMNKLX", 64, 0).2[..4], h("8743CB00"));
        let mut m = dict1();
        cn(&mut m, 0x4B, 3, 0x1C, 0, None, 270, b"PLL");
        c0(&mut m, 271, b"MN");
        assert_eq!(comp(&mut m, b"KLMNKLX", 64, 0).2[..5], h("8792C98580"));
        // A child pointer beyond the dictionary (512 entries): a data
        // exception when its entry becomes the parent, with X zero too,
        // whether a child matches or the text ends there (the probe's part
        // n); none with CCT 0, nor for a child taken unexamined.
        for x in [true, false] {
            for cptr in [1000, 512] {
                let mut m = dict1();
                c1(&mut m, 0x41, x, &[], cptr, b'B');
                for text in [&b"ABAB"[..], b"ACAB", b"A"] {
                    assert_eq!(comp(&mut m, text, 64, 0).0, End::Data, "{x} {cptr}");
                }
            }
            let mut m = dict1();
            c1(&mut m, 0x41, x, &[], 256, b'B');
            c1(&mut m, 256, true, &[], 1000, b'C');
            let (e, _, bytes) = comp(&mut m, b"ABDAB", 64, 0);
            if x {
                assert_eq!(e, End::Data);
            } else {
                assert_eq!((e, &bytes[..4]), (End::Cc(0), &h("80112000")[..]));
            }
        }
        let mut m = dict1();
        put(&mut m, DICT + 0x41 * 8, &[0, 0x1F, 0xFF, 0, 0, 0, 0, 0]);
        assert_eq!(comp(&mut m, b"AB", 64, 0).2[..3], h("209080"));
        // A later child beyond: a data exception where the oracle uses the
        // entry there (H113); the first operand full before the parent: no
        // exception.
        let mut m = dict1();
        cn(&mut m, 0x41, 2, 0x18, 0, None, 511, b"BC");
        assert_eq!(comp(&mut m, b"ABAD", 64, 0).2[..4], h("FF904880"));
        assert_eq!(comp(&mut m, b"AC", 64, 0).0, End::Data);
        c1(&mut m, 0x41, true, &[], 1000, b'B');
        assert_eq!(comp(&mut m, b"XA", 2, 0).0, End::Cc(1));
    }

    #[test]
    fn entries_checked_when_fetched() {
        // The probe's part p: an alphabet entry (A) with too many child
        // characters, an ACT of 6 or 7 with CCT 0, of 5 or more with CCT
        // 1: a data exception with A alone too; CCT 2 with YY 3 is none.
        let bad: [[u8; 8]; 6] = [
            [0xE0, 0x01, 0x00, b'B', b'C', b'D', b'E', b'F'],
            [0xC0, 0x21, 0x00, b'Z', b'B', b'C', b'D', b'E'],
            [0xE0, 0x21, 0x00, b'Z', b'B', b'C', b'D', b'E'],
            [0x30, 0xA1, 0x00, b'Q', b'R', b'S', b'T', b'U'],
            [0x30, 0xC1, 0x00, b'Q', b'R', b'S', b'T', b'U'],
            [0x00, 0xE0, 0x00, b'Q', b'R', b'S', b'T', b'U'],
        ];
        for e in bad {
            let mut m = dict1();
            put(&mut m, DICT + 0x41 * 8, &e);
            for text in [&b"A"[..], b"AY", b"AB"] {
                assert_eq!(comp(&mut m, text, 64, 0).0, End::Data, "{e:02X?}");
            }
        }
        let mut m = dict1();
        put(
            &mut m,
            DICT + 0x41 * 8,
            &[0x40, 0xC1, 0x00, b'B', b'C', 0, 0, 0],
        );
        assert_eq!(comp(&mut m, b"AY", 64, 0).2[..3], h("209640"));
        assert_eq!(comp(&mut m, b"AB", 64, 0).2[..2], h("8000"));
        // Part o: a child examined (B, 256) is checked whether its
        // extension characters match, differ or the text ends there; one
        // not examined is taken unread.
        let bad: [[u8; 8]; 6] = [
            [0xE0, 0x01, 0x10, b'Q', b'R', b'S', b'T', b'U'],
            [0xE0, 0x21, 0x10, b'X', b'Q', b'R', b'S', b'T'],
            [0xC0, 0x21, 0x10, b'X', b'Q', b'R', b'S', b'T'],
            [0x20, 0x23, 0xE8, b'X', b'Q', 0, 0, 0],
            [0x00, 0xC0, 0x00, b'X', b'X', b'X', b'X', b'X'],
            [0x30, 0xA1, 0x00, b'X', b'Q', b'R', b'S', b'T'],
        ];
        for e in bad {
            for x in [true, false] {
                let mut m = dict1();
                c1(&mut m, 0x41, x, &[], 256, b'B');
                put(&mut m, DICT + 256 * 8, &e);
                for (text, out) in [
                    (&b"ABXQ"[..], "80160A20"),
                    (b"ABYQ", "80164A20"),
                    (b"AB", "8000"),
                ] {
                    let (end, _, bytes) = comp(&mut m, text, 64, 0);
                    if x {
                        assert_eq!(end, End::Data, "{e:02X?}");
                    } else {
                        assert_eq!(bytes[..h(out).len()], h(out), "{e:02X?}");
                    }
                }
            }
        }
        // A child of CCT 1 with ACT 4, its child character the last byte
        // (its own child pointer, to itself).
        let mut m = dict1();
        c1(&mut m, 0x41, true, &[], 256, b'B');
        put(
            &mut m,
            DICT + 256 * 8,
            &[0x30, 0x81, 0x00, b'X', b'Q', b'R', b'S', b'T'],
        );
        assert_eq!(comp(&mut m, b"ABXQRST", 64, 0).2[..3], h("801500"));
        assert_eq!(comp(&mut m, b"ABY", 64, 0).2[..4], h("20908B20"));
    }

    #[test]
    fn the_ends_of_compression() {
        // The last symbol fills the first operand exactly: condition code
        // 0 at the second operand's end; the bits left of the CBN kept, the
        // byte after the symbol untouched.
        let mut m = dict1();
        let (end, op, bytes) = comp(&mut m, b"A", 2, 7);
        assert_eq!((end, op.first_length, op.cbn), (End::Cc(0), 0, 0));
        assert_eq!(bytes[..3], h("AA41AA"));
        assert_eq!(comp(&mut m, b"A", 64, 2).2[..3], h("8820AA"));
        // The second operand ends before the characters in storage after
        // it: its length counts, for an extension character and for a
        // child.
        put(&mut m, OP2, b"QRS");
        let mut op = operands(1, 64, 2, 0);
        assert_eq!(compress(&mut m, &mut op), End::Cc(0));
        assert_eq!(m.bytes[OP1 as usize..OP1 as usize + 3], h("289480"));
        put(&mut m, OP2, b"AB");
        let mut op = operands(1, 64, 1, 0);
        assert_eq!(compress(&mut m, &mut op), End::Cc(0));
        assert_eq!(m.bytes[OP1 as usize..OP1 as usize + 2], h("2080"));
        // A parent with children at the second operand's last byte: the
        // byte after it is not fetched (it may be inaccessible).
        m.fence = OP2 + 1;
        let mut op = operands(1, 64, 1, 0);
        assert_eq!(compress(&mut m, &mut op), End::Cc(0));
        m.fence = 0x10000;
        // An entry without children (its X bit one) does not fetch the
        // next character: no room for the next symbol is condition code 1
        // with the byte after it inaccessible.
        let mut m = dict1();
        put(&mut m, DICT + 0x41 * 8, &[0x10, 0, 0, 0, 0, 0, 0, 0]);
        put(&mut m, OP2, b"AB");
        m.fence = OP2 + 1;
        let mut op = operands(1, 2, 2, 0);
        assert_eq!(compress(&mut m, &mut op), End::Cc(1));
        // A store that fails ends the execution there.
        let mut m = dict1();
        put(&mut m, OP2, b"AB");
        m.fence = 0xF001;
        let mut op = operands(1, 64, 2, 0);
        op.first = 0xF000;
        assert_eq!(compress(&mut m, &mut op), End::Fault(0xF000));
        assert_eq!((op.second, op.second_length), (OP2, 2));
    }

    #[test]
    fn pointers_of_compression() {
        // A child pointer of 13 bits (CDSS 5, the dictionary at 64K): A's
        // child at 4352, the symbol 4352; with CDSS 4 a pointer of 4096 is
        // beyond the dictionary when A is fetched.
        let mut m = Mem {
            bytes: vec![0; 0x30000],
            fence: 0x30000,
        };
        put(
            &mut m,
            0x10000 + 0x41 * 8,
            &[0x30, 0x11, 0x00, b'B', 0, 0, 0, 0],
        );
        put(&mut m, OP2, b"AB");
        let mut op = operands(5, 64, 2, 0);
        op.dictionary = 0x10000;
        assert_eq!(compress(&mut m, &mut op), End::Cc(0));
        assert_eq!(m.bytes[OP1 as usize..OP1 as usize + 2], h("8800"));
        put(
            &mut m,
            0x10000 + 0x41 * 8,
            &[0x30, 0x10, 0x00, b'B', 0, 0, 0, 0],
        );
        for len in [1, 2] {
            let mut op = operands(4, 64, len, 0);
            op.dictionary = 0x10000;
            assert_eq!(compress(&mut m, &mut op), End::Data, "{len}");
        }
        // A sibling descriptor beyond the dictionary (512 entries), with
        // one in the storage after it; a second child beyond it, not
        // examined: data exceptions (H113).
        let mut m = dict1();
        cn(&mut m, 0x41, 6, 0, 0, None, 507, b"BCDEF");
        put(&mut m, DICT + 512 * 8, &[0x20, b'Z', 0, 0, 0, 0, 0, 0]);
        assert_eq!(comp(&mut m, b"AG", 64, 0).0, End::Data);
        assert_eq!(comp(&mut m, b"AF", 64, 0).2[..2], h("FF80"));
        let mut m = dict1();
        cn(&mut m, 0x41, 2, 0x10, 0, None, 511, b"BC");
        assert_eq!(comp(&mut m, b"AC", 64, 0).0, End::Data);
    }

    #[test]
    fn identical_leading_child_characters() {
        // The probe's part q: K's children L (270, EC P), L (271, EC Q),
        // M, N, O and a descriptor with the sibling L (276): after the two
        // Ls the matching goes on to the descriptor; with five Ls in the
        // parent it ends after the fifth; L, M, L and L, L, M, L: the L
        // after M is tried.
        let mut m = dict1();
        cn(&mut m, 0x4B, 6, 0x1F, 0, None, 270, b"LLMNO");
        c0(&mut m, 270, b"P");
        c0(&mut m, 271, b"Q");
        sd0(&mut m, 275, 1, 0x10, b"L");
        for (text, out) in [(&b"KLZ"[..], "8A1680"), (b"KLP", "8700"), (b"KLQ", "8780")] {
            assert_eq!(comp(&mut m, text, 64, 0).2[..h(out).len()], h(out));
        }
        let mut m = dict1();
        cn(&mut m, 0x4B, 6, 0x1F, 0, None, 270, b"LLLLL");
        for (i, ec) in b"PQRST".iter().enumerate() {
            c0(&mut m, 270 + i as u64, &[*ec]);
        }
        sd0(&mut m, 275, 1, 0x10, b"L");
        assert_eq!(comp(&mut m, b"KLZ", 64, 0).2[..4], h("25930B40"));
        assert_eq!(comp(&mut m, b"KLT", 64, 0).2[..2], h("8900"));
        let mut m = dict1();
        cn(&mut m, 0x4B, 3, 0x1C, 0, None, 270, b"LML");
        c0(&mut m, 270, b"P");
        assert_eq!(comp(&mut m, b"KLZ", 64, 0).2[..3], h("881680"));
        let mut m = dict1();
        cn(&mut m, 0x4B, 4, 0x1E, 0, None, 270, b"LLML");
        c0(&mut m, 270, b"P");
        c0(&mut m, 271, b"Q");
        assert_eq!(comp(&mut m, b"KLZ", 64, 0).2[..3], h("889680"));
        // A child examined with more than one child: D, its one extension
        // character.
        let mut m = dict1();
        cn(&mut m, 256, 2, 0x18, 0, Some(b'X'), 270, b"PQ");
        assert_eq!(comp(&mut m, b"ABXP", 64, 0).2[..2], h("8700"));
        assert_eq!(comp(&mut m, b"ABYP", 64, 0).2[..5], h("20908B2500"));
    }

    #[test]
    fn siblings_of_format_0() {
        // The probe's part f: SCT 0 (seven and another descriptor), the
        // siblings' Y bits, the parent's YY for the sixth and seventh;
        // part m: SCT 7 has seven and no descriptor after them (the
        // oracle goes on to one, H112).
        let base = |m: &mut Mem| cn(m, 0x4B, 6, 0, 0, None, 270, b"abcde");
        let mut m = dict1();
        base(&mut m);
        sd0(&mut m, 275, 0, 0, b"fghijkl");
        sd0(&mut m, 283, 1, 0, b"m");
        c0(&mut m, 276, b"FF");
        assert_eq!(comp(&mut m, b"KmKfFF", 64, 0).2[..5], h("8E4508C460"));
        for (y, text, out) in [
            (0x10, &b"KfFFKfX"[..], "8A12CCC580"),
            (0, b"KfFFKfX", "8A1188D142C0"),
        ] {
            let mut m = dict1();
            base(&mut m);
            sd0(&mut m, 275, 1, y, b"f");
            c0(&mut m, 276, b"FF");
            assert_eq!(comp(&mut m, text, 64, 0).2[..h(out).len()], h(out), "{y}");
        }
        let mut m = dict1();
        base(&mut m);
        sd0(&mut m, 275, 7, 0, b"fghijkl");
        sd0(&mut m, 283, 1, 0, b"m");
        assert_eq!(comp(&mut m, b"KmKf", 64, 0).2[..4], h("259B6280"));
        // The fifth sibling and its Y bit; the sixth sibling of a second
        // descriptor, examined whatever the parent's YY.
        for (y, out) in [(0x01, "8C00"), (0, "8C128940")] {
            let mut m = dict1();
            base(&mut m);
            sd0(&mut m, 275, 5, y, b"fghij");
            c0(&mut m, 280, b"JJ");
            assert_eq!(
                comp(&mut m, b"KjJJ", 64, 0).2[..h(out).len()],
                h(out),
                "{y}"
            );
        }
        let mut m = dict1();
        base(&mut m);
        sd0(&mut m, 275, 0, 0, b"fghijkl");
        sd0(&mut m, 283, 6, 0, b"mnopqr");
        c0(&mut m, 289, b"ZZ");
        assert_eq!(comp(&mut m, b"KrZZ", 64, 0).2[..3], h("9080AA"));
        for (yy, out) in [(0, "8D130991A0"), (1, "8D12CD80")] {
            let mut m = dict1();
            cn(&mut m, 0x4B, 6, 0, yy, None, 270, b"abcde");
            sd0(&mut m, 275, 7, 0, b"fghijkl");
            c0(&mut m, 282, b"LL");
            assert_eq!(
                comp(&mut m, b"KlLLKl", 64, 0).2[..h(out).len()],
                h(out),
                "{yy}"
            );
        }
    }

    #[test]
    fn siblings_of_format_1() {
        // The probe's part f: K's children a-e (270-274) and a format-1
        // descriptor at 275 with f and g; format 0 reads the same entry
        // otherwise.
        let base = |m: &mut Mem| cn(m, 0x4B, 6, 0, 0, None, 270, b"abcde");
        let mut m = dict1();
        base(&mut m);
        sd1(&mut m, 275, 2, 0, b"fg");
        assert_eq!(
            comp_with(&mut m, b"KfKgKaKh", true, None).2[..6],
            h("8A4561C4B340")
        );
        assert_eq!(
            comp(&mut m, b"KfKgKaKh", 64, 0).2[..8],
            h("2599896678712CD0")
        );
        // Fourteen siblings in one descriptor, the 7th to 14th in its
        // second half; SCT 15 and 0: fourteen and another descriptor.
        let scs: Vec<u8> = (b'f'..=b's').collect();
        let mut m = dict1();
        base(&mut m);
        sd1(&mut m, 275, 14, 0, &scs);
        assert_eq!(
            comp_with(&mut m, b"KlKsKt", true, None).2[..5],
            h("8D48496740")
        );
        for sct in [15, 0] {
            let mut m = dict1();
            base(&mut m);
            sd1(&mut m, 275, sct, 0, &scs);
            sd1(&mut m, 290, 1, 0, b"t");
            assert_eq!(
                comp_with(&mut m, b"KsKt", true, None).2[..3],
                h("90C8C0"),
                "{sct}"
            );
        }
        // Part r: the Y bits for siblings 1-12 (f, l, q), the parent's YY
        // for the 13th and 14th (r, s); each with the extension
        // characters ZZ, examined one symbol, else three.
        for (y, yy) in [(0u16, 0u8), (0xFFF, 0), (0, 3), (0xFFF, 3)] {
            let mut m = dict1();
            cn(&mut m, 0x4B, 6, 0, yy, None, 270, b"abcde");
            sd1(&mut m, 275, 14, y, &scs);
            for i in [276, 282, 287, 288, 289] {
                c0(&mut m, i, b"ZZ");
            }
            for (text, examined, unexamined, siblings) in [
                (&b"KfZZ"[..], "8A00", "8A168B40", y),
                (b"KlZZ", "8D00", "8D168B40", y),
                (b"KqZZ", "8F80", "8F968B40", y),
                (b"KrZZ", "9000", "90168B40", u16::from(yy)),
                (b"KsZZ", "9080", "90968B40", u16::from(yy)),
            ] {
                let out = if siblings != 0 { examined } else { unexamined };
                let bytes = comp_with(&mut m, text, true, None).2;
                assert_eq!(bytes[..h(out).len()], h(out), "{y:X} {yy}");
            }
        }
        // A second descriptor's 13th sibling is examined, its 12th by its
        // Y bit.
        let mut m = dict1();
        base(&mut m);
        sd1(&mut m, 275, 15, 0, &scs);
        sd1(&mut m, 290, 14, 0, b"tuvwxyz0123456");
        c0(&mut m, 302, b"ZZ");
        c0(&mut m, 303, b"ZZ");
        assert_eq!(comp_with(&mut m, b"K5ZZ", true, None).2[..2], h("9780"));
        assert_eq!(comp_with(&mut m, b"K4ZZ", true, None).2[..4], h("97168B40"));
    }

    #[test]
    fn symbol_translation() {
        // The probe's part c: the table at 4K, each entry 511 less its
        // index: ABCDE (257) and Q (81) as 254 and 430.
        let mut m = dict1();
        for i in 0..512u64 {
            put(
                &mut m,
                DICT + 0x1000 + 2 * i,
                &(511 - i as u16).to_be_bytes(),
            );
        }
        assert_eq!(
            comp_with(&mut m, b"ABCDEQ", false, Some(0x1000)).2[..3],
            h("7F6B80")
        );
        // Only the rightmost bits of an entry are the symbol.
        put(&mut m, DICT + 0x1000 + 2 * 0x51, &[0xFE, 0x01]);
        assert_eq!(
            comp_with(&mut m, b"Q", false, Some(0x1000)).2[..2],
            h("0080")
        );
        // A table that cannot be fetched (at X'C800', after the
        // operands): the execution ends there.
        m.fence = DICT + 0xC800;
        let fault = DICT + 0xC800 + 2 * 0x51;
        assert_eq!(
            comp_with(&mut m, b"Q", false, Some(0xC800)).0,
            End::Fault(fault)
        );
        m.fence = 0x10000;
        // The dictionary reaches to the table (1.2.1): with the table at
        // 8K, a child at 600 of a CDSS 1 dictionary (H114: the oracle
        // takes 512 entries from the CDSS, a data exception); with it at
        // 2K, one at 300 is beyond the dictionary.
        let mut m = Mem {
            bytes: vec![0; 0x10000],
            fence: 0x10000,
        };
        c1(&mut m, 0x4B, true, &[], 600, b'L');
        for i in 0..1024u64 {
            put(
                &mut m,
                DICT + 0x2000 + 2 * i,
                &(i as u16 & 0x1FF ^ 0x100).to_be_bytes(),
            );
        }
        assert_eq!(
            comp_with(&mut m, b"KLK", false, Some(0x2000)).2[..3],
            h("AC52C0")
        );
        let mut m = dict1();
        c1(&mut m, 0x4B, true, &[], 300, b'L');
        assert_eq!(comp_with(&mut m, b"KLK", false, Some(0x800)).0, End::Data);
    }

    #[test]
    fn the_counts_of_compression() {
        // A chain under a (CDSS 2): 51 children of five characters each
        // (256 characters), then four of one (307-310) and 311; 309 and
        // 310 examine their child or not. 260 characters are a symbol,
        // whether its last child is examined or not; 261 a data exception.
        for (x309, x310, n, end) in [
            (false, false, 260usize, End::Cc(0)),
            (true, false, 260, End::Cc(0)),
            (true, false, 261, End::Data),
            (true, true, 260, End::Cc(0)),
            (true, true, 261, End::Data),
        ] {
            let mut m = Mem {
                bytes: vec![0; 0x10000],
                fence: 0x10000,
            };
            c1(&mut m, 0x61, true, &[], 256, b'a');
            for i in 0..51u16 {
                c1(&mut m, 256 + u64::from(i), true, b"aaaa", 257 + i, b'a');
            }
            c1(&mut m, 307, true, &[], 308, b'a');
            c1(&mut m, 308, true, &[], 309, b'a');
            c1(&mut m, 309, x309, &[], 310, b'a');
            c1(&mut m, 310, x310, &[], 311, b'a');
            put(&mut m, OP2, &vec![b'a'; n]);
            let mut op = operands(2, 64, n as u64, 0);
            assert_eq!(compress(&mut m, &mut op), end, "{x309} {x310} {n}");
        }
        // Children of the character 1 under K: a data exception after the
        // 260th compared (with 285 the oracle crashes, H110).
        for (n, end) in [(260usize, End::Cc(0)), (261, End::Data), (285, End::Data)] {
            let mut m = Mem {
                bytes: vec![0; 0x10000],
                fence: 0x10000,
            };
            let mut at = 256u64;
            cn(&mut m, 0x4B, 6, 0, 0, None, at as u16, &[1; 5]);
            at += 5;
            let mut left = n - 5;
            while left > 0 {
                let k = left.min(7);
                sd0(
                    &mut m,
                    at,
                    if left > 7 { 0 } else { k as u8 },
                    0,
                    &vec![1; k],
                );
                at += 1 + k as u64;
                left -= k;
            }
            put(&mut m, OP2, &[0x4B, 2]);
            let mut op = operands(2, 64, 2, 0);
            assert_eq!(compress(&mut m, &mut op), end, "{n}");
        }
    }

    #[test]
    fn at_most_127_entries() {
        // The chains of 127 and 128 entries (CDSS 2).
        for (len, end) in [(127u64, End::Cc(0)), (128, End::Data)] {
            let mut m = mem();
            unpreceded(&mut m, 256, b"a");
            for i in 1..len {
                preceded(&mut m, 256 + i, (255 + i) as u16, b"b", i as u8);
            }
            put(&mut m, OP2, &pack(&[(255 + len) as u32], 10, 0));
            let mut op = operands(2, 0x200, 2, 0);
            assert_eq!(expand(&mut m, &mut op), end, "{len}");
        }
    }

    #[test]
    fn an_access_exception_after_symbols() {
        // The first operand ends in a fence after 3 bytes: the operands
        // stand after the three symbols done.
        let mut m = mem();
        m.fence = OP1 + 3;
        let mut op = operands(1, 64, 0x3000, 0);
        op.second = 0x100;
        put(&mut m, 0x100, &pack(&[0x41; 6], 9, 0));
        assert_eq!(expand(&mut m, &mut op), End::Fault(OP1 + 3));
        assert_eq!((op.first, op.second, op.cbn), (OP1 + 3, 0x103, 3));
    }
}
