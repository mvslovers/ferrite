//! The command line of a CPC's image (D247 Q4), on the library
//! `ferrite_system::image`, which the Support Element shares (H1):
//!
//! - `ferrite image check <system> --cpc <name|cpc-directory>` checks a
//!   system against the hardware of a CPC that is there (Q3): a line for
//!   each error (FE0831E) and warning (FE0832W), then the result
//!   (FE0833I); exit code 1 with an error.
//! - `ferrite image new [<IMAGE>] --cpc <name|cpc-directory> --system
//!   <system> [<release-directory>]` puts the system on the CPC as its
//!   image, of the system's `image` name unless one is given (Q5): checked
//!   first, then its release files or the bases already placed, then
//!   written (FE0834I). A CPC that has its image, one that is operating
//!   and one without `images/` are refused. A lone argument is the
//!   release directory where it is a directory, the image's name
//!   otherwise; a release directory that carries `ferrite-system.toml`
//!   names the system itself. A release that is needed and not there is
//!   fetched with `--fetch`, or after a yes on a terminal (Q8). With
//!   `--standalone` the image has its bases in its own directory.
//! - `ferrite image remove <IMAGE> --cpc <name|cpc-directory> [--yes]`
//!   takes the image off the CPC (FE0835I): its entries of `emio.toml`
//!   and `images/<IMAGE>/`, never a base of the shared media library.
//!   Where its shadow files hold changes made to its volumes, or it has
//!   bases of its own, it asks on a terminal, and needs `--yes` elsewhere.
//!
//! A CPC is named by a directory that is there, or by its name in
//! `$FERRITE_HOME/cpcs/`, as `ferrite cpc check` takes it.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ferrite_system::catalogue::{self, Source};
use ferrite_system::image::{self, AddRequest, Removal};

use crate::systems::{cpc_dir, fetch_needed, needed_home};

/// The usage of `ferrite image`.
pub const USAGE: &str = "\
usage: ferrite image check <system> --cpc <name|cpc-directory>
       ferrite image new [<IMAGE>] --cpc <name|cpc-directory> --system <system>
                         [<release-directory> | --fetch] [--standalone]
       ferrite image new [<IMAGE>] --cpc <name|cpc-directory> <release-directory> [--standalone]
                         (a release directory with ferrite-system.toml)
       ferrite image remove <IMAGE> --cpc <name|cpc-directory> [--yes]";

/// The arguments of a command: the options with a value, `--yes`,
/// `--fetch`, `--standalone`, and the others in their order.
#[derive(Default)]
struct Args {
    cpc: Option<String>,
    system: Option<String>,
    yes: bool,
    fetch: bool,
    standalone: bool,
    rest: Vec<String>,
}

fn parse(args: &[String], system: bool, yes: bool) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cpc" => out.cpc = Some(it.next().ok_or(USAGE)?.clone()),
            "--system" if system => out.system = Some(it.next().ok_or(USAGE)?.clone()),
            "--yes" if yes => out.yes = true,
            "--fetch" if system => out.fetch = true,
            "--standalone" if system => out.standalone = true,
            s if s.starts_with("--") => return Err(USAGE.into()),
            _ => out.rest.push(a.clone()),
        }
    }
    Ok(out)
}

/// The CPC directory of `--cpc`, which every command needs.
fn cpc_of(args: &Args) -> Result<PathBuf, String> {
    cpc_dir(args.cpc.as_deref().ok_or(USAGE)?)
}

/// `ferrite image check <system> --cpc <name|cpc-directory>`.
fn check(args: &[String]) -> Result<ExitCode, String> {
    let a = parse(args, false, false)?;
    let [system] = &a.rest[..] else {
        return Err(USAGE.into());
    };
    let dir = cpc_of(&a)?;
    let system = catalogue::system(system, Some(&needed_home()?))?;
    let errors = image::check(&dir, &system, &mut |m| eprintln!("{m}"))?;
    Ok(if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// `ferrite image new [<IMAGE>] --cpc ... --system ... [<release-directory>]`.
fn new(args: &[String]) -> Result<ExitCode, String> {
    let a = parse(args, true, false)?;
    let (image, mut release) = match &a.rest[..] {
        [] => (None, None),
        [one] if Path::new(one).is_dir() => (None, Some(PathBuf::from(one))),
        [one] => (Some(one.clone()), None),
        [image, release] => (Some(image.clone()), Some(PathBuf::from(release))),
        _ => return Err(USAGE.into()),
    };
    if a.fetch && (a.system.is_none() || release.is_some()) {
        return Err(format!(
            "--fetch gets the release of a system: give the system with --system, and no \
             release directory\n{USAGE}"
        ));
    }
    let dir = cpc_of(&a)?;
    let home = needed_home()?;
    // The system: by --system, or the one a release directory carries.
    let system = match (&a.system, &release) {
        (Some(arg), _) => catalogue::system(arg, Some(&home))?,
        (None, Some(r)) => catalogue::release_system(r)?.ok_or_else(|| {
            format!(
                "{}: no {}; name the system with --system",
                r.display(),
                ferrite_system::system::RELEASE_MANIFEST
            )
        })?,
        (None, None) => return Err(USAGE.into()),
    };
    // A release directory that carries its system is the release.
    if let (None, Source::Release(d)) = (&release, &system.source) {
        release = Some(d.clone());
    }
    let req = AddRequest {
        image,
        release,
        home,
        settings: ferrite_system::storage::settings(),
        profile: None,
        version: crate::VERSION.into(),
        standalone: a.standalone,
    };
    image::add_image(
        &dir,
        &system,
        &req,
        &mut |system, downloads, bases| fetch_needed(system, downloads, bases, a.fetch),
        &mut |m| eprintln!("{m}"),
    )?;
    Ok(ExitCode::SUCCESS)
}

/// `ferrite image remove <IMAGE> --cpc ... [--yes]`.
fn remove(args: &[String]) -> Result<ExitCode, String> {
    let a = parse(args, false, true)?;
    let [name] = &a.rest[..] else {
        return Err(USAGE.into());
    };
    let dir = cpc_of(&a)?;
    let yes = a.yes;
    let mut confirm = |removal: &Removal| {
        if yes {
            return true;
        }
        if !std::io::stdin().is_terminal() {
            return false;
        }
        let mut err = std::io::stderr().lock();
        // The bases by their number and size, as the release has them.
        let _ = writeln!(err, "{}.", removal.text());
        for file in removal.shadows.iter().chain(&removal.others) {
            let _ = writeln!(err, "  {}", file.display());
        }
        drop(err);
        crate::systems::yes("remove them with the image?")
    };
    image::remove_image(&dir, name, &mut confirm, &mut |m| eprintln!("{m}"))?;
    Ok(ExitCode::SUCCESS)
}

/// `ferrite image ...`.
pub fn command(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("new") => new(&args[1..]),
        Some("remove") => remove(&args[1..]),
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands() {
        let s = |v: &[&str]| v.iter().map(|a| (*a).to_string()).collect::<Vec<_>>();
        for bad in [
            &[][..],
            &["nosuch"],
            &["check"],
            &["check", "mvsce"],
            &["check", "a", "b", "--cpc", "X"],
            &["new"],
            &["new", "--cpc"],
            &["new", "A", "B", "C", "--cpc", "X"],
            &["remove"],
            &["remove", "MVS1"],
            &["remove", "--cpc", "X"],
            &["check", "mvsce", "--cpc", "X", "--yes"],
            &["new", "--cpc", "X", "--yes"],
            &["remove", "MVS1", "--cpc", "X", "--system", "mvsce"],
            &["remove", "MVS1", "--cpc", "X", "--standalone"],
        ] {
            assert_eq!(command(&s(bad)).unwrap_err(), USAGE, "{bad:?}");
        }
        let e = command(&s(&["remove", "MVS1", "--cpc", "no such"])).unwrap_err();
        assert!(e.contains("a CPC's name is"), "{e}");
    }
}
