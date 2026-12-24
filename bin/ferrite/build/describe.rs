//! The build's description, given to the crate as the environment variables
//! `FERRITE_BUILD_COMMIT`, `FERRITE_BUILD_TARGET` and `FERRITE_BUILD_RUSTC`:
//! a part of the build scripts of `ferrite` and of `ferritectl`, which each
//! say it with `--version`.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Describe the build and tell Cargo when to describe it again.
pub fn describe() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    // The workspace's root: the program's grandparent.
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .expect("bin/<program> in a workspace")
        .to_path_buf();
    let sources = sources(&root);
    for path in &sources {
        println!("cargo:rerun-if-changed={}", root.join(path).display());
    }
    let commit = commit(&root, &sources).unwrap_or_else(|| "unknown".into());
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".into());
    println!("cargo:rustc-env=FERRITE_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=FERRITE_BUILD_TARGET={target}");
    println!("cargo:rustc-env=FERRITE_BUILD_RUSTC={}", rustc());
}

/// The workspace's sources, relative to its root: its manifest and lock
/// file, and each member's manifest, build scripts and `src`. Not the
/// tests, the documentation or the tools, which are not in the binary.
fn sources(root: &Path) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("Cargo.toml"), PathBuf::from("Cargo.lock")];
    for group in ["bin", "crates"] {
        let Ok(entries) = std::fs::read_dir(root.join(group)) else {
            continue;
        };
        let mut members: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.path().join("Cargo.toml").is_file())
            .map(|e| Path::new(group).join(e.file_name()))
            .collect();
        members.sort();
        for member in members {
            for part in ["Cargo.toml", "build.rs", "build", "src"] {
                paths.push(member.join(part));
            }
        }
    }
    // Only what is there: Cargo runs the script at every build for a
    // path that is not.
    paths.retain(|p| root.join(p).exists());
    paths
}

/// The commit's short hash, with `-dirty` when a source differs from
/// it or is not in it; `None` without git or outside a checkout of
/// this workspace, as for a source archive (even when unpacked inside
/// another repository).
fn commit(root: &Path, sources: &[PathBuf]) -> Option<String> {
    let top = git(root, &["rev-parse", "--show-toplevel"])?;
    if std::fs::canonicalize(top.trim()).ok()? != std::fs::canonicalize(root).ok()? {
        return None;
    }
    // Again when HEAD or the branch it is on moves (a commit, a
    // checkout, a reset). A branch's ref may be packed, and the file
    // that a commit then writes not there yet: its nearest directory
    // that is there is watched instead.
    let mut watched = vec![
        "HEAD".to_string(),
        "logs/HEAD".to_string(),
        "packed-refs".to_string(),
    ];
    if let Some(branch) = git(root, &["symbolic-ref", "-q", "HEAD"]) {
        watched.push(branch.trim().to_string());
    }
    for name in watched {
        if let Some(path) = git(root, &["rev-parse", "--git-path", &name]) {
            let mut path = root.join(path.trim());
            // Never above the repository's `refs`.
            while !path.exists()
                && name.starts_with("refs/")
                && path.file_name().is_some_and(|n| n != "refs")
            {
                path.pop();
            }
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    let hash = git(root, &["rev-parse", "--short=7", "HEAD"])?;
    // Without optional locks git does not write the index, whose
    // change would run this script again at the next build.
    let mut status = vec!["--no-optional-locks", "status", "--porcelain", "--"];
    let paths: Vec<String> = sources.iter().map(|p| p.display().to_string()).collect();
    status.extend(paths.iter().map(String::as_str));
    let changes = git(root, &status)?;
    let dirty = if changes.trim().is_empty() {
        ""
    } else {
        "-dirty"
    };
    Some(format!("{}{dirty}", hash.trim()))
}

/// What `git <args>` writes in `dir`, if it ran and succeeded.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// The compiler's name and version, `rustc 1.89.0`, from `rustc -V`
/// of the compiler Cargo builds with.
fn rustc() -> String {
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    Command::new(rustc)
        .arg("-V")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|v| {
            let words: Vec<&str> = v.split_whitespace().take(2).collect();
            (words.len() == 2).then(|| words.join(" "))
        })
        .unwrap_or_else(|| "rustc unknown".into())
}
