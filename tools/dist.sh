#!/bin/sh
# Build Ferrite's two programs, ferrite and ferritectl, for others to
# download, and pack them into one archive (D252).
#
#   tools/dist.sh                       for this host
#   tools/dist.sh --target <triple>     for another target
#
# The Linux builds are static, for any distribution: --target
# x86_64-unknown-linux-musl, after `rustup target add
# x86_64-unknown-linux-musl`. Both musl targets need a C compiler too, and
# on a Mac an llvm-ar, as below.
#
# The 64-bit Raspberry Pi and other aarch64 Linux machines take
# --target aarch64-unknown-linux-musl, built on Linux or a Mac after
# `rustup target add aarch64-unknown-linux-musl`. It links with rust-lld,
# the linker that comes with the Rust toolchain: the musl targets carry
# their own C library and start files.
# CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER, if set, names another
# linker. The binary is static, not position independent, and its
# segments are aligned to 64 KiB, so it runs under kernels with 4, 16 and
# 64 KiB pages (the Raspberry Pi 5's kernel uses 16).
#
# The C in ring, of the release download (D247 Q8), needs a C compiler for
# the target. Both musl targets take clang, which compiles for any, where
# neither CC_<target> (with _ for -) is set nor the target's own
# <arch>-linux-musl-gcc is there. Nothing of a C library is linked by it.
# It gets CFLAGS_<target>=-U__musl__ unless that is set: with __musl__,
# which it defines for these targets, Apple's clang 21 has its own stddef.h
# ask for the C library's, which a Mac does not have.
#
# The objects of that C are packed with ar, and Apple's leaves out those of
# Linux, so that the link misses all of ring's symbols. On a Mac, where
# clang is taken as above and AR_<target> is not set, the script looks for
# an llvm-ar: Homebrew's (`brew install llvm`), one on the PATH, and the
# Rust toolchain's (`rustup component add llvm-tools`).
#
# A Windows build (D228 Q9) is made on a Windows host, in Git for Windows'
# bash (.github/workflows/release.yml), as cross-building the msvc target
# from another host would need Microsoft's SDK and its licence. Its
# programs carry Microsoft's C runtime in them (`crt-static`), as a Windows
# without Visual C++'s redistributable has no VCRUNTIME140.dll; one that
# asks for such a library is not packed.
#
# Nothing in an archive tells who built it: the paths of the checkout, of
# Cargo's home and of the toolchain, which a panic's place has, are
# replaced, and the files belong to user and group 0. A program or file
# with the builder's home directory or name in a path is not packed. The
# flags of rustc are the script's alone: RUSTFLAGS, and those of a Cargo
# configuration, are not taken.
#
# It builds a commit: a checkout with changes, or a source without .git, is
# refused, as each program names its commit with --version.
#
# The archive is ferrite-<version>-<target>.tar.gz, a .zip for Windows, in
# target/dist (under CARGO_TARGET_DIR where that is set), with its SHA-256
# beside it. It holds one directory of the same name with the programs,
# their symbols stripped, LICENSE and THIRD-PARTY-LICENSES.txt, the
# licences of what is linked into them (tools/third-party.sh).
# PowerShell's Compress-Archive makes the zip, as Git for Windows has no
# zip.

set -eu

root="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$root"

fail() {
    echo "tools/dist.sh: $1" >&2
    exit 2
}

usage() {
    echo "usage: tools/dist.sh [--target <triple>]" >&2
    exit "$1"
}

# The path of an llvm-ar; none is an error.
find_llvm_ar() {
    for candidate in /opt/homebrew/opt/llvm/bin/llvm-ar \
        /usr/local/opt/llvm/bin/llvm-ar \
        "$(command -v llvm-ar)" \
        "$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-ar"; do
        if [ -x "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    return 1
}

# On a Mac: set $1, an AR_<target>, to an llvm-ar, unless it is set.
use_llvm_ar() {
    [ "$(uname -s)" = Darwin ] || return 0
    eval "archiver=\"\${$1:-}\""
    if [ -z "$archiver" ]; then
        archiver="$(find_llvm_ar)" ||
            fail "no llvm-ar, and Apple's ar leaves Linux's objects out of a library: \
brew install llvm, or rustup component add llvm-tools, or set $1"
    fi
    eval "$1=\"\$archiver\""
    export "${1?}"
}

target=""
case "${1:-}" in
    "") ;;
    -h | --help) usage 0 ;;
    --target)
        [ -n "${2:-}" ] || usage 2
        target="$2"
        shift 2
        ;;
    *) usage 2 ;;
esac
[ $# -eq 0 ] || usage 2

if [ -n "$target" ]; then
    if command -v rustup > /dev/null &&
        ! rustup target list --installed | grep -qx "$target"; then
        fail "target $target is not installed: rustup target add $target"
    fi
    case "$target" in
        aarch64-unknown-linux-musl)
            : "${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:=rust-lld}"
            export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER
            if ! command -v aarch64-linux-musl-gcc > /dev/null; then
                : "${CC_aarch64_unknown_linux_musl:=clang}"
                : "${CFLAGS_aarch64_unknown_linux_musl:=-U__musl__}"
                export CC_aarch64_unknown_linux_musl CFLAGS_aarch64_unknown_linux_musl
                use_llvm_ar AR_aarch64_unknown_linux_musl
            fi
            ;;
        x86_64-unknown-linux-musl)
            if ! command -v x86_64-linux-musl-gcc > /dev/null; then
                : "${CC_x86_64_unknown_linux_musl:=clang}"
                : "${CFLAGS_x86_64_unknown_linux_musl:=-U__musl__}"
                export CC_x86_64_unknown_linux_musl CFLAGS_x86_64_unknown_linux_musl
                use_llvm_ar AR_x86_64_unknown_linux_musl
            fi
            ;;
    esac
fi

# The commit: a checkout whose top level is this tree, so that a source
# unpacked inside another repository does not take its HEAD. The prefix
# within the checkout, as its top level is written C:/ in Git for Windows
# and the shell's /c/.
prefix="$(git rev-parse --show-prefix 2>/dev/null)" && [ -z "$prefix" ] ||
    fail "$root is not a git checkout"
[ -z "$(git status --porcelain)" ] || fail "the checkout has changes: commit them first"

version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)"
[ -n "$version" ] || fail "no version in Cargo.toml"
built_for="${target:-$(rustc -vV | sed -n 's/^host: //p')}"
name="ferrite-$version-$built_for"

# $1, a path, as the host's programs name it: C:\... on Windows.
native() {
    if command -v cygpath > /dev/null; then
        cygpath -w "$1"
    else
        printf '%s\n' "$1"
    fi
}

# The flags, in Cargo's encoding, which allows a space in a path. Of two
# prefixes that fit, rustc takes the later.
target_dir="${CARGO_TARGET_DIR:-$root/target}"
mkdir -p "$target_dir"
target_dir="$(cd "$target_dir" && pwd -P)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
flags=""
flag() {
    flags="$flags${flags:+$(printf '\037')}$1"
}
flag "--remap-path-prefix=$(native "$HOME")=/home"
flag "--remap-path-prefix=$(native "$cargo_home")=/cargo"
flag "--remap-path-prefix=$(rustc --print sysroot)=/rust"
flag "--remap-path-prefix=$(native "$root")=/ferrite"
flag "--remap-path-prefix=$(native "$target_dir")=/target"
case "$built_for" in
    *-windows-msvc) flag "-Ctarget-feature=+crt-static" ;;
    *)
        # ring's C, whose flags cannot have a space in them. Microsoft's
        # compiler has no such flag; the search below is for all.
        case "$cargo_home" in
            *[[:space:]]*) ;;
            *)
                variable="CFLAGS_$(printf '%s' "$built_for" | tr - _)"
                eval "$variable=\"\${$variable:-} -ffile-prefix-map=\$cargo_home=/cargo\""
                export "${variable?}"
                ;;
        esac
        ;;
esac
export CARGO_ENCODED_RUSTFLAGS="$flags"

cargo build --locked --profile dist -p ferrite -p ferritectl ${target:+--target "$target"}

built="${CARGO_TARGET_DIR:-target}/${target:+$target/}dist"
to="${CARGO_TARGET_DIR:-target}/dist"
exe=""
case "$built_for" in *-windows-*) exe=".exe" ;; esac

# A program names the libraries it needs in its import table, in ASCII.
if [ -n "$exe" ]; then
    for program in ferrite ferritectl; do
        needs="$(LC_ALL=C grep -a -o -i -E '(vcruntime|msvcp)[0-9][0-9a-z_]*\.dll' \
            "$built/$program$exe" | sort -u | tr '\n' ' ')"
        [ -z "$needs" ] || fail "$program$exe needs $needs, which not every Windows has"
    done
fi

rm -rf "${to:?}/$name"
mkdir -p "$to/$name"
cp "$built/ferrite$exe" "$built/ferritectl$exe" LICENSE "$to/$name/"
tools/third-party.sh "$built_for" > "$to/$name/THIRD-PARTY-LICENSES.txt"

# The builder: the home directory, as the shell and as the host name it,
# and the user's name as a part of a path.
user="$(id -un)"
user="${user##*[\\+]}"
native_home="$(native "$HOME")"
told="$(LC_ALL=C grep -r -a -l -i -F -e "$HOME/" -e "$native_home/" -e "$native_home\\" \
    -e "/$user/" -e "\\$user\\" "$to/$name")" || [ $? -eq 1 ] || fail "the search for the builder"
[ -z "$told" ] || fail "the builder's home directory or name ($user) is in: $told"

# $1 for PowerShell; a path with a single quote is refused, as it would
# end PowerShell's string.
windows_path() {
    case "$1" in
        *"'"*) fail "no single quote in a Windows path: $1" ;;
    esac
    native "$1"
}

if [ -n "$exe" ]; then
    archive="$name.zip"
    rm -f "$to/$archive"
    # Separate assignments, so that set -e ends the script when a path is
    # refused.
    from="$(windows_path "$to/$name")"
    into="$(windows_path "$to/$archive")"
    powershell.exe -NoProfile -NonInteractive -Command \
        "Compress-Archive -LiteralPath '$from' -DestinationPath '$into'"
else
    archive="$name.tar.gz"
    # GNU's tar, or the BSD one of macOS, which would add its metadata and
    # extended attributes; GNU's tar warns of each of those at the unpacking.
    if tar --version | grep -q GNU; then
        tar -C "$to" --owner=0 --group=0 --numeric-owner -czf "$to/$archive" "$name"
    else
        COPYFILE_DISABLE=1 tar -C "$to" --no-xattrs --no-mac-metadata \
            --uid 0 --gid 0 --uname "" --gname "" -czf "$to/$archive" "$name"
    fi
    # The owner is in the second or the third column.
    if tar -tvzf "$to/$archive" | awk '{ print $2, $3, $4 }' | grep -q -w -F "$user"; then
        rm "$to/$archive"
        fail "the archive names $user as its files' owner"
    fi
    if gunzip -c "$to/$archive" | LC_ALL=C grep -a -q -F LIBARCHIVE.xattr; then
        rm "$to/$archive"
        fail "the archive holds extended attributes of its files"
    fi
fi

# macOS has shasum, the others sha256sum.
if command -v sha256sum > /dev/null; then
    (cd "$to" && sha256sum "$archive" > "$archive.sha256")
else
    (cd "$to" && shasum -a 256 "$archive" > "$archive.sha256")
fi
echo "built $to/$archive from $(git rev-parse --short HEAD)"
