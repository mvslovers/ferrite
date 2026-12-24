//! The build's line: what `ferrite --version` prints and what `ferrite run`
//! and `ferrite cpc` say at their start (FE0004I), so that every log names
//! the binary that wrote it:
//!
//! ```text
//! ferrite 1.0.0-rc.7 (43a8c87, x86_64-unknown-linux-gnu, rustc 1.89.0)
//! ```
//!
//! The package's version, the commit's short hash (`-dirty` after it when
//! a source of the build differed from the commit or was not in it; `commit
//! unknown` without a git checkout, as from a source archive), the target
//! and the compiler. `build.rs` finds the commit, the target and the
//! compiler when the binary is built.

/// The package's version, as the workspace's `Cargo.toml` has it and an
/// IOCDS's header names it ([`crate::VERSION`]).
pub const PACKAGE: &str = crate::VERSION;

/// The commit's short hash, `-dirty` after it when a source differed
/// from the commit, or `unknown`.
pub const COMMIT: &str = env!("FERRITE_BUILD_COMMIT");

/// The target triple the binary was built for.
pub const TARGET: &str = env!("FERRITE_BUILD_TARGET");

/// The compiler that built it, `rustc` and its version.
pub const RUSTC: &str = env!("FERRITE_BUILD_RUSTC");

/// The build's line.
pub fn line() -> String {
    let commit = if COMMIT == "unknown" {
        "commit unknown"
    } else {
        COMMIT
    };
    format!("ferrite {PACKAGE} ({commit}, {TARGET}, {RUSTC})")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_line_names_the_version_commit_target_and_compiler() {
        let line = super::line();
        let inner = line
            .strip_prefix(&format!("ferrite {} (", env!("CARGO_PKG_VERSION")))
            .and_then(|l| l.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{line}"));
        let parts: Vec<&str> = inner.split(", ").collect();
        assert_eq!(parts.len(), 3, "{line}");
        let hash = parts[0].strip_suffix("-dirty").unwrap_or(parts[0]);
        assert!(
            hash == "commit unknown"
                || (hash.len() >= 7 && hash.bytes().all(|b| b.is_ascii_hexdigit())),
            "{line}"
        );
        assert!(!parts[1].is_empty() && !parts[1].contains(' '), "{line}");
        assert!(parts[2].starts_with("rustc 1."), "{line}");
    }
}
