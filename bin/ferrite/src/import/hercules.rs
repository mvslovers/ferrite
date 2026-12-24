//! The statements of a Hercules configuration file, as Hercules' user
//! documentation describes the file (its `hercconf.html`, "Hercules
//! Version 4: Configuration File"; no source of Hercules was read): a
//! statement a line, blank lines and lines that begin with `#` or `*`
//! comments, and a `#` after blanks the start of a comment on a
//! statement. `INCLUDE filepath` reads another file at its place, nested
//! to a depth of 8; `IGNORE INCLUDE_ERRORS` lets the INCLUDEs after it
//! name files that do not exist. `DEFSYM symbol value` defines a symbol.
//!
//! Substitution, before a line is read as a statement: `$(NAME)` the
//! symbol of DEFSYM, else the environment variable, else nothing;
//! `$$(NAME)` stays as it is and `$$$(NAME)` is `$` and the symbol;
//! `${NAME}`, `${NAME=default}` and `${NAME:=default}` the environment
//! variable alone, else the default as written. One pass, nothing is
//! substituted twice. `$(CUU)`, `$(CCUU)`, `$(cuu)`, `$(ccuu)` and
//! `$(DEVN)` are the device numbers of a device statement, substituted
//! for each device ([`device_symbols`]).
//!
//! The documentation names no continuation of a line, and a path of
//! INCLUDE is a file path as for the devices: relative to the directory
//! Hercules runs in (the base), here also relative to the file with the
//! INCLUDE when the base has no such file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where a statement is: its file and line, from 1.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Origin {
    /// The file.
    pub file: PathBuf,
    /// The line, from 1.
    pub line: usize,
}

/// A statement: where it is, its text after substitution without its
/// comment, and its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    /// Where it is.
    pub origin: Origin,
    /// The text, substituted, without the comment.
    pub text: String,
    /// The words: separated by blanks, a word in quotes or apostrophes
    /// with its blanks and without them.
    pub words: Vec<String>,
}

/// What the reading found that is wrong: a file that is not there or
/// cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The statement of the INCLUDE, or none for the configuration
    /// itself.
    pub origin: Option<Origin>,
    /// What is wrong.
    pub text: String,
}

/// A configuration read: its statements in order, INCLUDEs resolved.
#[derive(Clone, Debug, Default)]
pub struct Configuration {
    /// The statements.
    pub statements: Vec<Statement>,
    /// The files that could not be read.
    pub problems: Vec<Problem>,
    /// The files read, the configuration first.
    pub files: Vec<PathBuf>,
    /// Where each line that is no comment is, in the order read.
    pub order: Vec<Origin>,
    /// The symbols of DEFSYM at the end of the configuration.
    pub symbols: BTreeMap<String, String>,
}

/// The symbols of a device statement, substituted for each device.
pub const DEVICE_SYMBOLS: [&str; 5] = ["CUU", "CCUU", "cuu", "ccuu", "DEVN"];

/// The deepest nesting of INCLUDE.
const DEPTH: usize = 8;

/// The state of the reading.
struct Reader<'a> {
    base: &'a Path,
    env: &'a dyn Fn(&str) -> Option<String>,
    symbols: BTreeMap<String, String>,
    ignore_include_errors: bool,
    out: Configuration,
}

/// Reads the configuration `path`, its relative paths from `base`, the
/// environment variables from `env`.
pub fn read(path: &Path, base: &Path, env: &dyn Fn(&str) -> Option<String>) -> Configuration {
    let mut r = Reader {
        base,
        env,
        symbols: BTreeMap::new(),
        ignore_include_errors: false,
        out: Configuration::default(),
    };
    match std::fs::read(path) {
        Ok(bytes) => r.file(path, &bytes, 0),
        Err(e) => r.out.problems.push(Problem {
            origin: None,
            text: format!("{}: {e}", path.display()),
        }),
    }
    r.out.symbols = r.symbols;
    r.out
}

/// The commands of Hercules' run-command file `path` (`hercules -r`,
/// D153), as Hercules' user documentation describes the file: a command
/// of Hercules' console a line, blank lines and lines that begin with `#`
/// or `*` (shown on the console) none, `pause n` a pause. The lines are
/// substituted as the configuration's, with its DEFSYM `symbols` and
/// those a DEFSYM of the file adds; the DEFSYMs are not commands.
pub fn commands(
    path: &Path,
    symbols: &BTreeMap<String, String>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<Statement>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut symbols = symbols.clone();
    let mut out = Vec::new();
    for (i, raw) in String::from_utf8_lossy(&bytes).lines().enumerate() {
        let line = substitute(raw, &symbols, env);
        let Some((text, words)) = split(&line) else {
            continue;
        };
        if words[0].eq_ignore_ascii_case("DEFSYM") && words.len() >= 2 {
            symbols.insert(words[1].clone(), words.get(2).cloned().unwrap_or_default());
            continue;
        }
        out.push(Statement {
            origin: Origin {
                file: path.to_path_buf(),
                line: i + 1,
            },
            text,
            words,
        });
    }
    Ok(out)
}

/// A relative `path` from `base`, else from `beside` (the directory of
/// the file that names it); `None` if neither has it. An absolute path is
/// itself.
pub fn resolve(path: &str, base: &Path, beside: Option<&Path>) -> Option<PathBuf> {
    let p = Path::new(path);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    let from_base = base.join(p);
    if from_base.exists() {
        return Some(from_base);
    }
    beside.map(|d| d.join(p)).filter(|q| q.exists())
}

impl Reader<'_> {
    fn file(&mut self, path: &Path, bytes: &[u8], depth: usize) {
        self.out.files.push(path.to_path_buf());
        // The files are ASCII; anything else is kept as it can be.
        let text = String::from_utf8_lossy(bytes);
        for (i, raw) in text.lines().enumerate() {
            let origin = Origin {
                file: path.to_path_buf(),
                line: i + 1,
            };
            let line = substitute(raw, &self.symbols, self.env);
            let Some((text, words)) = split(&line) else {
                continue;
            };
            self.out.order.push(origin.clone());
            let keyword = words[0].to_ascii_uppercase();
            match keyword.as_str() {
                "INCLUDE" if words.len() >= 2 => {
                    self.include(&origin, &words[1], path, depth);
                }
                "IGNORE" if words.len() == 2 && words[1].eq_ignore_ascii_case("INCLUDE_ERRORS") => {
                    self.ignore_include_errors = true;
                }
                "DEFSYM" if words.len() >= 2 => {
                    let value = words.get(2).cloned().unwrap_or_default();
                    self.symbols.insert(words[1].clone(), value);
                }
                _ => self.out.statements.push(Statement {
                    origin,
                    text,
                    words,
                }),
            }
        }
    }

    fn include(&mut self, origin: &Origin, name: &str, from: &Path, depth: usize) {
        if depth + 1 >= DEPTH {
            self.out.problems.push(Problem {
                origin: Some(origin.clone()),
                text: format!("INCLUDE {name}: nested deeper than {DEPTH} files, not read"),
            });
            return;
        }
        let Some(path) = resolve(name, self.base, from.parent()) else {
            if !self.ignore_include_errors {
                self.out.problems.push(Problem {
                    origin: Some(origin.clone()),
                    text: format!(
                        "INCLUDE {name}: no such file (from {})",
                        self.base.display()
                    ),
                });
            }
            return;
        };
        match std::fs::read(&path) {
            Ok(bytes) => self.file(&path, &bytes, depth + 1),
            Err(e) => self.out.problems.push(Problem {
                origin: Some(origin.clone()),
                text: format!("INCLUDE {name}: {}: {e}", path.display()),
            }),
        }
    }
}

/// The text of a line without its comment, and its words; `None` for a
/// comment line or a line without words.
pub fn split(line: &str) -> Option<(String, Vec<String>)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('*') {
        return None;
    }
    let chars: Vec<char> = line.chars().collect();
    let mut words = Vec::new();
    let mut end = chars.len();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        // A comment: a `#` that begins a word.
        if chars[i] == '#' {
            end = i;
            break;
        }
        let mut word = String::new();
        if chars[i] == '"' || chars[i] == '\'' {
            let quote = chars[i];
            i += 1;
            while i < chars.len() && chars[i] != quote {
                word.push(chars[i]);
                i += 1;
            }
            i += 1;
        } else {
            while i < chars.len() && !chars[i].is_whitespace() {
                word.push(chars[i]);
                i += 1;
            }
        }
        words.push(word);
    }
    if words.is_empty() {
        return None;
    }
    let text: String = chars[..end.min(chars.len())].iter().collect();
    Some((text.trim().to_string(), words))
}

/// Substitutes the symbols of `line`, one pass: `$(NAME)` by DEFSYM's
/// `symbols`, else the environment; `${NAME}` with its default by the
/// environment alone. The device symbols stay for [`device_symbols`]
/// unless DEFSYM or the environment defines them.
pub fn substitute(
    line: &str,
    symbols: &BTreeMap<String, String>,
    env: &dyn Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(t) = tail.strip_prefix("$$$(") {
            // `$` and the symbol.
            out.push('$');
            match t.find(')') {
                Some(end) => {
                    out.push_str(&normal(&t[..end], symbols, env));
                    rest = &t[end + 1..];
                }
                None => {
                    out.push_str(&tail[1..]);
                    rest = "";
                }
            }
        } else if tail.starts_with("$$(") {
            // Not substituted: as written.
            match tail.find(')') {
                Some(end) => {
                    out.push_str(&tail[..=end]);
                    rest = &tail[end + 1..];
                }
                None => {
                    out.push_str(tail);
                    rest = "";
                }
            }
        } else if let Some(t) = tail.strip_prefix("$(") {
            match t.find(')') {
                Some(end) => {
                    let name = &t[..end];
                    if DEVICE_SYMBOLS.contains(&name)
                        && !symbols.contains_key(name)
                        && env(name).is_none()
                    {
                        out.push_str(&tail[..end + 3]);
                    } else {
                        out.push_str(&normal(name, symbols, env));
                    }
                    rest = &t[end + 1..];
                }
                None => {
                    out.push_str(tail);
                    rest = "";
                }
            }
        } else if let Some(t) = tail.strip_prefix("${") {
            match t.find('}') {
                Some(end) => {
                    out.push_str(&enhanced(&t[..end], env));
                    rest = &t[end + 1..];
                }
                None => {
                    out.push_str(tail);
                    rest = "";
                }
            }
        } else {
            out.push('$');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// `$(NAME)`: DEFSYM's symbol, else the environment variable, else
/// nothing.
fn normal(
    name: &str,
    symbols: &BTreeMap<String, String>,
    env: &dyn Fn(&str) -> Option<String>,
) -> String {
    symbols
        .get(name)
        .cloned()
        .or_else(|| env(name))
        .unwrap_or_default()
}

/// `${NAME}`, `${NAME=default}`, `${NAME:=default}`: the environment
/// variable, else the default (as written, not substituted).
fn enhanced(inner: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let (name, default) = match (inner.find(":="), inner.find('=')) {
        (Some(c), Some(e)) if c < e => (&inner[..c], &inner[c + 2..]),
        (_, Some(e)) => (&inner[..e], &inner[e + 1..]),
        _ => (inner, ""),
    };
    env(name).unwrap_or_else(|| default.to_string())
}

/// The device symbols of `word` for the device `number`: `$(CUU)` and
/// `$(cuu)` three hexadecimal digits, `$(CCUU)`, `$(ccuu)` and `$(DEVN)`
/// four, upper or lower case.
pub fn device_symbols(word: &str, number: u16) -> String {
    if !word.contains("$(") {
        return word.to_string();
    }
    word.replace("$(CUU)", &format!("{number:03X}"))
        .replace("$(cuu)", &format!("{number:03x}"))
        .replace("$(CCUU)", &format!("{number:04X}"))
        .replace("$(ccuu)", &format!("{number:04x}"))
        .replace("$(DEVN)", &format!("{number:04X}"))
}

/// The device numbers of a device statement's first word,
/// `[n:]CCUU[,CCUU][-CCUU][.nn]...`: the channel set (0 without `n:`) and
/// the numbers in order; `None` if the word is not of that form.
pub fn device_numbers(word: &str) -> Option<(u8, Vec<u32>)> {
    let (set, list) = match word.split_once(':') {
        Some((s, l)) => (s.parse::<u8>().ok()?, l),
        None => (0, word),
    };
    let hex = |s: &str| -> Option<u32> {
        (!s.is_empty() && s.len() <= 4 && s.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(s, 16).ok())
            .flatten()
    };
    let mut numbers = Vec::new();
    for part in list.split(',') {
        if let Some((a, b)) = part.split_once('-') {
            let (a, b) = (hex(a)?, hex(b)?);
            if b < a {
                return None;
            }
            numbers.extend(a..=b);
        } else if let Some((a, n)) = part.split_once('.') {
            let a = hex(a)?;
            let n: u32 = n.parse().ok().filter(|n| *n >= 1)?;
            numbers.extend(a..a + n);
        } else {
            numbers.push(hex(part)?);
        }
    }
    (!numbers.is_empty()).then_some((set, numbers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn scratch(name: &str) -> crate::scratch::Scratch {
        crate::scratch::Scratch::new(&format!("hercules-{name}"))
    }

    #[test]
    fn comments_blanks_and_words() {
        assert_eq!(split("# a comment"), None);
        assert_eq!(split("   * another"), None);
        assert_eq!(split("   "), None);
        let (text, words) = split("000D    3525    pch00d.txt ebcdic          # JES2").unwrap();
        assert_eq!(text, "000D    3525    pch00d.txt ebcdic");
        assert_eq!(words, ["000D", "3525", "pch00d.txt", "ebcdic"]);
        // A `#` inside a word is no comment; quotes keep blanks.
        let (_, words) = split("PANTITLE \"VM370CE 1.1.2\" a#b").unwrap();
        assert_eq!(words, ["PANTITLE", "VM370CE 1.1.2", "a#b"]);
        let (_, words) = split("000E 1403 '|lpr -P x' crlf").unwrap();
        assert_eq!(words, ["000E", "1403", "|lpr -P x", "crlf"]);
        // Tabs separate words too, and a 3505 of `*`.
        let (_, words) = split("001C\t3505\t*").unwrap();
        assert_eq!(words, ["001C", "3505", "*"]);
    }

    #[test]
    fn symbols_by_the_documentation() {
        let mut symbols = BTreeMap::new();
        symbols.insert("TAPEDIR".to_string(), "/tapes".to_string());
        symbols.insert("FOO".to_string(), "BAR".to_string());
        let env = |n: &str| (n == "HOME").then(|| "/home/me".to_string());
        assert_eq!(
            substitute("0380 3420 $(TAPEDIR)/scratch.aws", &symbols, &env),
            "0380 3420 /tapes/scratch.aws"
        );
        // DEFSYM before the environment, the environment after it.
        assert_eq!(substitute("$(HOME)/x", &symbols, &env), "/home/me/x");
        assert_eq!(substitute("[$(NONE)]", &symbols, &env), "[]");
        // Escapes.
        assert_eq!(substitute("$$(FOO)", &symbols, &env), "$$(FOO)");
        assert_eq!(substitute("$$$(FOO)", &symbols, &env), "$BAR");
        // Enhanced: the environment alone, with defaults.
        assert_eq!(substitute("${FOO}", &symbols, &env), "");
        assert_eq!(substitute("${HOME=/x}", &symbols, &env), "/home/me");
        assert_eq!(
            substitute("MAINSIZE ${MAINSIZE:=16}", &symbols, &env),
            "MAINSIZE 16"
        );
        assert_eq!(
            substitute("${DASD=dasd/}a.120", &symbols, &env),
            "dasd/a.120"
        );
        assert_eq!(substitute("${EXPLICIT_LOG:=#}", &symbols, &env), "#");
        // A default is not substituted.
        assert_eq!(substitute("${a=${b}}", &symbols, &env), "${b}");
        // The device symbols wait for the device.
        assert_eq!(
            substitute("0200,0201 3340 v.$(CUU)", &symbols, &env),
            "0200,0201 3340 v.$(CUU)"
        );
        assert_eq!(device_symbols("v.$(CUU).$(ccuu)", 0x200), "v.200.0200");
        assert_eq!(device_symbols("$(DEVN)$(cuu)", 0x1A), "001A01a");
        // A dollar sign alone stays.
        assert_eq!(substitute("a$b", &symbols, &env), "a$b");
    }

    #[test]
    fn device_number_forms() {
        assert_eq!(device_numbers("000C"), Some((0, vec![0xC])));
        assert_eq!(
            device_numbers("0400.4"),
            Some((0, vec![0x400, 0x401, 0x402, 0x403]))
        );
        assert_eq!(device_numbers("00C0.32").unwrap().1.len(), 32);
        assert_eq!(
            device_numbers("0100,0110-0112"),
            Some((0, vec![0x100, 0x110, 0x111, 0x112]))
        );
        assert_eq!(device_numbers("1:0400-0401"), Some((1, vec![0x400, 0x401])));
        assert_eq!(device_numbers("CNSLPORT"), None);
        assert_eq!(device_numbers("HTTP"), None);
        assert_eq!(device_numbers("0200-01FF"), None);
        assert_eq!(device_numbers("12345"), None);
    }

    #[test]
    fn includes_from_the_base_then_beside_the_file() {
        let d = scratch("include");
        std::fs::create_dir_all(d.join("conf/local")).unwrap();
        std::fs::write(
            d.join("conf/main.cnf"),
            "CPUSERIAL 000611\nINCLUDE conf/${CONS:=intcons}.cnf\nINCLUDE beside.cnf\n\
             INCLUDE missing.cnf\nIGNORE INCLUDE_ERRORS\nINCLUDE also-missing.cnf\n\
             DEFSYM DIR \"conf/local\"\nINCLUDE $(DIR)/x.cnf\n0010 3270\n",
        )
        .unwrap();
        std::fs::write(d.join("conf/intcons.cnf"), "# console\n0009 3215-C /\n").unwrap();
        std::fs::write(d.join("conf/beside.cnf"), "000E 1403 prt.txt\n").unwrap();
        std::fs::write(d.join("conf/local/x.cnf"), "000C 3505 *\n").unwrap();
        let c = read(&d.join("conf/main.cnf"), &d, &no_env);
        let lines: Vec<(String, usize, &str)> = c
            .statements
            .iter()
            .map(|s| {
                (
                    s.origin
                        .file
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .to_string(),
                    s.origin.line,
                    s.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            lines,
            [
                ("main.cnf".to_string(), 1, "CPUSERIAL 000611"),
                ("intcons.cnf".to_string(), 2, "0009 3215-C /"),
                ("beside.cnf".to_string(), 1, "000E 1403 prt.txt"),
                ("x.cnf".to_string(), 1, "000C 3505 *"),
                ("main.cnf".to_string(), 9, "0010 3270"),
            ]
        );
        // The missing file before IGNORE INCLUDE_ERRORS is told, the one
        // after it is not.
        assert_eq!(c.problems.len(), 1, "{:?}", c.problems);
        assert_eq!(c.problems[0].origin.as_ref().unwrap().line, 4);
        assert_eq!(c.files.len(), 4);
    }

    #[test]
    fn a_statement_made_by_substitution() {
        let d = scratch("made");
        std::fs::write(d.join("a.cnf"), "${LOCALCNF:=INCLUDE b.cnf}\n").unwrap();
        std::fs::write(d.join("b.cnf"), "NUMCPU 2\n").unwrap();
        let c = read(&d.join("a.cnf"), &d, &no_env);
        assert_eq!(c.statements.len(), 1);
        assert_eq!(c.statements[0].words, ["NUMCPU", "2"]);
        // The environment can turn it off.
        let env = |n: &str| (n == "LOCALCNF").then(|| "#".to_string());
        assert!(read(&d.join("a.cnf"), &d, &env).statements.is_empty());
    }

    #[test]
    fn include_nesting_ends() {
        let d = scratch("nesting");
        std::fs::write(d.join("loop.cnf"), "INCLUDE loop.cnf\n").unwrap();
        let c = read(&d.join("loop.cnf"), &d, &no_env);
        assert_eq!(c.files.len(), DEPTH);
        assert_eq!(c.problems.len(), 1);
    }
}
