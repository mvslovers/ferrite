//! The CPCs `ferritectl` knows by its own file, and how it reaches their
//! SEs: `cpcs.toml` in `ferritectl`'s configuration directory (D251). An
//! entry per CPC, without secrets: its name, its SE's host and port, and
//! the file that holds that SE's token (`token_file`, D248) ([`token`]).
//! An SE that runs on this host needs no entry: its record
//! ([`ferrite_se_api::record`]) names it.
//!
//! The file is the user's. `ferritectl login` and `logout` alone change
//! it (D251 M1), a CPC's table at a time and in the text as written, so
//! that the user's own entries, comments and order stay ([`edit`]).

use std::io::Write;
use std::path::{Path, PathBuf};

use ferrite_se_api::{ApiToken, token as api_token};
use serde::Deserialize;

/// The SE API's port where an address the user types names none, as in
/// `ferritectl --se`: that of `[se] listen` where it is not set (D227
/// (3)).
pub const SE_PORT: u16 = 9950;

/// The inventory's file in `ferritectl`'s configuration directory.
pub const FILE: &str = "cpcs.toml";

/// The keys of `cpcs.toml`, for the reference's completeness test.
pub const KEYS: &[&str] = &["cpc", "name", "cpc_name", "se", "token_file", "login"];

/// A CPC of the inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The name the user gives the CPC: its own, unless `cpc_name` has
    /// that.
    pub name: String,
    /// The CPC's name as its SE names it, where `name` is another: two
    /// CPCs of one name at two SEs have two names here (D251 Q3).
    pub cpc_name: Option<String>,
    /// Its SE's host and port (`se = "HOST:PORT"`); an SE on another host
    /// through the user's own `ssh -L`, its local end.
    pub se: String,
    /// The file of its SE's token (`token_file`, D248): a path relative to
    /// the directory of `cpcs.toml`, or a full one.
    pub token_file: Option<PathBuf>,
    /// Whether `ferritectl login` made the entry, and its token's file:
    /// it and `logout` change no other.
    pub login: bool,
}

impl Entry {
    /// The CPC's name at its SE.
    pub fn cpc(&self) -> &str {
        self.cpc_name.as_deref().unwrap_or(&self.name)
    }

    /// The entry's `[[cpc]]` table, its lines ended with `nl`.
    fn table(&self, nl: &str) -> String {
        let quoted = |s: &str| toml::Value::String(s.to_owned()).to_string();
        let mut table = format!("[[cpc]]{nl}name = {}{nl}", quoted(&self.name));
        if let Some(cpc) = &self.cpc_name {
            table.push_str(&format!("cpc_name = {}{nl}", quoted(cpc)));
        }
        table.push_str(&format!("se = {}{nl}", quoted(&self.se)));
        if let Some(file) = &self.token_file {
            let file = quoted(&file.to_string_lossy());
            table.push_str(&format!("token_file = {file}{nl}"));
        }
        if self.login {
            table.push_str(&format!("login = true{nl}"));
        }
        table
    }
}

/// `cpcs.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    /// The CPCs, in the file's order.
    pub cpcs: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    cpc: Vec<FileEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEntry {
    name: String,
    #[serde(default)]
    cpc_name: Option<String>,
    se: String,
    #[serde(default)]
    token_file: Option<String>,
    #[serde(default)]
    login: bool,
}

/// Whether `name` may name a CPC: not empty, without a slash or a
/// backslash, and without blanks at its ends.
fn name_ok(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && name.trim() == name
}

impl Inventory {
    /// `cpcs.toml`'s text, checked: a name once each, and an SE's
    /// address each.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|e| e.message().to_owned())?;
        let mut cpcs: Vec<Entry> = Vec::new();
        for e in file.cpc {
            for name in [Some(&e.name), e.cpc_name.as_ref()].into_iter().flatten() {
                if !name_ok(name) {
                    return Err(format!("not a CPC's name: {name:?}"));
                }
            }
            if let Some(c) = cpcs.iter().find(|c| same(&c.name, &e.name)) {
                return Err(if c.name == e.name {
                    format!("CPC {} is listed twice", e.name)
                } else {
                    format!(
                        "CPC {} is listed twice, as {} too: a CPC's name is found in any case",
                        e.name, c.name
                    )
                });
            }
            if e.token_file.as_ref().is_some_and(String::is_empty) {
                return Err(format!("CPC {}: token_file names no file", e.name));
            }
            cpcs.push(Entry {
                se: address(&e.se).map_err(|why| format!("CPC {}: {why}", e.name))?,
                name: e.name,
                cpc_name: e.cpc_name,
                token_file: e.token_file.map(PathBuf::from),
                login: e.login,
            });
        }
        Ok(Self { cpcs })
    }

    /// `cpcs.toml` of `config`, `ferritectl`'s configuration directory;
    /// none there is an inventory without CPCs.
    pub fn load(config: &Path) -> Result<Self, String> {
        let path = config.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// The CPC `name`, in any case ([`same`]).
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.cpcs.iter().find(|c| same(&c.name, name))
    }

    /// The entry of the SE at `address`, `HOST:PORT`, a host's name
    /// compared without case: that of the CPC its SE names `cpc` where
    /// several name the address, else the first.
    pub fn at(&self, address: &str, cpc: Option<&str>) -> Option<&Entry> {
        let mut there = self
            .cpcs
            .iter()
            .filter(|c| c.se.eq_ignore_ascii_case(address));
        let first = there.next()?;
        let its = |c: &Entry| cpc.is_some_and(|cpc| same(c.cpc(), cpc));
        if its(first) {
            return Some(first);
        }
        there.find(|c| its(c)).or(Some(first))
    }
}

/// Whether `a` and `b` are one CPC's name: in any case, as those of files
/// on some hosts, and as an image's.
pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// A change of `cpcs.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// A CPC added, after the others.
    Add(Entry),
    /// The CPC of this `name` removed.
    Remove(String),
}

/// `cpcs.toml` with a change made in it, not yet written.
#[derive(Clone, Debug)]
pub struct Edit {
    path: PathBuf,
    text: String,
}

/// Makes `change` in `cpcs.toml` of `config`, none there a file without
/// CPCs, in its text as written: a CPC added is a `[[cpc]]` table at the
/// end; one removed takes its table with it, and the comment lines
/// directly above its header. The text then says what the file said with
/// the change made and nothing else, or the change is refused, as for a
/// file whose CPCs are in an inline array. Written by [`Edit::write`].
pub fn edit(config: &Path, change: &Change) -> Result<Edit, String> {
    // A link is followed, so that it stays one. Any other file keeps the
    // path it is known by: Windows' canonical one begins with `\\?\`.
    let mut path = config.join(FILE);
    if path.is_symlink() {
        path = std::fs::canonicalize(&path).unwrap_or(path);
    }
    let shown = path.display();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    let mut expected = Inventory::parse(&text).map_err(|e| format!("{shown}: {e}"))?;
    match change {
        Change::Add(entry) => expected.cpcs.push(entry.clone()),
        Change::Remove(name) => expected.cpcs.retain(|c| c.name != *name),
    }
    let text = edited(&text, change, &expected).ok_or_else(|| {
        format!("{shown}: written in a form that ferritectl does not change: no [[cpc]] tables")
    })?;
    Ok(Edit { path, text })
}

impl Edit {
    /// Replaces the file at once: written to a file beside it, flushed to
    /// the disk and renamed over it, so that a reader finds the old file
    /// or the new one.
    pub fn write(&self) -> Result<(), String> {
        let mut new = self.path.clone().into_os_string();
        new.push(format!(".new-{}", std::process::id()));
        let new = PathBuf::from(new);
        let written = (|| {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut file = std::fs::File::create(&new)?;
            file.write_all(self.text.as_bytes())?;
            if let Ok(old) = std::fs::metadata(&self.path) {
                file.set_permissions(old.permissions())?;
            }
            file.sync_all()?;
            drop(file);
            std::fs::rename(&new, &self.path)
        })();
        written.map_err(|e: std::io::Error| {
            let _ = std::fs::remove_file(&new);
            format!("{}: {e}", self.path.display())
        })
    }
}

/// Whether `line` is a table's header: `[name]` or `[[name]]`.
fn header(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// Whether `line` is a comment's line.
fn comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

/// Whether `text` is blank.
fn blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// `text` with `change` made in its text as written, which must then say
/// `expected`; `None` where its form does not allow that.
fn edited(text: &str, change: &Change, expected: &Inventory) -> Option<String> {
    let says = |text: &str| Inventory::parse(text).as_ref() == Ok(expected);
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    match change {
        Change::Add(entry) => {
            let mut out = text.to_owned();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(nl);
            }
            if !blank(&out) && !out.ends_with(&format!("{nl}{nl}")) {
                out.push_str(nl);
            }
            out.push_str(&entry.table(nl));
            says(&out).then_some(out)
        }
        Change::Remove(_) => {
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            let headers: Vec<usize> = (0..lines.len()).filter(|&i| header(lines[i])).collect();
            // The comment lines directly above the header at `at`.
            let above = |at: usize| {
                let comments = lines[..at].iter().rev().take_while(|l| comment(l));
                at - comments.count()
            };
            // The table whose removal says what is expected is the CPC's,
            // as each name is listed once.
            headers.iter().enumerate().find_map(|(k, &at)| {
                let end = headers.get(k + 1).map_or(lines.len(), |&next| above(next));
                let mut head = &lines[..above(at)];
                // No blank lines left at the file's end.
                while end == lines.len() && head.last().is_some_and(|l| blank(l)) {
                    head = &head[..head.len() - 1];
                }
                let out = [head, &lines[end..]].concat().concat();
                says(&out).then_some(out)
            })
        }
    }
}

/// An SE's address as the user types it, as `HOST:PORT`: `HOST` alone
/// takes [`SE_PORT`], and an IPv6 address is written in brackets
/// (`[::1]`, `[::1]:9950`); blanks at its ends are dropped.
pub fn se_address(typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    let bare = match typed.strip_prefix('[') {
        Some(_) => typed.ends_with(']'),
        None => !typed.contains(':'),
    };
    let full = if bare {
        format!("{typed}:{SE_PORT}")
    } else {
        typed.to_owned()
    };
    if valid(&full) {
        Ok(full)
    } else {
        Err(format!(
            "not an SE's address: {typed:?} (HOST or HOST:PORT)"
        ))
    }
}

/// `HOST:PORT` checked: a host, and a port of 1 to 65535; an IPv6
/// address in brackets.
fn address(se: &str) -> Result<String, String> {
    if valid(se) {
        Ok(se.to_owned())
    } else {
        Err(format!("not an SE's address: {se:?} (HOST:PORT)"))
    }
}

/// Whether `se` is `HOST:PORT`: a host without blanks, and a port of 1 to
/// 65535; an IPv6 address in brackets.
fn valid(se: &str) -> bool {
    let Some((host, port)) = se.rsplit_once(':') else {
        return false;
    };
    let host_ok = match host.strip_prefix('[') {
        Some(v6) => v6.strip_suffix(']').is_some_and(|h| !h.is_empty()),
        None => !host.is_empty() && !host.contains(|c: char| c == ':' || c.is_whitespace()),
    };
    host_ok && port.parse::<u16>().is_ok_and(|p| p != 0)
}

/// The SE API's token a client presents to the SE of `entry` (D248 Q5),
/// with `config` the directory of `cpcs.toml`: that of the file its
/// `token_file` names, relative to `config`, or to the user's home directory
/// after `~/` (D251 Q7); none without it. A file that does not hold a token:
/// why, with its path.
pub fn token(config: &Path, entry: &Entry) -> Result<Option<ApiToken>, String> {
    token_of(config, std::env::home_dir().as_deref(), entry)
}

/// As [`token`], with `home` the user's home directory.
fn token_of(config: &Path, home: Option<&Path>, entry: &Entry) -> Result<Option<ApiToken>, String> {
    let Some(file) = &entry.token_file else {
        return Ok(None);
    };
    let file = match file.strip_prefix("~") {
        Ok(in_home) => home
            .filter(|home| !home.as_os_str().is_empty())
            .ok_or_else(|| {
                format!(
                    "the SE's token: {}: the home directory is not known",
                    file.display()
                )
            })?
            .join(in_home),
        Err(_) => config.join(file),
    };
    api_token::read(&file)
        .map(Some)
        .map_err(|e| format!("the SE's token: {}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries() {
        let inv = Inventory::parse(
            r#"
            [[cpc]]
            name = "MVS1"
            se = "127.0.0.1:9950"
            token_file = "mvs1.token"

            [[cpc]]
            name = "FAR"
            se = "Se.lab:19950"

            [[cpc]]
            name = "FAR2"
            cpc_name = "MVS2"
            se = "se.lab:19950"
            "#,
        )
        .unwrap();
        assert_eq!(inv.cpcs.len(), 3);
        let mvs1 = inv.get("MVS1").unwrap();
        assert_eq!(mvs1.se, "127.0.0.1:9950");
        assert_eq!(mvs1.token_file.as_deref(), Some(Path::new("mvs1.token")));
        assert_eq!(inv.get("mvs1"), Some(mvs1));
        assert_eq!(inv.get("MVS2"), None);
        let at = |a: &str, cpc| inv.at(a, cpc).map(|e| e.name.as_str());
        assert_eq!(at("127.0.0.1:9950", None), Some("MVS1"));
        assert_eq!(at("127.0.0.1:9951", None), None);
        assert_eq!(at("se.lab:19950", None), Some("FAR"));
        assert_eq!(at("se.lab:19950", Some("MVS2")), Some("FAR2"));
        assert_eq!(at("se.lab:19950", Some("mvs2")), Some("FAR2"));
        assert_eq!(at("se.lab:19950", Some("MVS1")), Some("FAR"));
        assert_eq!(Inventory::parse("").unwrap(), Inventory::default());
        let none = std::env::temp_dir().join("ferrite-hmc-no-config");
        assert_eq!(Inventory::load(&none).unwrap(), Inventory::default());
    }

    #[test]
    fn what_is_refused() {
        for (text, why) in [
            ("[[cpc]]\nname = \"A\"\n", "missing field `se`"),
            (
                "[[cpc]]\nname = \"A\"\nse = \"h\"\n",
                "CPC A: not an SE's address",
            ),
            (
                "[[cpc]]\nname = \"A\"\nse = \"h:0\"\n",
                "not an SE's address",
            ),
            (
                "[[cpc]]\nname = \"A\"\nse = \"::1:9\"\n",
                "not an SE's address",
            ),
            (
                "[[cpc]]\nname = \"A/B\"\nse = \"h:1\"\n",
                "not a CPC's name",
            ),
            (
                "[[cpc]]\nname = \"A\"\nse = \"h:1\"\n[[cpc]]\nname = \"A\"\nse = \"h:2\"\n",
                "twice",
            ),
            (
                "[[cpc]]\nname = \"A\"\nse = \"h:1\"\ntoken_file = \"\"\n",
                "names no file",
            ),
            (
                "[[cpc]]\nname = \"A\"\nlocal = true\n",
                "unknown field `local`",
            ),
            ("cpcs = 1\n", "unknown field"),
        ] {
            let e = Inventory::parse(text).unwrap_err();
            assert!(e.contains(why), "{text}: {e}");
        }
    }

    fn entry(name: &str, se: &str) -> Entry {
        Entry {
            name: name.into(),
            cpc_name: None,
            se: se.into(),
            token_file: None,
            login: false,
        }
    }

    /// `change` made in `text` as written.
    fn made(text: &str, change: &Change) -> Option<String> {
        let mut expected = Inventory::parse(text).unwrap();
        match change {
            Change::Add(e) => expected.cpcs.push(e.clone()),
            Change::Remove(name) => expected.cpcs.retain(|c| c.name != *name),
        }
        edited(text, change, &expected)
    }

    const TEXT: &str = "# My CPCs.\n\
        \n\
        [[cpc]]\n\
        name = \"MVS1\"\n\
        se = \"127.0.0.1:9950\" # the bed\n\
        \n\
        # VM on the old pack\n\
        [[cpc]]\n\
        name = \"VM1\"\n\
        se = \"h:1\"\n\
        \n\
        [[ cpc ]]\n\
        name = \"FAR\"\n\
        se = \"[::1]:19950\"\n";

    #[test]
    fn a_cpc_added_and_removed_in_the_text_as_written() {
        let new = Entry {
            cpc_name: Some("MVS1".into()),
            token_file: Some("NEW.token".into()),
            login: true,
            ..entry("NEW", "se.lab:1")
        };
        assert_eq!(
            made(TEXT, &Change::Add(new)).unwrap(),
            format!(
                "{TEXT}\n[[cpc]]\nname = \"NEW\"\ncpc_name = \"MVS1\"\nse = \"se.lab:1\"\n\
                 token_file = \"NEW.token\"\nlogin = true\n"
            )
        );
        // The comment directly above its header goes with a CPC; the one
        // above the next header stays with that, as do the file's head and
        // the comment after a value.
        let vm1 = "# VM on the old pack\n[[cpc]]\nname = \"VM1\"\nse = \"h:1\"\n\n";
        assert_eq!(
            made(TEXT, &Change::Remove("VM1".into())).unwrap(),
            TEXT.replace(vm1, "")
        );
        let first = made(TEXT, &Change::Remove("MVS1".into())).unwrap();
        assert!(first.starts_with("# My CPCs.\n\n# VM on the old pack\n[[cpc]]\n"));
        // The last one: no blank lines left at the end.
        let last = made(TEXT, &Change::Remove("FAR".into())).unwrap();
        assert!(last.ends_with("name = \"VM1\"\nse = \"h:1\"\n"), "{last}");
        // The only one, then one added to the file left; to an empty file,
        // and to one without its last line's end.
        let b = "[[cpc]]\nname = \"B\"\nse = \"h:1\"\n";
        let none = made(&format!("# Mine.\n\n{b}"), &Change::Remove("B".into()));
        assert_eq!(none.as_deref(), Some("# Mine.\n"));
        let add = Change::Add(entry("B", "h:1"));
        for text in ["# Mine.\n", "# Mine."] {
            assert_eq!(made(text, &add).unwrap(), format!("# Mine.\n\n{b}"));
        }
        assert_eq!(made("", &add).unwrap(), b);
        // A file of Windows keeps its line ends.
        let windows = "[[cpc]]\r\nname = \"A\"\r\nse = \"h:2\"\r\n";
        let two = format!("{windows}\r\n{}", b.replace('\n', "\r\n"));
        assert_eq!(made(windows, &add).unwrap(), two);
        assert_eq!(made(&two, &Change::Remove("B".into())).unwrap(), windows);
    }

    #[test]
    fn a_form_the_text_cannot_be_changed_in() {
        let inline = "cpc = [{ name = \"A\", se = \"h:1\" }]\n";
        assert_eq!(made(inline, &Change::Add(entry("B", "h:2"))), None);
        assert_eq!(made(inline, &Change::Remove("A".into())), None);
        // A header in a string is no header: the table it seems to end is
        // not taken apart.
        let string = "[[cpc]]\nname = \"A\"\nse = \"h:1\"\ntoken_file = \"\"\"\n[[cpc]]\"\"\"\n";
        assert!(Inventory::parse(string).is_ok());
        assert_eq!(made(string, &Change::Remove("A".into())), None);
    }

    #[test]
    fn the_file_changed() {
        let dir = std::env::temp_dir().join(format!("ferrite-hmc-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join(FILE);
        // None there: made, with its directory, once it is written.
        let add = edit(&dir, &Change::Add(entry("A", "h:1"))).unwrap();
        assert!(!dir.exists());
        add.write().unwrap();
        assert_eq!(
            Inventory::load(&dir).unwrap().get("A"),
            Some(&entry("A", "h:1"))
        );
        // A link stays one, and the file's mode what it was.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let real = dir.join("real.toml");
            std::fs::rename(&file, &real).unwrap();
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
            std::os::unix::fs::symlink(&real, &file).unwrap();
            let add = Change::Add(entry("B", "h:2"));
            edit(&dir, &add).unwrap().write().unwrap();
            assert!(std::fs::symlink_metadata(&file).unwrap().is_symlink());
            let mode = std::fs::metadata(&real).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            assert_eq!(Inventory::load(&dir).unwrap().cpcs.len(), 2);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        }
        // One that does not parse is not changed.
        std::fs::write(&file, "cpc = 1\n").unwrap();
        let e = edit(&dir, &Change::Remove("A".into())).unwrap_err();
        assert!(e.contains(".toml: "), "{e}");
        // Named by its path as given, none of Windows' canonical form.
        #[cfg(windows)]
        assert!(e.starts_with(&format!("{}: ", file.display())), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_address_as_typed() {
        for (typed, full) in [
            ("se.lab", "se.lab:9950"),
            (" se.lab:1 ", "se.lab:1"),
            ("[::1]", "[::1]:9950"),
            ("[::1]:1", "[::1]:1"),
            ("127.0.0.1", "127.0.0.1:9950"),
        ] {
            assert_eq!(se_address(typed).as_deref(), Ok(full), "{typed}");
        }
        for bad in [
            "::1", "a:0", "a:", ":1", "[]:1", "[::1]x", "a b", "", "a\tb:1",
        ] {
            assert_eq!(
                se_address(bad),
                Err(format!(
                    "not an SE's address: {:?} (HOST or HOST:PORT)",
                    bad.trim()
                )),
                "{bad}"
            );
        }
    }

    /// A `token_file` after `~/` is in the home directory (D251 Q7), any
    /// other relative to the configuration.
    #[test]
    fn a_token_file_in_the_home_directory() {
        let dir = std::env::temp_dir().join(format!("ferrite-inv-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut files = Vec::new();
        for (place, digit) in [
            ("home/keys", "a"),
            ("config/~user", "b"),
            ("config/keys", "c"),
        ] {
            std::fs::create_dir_all(dir.join(place)).unwrap();
            let file = dir.join(place).join("t");
            std::fs::write(&file, digit.repeat(64)).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            files.push(api_token::read(&file).unwrap());
        }
        let (config, home) = (dir.join("config"), dir.join("home"));
        let entry = |file: &str| Entry {
            name: "A".into(),
            cpc_name: None,
            se: "h:1".into(),
            token_file: Some(file.into()),
            login: false,
        };
        for (file, n) in [("~/keys/t", 0), ("~user/t", 1), ("keys/t", 2)] {
            let token = token_of(&config, Some(&home), &entry(file)).unwrap();
            assert_eq!(token.as_ref(), Some(&files[n]), "{file}");
        }
        let e = token_of(&config, None, &entry("~/keys/t")).unwrap_err();
        assert!(e.contains("the home directory is not known"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
