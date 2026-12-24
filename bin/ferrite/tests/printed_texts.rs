//! What the programs print names nothing that a user cannot look up: no
//! number of a decision, a deviation or an issue of the project, and no
//! document of its maintainers. This test reads the sources: every string
//! outside the tests' own code, the values of the facility and the
//! instruction catalogue (`ferrite facilities`, FE0107I), and the files
//! that are built in and written as they are (the CPC templates, the
//! systems, the connect screen).
//!
//! Another project's number names its project (`s390guy/vm370#188`).

use std::fmt::Write;
use std::path::{Path, PathBuf};

/// Names that look like a number of the project's and are not: the file
/// and the word.
const OTHERS: &[(&str, &str)] = &[
    // The NCPs of TK5's 3705s.
    ("cpc-systems/tk5/README.md", "N07"),
    ("cpc-systems/tk5/README.md", "N10"),
    ("cpc-systems/tk5/README.md", "N12"),
    ("cpc-systems/tk5/README.md", "N14"),
];

/// The project's documents for its maintainers.
const DOCUMENTS: &[&str] = &["ARCHITECTURE.md", "oracle-deviations"];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The words of `text` that name something of the project's: `D223`,
/// `N57`, `H139`, `Q1`, `#55`, and [`DOCUMENTS`]. Not the hexadecimal
/// `X'D8'` and `0D0`, the models `A1` and `D1`, `vm370#188` and `{:#06X}`.
fn numbers(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let mut found: Vec<String> = DOCUMENTS
        .iter()
        .filter(|d| text.contains(*d))
        .map(|d| (*d).to_string())
        .collect();
    for (i, &first) in c.iter().enumerate() {
        let before = i.checked_sub(1).map(|b| c[b]);
        let digits = c[i + 1..].iter().take_while(|d| d.is_ascii_digit()).count();
        let least = match first {
            '#' | 'Q' => 1,
            'D' | 'H' | 'N' => 2,
            _ => continue,
        };
        let more = if first == '#' { 6 } else { 3 };
        // `\n` before a word is an escape of the source, not a letter.
        let escape = i >= 2 && c[i - 2] == '\\' && before == Some('n');
        // `X'D8'`, and not a quoted `'D247'`.
        let constant = i >= 2 && before == Some('\'') && is_word(c[i - 2]);
        if !(least..=more).contains(&digits)
            || c.get(i + 1 + digits).is_some_and(|&a| is_word(a))
            || constant
            || before.is_some_and(|b| !escape && (is_word(b) || b == ':'))
        {
            continue;
        }
        found.push(c[i..=i + digits].iter().collect());
    }
    found
}

/// The string literals of the Rust source `s`, each with its line.
fn strings(s: &str) -> Vec<(usize, String)> {
    let c: Vec<char> = s.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let line = |i: usize| c[..i].iter().filter(|&&x| x == '\n').count() + 1;
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        match (c[i], at(i + 1)) {
            ('/', '/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            ('/', '*') => {
                let mut depth = 0;
                loop {
                    match (at(i), at(i + 1)) {
                        ('/', '*') => (depth, i) = (depth + 1, i + 2),
                        ('*', '/') => (depth, i) = (depth - 1, i + 2),
                        _ => i += 1,
                    }
                    if depth == 0 || i >= c.len() {
                        break;
                    }
                }
            }
            ('r', '"' | '#') if i == 0 || !is_word(c[i - 1]) || matches!(c[i - 1], 'b' | 'c') => {
                let hashes = c[i + 1..].iter().take_while(|&&h| h == '#').count();
                let start = i + 2 + hashes;
                if at(start - 1) != '"' {
                    // A raw identifier.
                    i = start;
                    continue;
                }
                let mut end = start;
                while end < c.len() && !(c[end] == '"' && (1..=hashes).all(|h| at(end + h) == '#'))
                {
                    end += 1;
                }
                out.push((line(i), c[start..end].iter().collect()));
                i = end + 1 + hashes;
            }
            ('"', _) => {
                let start = i + 1;
                let mut text = String::new();
                i = start;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' && at(i + 1) == '\n' {
                        // The literal goes on at the next line's first
                        // character.
                        i += 2;
                        while at(i).is_whitespace() {
                            i += 1;
                        }
                    } else if c[i] == '\\' {
                        text.extend([c[i], at(i + 1)]);
                        i += 2;
                    } else {
                        text.push(c[i]);
                        i += 1;
                    }
                }
                out.push((line(start), text));
                i += 1;
            }
            // A character, and not a lifetime.
            ('\'', '\\') => {
                i += 3;
                while at(i) != '\'' && i < c.len() {
                    i += 1;
                }
                i += 1;
            }
            ('\'', _) if at(i + 2) == '\'' => i += 3,
            _ => i += 1,
        }
    }
    out
}

/// `s` with the modules of tests blank, its lines kept.
fn without_tests(s: &str) -> String {
    let mut out = String::new();
    let mut attribute = false;
    let mut tests = false;
    for l in s.lines() {
        if tests {
            tests = l != "}";
        } else if attribute && l.starts_with("mod ") && l.ends_with('{') {
            tests = true;
        } else {
            out.push_str(l);
        }
        attribute = l.starts_with("#[cfg(") && l.contains("test") && !l.contains("not(test)")
            || attribute && l.starts_with("#[");
        out.push('\n');
    }
    out
}

/// The files under `dir`, but for those of tests and what a build made.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(name.as_str(), "tests" | "benches" | "examples" | "target") {
                files(&path, out);
            }
        } else if name != "tests.rs" {
            out.push(path);
        }
    }
}

/// Every string in the TOML value `value`.
fn values(value: &toml::Value, out: &mut Vec<String>) {
    match value {
        toml::Value::String(s) => out.push(s.clone()),
        toml::Value::Array(a) => a.iter().for_each(|v| values(v, out)),
        toml::Value::Table(t) => t.iter().for_each(|(_, v)| values(v, out)),
        _ => {}
    }
}

#[test]
fn what_is_printed_names_no_number_of_the_project() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut paths = Vec::new();
    for dir in ["bin", "crates", "cpc-templates", "cpc-systems"] {
        files(&root.join(dir), &mut paths);
    }
    paths.sort();
    let mut read = 0;
    let mut found = String::new();
    for path in paths {
        let name = path.strip_prefix(&root).unwrap();
        let name = name.to_string_lossy().replace('\\', "/");
        let text = || std::fs::read_to_string(&path).unwrap();
        let texts: Vec<(usize, String)> = if name.starts_with("cpc-") || name.ends_with(".txt") {
            (1..).zip(text().lines().map(String::from)).collect()
        } else if name.starts_with("crates/isa/catalog/") {
            let mut all = Vec::new();
            values(&toml::Value::Table(text().parse().unwrap()), &mut all);
            all.into_iter().map(|v| (0, v)).collect()
        } else if name.ends_with(".rs") {
            strings(&without_tests(&text()))
        } else {
            continue;
        };
        read += texts.len();
        for (line, text) in texts {
            for word in numbers(&text) {
                if !OTHERS.contains(&(name.as_str(), word.as_str())) {
                    writeln!(found, "{name}:{line}: {word} in {text:?}").unwrap();
                }
            }
        }
    }
    assert!(read > 20_000, "{read} strings read");
    assert!(
        found.is_empty(),
        "say the reason in words, as a user cannot look the number up, or name the word in \
         OTHERS if it is not the project's:\n{found}"
    );
}

#[test]
fn a_number_is_found_and_what_looks_like_one_is_not() {
    for (text, expected) in [
        ("written before D223)", vec!["D223"]),
        ("(D227 (3) (c))", vec!["D227"]),
        ("model choice, D203; N57, H139", vec!["D203", "N57", "H139"]),
        ("(D55)", vec!["D55"]),
        (r"\n# D247, each\nD120", vec!["D247", "D120"]),
        ("see Q1, issue #26 or (#55)", vec!["Q1", "#26", "#55"]),
        ("docs/ARCHITECTURE.md", vec!["ARCHITECTURE.md"]),
        ("X'D8' to X'E0', 0D0, UNITADD=((D0,4)), D-3 note 6", vec![]),
        ("the A1's and the D1's, D1,D2,R3", vec![]),
        ("D247's, 'D248', \"D249\"", vec!["D247", "D248", "D249"]),
        ("s390guy/vm370#188, hyperion#864, {:#06X}, {x:#10}", vec![]),
        ("GA26-1661-9 p. 4-16, AD44, FE0107I, HHC00501E", vec![]),
    ] {
        assert_eq!(numbers(text), expected, "{text}");
    }
}

#[test]
fn the_strings_of_a_source_are_read() {
    let source = r##"
//! "D1"
fn f<'a>(c: char) -> &'a str { /* "D2" /* */ "D3" */
    if c == '"' || c == '\'' || c == '\u{22}' { "one \
        line" } else { r#"a "raw" one"# } // "D4"
}
const A: &[u8] = b"by\"te"; const B: &[u8] = br"C:\";
#[cfg(all(test, unix))]
#[allow(dead_code)]
mod tests {
    const C: &str = "D5";
}
const D: &str = "last";
"##;
    let read = strings(&without_tests(source));
    let read: Vec<(usize, &str)> = read.iter().map(|(l, s)| (*l, s.as_str())).collect();
    assert_eq!(
        read,
        [
            (4, "one line"),
            (5, "a \"raw\" one"),
            (7, "by\\\"te"),
            (7, "C:\\"),
            (13, "last"),
        ]
    );
}
