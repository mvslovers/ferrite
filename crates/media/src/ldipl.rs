//! Hercules' list-directed IPL format: a control file that names
//! binary files and the absolute addresses to load them at, one per
//! line, as written by ASMA:
//!
//! ```text
//! unnamed.bin 0x0
//! ```
//!
//! The address is hexadecimal, with or without `0x`, and defaults to
//! zero. Blank lines and lines beginning with `*` or `#` are comments.
//! File names are relative to the directory of the control file.

use std::io;
use std::path::Path;

/// A region to load: its absolute address and contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    /// The absolute address of the first byte.
    pub address: u64,
    /// The contents.
    pub bytes: Vec<u8>,
}

/// One entry of a control file: a file name and its load address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The file name, relative to the directory of the control file.
    pub file: String,
    /// The absolute load address.
    pub address: u64,
}

/// Parses the text of a control file.
pub fn parse(text: &str) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('*') || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let file = words.next().unwrap_or_default().to_string();
        let address = match words.next() {
            None => 0,
            Some(a) => {
                let digits = a
                    .strip_prefix("0x")
                    .or_else(|| a.strip_prefix("0X"))
                    .unwrap_or(a);
                u64::from_str_radix(digits, 16).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("line {}: invalid address {a:?}", n + 1),
                    )
                })?
            }
        };
        entries.push(Entry { file, address });
    }
    Ok(entries)
}

/// Reads a control file and the files it names.
pub fn load(control: &Path) -> io::Result<Vec<Region>> {
    let dir = control.parent().unwrap_or(Path::new("."));
    parse(&std::fs::read_to_string(control)?)?
        .into_iter()
        .map(|e| {
            Ok(Region {
                address: e.address,
                bytes: std::fs::read(dir.join(&e.file))?,
            })
        })
        .collect()
}

/// Whether every region is within `size` bytes of storage.
pub fn fits(regions: &[Region], size: u64) -> bool {
    regions.iter().all(|r| {
        let end = r.address.checked_add(r.bytes.len() as u64);
        end.is_some_and(|end| end <= size)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_entries() {
        let text = "* comment\n\nunnamed.bin 0x0\ncore.bin 2000\n# more\nlow.bin\n";
        let e = parse(text).unwrap();
        assert_eq!(
            e,
            [
                Entry {
                    file: "unnamed.bin".into(),
                    address: 0
                },
                Entry {
                    file: "core.bin".into(),
                    address: 0x2000
                },
                Entry {
                    file: "low.bin".into(),
                    address: 0
                },
            ]
        );
        assert!(parse("x.bin 0xZZ").is_err());
    }
}
