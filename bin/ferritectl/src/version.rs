//! The build's line, what `ferritectl --version` prints (D251 Q7), of the
//! form of `ferrite --version`:
//!
//! ```text
//! ferritectl 1.0.0-rc.7 (43a8c87, x86_64-unknown-linux-gnu, rustc 1.89.0)
//! ```

/// The build's line.
pub fn line() -> String {
    let commit = match env!("FERRITE_BUILD_COMMIT") {
        "unknown" => "commit unknown",
        hash => hash,
    };
    format!(
        "ferritectl {} ({commit}, {}, {})",
        env!("CARGO_PKG_VERSION"),
        env!("FERRITE_BUILD_TARGET"),
        env!("FERRITE_BUILD_RUSTC")
    )
}
