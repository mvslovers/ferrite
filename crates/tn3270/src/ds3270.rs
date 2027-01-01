//! The 3270 data stream on the buffer of a display (GA23-0059-4, "3270
//! Data Stream Programmer's Reference", cited as [DS]; GA23-0061-2, "3274
//! Control Unit Description and Programmer's Guide", [CU]): the write
//! commands with the write control character and the orders, the
//! inbound data of Read Buffer and Read Modified, and the operator's
//! keyboard for the test backend.
//!
//! Extended attributes (SFE, SA, MF types other than the field attribute)
//! are accepted, those a 3274 does not know too (D255); only a display with
//! the extended layer keeps them. The HMC's terminal has it for drawing
//! ([`Screen::with_extended`], D128 step 5), and its inbound data is in
//! field mode ([DS] p. 3-11), as that of a CPC's display without it: Read
//! Buffer gives SF orders and Read Modified SBA orders, never SFE or SA. A
//! CPC's display whose client has extended attributes
//! ([`Screen::with_attributes`], D253) keeps the values it knows, takes the
//! others for the default, and answers in the reply mode the program set.
//! Partitions, structured fields and printers are not modelled.

use ferrite_media::ebcdic;

/// The field attribute bit 2 (X'20'): protected ([DS] Table 4-1).
pub const PROTECTED: u8 = 0x20;
/// The field attribute bit 3 (X'10'): numeric.
pub const NUMERIC: u8 = 0x10;
/// The field attribute bits 4-5 = 11 (X'0C'): nondisplay.
pub const NONDISPLAY: u8 = 0x0C;
/// The field attribute bit 7 (X'01'): modified data tag.
pub const MDT: u8 = 0x01;

/// The AID codes ([DS] Table 3-4, p. 3-9).
pub mod aid {
    /// No AID (display).
    pub const NONE: u8 = 0x60;
    /// ENTER.
    pub const ENTER: u8 = 0x7D;
    /// CLEAR.
    pub const CLEAR: u8 = 0x6D;
    /// PA1.
    pub const PA1: u8 = 0x6C;
    /// PA2.
    pub const PA2: u8 = 0x6E;
    /// PA3.
    pub const PA3: u8 = 0x6B;
    /// SYS REQ / TEST REQ.
    pub const SYSREQ: u8 = 0xF0;
    /// No AID (printer, [CU] Fig. 1-15, p. 1-46).
    pub const PRINTER: u8 = 0xE8;
    /// Structured field: the inbound query replies ([CU] p. 1-49).
    pub const STRUCTURED_FIELD: u8 = 0x88;

    /// The AID of program function key `n` (1 to 24).
    pub const fn pf(n: u8) -> u8 {
        match n {
            1..=9 => 0xF0 + n,
            10..=12 => 0x7A + n - 10,
            13..=21 => 0xC1 + n - 13,
            _ => 0x4A + n - 22,
        }
    }

    /// Whether a read of the AID is a short read: the AID alone.
    pub const fn short(aid: u8) -> bool {
        matches!(aid, PA1 | PA2 | PA3 | CLEAR)
    }
}

/// The 6-bit codes of 12-bit addresses ([DS] Figure D-1).
const CODES: [u8; 64] = [
    0x40, 0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F,
    0x50, 0xD1, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F,
    0x60, 0x61, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x6F,
    0xF0, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x7F,
];

/// A buffer address in the 12-bit coded form ([DS] p. 4-4).
pub fn encode_address(address: u16) -> [u8; 2] {
    [
        CODES[usize::from(address >> 6) & 63],
        CODES[usize::from(address) & 63],
    ]
}

/// The size, in positions, from which a buffer gives its inbound
/// addresses in the 14-bit binary form ([DS] p. 4-4: "If the partition
/// is greater than 4096 characters, then all addresses from that
/// partition are in 14-bit form. If the partition is less than 4096
/// characters, then all addresses are generated in 12-bit form."). The
/// page leaves 4096 itself open; Ferrite gives it the 14-bit form, the
/// first size beyond the 12-bit form's 4095 (D167 Q3b, N78).
pub const BINARY_POSITIONS: u32 = 4096;

/// The most positions a buffer of a 3274 has: the 14-bit addresses
/// ([DS] p. 4-4; D167).
pub const MAX_POSITIONS: u16 = 16384;

/// A buffer address in the 14-bit binary form ([DS] p. 4-4).
pub fn encode_address_14(address: u16) -> [u8; 2] {
    [(address >> 8) as u8 & 0x3F, address as u8]
}

/// Whether a display of `size` (rows, columns) can take a client of it
/// as its alternate size (D167 Q2): at least 24 rows and 80 columns, at
/// most [`MAX_POSITIONS`] positions.
pub fn usable_size(size: (u16, u16)) -> bool {
    let (rows, columns) = size;
    rows >= 24 && columns >= 80 && u32::from(rows) * u32::from(columns) <= u32::from(MAX_POSITIONS)
}

/// The size in a client's query reply (AID X'88' and its query reply
/// structured fields, [CU] pp. 1-49 to 1-58), rows and columns: the
/// alternate size of its Implicit Partition (QR X'A6'), else the width
/// and height of its Usable Area (QR X'81'); `None` without either or
/// for a record that is no query reply (D167 Q2).
pub fn reply_size(record: &[u8]) -> Option<(u16, u16)> {
    let (mut usable, mut implicit) = (None, None);
    let word = |b: &[u8], at: usize| Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]));
    for sf in query_replies(record) {
        match sf[3] {
            // Usable Area: flags in bytes 4-5, then width and height.
            0x81 => usable = word(sf, 6).zip(word(sf, 8)).map(|(w, h)| (h, w)),
            // Implicit Partition: flags in bytes 4-5, then the
            // self-defining parameter X'01' (length, X'01', reserved),
            // the default width and height and the alternate's.
            0xA6 if sf.get(7) == Some(&0x01) => {
                implicit = word(sf, 13).zip(word(sf, 15)).map(|(w, h)| (h, w));
            }
            _ => {}
        }
    }
    implicit.or(usable)
}

/// The codes of the query replies in a client's record with the AID X'88',
/// each once in the order they come, and the number of bytes at its end that
/// hold no whole structured field.
pub fn reply_codes(record: &[u8]) -> (Vec<u8>, usize) {
    let (replies, rest) = split_replies(record);
    let mut codes = Vec::new();
    for sf in replies {
        if !codes.contains(&sf[3]) {
            codes.push(sf[3]);
        }
    }
    (codes, rest.len())
}

/// The query replies (X'81') of a client's record with the AID X'88', each
/// a structured field with its length; none for another record.
fn query_replies(record: &[u8]) -> Vec<&[u8]> {
    split_replies(record).0
}

/// Whether a client's record has a query reply.
pub fn is_query_reply(record: &[u8]) -> bool {
    !query_replies(record).is_empty()
}

/// [`query_replies`], and the bytes after the last whole structured field. A
/// length of zero "causes the structured field to be treated as the last
/// structured field in the transmission", "whether outbound or inbound"
/// ([CU] p. 1-26): it has the rest of the record.
fn split_replies(record: &[u8]) -> (Vec<&[u8]>, &[u8]) {
    let mut rest = record.strip_prefix(&[aid::STRUCTURED_FIELD]).unwrap_or(&[]);
    let mut replies = Vec::new();
    while rest.len() >= 4 {
        let length = match u16::from_be_bytes([rest[0], rest[1]]) {
            0 => rest.len(),
            n => usize::from(n),
        };
        if length < 4 || length > rest.len() {
            break;
        }
        let (sf, after) = rest.split_at(length);
        if sf[2] == 0x81 {
            replies.push(sf);
        }
        rest = after;
    }
    (replies, rest)
}

/// What a client with extended attributes can show, by its query reply
/// (D253).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    /// It shows the colours: a 3279; else a 3278, which takes the colours
    /// and shows none.
    pub color: bool,
    /// It takes Graphic Escape: the APL/Text characters.
    pub graphic_escape: bool,
    /// The colours (type X'42') its reply names.
    pub colors: Vec<u8>,
    /// The highlighting (type X'41') its reply names.
    pub highlights: Vec<u8>,
    /// Its loadable symbol sets, if it takes Load Programmed Symbols.
    pub symbols: Option<Symbols>,
}

/// The loadable symbol sets of a display ([CU] pp. 1-29 to 1-33, 1-55,
/// 1-56; D254): what its client takes, and the control unit's record of the
/// sets that programs loaded. The symbols themselves are the client's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Symbols {
    /// The client takes Load PS with its extension.
    pub extension: bool,
    /// The client takes compressed symbols (type 2).
    pub compressed: bool,
    /// The loadable storages, by number.
    pub storages: Vec<SymbolStorage>,
}

/// A loadable storage of a display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolStorage {
    /// Its number, X'02' to X'07'.
    pub number: u8,
    /// It has three planes, for symbols of more than one colour.
    pub triple: bool,
    /// The set may not be compared with a printer's: byte 8, bit 1 of the
    /// last load.
    no_comparison: bool,
    /// The ID of the set in it, [`NO_SET`] for none.
    set: u8,
}

/// The set ID of a storage without a set.
const NO_SET: u8 = 0xFF;

/// The bytes of a symbol in Load PS of type 1: 9 by 16 dots.
const SYMBOL: usize = 18;

/// The last code point of a symbol set.
const LAST_CODE: u8 = 0xFE;

impl Symbols {
    /// The loadable sets of a client by its query reply Symbol Sets `sf`
    /// ([CU] pp. 1-55, 1-56): `None` if it does not take Load PS of type 1
    /// or names no loadable storage. No storage has a set yet.
    fn of(sf: &[u8]) -> Option<Self> {
        let flags = *sf.get(4)?;
        let types = *sf.get(8)?;
        let length = usize::from(*sf.get(12)?);
        if flags & 0x20 == 0 || types & 0x40 == 0 || length < 3 {
            return None;
        }
        let mut storages: Vec<SymbolStorage> = Vec::new();
        for d in sf[13..].chunks_exact(length) {
            if matches!(d[0], 0x02..=0x07)
                && d[1] & 0x80 != 0
                && storages.iter().all(|s| s.number != d[0])
            {
                storages.push(SymbolStorage {
                    number: d[0],
                    triple: d[1] & 0x40 != 0,
                    no_comparison: false,
                    set: NO_SET,
                });
            }
        }
        storages.sort_by_key(|s| s.number);
        (!storages.is_empty()).then_some(Self {
            extension: flags & 0x10 != 0,
            compressed: types & 0x20 != 0,
            storages,
        })
    }

    /// Frees every storage with a set: the Load PS fields that free them at
    /// the client, whose symbols they clear too.
    fn free(&mut self) -> Vec<Vec<u8>> {
        let loaded = self.storages.iter_mut().filter(|s| s.set != NO_SET);
        loaded
            .map(|s| {
                s.set = NO_SET;
                s.no_comparison = false;
                vec![0x00, 0x07, 0x06, 0x41, NO_SET, 0x41, s.number]
            })
            .collect()
    }

    /// Load PS (X'06'), the structured field `sf` with its length: the
    /// field for the client, and whether it was valid to its end. Refused
    /// before it alters a storage, it is not for the client, and the sets
    /// stay. An error in the symbols (a last one that is not whole, or one
    /// beyond code point X'FE') comes after those before it are loaded: the
    /// field for the client ends with them, and the set has its ID ([CU]
    /// p. 1-31, [DS] pp. 5-18, 5-22). Compressed symbols go to the client
    /// unchecked, but for a field too long for its length (N128).
    fn load(&mut self, sf: &[u8]) -> Result<(Vec<u8>, bool), OperationCheck> {
        // Byte 3: bit 0 the extension, bit 1 clear, bit 2 skip
        // suppression, bit 3 zero, bits 4-7 the type.
        let &[_, _, _, flags, set, code, number, ..] = sf else {
            return Err(OperationCheck);
        };
        let compressed = match flags & 0x1F {
            0x01 => false,
            0x02 if self.compressed => true,
            _ => return Err(OperationCheck),
        };
        if !matches!(set, 0x40..=0xEF | NO_SET) || !matches!(code, 0x41..=LAST_CODE) {
            return Err(OperationCheck);
        }
        let at = self
            .storages
            .iter()
            .position(|s| s.number == number)
            .ok_or(OperationCheck)?;
        let mut header = 7;
        // The parameters of the extension, bytes 8 to 12; those left out
        // are zero, and a zero for the slot's width or height is the
        // 3274's own, each by itself ([CU] pp. 1-32, 1-33).
        let mut p = [0u8; 5];
        if flags & 0x80 != 0 {
            let length = usize::from(*sf.get(header).ok_or(OperationCheck)?);
            if !self.extension || !matches!(length, 1..=6) || sf.len() < header + length {
                return Err(OperationCheck);
            }
            p[..length - 1].copy_from_slice(&sf[header + 1..header + length]);
            header += length;
        }
        let [kind, width, height, reserved, plane] = p;
        if kind & 0x1F != 0
            || !matches!(width, 0x00 | 0x09)
            || !matches!(height, 0x00 | 0x10)
            || reserved != 0
            || !matches!(plane, 0 | 1 | 2 | 4)
            || (plane != 0 && !self.storages[at].triple)
        {
            return Err(OperationCheck);
        }
        let symbols = &sf[header..];
        let (loaded, complete) = if compressed {
            (symbols.len(), true)
        } else {
            let room = usize::from(LAST_CODE - code) + 1;
            let loaded = (symbols.len() / SYMBOL).min(room) * SYMBOL;
            (loaded, loaded == symbols.len())
        };
        // The last field of a Write Structured Field may be longer than a
        // length can say. No set needs that, compressed ones included.
        let end = header + loaded;
        let length = u16::try_from(end).map_err(|_| OperationCheck)?;
        // The set is in one storage: another that had its ID is free ([DS]
        // p. 5-22).
        for s in &mut self.storages {
            if s.set == set {
                s.set = NO_SET;
            }
        }
        self.storages[at].set = set;
        self.storages[at].no_comparison = kind & 0x40 != 0;
        let mut field = length.to_be_bytes().to_vec();
        field.extend_from_slice(&sf[2..end]);
        Ok((field, complete))
    }
}

/// The extended attributes a client's query reply names ([CU] pp. 1-51 to
/// 1-56): `None` without a Color (X'86') or Highlighting (X'87') reply,
/// for a display without an extended attribute buffer.
pub fn reply_attributes(record: &[u8]) -> Option<Attributes> {
    let mut found = None;
    let mut graphic_escape = false;
    let mut symbols = None;
    // The pairs of attribute value and action from `at` on, the number
    // `n` of them given.
    let pairs = |sf: &[u8], n: Option<&u8>, at: usize| -> Vec<(u8, u8)> {
        sf.get(at..)
            .unwrap_or(&[])
            .as_chunks::<2>()
            .0
            .iter()
            .take(n.map_or(0, |&n| usize::from(n)))
            .map(|&[value, action]| (value, action))
            .collect()
    };
    for sf in query_replies(record) {
        match sf[3] {
            0x85 => {
                graphic_escape = sf.get(4).is_some_and(|f| f & 0x80 != 0);
                symbols = Symbols::of(sf);
            }
            0x86 => {
                let a: &mut Attributes = found.get_or_insert_default();
                let named = pairs(sf, sf.get(5), 6);
                a.color = named
                    .iter()
                    .any(|&(v, action)| matches!(v, 0xF1..=0xF7) && action != 0);
                a.colors = named.iter().map(|p| p.0).collect();
            }
            0x87 => {
                let a: &mut Attributes = found.get_or_insert_default();
                a.highlights = pairs(sf, sf.get(4), 5).iter().map(|p| p.0).collect();
            }
            _ => {}
        }
    }
    found.map(|a| Attributes {
        graphic_escape,
        symbols,
        ..a
    })
}

impl Attributes {
    /// Whether the control unit knows the value of an attribute type: of
    /// the highlighting and the colours the default, what its own query
    /// reply names and what the client's named (D253, N127); of the
    /// character sets the base set, a loaded one, and in SA (`character`)
    /// the APL/Text set with graphic escape. The values of the other types,
    /// which no read gives, are not looked at.
    fn knows(&self, kind: u8, value: u8, character: bool) -> bool {
        match kind {
            0x41 => {
                matches!(value, 0x00 | 0xF0 | 0xF1 | 0xF2 | 0xF4)
                    || self.highlights.contains(&value)
            }
            0x42 => matches!(value, 0x00 | 0xF1..=0xF7) || self.colors.contains(&value),
            0x43 => match value {
                0x00 => true,
                APL_TEXT => character && self.graphic_escape,
                0x40..=0xEF => self
                    .symbols
                    .iter()
                    .flat_map(|s| &s.storages)
                    .any(|s| s.set == value),
                _ => false,
            },
            _ => true,
        }
    }
}

/// The set ID of the APL/Text characters ([CU] pp. 1-42, 1-56): the one a
/// Graphic Escape names.
const APL_TEXT: u8 = 0xF1;

/// Whether `c` is a character a Graphic Escape can name ([DS] p. 4-9).
fn graphic(c: u8) -> bool {
    matches!(c, 0x40..=0xFE)
}

/// The query reply Usable Area (X'81') of a 3278, with `color` of a 3279,
/// whose alternate size is `size`, rows and columns, without the AID ([CU]
/// pp. 1-49 to 1-58).
/// Xr, Yr, AW and AH are the models' ([CU] p. 1-54); another size takes
/// them from the models (D167, N78): Xr of model 5 beyond 80 columns, AH
/// X'10' within 32 rows of 80 columns (models 2, 3). A 3279 of any size
/// has the values of its models 2 and 3 (N127). Byte 4 is X'01'
/// (12/14-bit addressing), a model choice where the manual prints no
/// literal.
pub fn usable_area((rows, columns): (u16, u16), color: bool) -> Vec<u8> {
    let xr: u32 = if color {
        0x000A_02E5
    } else if columns > 80 {
        0x0001_0071
    } else {
        0x0002_0089
    };
    let yr: u32 = if color { 0x0002_006F } else { 0x0002_0085 };
    let ah: u8 = if rows <= 32 && columns <= 80 && !color {
        0x10
    } else {
        0x0C
    };
    let mut r = vec![0x00, 0x17, 0x81, 0x81, 0x01, 0x00];
    r.extend_from_slice(&columns.to_be_bytes());
    r.extend_from_slice(&rows.to_be_bytes());
    r.push(0x00);
    r.extend_from_slice(&xr.to_be_bytes());
    r.extend_from_slice(&yr.to_be_bytes());
    r.extend_from_slice(&[0x09, ah]);
    r.extend_from_slice(&(rows * columns).to_be_bytes());
    r
}

/// The query reply Implicit Partition (X'A6') of a 3278 whose alternate
/// size is `size`, rows and columns: the default size 24 by 80 and the
/// alternate ([CU] pp. 1-49 to 1-58).
pub fn implicit_partition((rows, columns): (u16, u16)) -> Vec<u8> {
    let mut r = vec![0x00, 0x11, 0x81, 0xA6, 0x00, 0x00, 0x0B, 0x01, 0x00];
    for v in [80u16, 24, columns, rows] {
        r.extend_from_slice(&v.to_be_bytes());
    }
    r
}

/// The query replies of a 3274 for a display with an extended attribute
/// buffer, without the AID ([CU] pp. 1-49 to 1-58): Color, Highlighting,
/// Usable Area, Reply Modes, Symbol Sets and Implicit Partition; no
/// Summary, which the 3274 does not have. Color is the 3279's or the
/// 3278's (p. 1-51); Symbol Sets has the APL/Text set with graphic escape
/// (D253), and the loadable storages with the sets in them (D254).
pub fn attribute_replies(size: (u16, u16), a: &Attributes) -> Vec<u8> {
    let mut r = Vec::new();
    let mut sf = |body: &[u8]| {
        r.extend_from_slice(&(body.len() as u16 + 2).to_be_bytes());
        r.extend_from_slice(body);
    };
    let mut color = vec![0x81, 0x86, 0x00, 0x08, 0x00, 0xF4];
    for c in 0xF1..=0xF7 {
        color.extend_from_slice(&[c, if a.color { c } else { 0x00 }]);
    }
    sf(&color);
    sf(&[
        0x81, 0x87, 0x04, 0x00, 0xF0, 0xF1, 0xF1, 0xF2, 0xF2, 0xF4, 0xF4,
    ]);
    sf(&usable_area(size, a.color)[2..]);
    sf(&[0x81, 0x88, 0x00, 0x01, 0x02]);
    let mut flags = if a.graphic_escape { 0x80 } else { 0x00 };
    let mut types = 0x00;
    if let Some(s) = &a.symbols {
        flags |= if s.extension { 0x30 } else { 0x20 };
        types = if s.compressed { 0x60 } else { 0x40 };
    }
    let mut sets = vec![
        0x81, 0x85, flags, 0x00, 0x09, 0x10, types, 0x00, 0x00, 0x00, 0x03,
    ];
    sets.extend_from_slice(&[0x00, 0x00, 0x00]);
    if a.graphic_escape {
        sets.extend_from_slice(&[0x01, 0x00, APL_TEXT]);
    }
    for s in a.symbols.iter().flat_map(|s| &s.storages) {
        let triple = if s.triple { 0x40 } else { 0x00 };
        let no_comparison = if s.no_comparison { 0x10 } else { 0x00 };
        sets.extend_from_slice(&[s.number, 0x80 | triple | no_comparison, s.set]);
    }
    sf(&sets);
    sf(&implicit_partition(size)[2..]);
    r
}

/// A buffer address: 14-bit binary when bits 0-1 of the first byte are
/// 00, 12-bit coded when 01 or 11; 10 is reserved.
pub fn decode_address(b0: u8, b1: u8) -> Option<u16> {
    match b0 >> 6 {
        0 => Some(u16::from(b0 & 0x3F) << 8 | u16::from(b1)),
        2 => None,
        _ => Some(u16::from(b0 & 0x3F) << 6 | u16::from(b1 & 0x3F)),
    }
}

/// The 3278 models and their screen sizes ([CU] p. 1-20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// 24x80.
    M2,
    /// 24x80, alternate 32x80.
    M3,
    /// 24x80, alternate 43x80.
    M4,
    /// 24x80, alternate 27x132.
    M5,
}

impl Model {
    /// The model of a 3278 by its number, 2 to 5.
    pub fn from_number(n: u8) -> Option<Self> {
        match n {
            2 => Some(Self::M2),
            3 => Some(Self::M3),
            4 => Some(Self::M4),
            5 => Some(Self::M5),
            _ => None,
        }
    }

    /// The model's number, 2 to 5.
    pub fn number(self) -> u8 {
        match self {
            Self::M2 => 2,
            Self::M3 => 3,
            Self::M4 => 4,
            Self::M5 => 5,
        }
    }

    /// The alternate size, rows and columns.
    pub fn alternate(self) -> (u16, u16) {
        match self {
            Self::M2 => (24, 80),
            Self::M3 => (32, 80),
            Self::M4 => (43, 80),
            Self::M5 => (27, 132),
        }
    }
}

/// A position of the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// A character (EBCDIC), X'00' for a null.
    Char(u8),
    /// A field attribute.
    Attribute(u8),
}

/// The write commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteCommand {
    /// Write: the buffer is not erased.
    Write,
    /// Erase/Write: the default size.
    EraseWrite,
    /// Erase/Write Alternate: the alternate size.
    EraseWriteAlternate,
}

/// Where a Write without an SBA after the WCC starts ([CU] pp. 1-16 to
/// 1-18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// At the cursor: unchained, or chained from Select, EAU, No-op or
    /// Sense.
    Cursor,
    /// At the current buffer address: chained from a read or a write.
    Current,
}

/// A write that the display cannot perform: operation check ([CU] p.
/// 1-73), with the changes made so far kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationCheck;

/// The keyboard input was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputInhibited;

/// Why the keyboard of the HMC's terminal refused a key: the
/// input-inhibited conditions the operator causes ([CU] pp. B-10, B-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// "An attempt has been made to enter, insert, erase, or delete a
    /// character when the cursor is in a protected field or at an
    /// attribute location" (Go Elsewhere).
    GoElsewhere,
    /// "The operator has attempted to enter too much information into a
    /// field" (More Than): an insert into a field without a null.
    MoreThan,
}

/// The extended attributes of a position ([DS] pp. 4-14 to 4-21): at a
/// field attribute its extended field attributes, at a character its
/// character attributes (validation and outlining are a field's only).
/// X'00' is each one's default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extended {
    /// Extended highlighting, type X'41'.
    pub highlight: u8,
    /// Foreground colour, type X'42'.
    pub foreground: u8,
    /// Character set, type X'43'.
    pub charset: u8,
    /// Background colour, type X'45'.
    pub background: u8,
    /// Transparency, type X'46'.
    pub transparency: u8,
    /// Field validation, type X'C1'.
    pub validation: u8,
    /// Field outlining, type X'C2'.
    pub outlining: u8,
}

impl Extended {
    /// Sets the attribute of type `kind`; type X'00' (SA only) resets
    /// all the character attributes ([DS] p. 4-17).
    fn set(&mut self, kind: u8, value: u8) {
        match kind {
            0x00 => *self = Self::default(),
            0x41 => self.highlight = value,
            0x42 => self.foreground = value,
            0x43 => self.charset = value,
            0x45 => self.background = value,
            0x46 => self.transparency = value,
            0xC1 => self.validation = value,
            0xC2 => self.outlining = value,
            _ => {}
        }
    }
}

/// The reply mode of a display with an extended attribute buffer: what
/// its reads give of the attributes ([DS] pp. 3-11 to 3-13, 5-61; [CU] p.
/// 1-34).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ReplyMode {
    /// Field mode: SF orders in Read Buffer, no other attribute.
    #[default]
    Field,
    /// Extended field mode: SFE orders in Read Buffer.
    ExtendedField,
    /// Character mode: as extended field mode, and SA orders for the
    /// character attributes of the types given, in both reads.
    Character(CharacterTypes),
}

/// The attribute types that a Set Reply Mode of character mode names, each
/// once however often the program names it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CharacterTypes {
    /// Highlighting, X'41'.
    highlight: bool,
    /// Color, X'42'.
    foreground: bool,
    /// The character set, X'43'.
    charset: bool,
}

impl CharacterTypes {
    /// The types in `types`: another than the three is an operation check.
    fn of(types: &[u8]) -> Result<Self, OperationCheck> {
        let mut named = Self::default();
        for t in types {
            match t {
                0x41 => named.highlight = true,
                0x42 => named.foreground = true,
                0x43 => named.charset = true,
                _ => return Err(OperationCheck),
            }
        }
        Ok(named)
    }

    /// Whether the program named the type `kind`.
    fn contains(self, kind: u8) -> bool {
        match kind {
            0x41 => self.highlight,
            0x42 => self.foreground,
            0x43 => self.charset,
            _ => false,
        }
    }

    /// The types named, in ascending order.
    pub fn list(self) -> Vec<u8> {
        (0x41..=0x43).filter(|&t| self.contains(t)).collect()
    }
}

/// The extended layer of a display: what it keeps beyond a display without
/// an extended attribute buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Layer {
    /// Each position's extended attributes.
    cells: Vec<Extended>,
    /// The character attributes of SA orders, applied to the characters
    /// that follow: back to the defaults at each write command, CLEAR and
    /// power-on ([DS] p. 4-5).
    current: Extended,
    /// An extended colour (type X'42') was written since base colour was
    /// last enabled: a 3279 then shows the fields without a colour of
    /// their own in green, and white if intensified, instead of the four
    /// base colours ([CU] p. 2-10, Note 1).
    color: bool,
    /// The reply mode of a CPC's display and what its client can show;
    /// `None` for the HMC's terminal, which knows field mode only and
    /// takes every value.
    unit: Option<(ReplyMode, Attributes)>,
}

impl Layer {
    /// The reply mode back to field mode.
    fn field_mode(&mut self) {
        if let Some(unit) = &mut self.unit {
            unit.0 = ReplyMode::Field;
        }
    }
}

/// The buffer of a display and its keyboard, or of a printer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    /// The default and the alternate size, rows and columns.
    sizes: [(u16, u16); 2],
    alternate: bool,
    buffer: Vec<Cell>,
    cursor: u16,
    address: u16,
    /// The keyboard is locked (System Lock after an AID).
    pub keyboard_locked: bool,
    /// The AID of the last operator action, [`aid::NONE`] after a reset.
    pub aid: u8,
    /// The AID without an operator action: [`aid::NONE`] for a display,
    /// [`aid::PRINTER`] for a printer.
    no_aid: u8,
    /// The alarm sounded since it was last cleared.
    pub alarm: bool,
    /// The extended attributes, for a display that keeps them.
    layer: Option<Box<Layer>>,
}

impl Screen {
    /// A display after power-on: the buffer nulled, the default size.
    pub fn new(model: Model) -> Self {
        Self::with_sizes((24, 80), model.alternate())
    }

    /// A buffer of the default size `default` and the alternate size
    /// `alternate`, rows and columns: a printer's ([CU] p. 1-20), or a
    /// display of its client's size (D167).
    pub fn with_sizes(default: (u16, u16), alternate: (u16, u16)) -> Self {
        Self {
            sizes: [default, alternate],
            alternate: false,
            buffer: vec![Cell::Char(0); usize::from(default.0 * default.1)],
            cursor: 0,
            address: 0,
            keyboard_locked: false,
            aid: aid::NONE,
            no_aid: aid::NONE,
            alarm: false,
            layer: None,
        }
    }

    /// The display with the extended layer: it keeps the extended field
    /// attributes and the character attributes the writes give (the HMC's
    /// terminal). What it reads inbound is the same as without.
    pub fn with_extended(mut self) -> Self {
        self.layer = Some(Box::new(Layer {
            cells: vec![Extended::default(); self.buffer.len()],
            current: Extended::default(),
            color: false,
            unit: None,
        }));
        self
    }

    /// The display with an extended attribute buffer, a CPC's, whose
    /// client can show `attributes`: it keeps the attributes as
    /// [`Self::with_extended`] does, a value it does not know as the
    /// default (D255), and gives them inbound as its reply mode says
    /// (D253).
    pub fn with_attributes(self, attributes: Attributes) -> Self {
        let mut s = self.with_extended();
        if let Some(l) = &mut s.layer {
            l.unit = Some((ReplyMode::Field, attributes));
        }
        s
    }

    /// What the client of a display with an extended attribute buffer can
    /// show; `None` for a display without.
    pub fn attributes(&self) -> Option<&Attributes> {
        self.layer.as_ref()?.unit.as_ref().map(|u| &u.1)
    }

    /// The reply mode: field mode without an extended attribute buffer.
    pub fn reply_mode(&self) -> &ReplyMode {
        const FIELD: &ReplyMode = &ReplyMode::Field;
        self.layer
            .as_ref()
            .and_then(|l| l.unit.as_ref())
            .map_or(FIELD, |u| &u.0)
    }

    /// Set Reply Mode ([CU] pp. 1-34, 1-35), its mode and the attribute
    /// types of character mode; another type than X'41', X'42' and X'43'
    /// is an operation check. It holds until it is set again, CLEAR, an
    /// Erase/Write or Erase/Write Alternate whose WCC has the reset bit
    /// (Figure 1-10, p. 1-19), or a system reset
    /// ([`Self::reset_reply_mode`]). Without effect on a display without an
    /// extended attribute buffer.
    pub fn set_reply_mode(&mut self, mode: u8, types: &[u8]) -> Result<(), OperationCheck> {
        let Some(unit) = self.layer.as_mut().and_then(|l| l.unit.as_mut()) else {
            return Ok(());
        };
        unit.0 = match mode {
            0x00 => ReplyMode::Field,
            0x01 => ReplyMode::ExtendedField,
            0x02 => ReplyMode::Character(CharacterTypes::of(types)?),
            _ => return Err(OperationCheck),
        };
        Ok(())
    }

    /// The reply mode after a system reset: field mode, as the program that
    /// set another is gone (N127). Whether it was another.
    pub fn reset_reply_mode(&mut self) -> bool {
        let other = *self.reply_mode() != ReplyMode::Field;
        if let Some(l) = &mut self.layer {
            l.field_mode();
        }
        other
    }

    /// Frees the storages that programs loaded: the structured fields that
    /// do so at the client.
    pub fn free_symbols(&mut self) -> Vec<Vec<u8>> {
        self.layer
            .as_mut()
            .and_then(|l| l.unit.as_mut())
            .and_then(|u| u.1.symbols.as_mut())
            .map_or_else(Vec::new, Symbols::free)
    }

    /// Load PS (X'06'), the structured field `field` with its length: what
    /// of it is for the client, and whether it was valid to its end (as
    /// `Symbols::load`; [CU] pp. 1-29 to 1-33). An operation check for a
    /// display whose client does not take it.
    pub fn load_symbols(&mut self, field: &[u8]) -> Result<(Vec<u8>, bool), OperationCheck> {
        self.layer
            .as_mut()
            .and_then(|l| l.unit.as_mut())
            .and_then(|u| u.1.symbols.as_mut())
            .ok_or(OperationCheck)?
            .load(field)
    }

    /// The extended attributes at `address`: all defaults without the
    /// extended layer.
    pub fn extended(&self, address: u16) -> Extended {
        self.layer
            .as_ref()
            .map_or_else(Extended::default, |l| l.cells[usize::from(address)])
    }

    /// Whether an extended colour was written since base colour was last
    /// enabled ([CU] p. 2-10, Note 1); false without the extended layer.
    pub fn extended_color(&self) -> bool {
        self.layer.as_ref().is_some_and(|l| l.color)
    }

    /// Sets the extended attributes at `address`, with the extended layer.
    fn set_extended(&mut self, address: u16, e: Extended) {
        if let Some(l) = &mut self.layer {
            l.cells[usize::from(address)] = e;
        }
    }

    /// A null at `address`, its character attributes the defaults.
    fn null(&mut self, address: u16) {
        self.buffer[usize::from(address)] = Cell::Char(0);
        self.set_extended(address, Extended::default());
    }

    /// The CLEAR key's reset of the extended layer: the SA's set, base
    /// colour and the reply mode ([DS] p. 4-5; [CU] p. 2-10, Figure 1-10).
    fn clear_layer(&mut self) {
        if let Some(l) = &mut self.layer {
            l.current = Extended::default();
            l.color = false;
            l.field_mode();
        }
    }

    /// The buffer of a printer ([CU] pp. 1-20, 2-51): no keyboard, so the
    /// AID is always the printer's.
    pub fn printer(default: (u16, u16), alternate: (u16, u16)) -> Self {
        let mut s = Self::with_sizes(default, alternate);
        s.aid = aid::PRINTER;
        s.no_aid = aid::PRINTER;
        s
    }

    /// Back to the default size, as at power-on or a system reset ([CU]
    /// p. 1-20): as an Erase/Write without data if the alternate size was
    /// in effect. Whether it was.
    pub fn default_size(&mut self) -> bool {
        let alternate = self.alternate;
        if alternate {
            self.erase(false);
            self.clear_layer();
        }
        alternate
    }

    /// The alternate size, rows and columns.
    pub fn alternate_size(&self) -> (u16, u16) {
        self.sizes[1]
    }

    /// An inbound address: the 14-bit binary form for a buffer of
    /// [`BINARY_POSITIONS`] positions or more in the size in effect, else
    /// the 12-bit coded form ([DS] p. 4-4, D-1; D167 Q3b).
    fn inbound_address(&self, address: u16) -> [u8; 2] {
        if u32::from(self.len()) >= BINARY_POSITIONS {
            encode_address_14(address)
        } else {
            encode_address(address)
        }
    }

    /// The size in effect, rows and columns.
    pub fn size(&self) -> (u16, u16) {
        self.sizes[usize::from(self.alternate)]
    }

    fn len(&self) -> u16 {
        self.buffer.len() as u16
    }

    fn next(&self, address: u16) -> u16 {
        (address + 1) % self.len()
    }

    /// The cursor address.
    pub fn cursor(&self) -> u16 {
        self.cursor
    }

    /// The position at `address`.
    pub fn cell(&self, address: u16) -> Cell {
        self.buffer[usize::from(address)]
    }

    /// Erases the buffer for the size given: nulls, cursor and address 0.
    fn erase(&mut self, alternate: bool) {
        self.alternate = alternate;
        let (rows, cols) = self.size();
        self.buffer = vec![Cell::Char(0); usize::from(rows * cols)];
        self.cursor = 0;
        self.address = 0;
        if let Some(l) = &mut self.layer {
            l.cells = vec![Extended::default(); self.buffer.len()];
            l.current = Extended::default();
        }
    }

    /// The attribute address of the field holding `address`, if the
    /// screen is formatted.
    fn field(&self, address: u16) -> Option<u16> {
        let n = self.len();
        (0..n)
            .map(|i| (address + n - i) % n)
            .find(|&a| matches!(self.cell(a), Cell::Attribute(_)))
    }

    fn attribute(&self, address: u16) -> Option<u8> {
        self.field(address).map(|a| match self.cell(a) {
            Cell::Attribute(v) => v,
            Cell::Char(_) => 0,
        })
    }

    fn formatted(&self) -> bool {
        self.buffer.iter().any(|c| matches!(c, Cell::Attribute(_)))
    }

    /// Nulls the characters of the unprotected fields in the `count`
    /// positions from `first` on, wrapping, in one pass; a buffer without
    /// fields is unprotected.
    fn null_unprotected(&mut self, first: u16, count: u16) {
        let mut attribute = self.attribute(first).unwrap_or(0);
        let (end, n) = (first + count, self.len());
        for a in (first..end.min(n)).chain(0..end.saturating_sub(n)) {
            match self.cell(a) {
                Cell::Attribute(v) => attribute = v,
                Cell::Char(_) if attribute & PROTECTED == 0 => self.null(a),
                Cell::Char(_) => {}
            }
        }
    }

    /// Resets the modified data tags of all fields.
    fn reset_mdts(&mut self) {
        for c in &mut self.buffer {
            if let Cell::Attribute(a) = c {
                *a &= !MDT;
            }
        }
    }

    /// The first character position of the next unprotected field after
    /// `address`, searching to the end of the buffer only.
    fn next_unprotected(&self, address: u16) -> Option<u16> {
        (address..self.len()).find_map(|a| match self.cell(a) {
            Cell::Attribute(v) if v & PROTECTED == 0 => Some(self.next(a)),
            _ => None,
        })
    }

    // ------------------------------------------------------------------
    // Outbound
    // ------------------------------------------------------------------

    /// Executes a write command with its data: the WCC, then orders and
    /// characters ([DS] chapters 3 and 4). Without a WCC the command does
    /// nothing.
    pub fn write(
        &mut self,
        command: WriteCommand,
        start: Start,
        data: &[u8],
    ) -> Result<(), OperationCheck> {
        let Some((&wcc, mut stream)) = data.split_first() else {
            return Ok(());
        };
        match command {
            WriteCommand::Write => {
                self.address = match start {
                    Start::Cursor => self.cursor,
                    Start::Current => self.address,
                };
            }
            WriteCommand::EraseWrite => self.erase(false),
            WriteCommand::EraseWriteAlternate => self.erase(true),
        }
        if let Some(l) = &mut self.layer {
            // Another write-type command: the SA's set back to the
            // defaults ([DS] p. 4-5); Erase/Write with the WCC's reset
            // bit enables base colour again ([CU] p. 2-10) and sets the
            // reply mode back to field mode.
            l.current = Extended::default();
            if command != WriteCommand::Write && wcc & 0x40 != 0 {
                l.color = false;
                l.field_mode();
            }
        }
        // Reset MDT acts before the data, the other bits after it ([DS]
        // Table 3-2).
        if wcc & 0x01 != 0 {
            self.reset_mdts();
        }
        let result = self.orders(&mut stream);
        if wcc & 0x04 != 0 {
            self.alarm = true;
        }
        if wcc & 0x02 != 0 {
            self.keyboard_locked = false;
            self.aid = self.no_aid;
        }
        result
    }

    fn take<'a>(stream: &mut &'a [u8], n: usize) -> Result<&'a [u8], OperationCheck> {
        if stream.len() < n {
            return Err(OperationCheck);
        }
        let (head, tail) = stream.split_at(n);
        *stream = tail;
        Ok(head)
    }

    fn take_address(&self, stream: &mut &[u8]) -> Result<u16, OperationCheck> {
        let b = Self::take(stream, 2)?;
        match decode_address(b[0], b[1]) {
            Some(a) if a < self.len() => Ok(a),
            _ => Err(OperationCheck),
        }
    }

    /// The (type, value) pairs of SFE and MF: the field attribute value,
    /// if one is given, and the pairs.
    fn pairs<'a>(stream: &mut &'a [u8]) -> Result<(Option<u8>, &'a [u8]), OperationCheck> {
        let n = Self::take(stream, 1)?[0];
        let all = *stream;
        let mut attribute = None;
        for _ in 0..n {
            let p = Self::take(stream, 2)?;
            if p[0] == 0xC0 {
                attribute = Some(p[1]);
            }
        }
        Ok((attribute, &all[..2 * usize::from(n)]))
    }

    /// The attribute type and value `pair` as the buffer has it, of an SA
    /// with `character`: a value that a display with an extended attribute
    /// buffer does not know is the type's default, X'00', and a type that
    /// is none of the order's has no effect (`None`). A 3274 refuses both
    /// with an operation check ([CU] pp. 1-40 to 1-42); programs send them,
    /// and the client takes them (D255). So it is for a printer, which has
    /// no extended attribute buffer.
    fn known(&self, pair: &[u8], character: bool) -> Option<(u8, u8)> {
        let (kind, value) = (pair[0], pair[1]);
        match (kind, character) {
            (0x41 | 0x42 | 0x43 | 0x45 | 0x46, _) | (0x00, true) | (0xC1 | 0xC2, false) => {
                let known = self
                    .attributes()
                    .is_none_or(|a| a.knows(kind, value, character));
                Some((kind, if known { value } else { 0 }))
            }
            _ => None,
        }
    }

    /// Whether the character `c` after a Graphic Escape is stored in the
    /// APL/Text set, whatever set SA gave ([DS] p. 4-9): with graphic
    /// escape, and an operation check for a code that names no character;
    /// without, the character alone.
    fn escaped(&self, c: u8) -> Result<bool, OperationCheck> {
        match self.attributes() {
            Some(a) if a.graphic_escape => {
                if graphic(c) {
                    Ok(true)
                } else {
                    Err(OperationCheck)
                }
            }
            _ => Ok(false),
        }
    }

    /// Stores the character `c` as [`Self::put`], in the APL/Text set with
    /// `escaped`.
    fn put_escaped(&mut self, c: u8, escaped: bool) {
        let at = self.address;
        self.put(Cell::Char(c));
        if escaped {
            let set = Extended {
                charset: APL_TEXT,
                ..self.extended(at)
            };
            self.set_extended(at, set);
        }
    }

    /// Applies the pairs of an SFE or MF to the extended field attributes
    /// at `address`, with the extended layer.
    fn apply_pairs(&mut self, address: u16, pairs: &[u8]) {
        for p in pairs.chunks(2) {
            let Some((kind, value)) = self.known(p, false) else {
                continue;
            };
            if let Some(l) = &mut self.layer {
                l.cells[usize::from(address)].set(kind, value);
                l.color |= kind == 0x42;
            }
        }
    }

    fn put(&mut self, cell: Cell) {
        self.buffer[usize::from(self.address)] = cell;
        if let Some(l) = &mut self.layer {
            // A character takes the SA's set; a field attribute's
            // extended field attributes are the defaults, as by SF ([DS]
            // pp. 4-2, 4-15).
            l.cells[usize::from(self.address)] = match cell {
                Cell::Char(_) => l.current,
                Cell::Attribute(_) => Extended::default(),
            };
        }
        self.address = self.next(self.address);
    }

    fn orders(&mut self, stream: &mut &[u8]) -> Result<(), OperationCheck> {
        // Whether the last item was a character, for PT.
        let mut after_data = false;
        while let Some((&byte, rest)) = stream.split_first() {
            *stream = rest;
            let data = matches!(byte, 0x40..=0xFE);
            match byte {
                // SF: the attribute.
                0x1D => {
                    let a = Self::take(stream, 1)?[0];
                    self.put(Cell::Attribute(a));
                }
                // SFE: the field attribute among the pairs, the types not
                // given their defaults.
                0x29 => {
                    let (a, pairs) = Self::pairs(stream)?;
                    let at = self.address;
                    self.put(Cell::Attribute(a.unwrap_or(0)));
                    self.apply_pairs(at, pairs);
                }
                // SBA.
                0x11 => self.address = self.take_address(stream)?,
                // SA: the value is kept with the extended layer.
                0x28 => {
                    let p = Self::take(stream, 2)?;
                    if let Some((kind, value)) = self.known(p, true)
                        && let Some(l) = &mut self.layer
                    {
                        l.current.set(kind, value);
                        l.color |= kind == 0x42;
                    }
                }
                // MF: at an attribute only; the types not given keep
                // their values.
                0x2C => {
                    let Cell::Attribute(old) = self.cell(self.address) else {
                        return Err(OperationCheck);
                    };
                    let (a, pairs) = Self::pairs(stream)?;
                    let at = self.address;
                    let kept = self.extended(at);
                    self.put(Cell::Attribute(a.unwrap_or(old)));
                    self.set_extended(at, kept);
                    self.apply_pairs(at, pairs);
                }
                // IC.
                0x13 => self.cursor = self.address,
                // PT: nulls to the end of the field after characters, then
                // the next unprotected field, or address 0.
                0x05 => {
                    if after_data {
                        while let Cell::Char(_) = self.cell(self.address) {
                            self.null(self.address);
                            self.address = self.next(self.address);
                            if self.address == 0 {
                                break;
                            }
                        }
                    }
                    self.address = self.next_unprotected(self.address).unwrap_or(0);
                }
                // RA: up to the stop address, exclusive; equal: everything.
                0x3C => {
                    let stop = self.take_address(stream)?;
                    let mut c = Self::take(stream, 1)?[0];
                    let mut escaped = false;
                    if c == 0x08 {
                        c = Self::take(stream, 1)?[0];
                        escaped = self.escaped(c)?;
                    }
                    loop {
                        self.put_escaped(c, escaped);
                        if self.address == stop {
                            break;
                        }
                    }
                }
                // EUA: nulls in unprotected fields up to the stop address.
                0x12 => {
                    let stop = self.take_address(stream)?;
                    let first = self.address;
                    // Equal: everything.
                    let count = match (stop + self.len() - first) % self.len() {
                        0 => self.len(),
                        n => n,
                    };
                    self.null_unprotected(first, count);
                    self.address = stop;
                }
                // GE: one character.
                0x08 => {
                    let c = Self::take(stream, 1)?[0];
                    let escaped = self.escaped(c)?;
                    self.put_escaped(c, escaped);
                }
                // Characters, and the controls stored in the buffer.
                0x00 | 0x0C | 0x0D | 0x15 | 0x19 | 0x1C | 0x1E | 0x3F | 0x40..=0xFF => {
                    self.put(Cell::Char(byte));
                }
                _ => return Err(OperationCheck),
            }
            after_data = data;
        }
        Ok(())
    }

    /// Erase All Unprotected ([CU] pp. 1-72, 1-73).
    pub fn erase_all_unprotected(&mut self) {
        self.null_unprotected(0, self.len());
        self.reset_mdts();
        self.keyboard_locked = false;
        self.aid = self.no_aid;
        self.cursor = if self.formatted() {
            self.next_unprotected(0).unwrap_or(0)
        } else {
            0
        };
        self.address = self.cursor;
    }

    // ------------------------------------------------------------------
    // Inbound
    // ------------------------------------------------------------------

    /// The attribute types of a display with an extended attribute buffer
    /// that its reads can give, with their values in `e`.
    fn values(e: Extended) -> [(u8, u8); 3] {
        [(0x41, e.highlight), (0x42, e.foreground), (0x43, e.charset)]
    }

    /// The field attribute `v` at `address` in Read Buffer: SF in field
    /// mode; else SFE with the field attribute and the extended field
    /// attributes that are not the defaults ([DS] p. 3-11).
    fn attribute_inbound(&self, address: u16, v: u8, out: &mut Vec<u8>) {
        if *self.reply_mode() == ReplyMode::Field {
            out.extend_from_slice(&[0x1D, v]);
            return;
        }
        let mut pairs = vec![0xC0, v];
        for (kind, value) in Self::values(self.extended(address)) {
            if value != 0 {
                pairs.extend_from_slice(&[kind, value]);
            }
        }
        out.extend_from_slice(&[0x29, (pairs.len() / 2) as u8]);
        out.extend(pairs);
    }

    /// The character `c` at `address` inbound: in character mode an SA
    /// before it for each type of the mode whose value is another than in
    /// `sent`, what the transmission gave last, all defaults at its start
    /// ([DS] pp. 3-11 to 3-13). A character of the APL/Text set has a
    /// Graphic Escape in every mode ([DS] p. 4-9; [CU] p. 1-34), and no SA
    /// for its set (N127).
    fn character_inbound(&self, address: u16, c: u8, sent: &mut Extended, out: &mut Vec<u8>) {
        let mut now = self.extended(address);
        let escaped = self.attributes().is_some() && now.charset == APL_TEXT;
        if escaped {
            now.charset = 0;
        }
        if let ReplyMode::Character(types) = self.reply_mode() {
            let now = Self::values(now);
            let before = Self::values(*sent);
            for ((kind, value), (_, last)) in now.into_iter().zip(before) {
                if value != last && types.contains(kind) {
                    out.extend_from_slice(&[0x28, kind, value]);
                    sent.set(kind, value);
                }
            }
        }
        if escaped && graphic(c) {
            out.push(0x08);
        }
        out.push(c);
    }

    /// Read Buffer: the AID, the cursor address, then every position from
    /// `start` (0 unchained), nulls included, an attribute as SF and the
    /// attribute ([CU] pp. 1-44, 1-45), or as the reply mode has it.
    pub fn read_buffer(&mut self, start: Start) -> Vec<u8> {
        let mut out = vec![self.aid];
        out.extend_from_slice(&self.inbound_address(self.cursor));
        let from = match start {
            Start::Cursor => 0,
            Start::Current => self.address,
        };
        let mut sent = Extended::default();
        for a in from..self.len() {
            match self.cell(a) {
                Cell::Char(c) => self.character_inbound(a, c, &mut sent, &mut out),
                Cell::Attribute(v) => self.attribute_inbound(a, v, &mut out),
            }
        }
        out
    }

    /// Read Modified: the AID alone for PA keys and CLEAR; otherwise the
    /// AID, the cursor address, and on a formatted screen each modified
    /// field as SBA, its first address and its characters without nulls;
    /// on an unformatted one all characters but nulls ([CU] pp. 1-45 to
    /// 1-48); in character mode with SA orders, none for a null ([DS] pp.
    /// 3-12, 3-13).
    pub fn read_modified(&mut self) -> Vec<u8> {
        self.read_modified_from(Start::Cursor)
    }

    /// Read Modified from a position, after a D unit's Select RMP and its
    /// Write of WCC and SBA (D166, N76): from the current buffer address
    /// (`Start::Current`), the modified fields whose first position is at
    /// or after that address, then on in buffer order to the end of the
    /// buffer; on an unformatted screen the characters but nulls from that
    /// address to the end. `Start::Cursor` reads from 0, as Read Modified.
    pub fn read_modified_from(&mut self, start: Start) -> Vec<u8> {
        let from = match start {
            Start::Cursor => 0,
            Start::Current => self.address,
        };
        if aid::short(self.aid) {
            return vec![self.aid];
        }
        let mut out = vec![self.aid];
        out.extend_from_slice(&self.inbound_address(self.cursor));
        let mut sent = Extended::default();
        let mut chars = |s: &Self, from: u16, out: &mut Vec<u8>| {
            let mut a = from;
            loop {
                match s.cell(a) {
                    Cell::Attribute(_) => break,
                    Cell::Char(0) => {}
                    Cell::Char(c) => s.character_inbound(a, c, &mut sent, out),
                }
                a = s.next(a);
                if a == from {
                    break;
                }
            }
        };
        if !self.formatted() {
            let mut sent = Extended::default();
            for a in from..self.len() {
                if let Cell::Char(c) = self.cell(a)
                    && c != 0
                {
                    self.character_inbound(a, c, &mut sent, &mut out);
                }
            }
            self.address = 0;
            return out;
        }
        for a in 0..self.len() {
            if let Cell::Attribute(v) = self.cell(a)
                && v & MDT != 0
                && self.next(a) >= from
            {
                let first = self.next(a);
                out.push(0x11);
                out.extend_from_slice(&self.inbound_address(first));
                chars(self, first, &mut out);
            }
        }
        self.address = 0;
        out
    }

    /// Takes the inbound data of a display whose buffer is kept elsewhere,
    /// as by a TN3270 client: the AID, the cursor and the modified fields
    /// (SBA, address, characters), or the AID alone for a short read. The
    /// characters replace the field's contents, the rest of the field is
    /// nulled, and its modified data tag is set; on an unformatted screen
    /// the characters fill the buffer from address 0. The keyboard locks.
    /// A client in character mode gives the character attributes by SA
    /// orders, all defaults at the start of its record. The APL/Text set
    /// is taken from a client that takes Graphic Escape alone: of another's
    /// the character is kept without it, as the reads would give the
    /// program a Graphic Escape.
    pub fn apply_inbound(&mut self, record: &[u8]) {
        let Some((&key, rest)) = record.split_first() else {
            return;
        };
        self.aid = key;
        self.keyboard_locked = true;
        if key == aid::CLEAR {
            self.erase(false);
            self.clear_layer();
        }
        if aid::short(key) || rest.len() < 2 {
            return;
        }
        if let Some(c) = decode_address(rest[0], rest[1]) {
            self.cursor = c % self.len();
        }
        let escapes = self.attributes().is_none_or(|a| a.graphic_escape);
        let mut stream = &rest[2..];
        let mut set = Extended::default();
        if !self.formatted() {
            for a in 0..self.len() {
                self.null(a);
            }
            self.address = 0;
        }
        while let Some((&byte, tail)) = stream.split_first() {
            stream = tail;
            match byte {
                0x11 if stream.len() >= 2 => {
                    self.null_field();
                    if let Some(a) = decode_address(stream[0], stream[1]) {
                        self.address = a % self.len();
                    }
                    stream = &stream[2..];
                    if let Some(f) = self.field(self.address)
                        && let Cell::Attribute(v) = self.cell(f)
                    {
                        self.buffer[usize::from(f)] = Cell::Attribute(v | MDT);
                    }
                }
                0x28 if stream.len() >= 2 => {
                    // A client may send back what it was sent.
                    if let Some((kind, value)) = self.known(stream, true) {
                        set.set(kind, value);
                    }
                    stream = &stream[2..];
                }
                0x08 if !stream.is_empty() => {
                    let escaped = Extended {
                        charset: APL_TEXT,
                        ..set
                    };
                    self.put_char(stream[0], if escapes { escaped } else { set });
                    stream = &stream[1..];
                }
                c => self.put_char(c, set),
            }
        }
        self.null_field();
    }

    /// Stores a character from the operator's side with its character
    /// attributes `set`, not over an attribute.
    fn put_char(&mut self, c: u8, set: Extended) {
        if let Cell::Char(_) = self.cell(self.address) {
            self.buffer[usize::from(self.address)] = Cell::Char(c);
            self.set_extended(self.address, set);
            self.address = self.next(self.address);
        }
    }

    /// Nulls the rest of the field from the current address, on a formatted
    /// screen.
    fn null_field(&mut self) {
        if !self.formatted() {
            return;
        }
        let start = self.address;
        while let Cell::Char(_) = self.cell(self.address) {
            self.null(self.address);
            self.address = self.next(self.address);
            if self.address == start {
                break;
            }
        }
    }

    // ------------------------------------------------------------------
    // The operator
    // ------------------------------------------------------------------

    /// Moves the cursor to a row and column, from 0.
    pub fn set_cursor(&mut self, row: u16, column: u16) {
        let (_, cols) = self.size();
        self.cursor = (row * cols + column) % self.len();
    }

    /// The TAB key: the first position of the next unprotected field,
    /// wrapping.
    pub fn tab(&mut self) {
        let n = self.len();
        self.cursor = (1..=n)
            .map(|i| (self.cursor + i) % n)
            .find(|&a| matches!(self.cell(a), Cell::Attribute(v) if v & PROTECTED == 0))
            .map_or(0, |a| self.next(a));
    }

    /// Types ASCII text at the cursor: each character goes into an
    /// unprotected field, sets its modified data tag and moves the
    /// cursor on; at an attribute the cursor skips to the next
    /// unprotected field.
    pub fn type_text(&mut self, text: &str) -> Result<(), InputInhibited> {
        for c in ebcdic::encode(text) {
            if self.keyboard_locked {
                return Err(InputInhibited);
            }
            let a = self.cursor;
            if matches!(self.cell(a), Cell::Attribute(_)) {
                return Err(InputInhibited);
            }
            if let Some(f) = self.field(a) {
                let Cell::Attribute(v) = self.cell(f) else {
                    unreachable!()
                };
                if v & PROTECTED != 0 {
                    return Err(InputInhibited);
                }
                self.buffer[usize::from(f)] = Cell::Attribute(v | MDT);
            }
            self.buffer[usize::from(a)] = Cell::Char(c);
            self.set_extended(a, Extended::default());
            self.cursor = self.next(a);
            if matches!(self.cell(self.cursor), Cell::Attribute(_)) {
                self.tab();
            }
        }
        Ok(())
    }

    /// An AID key: the keyboard locks until the program restores it.
    /// CLEAR also nulls the buffer and returns to the default size.
    /// Returns whether the key was accepted.
    pub fn press(&mut self, key: u8) -> bool {
        if self.keyboard_locked {
            return false;
        }
        if key == aid::CLEAR {
            self.erase(false);
            self.clear_layer();
        }
        self.aid = key;
        self.keyboard_locked = true;
        true
    }

    // ------------------------------------------------------------------
    // The keyboard of a 3278 ([CU] Appendix C, pp. C-3 to C-7), for the
    // HMC's terminal: the CPC's displays take the operator's input from
    // their clients as records ([`Screen::apply_inbound`]).
    // ------------------------------------------------------------------

    /// The field attribute's address of an input position: `Ok(None)` on
    /// an unformatted screen, a refusal at an attribute or in a protected
    /// field.
    fn input_field(&self, address: u16) -> Result<Option<u16>, Refusal> {
        if matches!(self.cell(address), Cell::Attribute(_)) {
            return Err(Refusal::GoElsewhere);
        }
        match self.field(address) {
            None => Ok(None),
            Some(f) => match self.cell(f) {
                Cell::Attribute(v) if v & PROTECTED == 0 => Ok(Some(f)),
                _ => Err(Refusal::GoElsewhere),
            },
        }
    }

    /// Sets the modified data tag of the field attribute at `field`.
    fn modify(&mut self, field: Option<u16>) {
        if let Some(f) = field
            && let Cell::Attribute(v) = self.cell(f)
        {
            self.buffer[usize::from(f)] = Cell::Attribute(v | MDT);
        }
    }

    /// The positions of the input field at `address` from it to the
    /// field's end, wrapping; on an unformatted screen to the end of the
    /// buffer (Ferrite's choice: [CU] leaves it open).
    fn rest_of_field(&self, address: u16, field: Option<u16>) -> Vec<u16> {
        let mut out = Vec::new();
        let mut a = address;
        loop {
            out.push(a);
            a = self.next(a);
            if a == 0 && field.is_none() {
                break;
            }
            if matches!(self.cell(a), Cell::Attribute(_)) || a == address {
                break;
            }
        }
        out
    }

    /// A character key, `c` in EBCDIC ([CU] pp. C-3, C-5): into an input
    /// position its character with the default character attributes, the
    /// field's modified data tag set, the cursor on; in insert mode the
    /// characters up to the field's first null move one to the right with
    /// their attributes, and a field without a null refuses it. After the
    /// last position of a field the cursor moves to the next input field
    /// when the next field is protected and numeric (autoskip).
    pub fn key_char(&mut self, c: u8, insert: bool) -> Result<(), Refusal> {
        let a = self.cursor;
        let field = self.input_field(a)?;
        if insert {
            let rest = self.rest_of_field(a, field);
            let Some(end) = rest.iter().position(|&p| self.cell(p) == Cell::Char(0)) else {
                return Err(Refusal::MoreThan);
            };
            for i in (0..end).rev() {
                let (from, to) = (rest[i], rest[i + 1]);
                self.buffer[usize::from(to)] = self.cell(from);
                self.set_extended(to, self.extended(from));
            }
        }
        self.buffer[usize::from(a)] = Cell::Char(c);
        self.set_extended(a, Extended::default());
        self.modify(field);
        self.cursor = self.next(a);
        if let Cell::Attribute(v) = self.cell(self.cursor)
            && v & (PROTECTED | NUMERIC) == PROTECTED | NUMERIC
        {
            self.tab();
        }
        Ok(())
    }

    /// DUP ([CU] p. C-6): X'1C' at the cursor, the modified data tag set,
    /// then a Tab.
    pub fn dup(&mut self) -> Result<(), Refusal> {
        let a = self.cursor;
        let field = self.input_field(a)?;
        self.buffer[usize::from(a)] = Cell::Char(0x1C);
        self.set_extended(a, Extended::default());
        self.modify(field);
        self.tab();
        Ok(())
    }

    /// ERASE EOF ([CU] p. C-4): nulls from the cursor to the end of its
    /// field, the modified data tag set, the cursor where it is.
    pub fn erase_eof(&mut self) -> Result<(), Refusal> {
        let field = self.input_field(self.cursor)?;
        for p in self.rest_of_field(self.cursor, field) {
            self.null(p);
        }
        self.modify(field);
        Ok(())
    }

    /// ERASE INPUT ([CU] p. C-5): nulls in every unprotected position, the
    /// modified data tags of the unprotected fields reset, the cursor at
    /// the first unprotected position; with only protected fields nothing
    /// is erased and the cursor goes to 0; without fields the whole
    /// buffer is nulled.
    pub fn erase_input(&mut self) {
        self.null_unprotected(0, self.len());
        for c in &mut self.buffer {
            if let Cell::Attribute(v) = c
                && *v & PROTECTED == 0
            {
                *v &= !MDT;
            }
        }
        self.home();
    }

    /// The Delete key ([CU] p. C-6): the character at the cursor removed,
    /// the rest of the field on the same row one position to the left, a
    /// null at its end, the modified data tag set.
    pub fn delete(&mut self) -> Result<(), Refusal> {
        let a = self.cursor;
        let field = self.input_field(a)?;
        let cols = self.size().1;
        let row_end = (a / cols + 1) * cols;
        let mut end = a;
        while end + 1 < row_end && matches!(self.cell(end + 1), Cell::Char(_)) {
            end += 1;
        }
        for p in a..end {
            self.buffer[usize::from(p)] = self.cell(p + 1);
            self.set_extended(p, self.extended(p + 1));
        }
        self.null(end);
        self.modify(field);
        Ok(())
    }

    /// The Backtab key ([CU] p. C-4): within an unprotected field past its
    /// first position, to that position; else to the first position of
    /// the preceding unprotected field; to 0 without one.
    pub fn backtab(&mut self) {
        let n = self.len();
        let Some(f) = self.field(self.cursor) else {
            self.cursor = 0;
            return;
        };
        if let Cell::Attribute(v) = self.cell(f)
            && v & PROTECTED == 0
            && self.cursor != f
            && self.cursor != self.next(f)
        {
            self.cursor = self.next(f);
            return;
        }
        self.cursor = (1..=n)
            .map(|i| (f + n - i) % n)
            .find(|&a| matches!(self.cell(a), Cell::Attribute(v) if v & PROTECTED == 0))
            .map_or(0, |a| self.next(a));
    }

    /// The Home key ([CU] p. C-4): the first unprotected position of the
    /// screen; 0 on a screen without one (Ferrite's choice: [CU] leaves
    /// it open).
    pub fn home(&mut self) {
        self.cursor = (0..self.len())
            .find(|&a| matches!(self.cell(a), Cell::Attribute(v) if v & PROTECTED == 0))
            .map_or(0, |a| self.next(a));
    }

    /// FIELD END, a key of the 3278's emulators, not of the 3278: the
    /// cursor after the last character of its unprotected field that is
    /// neither a null nor a blank, at the field's last position when that
    /// one holds such a character, at its first when none does. The field
    /// of an unformatted screen is the whole buffer. In a protected field
    /// or on an attribute the cursor stays, as with the other keys that
    /// only move it.
    pub fn field_end(&mut self) {
        let Ok(field) = self.input_field(self.cursor) else {
            return;
        };
        let first = field.map_or(0, |f| self.next(f));
        let positions = self.rest_of_field(first, field);
        let last = positions
            .iter()
            .rposition(|&p| !matches!(self.cell(p), Cell::Char(0x00 | 0x40)));
        self.cursor = match last {
            None => first,
            Some(i) => positions[(i + 1).min(positions.len() - 1)],
        };
    }

    /// The New Line key ([CU] p. C-4): the first unprotected position from
    /// the start of the next row on; 0 on a formatted screen without one;
    /// the start of the next row on an unformatted screen.
    pub fn newline(&mut self) {
        let n = self.len();
        let cols = self.size().1;
        let start = (self.cursor / cols + 1) * cols % n;
        if !self.formatted() {
            self.cursor = start;
            return;
        }
        self.cursor = (0..n)
            .map(|i| (start + i) % n)
            .find(|&a| {
                matches!(self.cell(a), Cell::Char(_))
                    && self.attribute(a).unwrap_or(0) & PROTECTED == 0
            })
            .unwrap_or(0);
    }

    /// A cursor key ([CU] p. C-3): `rows` and `columns` positions on,
    /// wrapping (a row past the right or left edge, the column past the
    /// bottom or the top).
    pub fn move_cursor(&mut self, rows: i32, columns: i32) {
        let (r, c) = self.size();
        let (r, c) = (i32::from(r), i32::from(c));
        let at = i32::from(self.cursor);
        let row = (at / c + rows).rem_euclid(r);
        let linear = (row * c + at % c + columns).rem_euclid(r * c);
        self.cursor = linear as u16;
    }

    /// The screen as text, one line per row: characters in ASCII,
    /// attributes, nulls and nondisplay fields as blanks.
    pub fn text(&self) -> String {
        let (rows, cols) = self.size();
        let mut s = String::new();
        for r in 0..rows {
            let line: Vec<u8> = (0..cols)
                .map(|c| {
                    let a = r * cols + c;
                    match self.cell(a) {
                        Cell::Char(ch) if ch >= 0x40 => {
                            let hidden = self
                                .attribute(a)
                                .is_some_and(|v| v & NONDISPLAY == NONDISPLAY);
                            if hidden { 0x40 } else { ch }
                        }
                        _ => 0x40,
                    }
                })
                .collect();
            s += ebcdic::decode(&line).trim_end();
            s.push('\n');
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> Vec<u8> {
        ebcdic::encode(s)
    }

    fn hex(text: &str) -> Vec<u8> {
        let digits: String = text.split_whitespace().collect();
        (0..digits.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
            .collect()
    }

    /// The unprotected positions from `first` up to `stop`, everything if
    /// equal, nulled by the definition: each character whose field, searched
    /// back from it, is unprotected.
    fn null_by_search(s: &mut Screen, first: u16, stop: u16) {
        let mut a = first;
        loop {
            if let Cell::Char(_) = s.cell(a)
                && s.attribute(a).unwrap_or(0) & PROTECTED == 0
            {
                s.null(a);
            }
            a = s.next(a);
            if a == stop {
                break;
            }
        }
    }

    /// Erase Unprotected to Address, Erase All Unprotected and ERASE INPUT
    /// null in one pass what the definition says, on random buffers of all
    /// densities: without fields, with one that wraps, and with many.
    #[test]
    fn unprotected_positions_in_one_pass() {
        let attributes =
            reply_attributes(&hex("88 00168186 0008 00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7"));
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) % n
        };
        let (mut unformatted, mut wrapped) = (0, 0);
        for round in 0..3000 {
            let size = (1 + random(5) as u16, 2 + random(11) as u16);
            let mut s = Screen::with_sizes(size, size).with_attributes(attributes.clone().unwrap());
            let n = s.len();
            // One attribute in 2, 8, 32 or 128 positions.
            let density = 2 << (2 * (round % 4));
            for a in 0..n {
                s.buffer[usize::from(a)] = if random(density) == 0 {
                    Cell::Attribute(random(64) as u8)
                } else {
                    Cell::Char(0xC1 + random(9) as u8)
                };
                let mut extended = Extended::default();
                extended.set(0x42, 0xF1 + random(7) as u8);
                s.set_extended(a, extended);
            }
            s.cursor = random(n.into()) as u16;
            unformatted += u32::from(!s.formatted());
            wrapped += u32::from(s.formatted() && !matches!(s.cell(0), Cell::Attribute(_)));

            let (first, stop) = (random(n.into()) as u16, random(n.into()) as u16);
            let mut expected = s.clone();
            null_by_search(&mut expected, first, stop);
            expected.address = stop;
            let mut eua = s.clone();
            eua.address = first;
            let [high, low] = encode_address(stop);
            eua.orders(&mut &[0x12, high, low][..]).unwrap();
            assert_eq!(eua, expected, "{first} to {stop} of {s:?}");

            // The rest of the two commands acts on the positions nulled.
            let mut nulled = s.clone();
            null_by_search(&mut nulled, 0, 0);
            let mut all = s.clone();
            all.erase_all_unprotected();
            let mut input = s.clone();
            input.erase_input();
            for i in 0..n {
                for done in [&all, &input] {
                    assert_eq!(done.extended(i), nulled.extended(i), "{i} of {s:?}");
                    if let Cell::Char(_) = nulled.cell(i) {
                        assert_eq!(done.cell(i), nulled.cell(i), "{i} of {s:?}");
                    } else {
                        assert!(matches!(done.cell(i), Cell::Attribute(_)));
                    }
                }
            }
        }
        assert!(
            unformatted > 100 && wrapped > 100,
            "{unformatted}, {wrapped}"
        );
    }

    /// The query replies of s3270 4.5 as a 3279 of model 2 and of 4, and
    /// of s3270 4.1 as a 3278: what they name of the attributes, the size
    /// theirs.
    #[test]
    fn the_attributes_in_a_query_reply() {
        // The codes, and what no structured field takes at the end.
        let codes = |r: &[u8]| reply_codes(r);
        let two = [0x88, 0, 4, 0x81, 0x80, 0, 5, 0x81, 0xA6, 0];
        assert_eq!(codes(&two), (vec![0x80, 0xA6], 0));
        assert_eq!(codes(&two[..9]), (vec![0x80], 4));
        assert_eq!(codes(&[0x88]), (vec![], 0));
        let again = [&two[..], &two[1..], &[0, 4, 0x81, 0x81]].concat();
        assert_eq!(codes(&again), (vec![0x80, 0xA6, 0x81], 0));
        assert_eq!(codes(&[0x7D, 0x40, 0x40]), (vec![], 0));
        // A length of zero: the last one, to the end of the record.
        let last = [0x88, 0, 4, 0x81, 0x80, 0, 0, 0x81, 0x87, 1, 0xF1, 0xF1];
        assert_eq!(codes(&last), (vec![0x80, 0x87], 0));
        let named = reply_attributes(&last).unwrap();
        assert_eq!(named.highlights, [0xF1]);
        assert_eq!(codes(&[0x88, 0, 0, 0x81]), (vec![], 3));
        assert!(is_query_reply(&last) && is_query_reply(&two[..9]));
        // Another structured field (X'0E'), a cut one and a key are none.
        let other = [0x88, 0, 0, 0x0E, 0x81, 0, 4, 0x81, 0x80];
        for none in [&other[..], &[0x88], &two[..4], &[0x7D, 0x40, 0x40]] {
            assert!(!is_query_reply(none), "{none:02X?}");
        }
        let reply = |rows: &str, cells: &str, color: &str| {
            hex(&format!(
                "88 000E81808081848586878895A1A6
                 0017818101000050{rows}01000A02E50002006F090C{cells} 0008818400078000
                 001B81858200090C000000000700100002B900250100F103C30136
                 002681860010{color} 000F81870500F0F1F1F2F2F4F4F8F8 00078188000102
                 000C81950000400040000101 001281A1000000000000000006A7F3F2F7F0
                 001181A600000B0100005000180050{rows}"
            ))
        };
        let shown = "00F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7F8F8F9F9FAFAFBFBFCFCFDFDFEFEFFFF";
        let mono = "00F4F100F200F300F400F500F600F700F800F900FA00FB00FC00FD00FE00FF00";
        for (record, size, color) in [
            (reply("0018", "0780", shown), (24, 80), true),
            (reply("002B", "0D70", shown), (43, 80), true),
            (reply("0018", "0780", mono), (24, 80), false),
        ] {
            assert_eq!(reply_size(&record), Some(size));
            let a = reply_attributes(&record).unwrap();
            assert_eq!((a.color, a.graphic_escape), (color, true));
            let mut colors = vec![0x00];
            colors.extend(0xF1..=0xFF);
            assert_eq!(a.colors, colors);
            assert_eq!(a.highlights, [0x00, 0xF1, 0xF2, 0xF4, 0xF8]);
        }
        // Without Color and Highlighting, none; a reply cut short names
        // what it holds, and another record nothing.
        let plain = hex("88 0017818101000050001801000A02E50002006F090C0780");
        assert_eq!(reply_attributes(&plain), None);
        assert_eq!(reply_attributes(&hex("7D 4040")), None);
        let cut = reply_attributes(&hex("88 0009 8186 0008 00F4 F1")).unwrap();
        assert_eq!((cut.colors, cut.color), (vec![0x00], false));
        assert!(reply_attributes(&hex("88 0004 8186")).is_some());
    }

    /// The query reply Symbol Sets of a client with loadable sets: `flags`,
    /// the `types` of Load PS, and six storages, 04, 05 and 07 of three
    /// planes.
    fn symbol_sets(flags: &str, types: &str) -> Vec<u8> {
        hex(&format!(
            "0025 8185 {flags} 00 0910 {types}000000 03 000000 0100F1
             0280FF 0380FF 04C0FF 05C0FF 0680FF 07C0FF"
        ))
    }

    /// A 3279 whose client takes Load PS as `flags` and `types` say.
    fn loadable(flags: &str, types: &str) -> Screen {
        let mut record = hex("88 0016 8186 0008 00F4 F1F1F2F2F3F3F4F4F5F5F6F6F7F7");
        record.extend(symbol_sets(flags, types));
        Screen::new(Model::M2).with_attributes(reply_attributes(&record).unwrap())
    }

    /// The Symbol Sets that the control unit answers for `s`.
    fn answered(s: &Screen) -> Vec<u8> {
        let mut record = vec![aid::STRUCTURED_FIELD];
        record.extend(attribute_replies((24, 80), s.attributes().unwrap()));
        query_replies(&record)
            .into_iter()
            .find(|sf| sf[3] == 0x85)
            .unwrap()
            .to_vec()
    }

    /// A Load PS of `head` (its bytes from 3 on) and `count` symbols.
    fn load_ps(head: &str, count: usize) -> Vec<u8> {
        let mut sf = vec![0x00, 0x00, 0x06];
        sf.extend(hex(head));
        for i in 0..count * SYMBOL {
            sf.push(i as u8);
        }
        let length = (sf.len() as u16).to_be_bytes();
        sf[..2].copy_from_slice(&length);
        sf
    }

    /// The loadable sets a client names are the display's, and none without
    /// Load PS, its type 1, or a loadable storage ([CU] pp. 1-55, 1-56).
    #[test]
    fn the_loadable_sets_in_a_query_reply() {
        for (flags, types) in [("B0", "40"), ("B0", "60"), ("A0", "40"), ("30", "40")] {
            let mut expected = symbol_sets(flags, types);
            if flags == "30" {
                // No graphic escape: no APL/Text set.
                expected.drain(16..19);
                expected[1] -= 3;
            }
            assert_eq!(answered(&loadable(flags, types)), expected, "{flags}");
        }
        let none = hex("0013 8185 80 00 0910 00000000 03 000000 0100F1");
        for (flags, types) in [("80", "40"), ("90", "40"), ("B0", "20"), ("B0", "00")] {
            let mut s = loadable(flags, types);
            assert_eq!(answered(&s), none, "{flags} {types}");
            assert!(s.load_symbols(&load_ps("41 D6 41 02", 1)).is_err());
        }
        // Descriptors of another length, as s3270's of 7 bytes, not
        // loadable or not a loadable storage's number.
        let record = hex("88 0004 8187 0029 8185 B0 00 090C 40000000 07
             00 10 00 02B90025 03 80 FF 00000000 02 00 FF 00000000 08 80 FF 00000000");
        let a = reply_attributes(&record).unwrap();
        let numbers = |s: Symbols| s.storages.iter().map(|s| s.number).collect::<Vec<_>>();
        assert_eq!(a.symbols.map(numbers), Some(vec![0x03]));
        assert!(
            Screen::new(Model::M2)
                .load_symbols(&load_ps("41 D6 41 02", 1))
                .is_err()
        );
    }

    /// Load PS as DUCHESS sends it, the basic form, and as IMON/370, the
    /// extension with a colour plane: the set may then be used in SA and
    /// SFE, its ID is in the next query reply, and one ID is in one storage
    /// ([CU] pp. 1-29 to 1-33; [DS] p. 5-22). A set that is in none is the
    /// base set (D255).
    #[test]
    fn load_ps_names_the_set() {
        let mut s = loadable("B0", "40");
        // The set of the position at 0 after `order` on a copy.
        let set = |s: &Screen, order: &str| {
            let mut s = s.clone();
            put(&mut s, WriteCommand::Write, &format!("00 114040 {order}")).unwrap();
            s.extended(0).charset
        };
        for order in ["2843D6 C1", "2901 43D6"] {
            assert_eq!(set(&s, order), 0x00, "{order}");
        }
        let sf = load_ps("41 D6 41 02", 49);
        assert_eq!(sf[..2], [0x03, 0x79]);
        assert_eq!(s.load_symbols(&sf), Ok((sf.clone(), true)));
        for order in ["02 114040 2843D6 C1 284300 C2", "00 1140C5 2902 C0C1 43D6"] {
            assert_eq!(put(&mut s, WriteCommand::Write, order), Ok(()));
        }
        s.set_reply_mode(2, &[0x43]).unwrap();
        assert_eq!(
            s.read_buffer(Start::Cursor)[3..20],
            hex("2843D6 C1 284300 C2 000000 2902C0C143D6")[..]
        );
        for plane in ["01", "02", "04"] {
            let sf = load_ps(&format!("C1 CB 41 07 06 00 0910 00 {plane}"), 41);
            assert_eq!(sf[..2], [0x02, 0xEF]);
            assert_eq!(s.load_symbols(&sf), Ok((sf.clone(), true)));
        }
        let sets = |s: &Screen| -> Vec<u8> { answered(s)[19..].to_vec() };
        assert_eq!(sets(&s), hex("0280D6 0380FF 04C0FF 05C0FF 0680FF 07C0CB"));
        // D6 in another storage frees the first; another ID renames; no
        // symbols are needed; byte 8 bit 1 is in the reply.
        assert!(s.load_symbols(&load_ps("81 D6 FE 04 02 40", 0)).is_ok());
        assert!(s.load_symbols(&load_ps("01 40 41 07", 0)).is_ok());
        assert_eq!(sets(&s), hex("0280FF 0380FF 04D0D6 05C0FF 0680FF 07C040"));
        assert_eq!(set(&s, "2843CB C1"), 0x00);
        assert_eq!(set(&s, "2843D6 C1"), 0xD6);
        // X'FF' frees the storage; the characters keep their set.
        assert!(s.load_symbols(&load_ps("01 FF 41 04", 0)).is_ok());
        assert_eq!(sets(&s), hex("0280FF 0380FF 04C0FF 05C0FF 0680FF 07C040"));
        assert_eq!(set(&s, "2843D6 C1"), 0x00);
        assert_eq!(s.extended(0).charset, 0xD6);
        // CLEAR, Erase/Write and a system reset leave the sets.
        s.press(aid::CLEAR);
        s.reset_reply_mode();
        put(&mut s, WriteCommand::EraseWrite, "42").unwrap();
        assert_eq!(put(&mut s, WriteCommand::Write, "00 284340"), Ok(()));
    }

    /// The fields that are refused before a storage is altered ([CU] pp.
    /// 1-29 to 1-33).
    #[test]
    fn load_ps_checks_its_parameters() {
        for (head, flags, types) in [
            ("41 D6 41", "B0", "40"),
            ("51 D6 41 02", "B0", "40"),
            ("40 D6 41 02", "B0", "40"),
            ("43 D6 41 02", "B0", "60"),
            ("45 D6 41 02", "B0", "60"),
            ("46 D6 41 02", "B0", "60"),
            ("42 D6 41 02", "B0", "40"),
            ("41 3F 41 02", "B0", "40"),
            ("41 F0 41 02", "B0", "40"),
            ("41 D6 40 02", "B0", "40"),
            ("41 D6 FF 02", "B0", "40"),
            ("41 FF 40 02", "B0", "40"),
            ("41 D6 41 01", "B0", "40"),
            ("41 D6 41 08", "B0", "40"),
            ("C1 D6 41 02", "B0", "40"),
            ("C1 D6 41 02 01", "A0", "40"),
            ("C1 D6 41 02 00", "B0", "40"),
            ("C1 D6 41 02 07 000910000000", "B0", "40"),
            ("C1 D6 41 02 06 00091000", "B0", "40"),
            ("C1 D6 41 02 06 0109100000", "B0", "40"),
            ("C1 D6 41 02 06 0008100000", "B0", "40"),
            ("C1 D6 41 02 06 0009090000", "B0", "40"),
            ("C1 D6 41 02 03 0010", "B0", "40"),
            ("C1 D6 41 02 06 0009100100", "B0", "40"),
            ("C1 D6 41 04 06 0009100003", "B0", "40"),
            ("C1 D6 41 04 06 0009100008", "B0", "40"),
            ("C1 D6 41 02 06 0009100001", "B0", "40"),
        ] {
            let mut s = loadable(flags, types);
            // A field cut within its parameters has no symbols.
            let before = s.clone();
            let r = s.load_symbols(&load_ps(head, 0));
            assert_eq!(r, Err(OperationCheck), "{head}");
            assert_eq!(s, before, "{head}");
        }
        for (head, types) in [
            ("C1 D6 41 02 01", "40"),
            ("C1 D6 41 02 03 0009", "40"),
            ("C1 D6 41 02 06 0009000000", "40"),
            ("C1 D6 41 02 06 0000100000", "40"),
            ("E1 D6 FE 03 06 E000000000", "40"),
            ("41 40 41 06", "40"),
            ("01 EF 41 05", "40"),
            ("42 D6 41 02", "60"),
        ] {
            let sf = load_ps(head, 1);
            let r = loadable("B0", types).load_symbols(&sf);
            assert_eq!(r, Ok((sf, true)), "{head}");
        }
    }

    /// An error in the symbols: those before it are loaded, and the set has
    /// its ID ([CU] p. 1-31, [DS] p. 5-22); compressed ones are not
    /// checked.
    #[test]
    fn load_ps_loads_the_symbols_before_an_error() {
        let whole = load_ps("41 D6 FD 02", 2);
        // A third symbol, beyond X'FE', and a part of one.
        let over = load_ps("41 D6 FD 02", 3);
        let mut part = whole.clone();
        part.extend([0xAA; 17]);
        part[1] += 17;
        for sf in [over, part] {
            let mut s = loadable("B0", "40");
            assert_eq!(s.load_symbols(&sf), Ok((whole.clone(), false)));
            assert_eq!(put(&mut s, WriteCommand::Write, "00 2843D6"), Ok(()));
        }
        let mut sf = load_ps("42 D6 FE 02", 1);
        sf.extend([0xAA; 5]);
        sf[1] += 5;
        let r = loadable("B0", "60").load_symbols(&sf);
        assert_eq!(r, Ok((sf, true)));
    }

    /// A field longer than its length can say, the last one with the
    /// length 0: its own length goes to the client, or the field is refused.
    #[test]
    fn load_ps_longer_than_its_length() {
        let long = |head: &str, bytes: usize| {
            let mut sf = load_ps(head, 0);
            sf[..2].fill(0);
            sf.resize(bytes, 0xAA);
            sf
        };
        // Compressed symbols: as many as a length can say.
        let mut s = loadable("B0", "60");
        let mut sf = long("42 D6 41 02", 65_535);
        let sent = s.load_symbols(&sf);
        sf[..2].fill(0xFF);
        assert_eq!(sent, Ok((sf, true)));
        let before = s.clone();
        for bytes in [65_536, 65_546, 70_000] {
            let r = s.load_symbols(&long("42 C1 41 02", bytes));
            assert_eq!(r, Err(OperationCheck), "{bytes}");
            assert_eq!(s, before);
        }
        // Others: the 190 symbols of a set, and an operation check.
        let (sent, complete) = s.load_symbols(&long("41 C1 41 02", 70_000)).unwrap();
        assert_eq!((sent.len(), complete), (7 + 190 * SYMBOL, false));
        assert_eq!(sent[..2], (sent.len() as u16).to_be_bytes());
    }

    /// A display with the attributes of s3270 as a 3279.
    fn colored(graphic_escape: bool) -> Screen {
        let mut colors = vec![0x00];
        colors.extend(0xF1..=0xFF);
        Screen::new(Model::M2).with_attributes(Attributes {
            color: true,
            graphic_escape,
            colors,
            highlights: vec![0x00, 0xF1, 0xF2, 0xF4, 0xF8],
            symbols: None,
        })
    }

    fn put(s: &mut Screen, command: WriteCommand, data: &str) -> Result<(), OperationCheck> {
        s.write(command, Start::Cursor, &hex(data))
    }

    /// The screen after an Erase/Write of `data`, and what it reads in
    /// character mode of every type.
    fn written(mut s: Screen, data: &str) -> (Screen, Vec<u8>) {
        let r = put(&mut s, WriteCommand::EraseWrite, &format!("02 {data}"));
        assert_eq!(r, Ok(()), "{data}");
        let mut character = s.clone();
        character.set_reply_mode(2, &[0x41, 0x42, 0x43]).unwrap();
        let read = character.read_buffer(Start::Cursor);
        (s, read)
    }

    /// The values the display knows ([CU] pp. 1-40 to 1-42; D253, N127) are
    /// kept and read. One it does not know is the default of its type, and
    /// an unknown type has no effect (D255): the display is as if the
    /// program had sent the order beside it, and so are its reads.
    #[test]
    fn unknown_attributes_are_the_defaults() {
        for (order, read) in [
            ("2841F0 C1", "2841F0 C1"),
            ("2841F1 C1", "2841F1 C1"),
            ("2841F2 C1", "2841F2 C1"),
            ("2841F4 C1", "2841F4 C1"),
            ("2841F8 C1", "2841F8 C1"),
            ("2842F1 C1", "2842F1 C1"),
            ("2842F7 C1", "2842F7 C1"),
            ("2842FF C1", "2842FF C1"),
            ("2843F1 AD", "08AD"),
            ("08AD", "08AD"),
            ("2902C0C142F2", "2902C0C142F2"),
            ("2903 42F2 42F3 C0C1", "2902C0C142F3"),
            ("2902 45F2 C2F0", "2901C000"),
        ] {
            let read = hex(read);
            let (_, got) = written(colored(true), order);
            assert_eq!(got[3..3 + read.len()], read, "{order}");
        }
        for (order, same) in [
            // SA: each type's default after another value, or none.
            ("2841F2 284140 C1", "2841F2 284100 C1"),
            ("2841F3 C1", "284100 C1"),
            ("2842F2 2842F0 C1", "2842F2 284200 C1"),
            ("2842C1 C1", "284200 C1"),
            ("2843F1 284340 C1", "2843F1 284300 C1"),
            ("2843C1 C1", "284300 C1"),
            ("2841F2 2842F2 2800F1 C1", "2841F2 2842F2 280000 C1"),
            // SA: an unknown type, a field's own among them.
            ("2841F2 284440 C1", "2841F2 C1"),
            ("2841F2 28C060 C1", "2841F2 C1"),
            ("2841F2 28C1F0 28C2F0 C1", "2841F2 C1"),
            ("282828 2811C1 C1", "C1"),
            // SFE: also SA's own type X'00', and a set of SA alone.
            ("2902 41F3 C0C1", "2902 4100 C0C1"),
            ("2902 42F1 42F0", "2902 42F1 4200"),
            ("2902 43F1 C0C1", "2902 4300 C0C1"),
            ("2902 4340 C0C1", "2902 4300 C0C1"),
            ("2904 41F2 0000 4401 C0C1", "2902 41F2 C0C1"),
            ("2901 4401", "2900"),
            // MF: what it does not change stays.
            (
                "2903C0C141F242F2 114040 2C0141F3",
                "2903C0C141F242F2 114040 2C014100",
            ),
            (
                "2903C0C141F242F2 114040 2C0344010000FEFF C1",
                "2903C0C141F242F2 114040 2C00 C1",
            ),
        ] {
            assert_eq!(
                written(colored(true), order),
                written(colored(true), same),
                "{order}"
            );
            // Without the buffer nothing is kept, and the address is the
            // same.
            let plain = || Screen::new(Model::M2);
            assert_eq!(written(plain(), order), written(plain(), same), "{order}");
        }
        // Without graphic escape the APL/Text set is no value, and the
        // character of a Graphic Escape is taken as before.
        assert_eq!(
            written(colored(false), "2843F1 AD"),
            written(colored(false), "AD")
        );
        assert_eq!(
            written(colored(false), "08AD"),
            written(colored(false), "AD")
        );
    }

    /// What stays an operation check beside unknown attributes: an order
    /// cut short, MF not at an attribute, a Graphic Escape without a
    /// character, an address beyond the buffer, an unknown order. A printer
    /// has the same checks.
    #[test]
    fn other_errors_stay_checks() {
        for data in [
            "28",
            "2841",
            "2828",
            "29",
            "2901",
            "2902C0C141",
            "29014400 2901",
            "2C0142F2",
            "2C014401",
            "083F",
            "08FF",
            "3C40410800",
            "115E40",
            "125E40",
            "3C5E4040",
            "14",
        ] {
            let printer = Screen::printer((24, 80), (24, 80));
            for mut s in [colored(true), Screen::new(Model::M2), printer] {
                let escape = matches!(data, "083F" | "08FF" | "3C40410800");
                let checked = !escape || s.attributes().is_some();
                let r = put(&mut s, WriteCommand::EraseWrite, &format!("02{data}"));
                assert_eq!(r.is_err(), checked, "{data}");
            }
        }
    }

    /// SFE and MF on a printer, which has no extended attribute buffer: the
    /// field attribute alone, and beside types that the printer's buffer
    /// knows and one that it does not, in either order (D255).
    #[test]
    fn a_field_attribute_among_the_pairs_of_a_printer() {
        let printer = Screen::printer((24, 80), (24, 80));
        for (pairs, attribute) in [
            ("01 C0C1", 0xC1),
            ("02 C0C1 41F2", 0xC1),
            ("02 42F2 C0C1", 0xC1),
            ("02 43F1 C0C1", 0xC1),
            ("02 C0C1 4401", 0xC1),
            ("05 41F2 42F2 C0C1 43F1 4401", 0xC1),
            ("04 41F2 42F2 43F1 4401", 0x00),
        ] {
            let (s, _) = written(printer.clone(), &format!("29{pairs} E7"));
            assert_eq!(s.cell(0), Cell::Attribute(attribute), "SFE {pairs}");
            assert_eq!(s.cell(1), Cell::Char(0xE7), "SFE {pairs}");
            // MF without the field attribute leaves it.
            let kept = if attribute == 0 { 0x40 } else { attribute };
            let (s, _) = written(printer.clone(), &format!("1D40 114040 2C{pairs} E7"));
            assert_eq!(s.cell(0), Cell::Attribute(kept), "MF {pairs}");
            assert_eq!(s.cell(1), Cell::Char(0xE7), "MF {pairs}");
        }
    }

    /// The orders of two programs of MVS/CE's ISPF (D255): highlighting
    /// X'40' before a text; and a field of 19 characters X'28', which are
    /// six SA orders and a seventh with the SBA order behind the field and
    /// its first address byte. The second address byte is a character then,
    /// for the display as for its client.
    #[test]
    fn the_orders_of_two_programs() {
        let first = "114040 1DE8 284140 E4E3 11C150 1D40";
        let second = format!("{first} {} 11C1E5 1D60 C5", "28".repeat(19));
        let printer = Screen::printer((24, 80), (24, 80));
        for s in [colored(true), Screen::new(Model::M2), printer] {
            let (one, _) = written(s.clone(), first);
            assert_eq!(one.cell(1), Cell::Char(0xE4));
            assert_eq!(one.extended(1), Extended::default());
            assert_eq!(one.address, 81);
            let (two, read) = written(s, &second);
            let cells: Vec<Cell> = (80..85).map(|a| two.cell(a)).collect();
            assert_eq!(
                cells,
                [
                    Cell::Attribute(0x40),
                    Cell::Char(0xE5),
                    Cell::Attribute(0x60),
                    Cell::Char(0xC5),
                    Cell::Char(0x00),
                ]
            );
            assert!(!read.contains(&0x28), "{read:02X?}");
        }
    }

    /// A client in character mode that sends back the unknown attributes it
    /// was sent: no read gives them.
    #[test]
    fn unknown_attributes_of_a_client_are_the_defaults() {
        let mut s = colored(true);
        put(&mut s, WriteCommand::EraseWrite, "02 1DC1").unwrap();
        s.set_reply_mode(2, &[0x41, 0x42, 0x43]).unwrap();
        s.apply_inbound(&hex("7D 4040 1140C1 284140 C1 2842F2 2843C1 284440 C2"));
        assert_eq!(s.read_modified(), hex("7D 4040 1140C1 C1 2842F2 C2"));
    }

    /// Read Buffer and Read Modified in the three reply modes ([DS] pp.
    /// 3-11 to 3-13, 4-9): a green field with a red, a reversed, a default
    /// and an APL character, a null in red, then a protected field.
    #[test]
    fn the_reads_in_each_reply_mode() {
        let text = "02 114040 2902C0C142F4 2842F2C1 2841F2C2 280000C3 08AD 2842F200 1D60";
        let mut s = colored(true);
        put(&mut s, WriteCommand::EraseWrite, text).unwrap();
        let field = "60 4040 1DC1 C1 C2 C3 08AD 00 1D60 00";
        let extended = "60 4040 2902C0C142F4 C1 C2 C3 08AD 00 2901C060 00";
        let all = "60 4040 2902C0C142F4 2842F2C1 2841F2C2 284100 284200C3 08AD 2842F200
                   2901C060 28420000";
        let color = "60 4040 2902C0C142F4 2842F2C1 C2 284200C3 08AD 2842F200 2901C060 28420000";
        let modified = "60 4040 1140C1 C1 C2 C3 08AD";
        for (mode, types, buffer, read) in [
            (0, "", field, modified),
            (1, "", extended, modified),
            (
                2,
                "414243",
                all,
                "60 4040 1140C1 2842F2C1 2841F2C2 284100 284200C3 08AD",
            ),
            (2, "42", color, "60 4040 1140C1 2842F2C1 C2 284200C3 08AD"),
            (
                2,
                "42424242",
                color,
                "60 4040 1140C1 2842F2C1 C2 284200C3 08AD",
            ),
            (2, "", extended, modified),
        ] {
            s.set_reply_mode(mode, &hex(types)).unwrap();
            let buffer = hex(buffer);
            assert_eq!(
                s.read_buffer(Start::Cursor)[..buffer.len()],
                buffer,
                "{mode} {types}"
            );
            assert_eq!(s.read_modified(), hex(read), "{mode} {types}");
        }
        assert!(s.set_reply_mode(2, &[0x41, 0x45]).is_err());
        assert!(s.set_reply_mode(3, &[]).is_err());
        // An unformatted display in character mode.
        s.set_reply_mode(2, &[0x42]).unwrap();
        put(
            &mut s,
            WriteCommand::EraseWrite,
            "02 2842F2C1 00 C2 284200C3",
        )
        .unwrap();
        assert_eq!(s.read_modified(), hex("60 4040 2842F2C1 C2 284200C3"));
        // The defaults: Read Buffer as without the buffer.
        let mut plain = Screen::new(Model::M2);
        let mut s = colored(true);
        for d in [&mut s, &mut plain] {
            put(d, WriteCommand::EraseWrite, "02 1DC1 C1C2 1D60").unwrap();
        }
        assert_eq!(
            s.read_buffer(Start::Cursor),
            plain.read_buffer(Start::Cursor)
        );
    }

    /// What sets the reply mode back to field mode ([CU] Figure 1-10): the
    /// WCC's reset bit in Erase/Write and Erase/Write Alternate, and
    /// CLEAR, pressed or from the client; a Write does not.
    #[test]
    fn the_reply_mode_is_reset() {
        use WriteCommand::{EraseWrite, EraseWriteAlternate, Write};
        for (command, wcc, stays) in [
            (Write, "C2", true),
            (EraseWrite, "02", true),
            (EraseWriteAlternate, "02", true),
            (EraseWrite, "42", false),
            (EraseWriteAlternate, "42", false),
        ] {
            let mut s = colored(true);
            s.set_reply_mode(1, &[]).unwrap();
            put(&mut s, command, wcc).unwrap();
            let mode = if stays {
                ReplyMode::ExtendedField
            } else {
                ReplyMode::Field
            };
            assert_eq!(*s.reply_mode(), mode, "{command:?} {wcc}");
        }
        let mut s = colored(true);
        s.set_reply_mode(2, &[0x41]).unwrap();
        assert!(s.reset_reply_mode());
        assert_eq!(*s.reply_mode(), ReplyMode::Field);
        assert!(!s.reset_reply_mode());
        for by_client in [true, false] {
            let mut s = colored(true);
            s.set_reply_mode(1, &[]).unwrap();
            if by_client {
                s.apply_inbound(&[aid::CLEAR]);
            } else {
                assert!(s.press(aid::CLEAR));
            }
            assert_eq!(*s.reply_mode(), ReplyMode::Field);
        }
    }

    /// A client in character mode after the display's CLEAR: its SA orders
    /// are kept, and the read gives none.
    #[test]
    fn sa_orders_of_a_client_are_kept_and_read_by_the_mode() {
        let mut s = colored(true);
        put(&mut s, WriteCommand::Write, "02 114040 1DC1 C1C2").unwrap();
        s.apply_inbound(&hex("7D 4040 1140C1 2842F2 C1 08AD 280000 C3"));
        assert_eq!(s.read_modified(), hex("7D 4040 1140C1 C1 08AD C3"));
        s.set_reply_mode(2, &[0x42]).unwrap();
        assert_eq!(
            s.read_modified(),
            hex("7D 4040 1140C1 2842F2C1 08AD 284200C3")
        );
        // A client whose reply names no graphic escape sends one all the
        // same, or SA with the set: the character alone.
        let mut s = colored(false);
        put(&mut s, WriteCommand::Write, "02 114040 1DC1 C1C2").unwrap();
        s.apply_inbound(&hex("7D 4040 1140C1 08AD 2843F1 AE 2842F2 AF"));
        s.set_reply_mode(2, &[0x42, 0x43]).unwrap();
        assert_eq!(s.read_modified(), hex("7D 4040 1140C1 ADAE 2842F2AF"));
    }

    #[test]
    fn addresses() {
        // [DS] Appendix D: 160 is X'C2' X'60' in the 12-bit form; 800
        // 14-bit is X'03' X'20'.
        assert_eq!(encode_address(160), [0xC2, 0x60]);
        assert_eq!(decode_address(0xC2, 0x60), Some(160));
        assert_eq!(decode_address(0x03, 0x20), Some(800));
        assert_eq!(decode_address(0x83, 0x20), None);
        for a in [0, 79, 1919, 3563] {
            let [b0, b1] = encode_address(a);
            assert_eq!(decode_address(b0, b1), Some(a));
        }
    }

    /// A client's query reply (D167 Q2): s3270 4.1 with `-oversize
    /// 100x40`, as it answered Hercules' Read Partition Query (the black
    /// box of 2026-11-30): the Implicit Partition's alternate size.
    #[test]
    fn the_size_in_a_query_reply() {
        let reply = [
            &[0x88][..],
            &[
                0x00, 0x0E, 0x81, 0x80, 0x80, 0x81, 0x84, 0x85, 0x86, 0x87, 0x88, 0x95, 0xA1, 0xA6,
            ],
            &[
                0x00, 0x17, 0x81, 0x81, 0x01, 0x00, 0x00, 0x64, 0x00, 0x28, 0x01, 0x00, 0x0A, 0x02,
            ],
            &[0xE5, 0x00, 0x02, 0x00, 0x6F, 0x09, 0x0C, 0x0F, 0xA0],
            &[0x00, 0x07, 0x81, 0x88, 0x00, 0x01, 0x02],
            &[
                0x00, 0x11, 0x81, 0xA6, 0x00, 0x00, 0x0B, 0x01, 0x00, 0x00, 0x50, 0x00, 0x18,
            ],
            &[0x00, 0x64, 0x00, 0x28],
        ]
        .concat();
        assert_eq!(reply_size(&reply), Some((40, 100)));
        // The Usable Area alone; neither; no query reply; a length
        // beyond the record.
        let usable = &reply[..reply.len() - 17];
        let usable = [usable, &[0x00, 0x17, 0x81, 0x81][..]].concat();
        assert_eq!(reply_size(&usable[..usable.len() - 4]), Some((40, 100)));
        assert_eq!(reply_size(&reply[..15]), None);
        assert_eq!(reply_size(&[aid::ENTER, 0x40, 0x40]), None);
        assert_eq!(reply_size(&[0x88, 0x00, 0x17, 0x81, 0x81, 0x01]), None);
        // What a display takes (Q2): 24x80 to 16384 positions.
        for (size, usable) in [
            ((24, 80), true),
            ((40, 100), true),
            ((62, 160), true),
            ((128, 128), true),
            ((128, 129), false),
            ((23, 132), false),
            ((43, 79), false),
        ] {
            assert_eq!(usable_size(size), usable, "{size:?}");
        }
    }

    /// Inbound addresses of a buffer of 4096 positions or more are
    /// 14-bit ([DS] p. 4-4; D167 Q3b, N78); 9000 is X'2328'.
    #[test]
    fn a_large_buffer_reads_14_bit_addresses() {
        let mut s = Screen::with_sizes((24, 80), (62, 160));
        let mut stream = vec![0xC3, 0x11, 0x23, 0x28, 0x1D, 0xC1, 0x13];
        stream.extend(e("AB"));
        s.write(WriteCommand::EraseWriteAlternate, Start::Cursor, &stream)
            .unwrap();
        assert_eq!(s.size(), (62, 160));
        assert_eq!(s.cursor(), 9001);
        let mut expected = vec![aid::NONE, 0x23, 0x29, 0x11, 0x23, 0x29];
        expected.extend(e("AB"));
        assert_eq!(s.read_modified(), expected);
        assert_eq!(s.read_buffer(Start::Cursor)[..3], [aid::NONE, 0x23, 0x29]);
        // The last position, and one beyond: operation check.
        let last = 62 * 160 - 1;
        let at = |a: u16| [&[0xC3, 0x11][..], &encode_address_14(a), &[0xC1]].concat();
        assert!(
            s.write(WriteCommand::EraseWriteAlternate, Start::Cursor, &at(last))
                .is_ok()
        );
        assert_eq!(
            s.write(
                WriteCommand::EraseWriteAlternate,
                Start::Cursor,
                &at(last + 1)
            ),
            Err(OperationCheck)
        );
        // The same display in its default size: 12-bit.
        s.write(
            WriteCommand::EraseWrite,
            Start::Cursor,
            &[0xC3, 0x11, 0x5D, 0x7F, 0x13],
        )
        .unwrap();
        assert_eq!(s.read_modified(), [aid::NONE, 0x5D, 0x7F]);
        // Below 4096 positions the 12-bit form, as for the models; 4096
        // itself (32x128) the 14-bit form.
        let mut s = Screen::with_sizes((24, 80), (40, 100));
        s.write(
            WriteCommand::EraseWriteAlternate,
            Start::Cursor,
            &[0xC3, 0x11, 0x7E, 0x5F, 0x13],
        )
        .unwrap();
        assert_eq!(s.read_modified(), [aid::NONE, 0x7E, 0x5F]);
        let mut s = Screen::with_sizes((24, 80), (32, 128));
        s.write(
            WriteCommand::EraseWriteAlternate,
            Start::Cursor,
            &[0xC3, 0x11, 0x0F, 0xFF, 0x13],
        )
        .unwrap();
        assert_eq!(s.read_modified(), [aid::NONE, 0x0F, 0xFF]);
    }

    /// A screen with a protected label and an unprotected input field.
    fn logon() -> Screen {
        let mut s = Screen::new(Model::M2);
        let mut stream = vec![0x03]; // WCC: keyboard restore, reset MDT
        stream.extend_from_slice(&[0x11, 0x40, 0x40, 0x1D, 0x60]); // SBA 0, SF protected
        stream.extend(e("LOGON:"));
        stream.extend_from_slice(&[0x1D, 0x40, 0x13]); // SF unprotected, IC
        stream.extend_from_slice(&[0x11, 0x40, 0x5A, 0x1D, 0x60]); // SBA 26, SF protected
        s.write(WriteCommand::EraseWrite, Start::Cursor, &stream)
            .unwrap();
        s
    }

    #[test]
    fn writes_and_reads_a_formatted_screen() {
        let mut s = logon();
        assert_eq!(s.cursor(), 8);
        assert_eq!(s.text().lines().next(), Some(" LOGON:"));
        // The operator types into the input field and presses ENTER.
        s.type_text("TSO").unwrap();
        assert!(s.press(aid::ENTER));
        assert!(s.keyboard_locked);
        // Read Modified: AID, cursor 11, SBA 8 and the field.
        let mut expected = vec![aid::ENTER, 0x40, 0x4B, 0x11, 0x40, 0xC8];
        expected.extend(e("TSO"));
        assert_eq!(s.read_modified(), expected);
        // Typing into the protected label is inhibited; the keyboard is
        // locked until a write restores it.
        s.write(WriteCommand::Write, Start::Cursor, &[0x02])
            .unwrap();
        s.set_cursor(0, 2);
        assert_eq!(s.type_text("X"), Err(InputInhibited));
        // Read Buffer: AID none, cursor, every position.
        let rb = s.read_buffer(Start::Cursor);
        assert_eq!(rb[..6], [aid::NONE, 0x40, 0xC2, 0x1D, 0x60, 0xD3]);
        assert_eq!(rb.len(), 3 + 1920 + 3);
    }

    #[test]
    fn orders() {
        let mut s = Screen::new(Model::M5);
        // E/WA: 27x132; RA fills row 0 with '-', EUA keeps attributes.
        let mut stream = vec![0x00, 0x3C];
        stream.extend_from_slice(&encode_address(132));
        stream.push(0x60);
        s.write(WriteCommand::EraseWriteAlternate, Start::Cursor, &stream)
            .unwrap();
        assert_eq!(s.size(), (27, 132));
        assert_eq!(s.text().lines().next().unwrap(), "-".repeat(132));
        // PT to the next unprotected field, MF on an attribute, an SBA
        // beyond the buffer: operation check.
        let mut s = logon();
        s.write(
            WriteCommand::Write,
            Start::Cursor,
            &[0x00, 0x11, 0x40, 0x40, 0x05, 0xC1],
        )
        .unwrap();
        assert_eq!(s.cell(8), Cell::Char(0xC1));
        s.write(
            WriteCommand::Write,
            Start::Cursor,
            &[0x00, 0x11, 0x40, 0x47, 0x2C, 0x01, 0xC0, 0x41],
        )
        .unwrap();
        assert_eq!(s.cell(7), Cell::Attribute(0x41));
        assert_eq!(
            s.write(
                WriteCommand::Write,
                Start::Cursor,
                &[0x00, 0x11, 0x7F, 0x7F]
            ),
            Err(OperationCheck)
        );
        // A truncated order and an invalid code.
        assert_eq!(
            s.write(WriteCommand::Write, Start::Cursor, &[0x00, 0x1D]),
            Err(OperationCheck)
        );
        assert_eq!(
            s.write(WriteCommand::Write, Start::Cursor, &[0x00, 0x01]),
            Err(OperationCheck)
        );
    }

    #[test]
    fn inbound_of_a_remote_buffer() {
        // The screen of a TN3270 client: ENTER with "TSO" in the field at
        // 8; the shadow buffer reads it back the same way.
        let mut s = logon();
        let mut record = vec![aid::ENTER, 0x40, 0x4B, 0x11, 0x40, 0xC8];
        record.extend(e("TSO"));
        s.apply_inbound(&record);
        assert!(s.keyboard_locked);
        assert_eq!(s.cursor(), 11);
        assert_eq!(s.read_modified(), record);
        // A shorter field later: the rest of the field is nulled.
        s.write(WriteCommand::Write, Start::Cursor, &[0x02])
            .unwrap();
        let mut record = vec![aid::ENTER, 0x40, 0xC9, 0x11, 0x40, 0xC8];
        record.extend(e("X"));
        s.apply_inbound(&record);
        assert_eq!(s.cell(9), Cell::Char(0));
        assert_eq!(s.read_modified(), record);
        // A PA key: the AID alone.
        s.write(WriteCommand::Write, Start::Cursor, &[0x02])
            .unwrap();
        s.apply_inbound(&[aid::PA2]);
        assert_eq!(s.read_modified(), [aid::PA2]);
    }

    #[test]
    fn short_reads_clear_and_unformatted_screens() {
        let mut s = logon();
        assert!(s.press(aid::PA1));
        assert_eq!(s.read_modified(), [aid::PA1]);
        s.write(WriteCommand::Write, Start::Cursor, &[0x02])
            .unwrap();
        assert!(s.press(aid::CLEAR));
        assert_eq!(s.text().trim(), "");
        s.write(WriteCommand::Write, Start::Cursor, &[0x02])
            .unwrap();
        s.type_text("HELLO").unwrap();
        s.press(aid::ENTER);
        let mut expected = vec![aid::ENTER, 0x40, 0xC5];
        expected.extend(e("HELLO"));
        assert_eq!(s.read_modified(), expected);
        assert_eq!(aid::pf(1), 0xF1);
        assert_eq!(aid::pf(12), 0x7C);
        assert_eq!(aid::pf(24), 0x4C);
        // Erase All Unprotected: the input field emptied, the cursor in
        // it, the keyboard restored.
        let mut s = logon();
        s.type_text("TSO").unwrap();
        s.press(aid::ENTER);
        s.erase_all_unprotected();
        assert_eq!(s.cursor(), 8);
        assert!(!s.keyboard_locked);
        assert_eq!(s.cell(8), Cell::Char(0));
    }
}
