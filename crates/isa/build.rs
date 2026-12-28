//! Generates static instruction and facility tables from the catalogue
//! files in `catalog/` (see `catalog/s370.toml` and
//! `catalog/s370-facilities.toml` for the field definitions).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;

#[derive(Deserialize)]
struct Catalogue {
    insn: Vec<Entry>,
}

#[derive(Deserialize)]
struct Facilities {
    facility: Vec<FacilityEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FacilityEntry {
    id: String,
    name: String,
    source: String,
    state: String,
    #[serde(default)]
    removable: bool,
    #[serde(default)]
    fixed_on: Vec<String>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    members: Vec<String>,
    #[serde(default)]
    excludes: Vec<String>,
    #[serde(default)]
    limits: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Cc {
    Codes(Vec<String>),
    Word(String),
}

#[derive(Deserialize)]
struct Entry {
    mnemonic: String,
    name: String,
    opcode: String,
    format: String,
    #[serde(default)]
    ss_form: String,
    privileged: bool,
    semiprivileged: bool,
    cc: Cc,
    exceptions: Vec<String>,
    alignment: String,
    interruptible: bool,
    facility: String,
    page: String,
    #[serde(default)]
    implementation: String,
    #[serde(default)]
    limits: String,
}

fn format_variant(entry: &Entry) -> &'static str {
    match (entry.format.as_str(), entry.ss_form.as_str()) {
        ("RR", _) => "Rr",
        ("RX", _) => "Rx",
        ("RS", _) => "Rs",
        ("SI", _) => "Si",
        ("S", _) => "S",
        ("RRE", _) => "Rre",
        ("E", _) => "E",
        ("RI", _) => "Ri",
        ("RSI", _) => "Rsi",
        ("RIL", _) => "Ril",
        ("RXY", _) => "Rxy",
        ("RSY", _) => "Rsy",
        ("RSY-b", _) => "RsyB",
        ("RSL", _) => "Rsl",
        ("RRS", _) => "Rrs",
        ("RIS", _) => "Ris",
        ("RIE-a", _) => "RieA",
        ("RIE-b", _) => "RieB",
        ("RIE-c", _) => "RieC",
        ("RIE-d", _) => "RieD",
        ("RRF", _) => "Rrf",
        ("RRF-a", _) => "RrfA",
        ("RRF-b", _) => "RrfB",
        ("RRF-e", _) => "RrfE",
        ("RRF-b4", _) => "RrfB4",
        ("RXE", _) => "Rxe",
        ("RRD", _) => "Rrd",
        ("RXF", _) => "Rxf",
        ("SIL", _) => "Sil",
        ("SIY", _) => "Siy",
        ("SSE", _) => "Sse",
        ("SSF", "D1,D2,R3") => "SsfR3Last",
        ("SSF", _) => "Ssf",
        ("SS", "L") => "SsL",
        ("SS", "L2") => "SsL2",
        ("SS", "L1,L2") => "SsL1L2",
        ("SS", "L1,I3") => "SsL1I3",
        ("SS", "R1,R3") => "SsR1R3",
        ("", _) => "Unknown",
        (f, s) => panic!("{}: unknown format {f:?} / {s:?}", entry.mnemonic),
    }
}

/// The facility catalogue of `name`: a static for each facility, the list
/// of them in the catalogue's order (the order of the indices of a
/// `FacilitySet`), and the set of the standard facilities. Returns the
/// ids by index.
fn generate_facilities(name: &str, path: &Path, out: &mut String) -> Vec<String> {
    let text = std::fs::read_to_string(path).expect("read facility catalogue");
    let cat: Facilities = toml::from_str(&text).expect("parse facility catalogue");
    assert!(cat.facility.len() <= 256, "at most 256 facilities");
    let ids: Vec<String> = cat.facility.iter().map(|f| f.id.clone()).collect();
    let mut standard = [0u64; 4];
    for (index, f) in cat.facility.iter().enumerate() {
        assert!(
            ids.iter().filter(|id| **id == f.id).count() == 1,
            "duplicate facility {}",
            f.id
        );
        assert!(
            f.id.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "facility id {:?}: lower case, digits and hyphens",
            f.id
        );
        for r in &f.requires {
            assert!(ids.contains(r), "facility {} requires unknown {r}", f.id);
        }
        for m in &f.members {
            assert!(
                ids.contains(m),
                "facility {} has the unknown member {m}",
                f.id
            );
            assert!(*m != f.id, "facility {} is no member of itself", f.id);
        }
        for x in &f.excludes {
            assert!(ids.contains(x), "facility {} excludes unknown {x}", f.id);
            assert!(*x != f.id, "facility {} does not exclude itself", f.id);
        }
        let state = match f.state.as_str() {
            "standard" => "Standard",
            "optional" => "Optional",
            "absent" => "Absent",
            other => panic!("facility {}: unknown state {other:?}", f.id),
        };
        assert!(
            !f.removable || state == "Standard",
            "facility {}: only a standard facility is removable",
            f.id
        );
        assert!(
            f.fixed_on.is_empty() || f.removable,
            "facility {}: fixed_on is for a removable one",
            f.id
        );
        for m in &f.fixed_on {
            assert!(
                !m.is_empty() && m.chars().all(|c| c.is_ascii_digit()),
                "facility {}: fixed_on {m:?}: a model's number",
                f.id
            );
        }
        if state == "Standard" {
            standard[index >> 6] |= 1 << (index & 63);
        }
        assert!(
            !f.source.is_empty(),
            "facility {}: source names the manual and its pages",
            f.id
        );
        writeln!(
            out,
            "static {name}_FACILITY_{index}: Facility = Facility {{ index: {index}, id: {:?}, \
             name: {:?}, state: FacilityState::{state}, removable: {}, \
             fixed_on: &{:?}, requires: &{:?}, members: &{:?}, excludes: &{:?}, limits: {:?} }};",
            f.id, f.name, f.removable, f.fixed_on, f.requires, f.members, f.excludes, f.limits,
        )
        .unwrap();
    }
    writeln!(
        out,
        "/// The facilities of the {name} catalogue, by index.\n\
         pub static {name}_FACILITIES: &[&Facility] = &["
    )
    .unwrap();
    for index in 0..cat.facility.len() {
        writeln!(out, "    &{name}_FACILITY_{index},").unwrap();
    }
    writeln!(out, "];").unwrap();
    writeln!(
        out,
        "/// The standard facilities of the {name} catalogue: installed unless\n\
         /// the configuration removes them.\n\
         pub const {name}_STANDARD_FACILITIES: FacilitySet = FacilitySet::from_bits({standard:?});"
    )
    .unwrap();
    ids
}

fn generate(name: &str, path: &Path, facilities: &[String], out: &mut String) {
    let text = std::fs::read_to_string(path).expect("read catalogue");
    let cat: Catalogue = toml::from_str(&text).expect("parse catalogue");

    // The instruction of each operation code, and those that share it
    // with one of another facility (X'84' is WRITE DIRECT of direct
    // control and BRANCH RELATIVE ON INDEX HIGH): the first in the
    // catalogue's order is the one of the decoder tables, the others are
    // its alternates.
    let mut by_opcode: BTreeMap<String, usize> = BTreeMap::new();
    let mut alternates: Vec<(usize, usize)> = Vec::new();
    writeln!(
        out,
        "/// Instructions of the {name} catalogue, sorted by opcode."
    )
    .unwrap();
    writeln!(out, "pub static {name}: &[Insn] = &[").unwrap();
    let mut entries: Vec<&Entry> = cat.insn.iter().collect();
    entries.sort_by(|a, b| a.opcode.cmp(&b.opcode));
    for (index, e) in entries.iter().enumerate() {
        // Two hexadecimal digits: one byte. Four: two bytes. Three: the
        // first byte and the extension in bits 12-15, as IBM writes the
        // operation codes of the RI format (A7A); bits 8-11 are R1.
        let digits = u16::from_str_radix(&e.opcode, 16).expect("hex opcode");
        let (opcode, bytes, extension) = match e.opcode.len() {
            2 => (digits, 1, false),
            4 => (digits, 2, false),
            3 => ((digits & 0xFF0) << 4 | (digits & 0xF), 2, true),
            _ => panic!(
                "{}: opcode {:?} of two, three or four digits",
                e.mnemonic, e.opcode
            ),
        };
        assert_eq!(
            extension,
            e.format == "RI" || e.format == "RIL" || e.format == "SSF",
            "{}: an opcode of three digits is one of the RI, RIL or SSF format, and only that",
            e.mnemonic
        );
        if let Some(&first) = by_opcode.get(&e.opcode) {
            assert_ne!(
                entries[first].facility, e.facility,
                "duplicate opcode {} in the facility {}",
                e.opcode, e.facility
            );
            alternates.push((first, index));
        } else {
            by_opcode.insert(e.opcode.clone(), index);
        }
        let facility = facilities
            .iter()
            .position(|f| *f == e.facility)
            .unwrap_or_else(|| panic!("{}: unknown facility {:?}", e.mnemonic, e.facility));
        let cc = match &e.cc {
            Cc::Codes(c) => {
                assert_eq!(c.len(), 4, "{}: cc needs four entries", e.mnemonic);
                format!("Cc::Set([{:?}, {:?}, {:?}, {:?}])", c[0], c[1], c[2], c[3])
            }
            Cc::Word(w) => match w.as_str() {
                "unchanged" => "Cc::Unchanged".into(),
                "loaded" => "Cc::Loaded".into(),
                "model-dependent" => "Cc::ModelDependent".into(),
                other => panic!("{}: unknown cc {other:?}", e.mnemonic),
            },
        };
        let implementation = match e.implementation.as_str() {
            "" | "complete" => "Complete",
            "simplified" => "Simplified",
            other => panic!("{}: unknown implementation {other:?}", e.opcode),
        };
        assert_eq!(
            implementation == "Simplified",
            !e.limits.is_empty(),
            "{}: a simplified implementation, and only one, has limits",
            e.opcode
        );
        writeln!(
            out,
            "    Insn {{ mnemonic: {:?}, name: {:?}, opcode: {:#06X}, opcode_bytes: {}, extension: {extension}, \
             format: Format::{}, privileged: {}, semiprivileged: {}, cc: {}, \
             exceptions: &{:?}, alignment: {:?}, interruptible: {}, facility: &{name}_FACILITY_{}, page: {:?}, \
             implementation: Implementation::{implementation}, limits: {:?} }},",
            e.mnemonic,
            e.name,
            opcode,
            bytes,
            format_variant(e),
            e.privileged,
            e.semiprivileged,
            cc,
            e.exceptions,
            e.alignment,
            e.interruptible,
            facility,
            e.page,
            e.limits,
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();

    // First-byte table: 0 = not assigned, 1..=n = index + 1 of a one-byte
    // opcode, 0x8000 | k = second-byte table k, and 0xC000 | k where that
    // second byte is the instruction's sixth.
    let mut first = vec![0u16; 256];
    let mut second: Vec<(u8, Vec<u16>)> = Vec::new();
    // The first bytes whose instructions have the second byte of the
    // operation code at their end, in the sixth byte (RXY, RSY, RSL,
    // RXF and the formats of X'EC' and SIY), and
    // those whose instructions have it in the second byte.
    let mut sixth: Vec<u8> = Vec::new();
    let mut not_sixth: Vec<u8> = Vec::new();
    for (op, &index) in &by_opcode {
        let bytes = u16::from_str_radix(op, 16).unwrap();
        if op.len() == 4 {
            let hi = (bytes >> 8) as u8;
            let list = if matches!(
                entries[index].format.as_str(),
                "RXY"
                    | "RSY"
                    | "RSY-b"
                    | "RSL"
                    | "RRS"
                    | "RIS"
                    | "RIE-a"
                    | "RIE-b"
                    | "RIE-c"
                    | "RIE-d"
                    | "RXF"
                    | "RXE"
                    | "SIY"
            ) {
                &mut sixth
            } else {
                &mut not_sixth
            };
            if !list.contains(&hi) {
                list.push(hi);
            }
        }
        if op.len() == 2 {
            assert_eq!(
                first[bytes as usize], 0,
                "opcode {op} also used as a prefix"
            );
            first[bytes as usize] = index as u16 + 1;
        } else {
            // Three digits: the second byte's high digit is R1, so the
            // instruction takes the sixteen places with its extension.
            let (hi, places): (u8, Vec<usize>) = if op.len() == 3 {
                let ext = (bytes & 0xF) as usize;
                ((bytes >> 4) as u8, (0..16).map(|r| r << 4 | ext).collect())
            } else {
                ((bytes >> 8) as u8, vec![(bytes & 0xFF) as usize])
            };
            let k = match second.iter().position(|(p, _)| *p == hi) {
                Some(k) => k,
                None => {
                    assert_eq!(first[hi as usize], 0, "prefix {hi:02X} is also an opcode");
                    second.push((hi, vec![0; 256]));
                    let at_the_end = if sixth.contains(&hi) { 0x4000 } else { 0 };
                    assert!(second.len() <= 0x4000, "too many second-byte tables");
                    first[hi as usize] = 0x8000 | at_the_end | (second.len() as u16 - 1);
                    second.len() - 1
                }
            };
            for lo in places {
                assert_eq!(
                    second[k].1[lo], 0,
                    "opcode {op} meets another of its prefix"
                );
                second[k].1[lo] = index as u16 + 1;
            }
        }
    }
    writeln!(
        out,
        "/// The instructions of the {name} catalogue that share an operation\n\
         /// code with one of another facility: the index of the one in the\n\
         /// decoder tables, and the index of the other.\n\
         static {name}_ALTERNATES: &[(u16, u16)] = &{alternates:?};"
    )
    .unwrap();
    for hi in &sixth {
        assert!(
            !not_sixth.contains(hi),
            "the operation codes that begin with {hi:02X} end in the second byte and in the sixth"
        );
    }
    writeln!(out, "static {name}_FIRST: [u16; 256] = {first:?};").unwrap();
    writeln!(
        out,
        "static {name}_SECOND: [[u16; 256]; {}] = [",
        second.len()
    )
    .unwrap();
    for (_, table) in &second {
        writeln!(out, "    {table:?},").unwrap();
    }
    writeln!(out, "];").unwrap();
    writeln!(
        out,
        "/// Decoder tables of the {name} catalogue.\n\
         pub static {name}_TABLES: Tables = Tables {{ insns: {name}, first: &{name}_FIRST, second: &{name}_SECOND, alternates: {name}_ALTERNATES }};"
    )
    .unwrap();
}

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("catalog");
    let s370 = dir.join("s370.toml");
    let s370_facilities = dir.join("s370-facilities.toml");
    println!("cargo:rerun-if-changed={}", s370.display());
    println!("cargo:rerun-if-changed={}", s370_facilities.display());

    let mut out = String::from("// Generated by build.rs from catalog/*.toml. Do not edit.\n\n");
    let facilities = generate_facilities("S370", &s370_facilities, &mut out);
    generate("S370", &s370, &facilities, &mut out);
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("catalog.rs");
    std::fs::write(dest, out).expect("write generated tables");
}
