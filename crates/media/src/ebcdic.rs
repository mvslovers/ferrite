//! Translation between ASCII text and EBCDIC, code page 037 (US/Canada),
//! for the printable ASCII characters. Other bytes translate to the
//! substitute character: '?' (X'6F') towards EBCDIC, '.' towards ASCII.

/// EBCDIC code points of the ASCII characters X'20' to X'7E'.
const PRINTABLE: [u8; 95] = [
    0x40, 0x5A, 0x7F, 0x7B, 0x5B, 0x6C, 0x50, 0x7D, 0x4D, 0x5D, 0x5C, 0x4E, 0x6B, 0x60, 0x4B,
    0x61, // space to /
    0xF0, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, // 0 to 9
    0x7A, 0x5E, 0x4C, 0x7E, 0x6E, 0x6F, 0x7C, // : to @
    0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xD1, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7,
    0xD8, 0xD9, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, // A to Z
    0xBA, 0xE0, 0xBB, 0xB0, 0x6D, 0x79, // [ \ ] ^ _ `
    0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
    0x98, 0x99, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, // a to z
    0xC0, 0x4F, 0xD0, 0xA1, // { | } ~
];

/// The EBCDIC substitute for untranslatable characters ('?').
const SUBSTITUTE: u8 = 0x6F;

/// Translates an ASCII byte to EBCDIC.
pub fn from_ascii(b: u8) -> u8 {
    match b {
        0x20..=0x7E => PRINTABLE[usize::from(b - 0x20)],
        _ => SUBSTITUTE,
    }
}

/// The printable ASCII character of an EBCDIC byte, if it has one.
pub fn printable(b: u8) -> Option<u8> {
    PRINTABLE
        .iter()
        .position(|&e| e == b)
        .map(|i| 0x20 + i as u8)
}

/// Translates an EBCDIC byte to ASCII.
pub fn to_ascii(b: u8) -> u8 {
    printable(b).unwrap_or(b'.')
}

/// Translates ASCII text to EBCDIC.
pub fn encode(text: &str) -> Vec<u8> {
    text.bytes().map(from_ascii).collect()
}

/// Translates EBCDIC to ASCII text.
pub fn decode(data: &[u8]) -> String {
    data.iter().map(|&b| char::from(to_ascii(b))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let text: String = (0x20u8..=0x7E).map(char::from).collect();
        assert_eq!(decode(&encode(&text)), text);
        assert_eq!(
            encode("HELLO, World 1"),
            [
                0xC8, 0xC5, 0xD3, 0xD3, 0xD6, 0x6B, 0x40, 0xE6, 0x96, 0x99, 0x93, 0x84, 0x40, 0xF1
            ]
        );
        assert_eq!(from_ascii(b'\n'), SUBSTITUTE);
        assert_eq!(to_ascii(0x00), b'.');
        assert_eq!(printable(0x00), None);
        assert_eq!(printable(0x4B), Some(b'.'));
        assert_eq!(printable(0x40), Some(b' '));
    }
}
