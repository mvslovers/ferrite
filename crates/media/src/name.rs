//! The names of media files in a media library (D220 M4, D228 N4 and N5,
//! D231): which paths a library serves, and which new names it takes.
//!
//! A path is relative to its library, with `/` between its components.
//!
//! - [`check`] is the check at every use of a path, of a file that exists
//!   or not. On every host it refuses an empty component, a leading `/`, a
//!   component that begins with a dot (`.` and `..`, and the hidden files
//!   a bed keeps beside its volumes, which are not media), and the control
//!   characters 0 to 31 and DEL; in the CPC's library also a control entry
//!   of the CPC directory ([`CONTROL`]) in any case, and in the image's
//!   its record ([`RECORD`]). With Windows' rules (D228 N4) it also
//!   refuses what Windows takes for something else: `\`
//!   and `:`, so no drive or UNC prefix; the characters `<`, `>`, `"`,
//!   `?`, `*` and `|`; a component that ends in a dot or a space, which
//!   Windows drops; a device's name ([`device`]); and `~` followed by a
//!   digit, which a short name (8.3) of another file may have.
//! - [`check_new`] is the check of a name that a client creates: Windows'
//!   rules on every host, so that a library can move between hosts (D231
//!   Q4), printable ASCII only, so that NFC and NFD cannot differ and case
//!   is folded exactly (D231), and at most 255 characters a component.
//! - [`same_but_case`] finds a name that differs from a new one only by
//!   case, which a library refuses on every host (D228 N5).
//! - [`beyond_max_path`] tells a path that programs bound by `MAX_PATH`
//!   cannot open on Windows, for a warning.
//! - [`shadow_name`] is the name of a shadow file by its template
//!   (D133), which `ferrite dasd` and the Support Element both use.
//!
//! Symbolic links and junctions are not checked here: the Support Element
//! follows none, looking at each component of a path on the disk at its
//! use (D231).

use std::fmt;
use std::path::{Path, PathBuf};

/// The host whose rules apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    /// Linux, macOS and the other Unix systems.
    Unix,
    /// Windows.
    Windows,
}

impl Host {
    /// This host.
    pub const THIS: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Unix
    };
}

/// The library of a path (D220 Q10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Library {
    /// The CPC's: its directory, without its control entries (D231 Q1).
    Cpc,
    /// The shared one: the storage root `bases`, or `$FERRITE_HOME/media`
    /// without one (D247 Q6).
    Shared,
    /// The image's: `images/<IMAGE>/` of the CPC directory, without its
    /// record [`RECORD`] (D247 Q6).
    Image,
}

/// The entry of an image's directory that is no medium but the record of
/// the system put on as the image (D247 Q6), which the image's library
/// leaves out in any case.
pub const RECORD: &str = "image.toml";

/// The entries of a CPC directory that are not media but its
/// configuration and its state (D231 Q1), which the CPC's library leaves
/// out in any case: run/ holds the CPC process's port and token,
/// `cpc.toml.1` and `emio.toml.1` are the files the SE's last JSON write
/// of each replaced (D242 Q1), and `se.token` is the SE API's token, which
/// no client reads, replaces or removes through the library (D248), nor
/// `.gitignore`, which keeps it out of a repository. `images` holds the
/// images' own files, which an image's library serves, not the CPC's
/// (D247 C2). A test holds this list to the reference's
/// (`docs/reference/configuration.md`).
pub const CONTROL: [&str; 13] = [
    "cpc.toml",
    "cpc.toml.1",
    "emio.toml",
    "emio.toml.1",
    "iocds",
    "profiles",
    "logs",
    "run",
    "dumps",
    "snapshots",
    "se.token",
    ".gitignore",
    "images",
];

/// The length of a path, in UTF-16 units with its terminating NUL, that
/// programs bound by `MAX_PATH` cannot open on Windows (Explorer, copy and
/// archivers among them).
pub const MAX_PATH: usize = 260;

/// The most characters of a component: NTFS takes 255 UTF-16 units, most
/// Unix file systems 255 bytes, which a printable ASCII name is both.
pub const MAX_COMPONENT: usize = 255;

/// Why a path is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The path, or one of its components, is empty.
    Empty,
    /// The path begins with `/`.
    Absolute,
    /// The component begins with a dot.
    Hidden,
    /// A control character, 0 to 31 or DEL.
    Control(char),
    /// A control entry of the CPC directory ([`CONTROL`]).
    ControlEntry,
    /// The record of an image's directory ([`RECORD`]).
    Record,
    /// A character that Windows refuses or takes for a separator.
    Character(char),
    /// A name that Windows takes for a device.
    Device,
    /// The component ends in a dot or a space.
    TrailingDotOrSpace,
    /// `~` followed by a digit, as a short name (8.3) has it.
    ShortName,
    /// A character that is not printable ASCII, in a new name.
    NotAscii(char),
    /// More than [`MAX_COMPONENT`] characters, in a new name.
    TooLong(usize),
}

/// A path refused: the component and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameError {
    /// The component refused; empty for [`Refusal::Empty`] and
    /// [`Refusal::Absolute`].
    pub component: String,
    /// Why.
    pub refusal: Refusal,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = &self.component;
        match &self.refusal {
            Refusal::Empty => write!(f, "the path has an empty component"),
            Refusal::Absolute => write!(f, "a path in a library is relative, without a leading /"),
            Refusal::Hidden => write!(f, "{c:?}: a name that begins with a dot is not a medium"),
            Refusal::Control(ch) => {
                write!(f, "{c:?}: the control character X'{:02X}'", u32::from(*ch))
            }
            Refusal::ControlEntry => {
                write!(f, "{c:?}: an entry of the CPC directory, not a medium")
            }
            Refusal::Record => write!(f, "{c:?}: the image's record, not a medium"),
            Refusal::Character(ch) => {
                write!(
                    f,
                    "{c:?}: the character {ch:?}, which Windows does not take in a name"
                )
            }
            Refusal::Device => write!(f, "{c:?}: Windows takes this name for a device"),
            Refusal::TrailingDotOrSpace => {
                write!(f, "{c:?}: it ends in a dot or a space, which Windows drops")
            }
            Refusal::ShortName => write!(
                f,
                "{c:?}: `~` and a digit, which a short name (8.3) of another file may have"
            ),
            Refusal::NotAscii(ch) => write!(
                f,
                "{c:?}: the character {ch:?}; a new name is printable ASCII"
            ),
            Refusal::TooLong(n) => write!(
                f,
                "{c:?}: {n} characters, more than {MAX_COMPONENT} in one component"
            ),
        }
    }
}

impl std::error::Error for NameError {}

fn refused(component: &str, refusal: Refusal) -> NameError {
    NameError {
        component: component.to_string(),
        refusal,
    }
}

/// The components of `path` in `library`, or why it is refused, by the
/// rules of every host and those of `host` (see the module).
pub fn check(path: &str, library: Library, host: Host) -> Result<Vec<&str>, NameError> {
    if path.is_empty() {
        return Err(refused("", Refusal::Empty));
    }
    if path.starts_with('/') {
        return Err(refused("", Refusal::Absolute));
    }
    let components: Vec<&str> = path.split('/').collect();
    for (i, c) in components.iter().enumerate() {
        component(c, host)?;
        match library {
            Library::Cpc if i == 0 && is_control(c) => {
                return Err(refused(c, Refusal::ControlEntry));
            }
            Library::Image if i == 0 && same_letters(RECORD, c) => {
                return Err(refused(c, Refusal::Record));
            }
            _ => {}
        }
    }
    Ok(components)
}

/// The components of `path`, a new name in `library`, or why it is
/// refused: [`check`] with Windows' rules on every host, printable ASCII
/// and at most [`MAX_COMPONENT`] characters a component (D231).
pub fn check_new(path: &str, library: Library) -> Result<Vec<&str>, NameError> {
    let components = check(path, library, Host::Windows)?;
    for c in &components {
        if let Some(ch) = c.chars().find(|ch| !(' '..='~').contains(ch)) {
            return Err(refused(c, Refusal::NotAscii(ch)));
        }
        if c.len() > MAX_COMPONENT {
            return Err(refused(c, Refusal::TooLong(c.len())));
        }
    }
    Ok(components)
}

/// One component, by the rules of every host and those of `host`.
fn component(c: &str, host: Host) -> Result<(), NameError> {
    if c.is_empty() {
        return Err(refused(c, Refusal::Empty));
    }
    if c.starts_with('.') {
        return Err(refused(c, Refusal::Hidden));
    }
    if let Some(ch) = c.chars().find(|&ch| ch < ' ' || ch == '\u{7f}') {
        return Err(refused(c, Refusal::Control(ch)));
    }
    if host == Host::Windows {
        if let Some(ch) = c.chars().find(|ch| "\\:<>\"?*|".contains(*ch)) {
            return Err(refused(c, Refusal::Character(ch)));
        }
        if c.ends_with(['.', ' ']) {
            return Err(refused(c, Refusal::TrailingDotOrSpace));
        }
        if device(c) {
            return Err(refused(c, Refusal::Device));
        }
        if c.as_bytes()
            .windows(2)
            .any(|w| w[0] == b'~' && w[1].is_ascii_digit())
        {
            return Err(refused(c, Refusal::ShortName));
        }
    }
    Ok(())
}

/// Whether Windows takes the component `c` for a device: its part before
/// the first dot, without the spaces at its end, is in any case CON, PRN,
/// AUX, NUL, CONIN$, CONOUT$, or COM or LPT followed by a digit, ¹, ² or
/// ³ ("con.txt", "CON .txt" and "NUL..txt" among them, as Windows 10 has
/// them).
pub fn device(c: &str) -> bool {
    let stem = c.split('.').next().unwrap_or(c).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&upper.as_str()) {
        return true;
    }
    let mut chars = upper.chars();
    let head: String = chars.by_ref().take(3).collect();
    let tail: Vec<char> = chars.collect();
    (head == "COM" || head == "LPT")
        && matches!(tail[..], [d] if d.is_ascii_digit() || matches!(d, '¹' | '²' | '³'))
}

/// Whether `name` can name a CPC that Ferrite makes a file or a directory
/// for, by `ferrite cpc new` or `ferritectl login`: 1 to 32 letters,
/// digits, `-` and `_` of ASCII, the first a letter or a digit, and not a
/// name Windows takes for a device. It is the CPC directory's name and
/// `cpc.toml`'s `name` (D234).
pub fn cpc(name: &str) -> Result<(), String> {
    let ok = (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !device(name);
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?}: a CPC's name is 1 to 32 letters, digits, - and _, the first a letter \
             or a digit, and not a name Windows keeps for a device"
        ))
    }
}

/// Whether the component `c`, the first of a path in the CPC's library,
/// is one of its control entries, in any case: by Unicode's lower and
/// upper case both, as file systems that ignore case fold some letters
/// outside ASCII onto ASCII ones (the long s onto s).
pub fn is_control(c: &str) -> bool {
    CONTROL.iter().any(|e| same_letters(e, c))
}

/// Whether `a` and `b` are the same but for case.
fn same_letters(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase() || a.to_uppercase() == b.to_uppercase()
}

/// The name among `names`, those of one directory, that differs from
/// `new` only by case (D228 N5): NTFS and APFS take them for one name by
/// default, so a library refuses the second on every host. A name equal to
/// `new` is not such a one.
pub fn same_but_case<'a>(names: impl IntoIterator<Item = &'a str>, new: &str) -> Option<&'a str> {
    names
        .into_iter()
        .find(|n| *n != new && same_letters(n, new))
}

/// Whether `path`, a full path, is too long for programs bound by
/// [`MAX_PATH`] on Windows: Ferrite opens it, as std prefixes long paths
/// itself (D228 N5), but Explorer, copy and archivers may not.
pub fn beyond_max_path(path: &Path) -> bool {
    path.to_string_lossy().encode_utf16().count() >= MAX_PATH
}

/// The name of shadow file `n` (1 to 8) by Hercules' template (D133): the
/// character before the last `.` of the file name, or its last character
/// without one, replaced by the number.
pub fn shadow_name(template: &Path, n: u8) -> PathBuf {
    let name = template
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut chars: Vec<char> = name.chars().collect();
    let at = match name.rfind('.').map(|b| name[..b].chars().count()) {
        Some(dot) if dot > 0 => Some(dot - 1),
        _ => chars.len().checked_sub(1),
    };
    if let Some(at) = at {
        chars[at] = char::from(b'0' + n);
    }
    template.with_file_name(chars.into_iter().collect::<String>())
}

#[cfg(test)]
mod tests;
