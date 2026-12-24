//! Where Ferrite keeps what is not a CPC directory's (D251 M3), by
//! kind: the data under `$FERRITE_HOME` ([`home`]), and the
//! configuration of `ferrite` and of `ferritectl` where the host keeps
//! its users' ([`config`]), and the records of the SEs that run
//! ([`run`]). `ferrite`, the SE and `ferritectl` take the
//! places from here, so that each finds what another wrote.
//!
//! Each takes the environment's variables from `var`, [`env()`] outside the
//! tests; one that is empty counts as not set. `None` is a place that has
//! no name, as none of the variables it needs is set.

use std::ffi::OsString;
use std::path::PathBuf;

/// The directory of `ferrite`'s own configuration ([`config`]).
pub const FERRITE: &str = "ferrite";

/// The directory of `ferritectl`'s configuration ([`config`]).
pub const FERRITECTL: &str = "ferritectl";

/// The environment's variable `name`.
pub fn env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// The variable `name` of `var`, where it is set and not empty.
fn set(var: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    var(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// `$FERRITE_HOME`, the data: `cpcs/`, `media/`, `downloads/`, and the
/// user's `templates/` and `systems/`. Without the variable
/// `%LOCALAPPDATA%\Ferrite` on Windows, the local profile, as images are
/// large (D228 Q5), and `~/.local/share/ferrite` on every other host, on
/// macOS too.
pub fn home(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    set(&var, "FERRITE_HOME").or_else(|| {
        if cfg!(windows) {
            set(&var, "LOCALAPPDATA").map(|base| base.join("Ferrite"))
        } else {
            set(&var, "HOME").map(|home| home.join(".local/share/ferrite"))
        }
    })
}

/// The configuration directory of `program`, [`FERRITE`] or
/// [`FERRITECTL`]: `%APPDATA%\<program>` on Windows, and
/// `$XDG_CONFIG_HOME/<program>`, else `~/.config/<program>`, on every
/// other host, on macOS too. An `XDG_CONFIG_HOME` that is not an absolute
/// path counts as not set, as the XDG Base Directory Specification has it.
/// `FERRITE_HOME` moves the data only.
pub fn config(var: impl Fn(&str) -> Option<OsString>, program: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        return set(&var, "APPDATA").map(|base| base.join(program));
    }
    set(&var, "XDG_CONFIG_HOME")
        .filter(|base| base.is_absolute())
        .or_else(|| set(&var, "HOME").map(|home| home.join(".config")))
        .map(|base| base.join(program))
}

/// The directory of the records of this user's SEs that run on this host
/// ([`crate::record`]): `%LOCALAPPDATA%\Ferrite\run` on Windows, and
/// `$XDG_STATE_HOME/ferrite/run`, else `~/.local/state/ferrite/run`, on
/// every other host, on macOS too: one place, whatever session a program
/// runs in, as `$XDG_RUNTIME_DIR` is not (D251 M3). An `XDG_STATE_HOME`
/// that is not an absolute path counts as not set. `FERRITE_HOME` moves
/// the data only.
pub fn run(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if cfg!(windows) {
        return set(&var, "LOCALAPPDATA").map(|base| base.join("Ferrite").join("run"));
    }
    set(&var, "XDG_STATE_HOME")
        .filter(|base| base.is_absolute())
        .or_else(|| set(&var, "HOME").map(|home| home.join(".local/state")))
        .map(|base| base.join(FERRITE).join("run"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn the_home() {
        let all = [
            ("FERRITE_HOME", "/f"),
            ("LOCALAPPDATA", "/l"),
            ("HOME", "/h"),
        ];
        assert_eq!(home(vars(&all)), Some("/f".into()));
        let unset = [("FERRITE_HOME", ""), ("LOCALAPPDATA", "/l"), ("HOME", "/h")];
        let default = if cfg!(windows) {
            PathBuf::from("/l").join("Ferrite")
        } else {
            PathBuf::from("/h/.local/share/ferrite")
        };
        assert_eq!(home(vars(&unset)), Some(default));
        assert_eq!(home(vars(&[])), None);
        assert_eq!(home(vars(&[("LOCALAPPDATA", ""), ("HOME", "")])), None);
    }

    #[test]
    fn the_configuration() {
        // FERRITE_HOME moves the data only.
        let all = [
            ("FERRITE_HOME", "/f"),
            ("XDG_CONFIG_HOME", "/x"),
            ("APPDATA", "/a"),
            ("HOME", "/h"),
        ];
        let base = if cfg!(windows) { "/a" } else { "/x" };
        assert_eq!(
            config(vars(&all), FERRITE),
            Some(PathBuf::from(base).join("ferrite"))
        );
        assert_eq!(
            config(vars(&all), FERRITECTL),
            Some(PathBuf::from(base).join("ferritectl"))
        );
        assert_eq!(config(vars(&[("FERRITE_HOME", "/f")]), FERRITE), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_configuration_without_xdg() {
        for xdg in ["", "rel/config"] {
            assert_eq!(
                config(vars(&[("XDG_CONFIG_HOME", xdg), ("HOME", "/h")]), FERRITE),
                Some("/h/.config/ferrite".into()),
                "{xdg:?}"
            );
        }
    }

    #[test]
    fn the_records_of_the_ses() {
        let all = [
            ("FERRITE_HOME", "/f"),
            ("XDG_STATE_HOME", "/s"),
            ("LOCALAPPDATA", "/l"),
            ("HOME", "/h"),
        ];
        let dir = if cfg!(windows) {
            PathBuf::from("/l").join("Ferrite").join("run")
        } else {
            PathBuf::from("/s/ferrite/run")
        };
        assert_eq!(run(vars(&all)), Some(dir));
        assert_eq!(run(vars(&[("FERRITE_HOME", "/f")])), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_records_without_xdg() {
        for xdg in ["", "rel/state"] {
            assert_eq!(
                run(vars(&[("XDG_STATE_HOME", xdg), ("HOME", "/h")])),
                Some("/h/.local/state/ferrite/run".into()),
                "{xdg:?}"
            );
        }
    }
}
