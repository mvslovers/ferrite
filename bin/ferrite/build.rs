//! Build script for `ferrite`.
//!
//! It names the build for `src/version.rs`: the commit, the target and the
//! compiler, which `ferrite --version` prints and `ferrite run` says at its
//! start (FE0004I), so that every log names the binary that wrote it.

#[path = "build/describe.rs"]
mod describe;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    describe::describe();
}
