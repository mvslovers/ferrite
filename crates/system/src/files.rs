//! The files of a template or a system: their paths, and a directory of
//! them read from the host (D247 Q7).
//!
//! A template or a system from outside the binary is a directory of text
//! files. [`read_dir`] takes it as strictly as the SE takes a client's
//! files (D242 Q1): every path relative with `/`, no symbolic link at any
//! level (not followed, refused), nothing but plain files and
//! directories, each file UTF-8 text, and limits on their number and
//! size. What a CPC directory holds of its own and no copy may carry is
//! left out (D248): the SE's token `se.token`, the CPC's control token
//! `cpc.token`, the running CPC's `run/`, the logs of its runs in
//! `logs/`, and dot-files.

use std::path::Path;

/// The most files a template or a system has.
pub const MAX_FILES: usize = 256;

/// The largest file of a template or a system: 1 MiB, text.
pub const MAX_SIZE: u64 = 1 << 20;

/// The most bytes of all the files of a template or a system.
pub const MAX_TOTAL: u64 = 16 << 20;

/// The files no template, system or copy of a CPC directory carries
/// (D248): the SE's API token, kept in the CPC directory across its
/// starts, and the CPC's control token in `run/`.
pub const TOKENS: [&str; 2] = ["se.token", "cpc.token"];

/// The directory of a running CPC (D229, D241, D248): its ports, its
/// control token, its settings. Never copied.
pub const RUN: &str = "run";

/// The directory of the logs of a CPC's runs (D264), which hold what was
/// typed, passwords too. Never copied.
pub const LOGS: &str = "logs";

/// Whether the path `path` (relative, with `/`) is one that is left out:
/// a token, anything in `run/` or `logs/` at the top, a dot-file or a file
/// in a dot-directory.
pub fn left_out(path: &str) -> bool {
    path.split_once('/')
        .is_some_and(|(first, _)| [RUN, LOGS].contains(&first))
        || path.split('/').any(|c| c.starts_with('.'))
        || path.rsplit('/').next().is_some_and(|f| TOKENS.contains(&f))
}

/// Checks that `path` is a path of a template's or a system's file:
/// relative, with `/` between its components, none of them empty, `.` or
/// `..`, no `\`, no drive (`:`), and no component that Windows takes for
/// a device (`NUL`, `com1.txt`).
pub fn relative(path: &str) -> Result<(), String> {
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == ".." || ferrite_media::name::device(c));
    if bad {
        return Err(format!("{path:?} is not a relative path with /"));
    }
    Ok(())
}

/// Checks the texts of a manifest `manifest`, a TOML file, and its keys,
/// which an error names: none has a
/// character that does not show as itself, a control character or one
/// that turns or joins the text around it. A system or a template may
/// come from someone else, and what Ferrite says of it on a terminal,
/// its question before a download too, is to be what is asked.
pub fn shown(manifest: &toml::Value) -> Result<(), String> {
    match manifest {
        toml::Value::String(s) => text_shown(s),
        toml::Value::Array(a) => a.iter().try_for_each(shown),
        toml::Value::Table(t) => t.iter().try_for_each(|(key, value)| {
            text_shown(key)?;
            shown(value)
        }),
        _ => Ok(()),
    }
}

/// Checks one text for [`shown`].
fn text_shown(s: &str) -> Result<(), String> {
    match s.chars().find(|&c| ferrite_se::config::hidden(c)) {
        Some(c) => Err(format!(
            "the character U+{:04X} in a text: only what shows as itself is taken",
            u32::from(c)
        )),
        None => Ok(()),
    }
}

/// The files of the directory `dir` by their paths in it, with `/`, and
/// their texts, sorted by path; what [`left_out`] names is left out.
/// Refused: `dir` or anything in it a symbolic link, anything but a plain
/// file or a directory, a name that is not UTF-8 or not a [`relative`]
/// component, a file that is not UTF-8, more than [`MAX_FILES`] files, a
/// file larger than [`MAX_SIZE`], more than [`MAX_TOTAL`] bytes in all.
pub fn read_dir(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "{}: a symbolic link; a template or a system is read from a directory, never \
             through a link",
            dir.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!("{}: not a directory", dir.display()));
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, String)>) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            return Err(format!("{}: a name that is not UTF-8", path.display()));
        };
        let rel = format!("{prefix}{name}");
        if left_out(&rel) || prefix.is_empty() && [RUN, LOGS].contains(&name.as_str()) {
            continue;
        }
        relative(&rel).map_err(|e| format!("{}: {e}", path.display()))?;
        let meta =
            std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let kind = meta.file_type();
        if kind.is_symlink() {
            return Err(format!(
                "{}: a symbolic link, which a template or a system may not hold",
                path.display()
            ));
        }
        if kind.is_dir() {
            walk(&path, &format!("{rel}/"), out)?;
        } else if kind.is_file() {
            if out.len() == MAX_FILES {
                return Err(format!("{}: more than {MAX_FILES} files", dir.display()));
            }
            if meta.len() > MAX_SIZE {
                return Err(format!(
                    "{}: {} bytes, more than a template's or a system's file may have ({MAX_SIZE})",
                    path.display(),
                    meta.len()
                ));
            }
            let total: u64 = out.iter().map(|(_, t)| t.len() as u64).sum();
            if total + meta.len() > MAX_TOTAL {
                return Err(format!(
                    "{}: more than {MAX_TOTAL} bytes in all",
                    dir.display()
                ));
            }
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let text = String::from_utf8(bytes)
                .map_err(|_| format!("{}: not UTF-8 text", path.display()))?;
            out.push((rel, text));
        } else {
            return Err(format!(
                "{}: neither a file nor a directory",
                path.display()
            ));
        }
    }
    Ok(())
}
