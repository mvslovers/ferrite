//! Build script for `ferritectl`: it names the build, as `ferrite`'s does,
//! for `ferritectl --version`.

#[path = "../ferrite/build/describe.rs"]
mod describe;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../ferrite/build/describe.rs");
    describe::describe();
}
