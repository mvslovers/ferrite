//! The SE API's token (D248, the minimum for 1.0.0): one per SE,
//! kept across its starts, presented by every client as `Authorization:
//! Bearer <token>`; `GET /api/version` and a CORS preflight go without it.
//!
//! The token is 64 lowercase hexadecimal digits: 32 bytes of the system's
//! random source, which the SE draws at its first start and again at a
//! start with `--new-token`. Its file is the SE's own user's alone:
//!
//! - on Unix, `se.token` in the CPC directory, mode 0600, outside `run/`
//!   so that cleaning `run/` after a crash keeps it;
//! - on Windows, where std cannot set an ACL,
//!   `%LOCALAPPDATA%\Ferrite\tokens\<key>.se.token`, private to the user
//!   by the profile's ACL, `<key>` the FNV-1a hash of the CPC directory's
//!   full path, as the control connection's token (D229 Q7).
//!
//! The file holds the token and a newline, as the SE writes it; a reader
//! also takes `\r\n`, the line end of a file written by hand on Windows.
//! The SE and its local clients (`ferritectl` for an SE that it found by
//! its record, [`crate::record`]) find it by the CPC directory with
//! [`file()`], and read it with [`read`].

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::problem::{Problem, ProblemType};

/// The token's file in a CPC directory on Unix.
pub const FILE_NAME: &str = "se.token";

/// The environment variable a client takes the token from (D248 Q5).
pub const ENV: &str = "FERRITE_SE_TOKEN";

/// The realm of the SE's challenge, `WWW-Authenticate: Bearer
/// realm="ferrite-se"` (RFC 6750 3).
pub const REALM: &str = "ferrite-se";

/// The number of hexadecimal digits of a token.
pub const DIGITS: usize = 64;

/// An SE API token. Its `Debug` never shows it. A token presented to an
/// SE is compared with [`ApiToken::matches`], in constant time, never with
/// `==`, whose time tells how many leading digits agree (D248).
#[derive(Clone, PartialEq, Eq)]
pub struct ApiToken(String);

impl ApiToken {
    /// The token `text` is: exactly [`DIGITS`] lowercase hexadecimal
    /// digits, nothing around them.
    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == DIGITS
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| Self(text.to_string()))
    }

    /// The token as its file and the header write it.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The value of an `Authorization` field that presents it.
    pub fn authorization(&self) -> String {
        format!("Bearer {}", self.0)
    }

    /// Whether `presented` is the token, compared in constant time: all
    /// [`DIGITS`] bytes are compared whatever was presented, one of
    /// another length too.
    pub fn matches(&self, presented: &str) -> bool {
        let (a, b) = (self.0.as_bytes(), presented.as_bytes());
        let differ = (0..DIGITS).fold(u8::from(b.len() != DIGITS), |d, i| {
            d | (a[i] ^ b.get(i).copied().unwrap_or(0))
        });
        std::hint::black_box(differ) == 0
    }
}

impl std::fmt::Debug for ApiToken {
    /// Never the token itself.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiToken(..)")
    }
}

/// What an `Authorization` field presents as a bearer token: the text
/// after the scheme `Bearer`, matched in any letter case, and one or more
/// spaces; `None` for another scheme or no token.
pub fn presented(authorization: &str) -> Option<&str> {
    let (scheme, rest) = authorization.split_once(' ')?;
    let token = rest.trim_start_matches(' ');
    (scheme.eq_ignore_ascii_case("Bearer") && !token.is_empty()).then_some(token)
}

/// The SE's answer to a request without its token, or with another
/// (D248 Q3), as the real SE and the fake SE give it: 401
/// `unauthenticated`, whose detail never holds what came, and the value
/// of its `WWW-Authenticate` field (RFC 6750 section 3), the realm, and
/// `error="invalid_token"` where a bearer token came (`presented`).
pub fn refusal(presented: bool) -> (Problem, String) {
    let (detail, challenge) = if presented {
        (
            "the token presented is not this SE's",
            format!("Bearer realm=\"{REALM}\", error=\"invalid_token\""),
        )
    } else {
        (
            "a request to this SE presents its token, `Authorization: Bearer <token>`",
            format!("Bearer realm=\"{REALM}\""),
        )
    };
    let problem = Problem {
        detail: Some(format!(
            "{detail}; the SE's start message FE0840I names the file that holds it, for the \
             SE's own user"
        )),
        ..Problem::new(ProblemType::Unauthenticated, 401)
    };
    (problem, challenge)
}

/// The token's file of the CPC directory `dir`.
#[cfg(not(windows))]
pub fn file(dir: &Path) -> io::Result<PathBuf> {
    Ok(dir.join(FILE_NAME))
}

/// The token's file of the CPC directory `dir`.
#[cfg(windows)]
pub fn file(dir: &Path) -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
        io::Error::other("LOCALAPPDATA is not set: the SE API's token has no private place")
    })?;
    Ok(PathBuf::from(base)
        .join("Ferrite")
        .join("tokens")
        .join(format!("{}.se.token", key(dir)?)))
}

/// The hash that names a CPC directory's token on Windows: FNV-1a of its
/// full path, links and junctions resolved, without case on Windows, as
/// the control connection's (`ferrite_control::Files::key`).
pub fn key(dir: &Path) -> io::Result<String> {
    let full = std::fs::canonicalize(dir)?;
    #[cfg(windows)]
    let full = std::ffi::OsString::from(full.to_string_lossy().to_lowercase());
    #[cfg(not(windows))]
    let full = full.into_os_string();
    Ok(hash(full.as_encoded_bytes()))
}

/// FNV-1a of `bytes`, 16 hexadecimal digits.
pub(crate) fn hash(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Why a token's file was not taken.
#[derive(Debug)]
pub enum BadFile {
    /// It could not be read.
    Unread(io::Error),
    /// It does not hold a token and a line end.
    NoToken,
    /// Its mode lets others than its owner read or write it (Unix): the
    /// mode.
    Open(u32),
}

impl std::fmt::Display for BadFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unread(e) => write!(f, "{e}"),
            Self::NoToken => write!(
                f,
                "it does not hold a token ({DIGITS} lowercase hexadecimal digits and a line end)"
            ),
            Self::Open(mode) => write!(f, "its mode {mode:03o} lets others read or write it"),
        }
    }
}

/// Reads the token of the file `path`: its text, a token and one line
/// end, `\n` as the SE writes it or `\r\n` as an editor on Windows does
/// (D248), or a token alone.
pub fn read(path: &Path) -> Result<ApiToken, BadFile> {
    let text = std::fs::read_to_string(path).map_err(BadFile::Unread)?;
    let token = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    ApiToken::parse(token).ok_or(BadFile::NoToken)
}

/// Writes `token` and a newline to `file` through a temporary file beside
/// it, created new (0600 on Unix), flushed to the disk and renamed over
/// `file`.
pub fn write(file: &Path, token: &ApiToken) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut temporary = file.to_path_buf().into_os_string();
    temporary.push(format!(".new-{}", std::process::id()));
    let temporary = PathBuf::from(temporary);
    // One that a start killed on the way left.
    match fs::remove_file(&temporary) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let written = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        // The user's alone by its mode on Unix; on Windows the file lies in
        // the user's profile, whose ACL keeps it private (D229 Q7).
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut f = options.open(&temporary)?;
        f.write_all(format!("{}\n", token.as_str()).as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temporary, file)?;
        // The rename itself on the disk, so that a crash leaves the old
        // file or the new one.
        #[cfg(unix)]
        if let Some(parent) = file.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Whether the file `path` is its owner's alone: on Unix no permission bit
/// for the group or others (the SE refuses such a file at its start, as
/// ssh refuses a key); elsewhere always.
pub fn private(path: &Path) -> Result<(), BadFile> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(BadFile::Unread)?
            .permissions()
            .mode()
            & 0o777;
        if mode & 0o077 != 0 {
            return Err(BadFile::Open(mode));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_token_is_64_lowercase_hex_digits() {
        assert_eq!(ApiToken::parse(T).unwrap().as_str(), T);
        assert!(ApiToken::parse(&T[1..]).is_none());
        assert!(ApiToken::parse(&format!("{T}0")).is_none());
        assert!(ApiToken::parse(&T.to_uppercase()).is_none());
        assert!(ApiToken::parse(&format!("{T}\n")).is_none());
        assert!(ApiToken::parse(&format!(" {}", &T[1..])).is_none());
        assert!(ApiToken::parse(&T.replace('0', "g")).is_none());
    }

    #[test]
    fn a_token_matches_itself_only_and_never_shows() {
        let t = ApiToken::parse(T).unwrap();
        assert!(t.matches(T));
        assert!(!t.matches(&T.replace('f', "e")));
        assert!(!t.matches(&T[..63]));
        assert!(!t.matches(&format!("{T}0")));
        assert!(!t.matches(""));
        assert_eq!(format!("{t:?}"), "ApiToken(..)");
        assert_eq!(t.authorization(), format!("Bearer {T}"));
    }

    #[test]
    fn the_bearer_scheme_in_any_case_and_one_or_more_spaces() {
        assert_eq!(presented(&format!("Bearer {T}")), Some(T));
        assert_eq!(presented(&format!("bearer {T}")), Some(T));
        assert_eq!(presented(&format!("BEARER   {T}")), Some(T));
        assert_eq!(presented("Bearer x"), Some("x"));
        assert_eq!(presented(&format!("Basic {T}")), None);
        assert_eq!(presented("Bearer"), None);
        assert_eq!(presented("Bearer "), None);
        assert_eq!(presented(&format!("Bearer{T}")), None);
    }

    #[test]
    fn the_refusal_challenges_and_never_holds_what_came() {
        let (p, challenge) = refusal(false);
        assert_eq!(
            (p.status, p.kind.as_deref()),
            (Some(401), Some("urn:ferrite:problem:unauthenticated"))
        );
        assert_eq!(challenge, "Bearer realm=\"ferrite-se\"");
        let (p, challenge) = refusal(true);
        assert!(
            p.detail
                .unwrap()
                .starts_with("the token presented is not this SE's; ")
        );
        assert_eq!(
            challenge,
            "Bearer realm=\"ferrite-se\", error=\"invalid_token\""
        );
    }

    /// A directory of its own under the system's temporary one.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ferrite-se-api-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_file_holds_a_token_and_a_line_end() {
        let d = scratch("read");
        let f = d.join(FILE_NAME);
        std::fs::write(&f, format!("{T}\n")).unwrap();
        assert_eq!(read(&f).unwrap().as_str(), T);
        std::fs::write(&f, T).unwrap();
        assert_eq!(read(&f).unwrap().as_str(), T);
        std::fs::write(&f, format!("{T}\r\n")).unwrap();
        assert_eq!(read(&f).unwrap().as_str(), T);
        for more in ["\n\n", "\r\n\n", "\n\r\n", "\r", "\r\r\n", " \n"] {
            std::fs::write(&f, format!("{T}{more}")).unwrap();
            assert!(matches!(read(&f), Err(BadFile::NoToken)), "{more:?}");
        }
        std::fs::write(&f, "").unwrap();
        assert!(matches!(read(&f), Err(BadFile::NoToken)));
        assert!(matches!(
            read(&d.join("missing")),
            Err(BadFile::Unread(e)) if e.kind() == io::ErrorKind::NotFound
        ));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_others_may_read_is_not_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("private");
        let f = d.join(FILE_NAME);
        std::fs::write(&f, T).unwrap();
        for (mode, ok) in [(0o600, true), (0o400, true), (0o640, false), (0o604, false)] {
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(private(&f).is_ok(), ok, "{mode:o}");
        }
        assert_eq!(
            private(&f).unwrap_err().to_string(),
            "its mode 604 lets others read or write it"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn the_file_is_in_the_cpc_directory() {
        assert_eq!(
            file(Path::new("/x/cpc")).unwrap(),
            Path::new("/x/cpc/se.token")
        );
    }

    #[test]
    fn the_key_is_the_same_by_any_path_to_the_directory() {
        let d = scratch("key");
        std::fs::create_dir_all(d.join("cpc")).unwrap();
        let a = key(&d.join("cpc")).unwrap();
        assert_eq!(a, key(&d.join("cpc").join("..").join("cpc")).unwrap());
        assert_eq!(a.len(), 16);
        assert_ne!(a, key(&d).unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
