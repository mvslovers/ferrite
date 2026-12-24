#!/usr/bin/env bash
# Builds the oracle: SDL Hercules with the oracle shim, at the one commit
# of mvslovers/hyperion that every host builds, and installs it.
# The fork's tag ferrite-oracle-1 names that commit, so that it stays
# reachable if the branch is ever rewritten; the script checks out the
# commit itself, which a tag cannot move.
#
#   tools/oracle/hercules.sh PREFIX     build and install into PREFIX
#   tools/oracle/hercules.sh --commit   print the pinned commit
#
# Environment:
#   CPPFLAGS, LDFLAGS  given to configure; on macOS, if neither is set,
#                      Homebrew's include and lib directories (brew
#                      --prefix), where libtool's libltdl is
#   EXTPKGS            a directory with Hercules' external packages
#                      (crypto, decNumber, SoftFloat, telnet) built for this
#                      host, given to configure as --enable-extpkgs; the
#                      pinned tree has them built for x86-64
#                      (tools/oracle/README.md, "On AArch64")
#
# The tests of the disk images find its programs by
# FERRITE_HERCULES_BIN=PREFIX/bin. The oracle is named by its commit: its
# reply to HELLO, and `hercules --version`, carry the commit's abbreviated
# hash after "-g" in Hercules' version text. The rest of that text counts
# the commits of the clone it was built from, so it differs between hosts,
# and a build from a tree with changes ends in "-modified" (or "-dirty")
# and names no commit; the script refuses it (docs/oracle-protocol.md,
# section 6).
#
# Each run clones anew, with the whole history, into a directory of its
# own, never into a clone that is already there; it removes that
# directory when the build has passed and keeps it when one did not.
#
# Needs git, a C compiler, make, autoconf's runtime, libtool's libltdl,
# zlib and libbz2: on Debian and Ubuntu `apt-get install build-essential
# libltdl-dev zlib1g-dev libbz2-dev`; on macOS the Command Line Tools and
# `brew install libtool`.
#
# The shim and the patch to Hercules' trace path are Hercules
# modifications under the Q Public License, in the fork's branch
# ferrite-oracle, and are not part of Ferrite (tools/oracle/README.md).
set -euo pipefail

repository=https://github.com/mvslovers/hyperion
commit=6c9007d54e4edc12d5c92f32193379e1640374cc

case ${1:-} in
--commit)
    echo "$commit"
    exit 0
    ;;
'' | -*)
    echo "usage: tools/oracle/hercules.sh PREFIX | --commit" >&2
    exit 2
    ;;
esac
prefix=$1
case $prefix in
/*) ;;
*) prefix=$PWD/$prefix ;;
esac

work=$(mktemp -d "${TMPDIR:-/tmp}/ferrite-hercules.XXXXXX")
failed() {
    echo "hercules.sh: $1; the clone and the build are kept in $work" >&2
    exit 1
}
echo "cloning $repository into $work"
git clone -q --no-checkout "$repository" "$work/hyperion" || failed "the clone failed"
git -C "$work/hyperion" -c advice.detachedHead=false checkout -q "$commit" ||
    failed "no commit $commit in $repository"
[ -z "$(git -C "$work/hyperion" status --porcelain)" ] || failed "the checkout has changes"

cores=$(getconf _NPROCESSORS_ONLN 2> /dev/null || echo 2)
# configure's options beyond the prefix and the flags: the compiler's and
# the linker's search paths, and the external packages, if given.
options=()
if [ "$(uname -s)" = Darwin ] && [ -z "${CPPFLAGS:-}${LDFLAGS:-}" ] &&
    brew=$(brew --prefix 2> /dev/null); then
    CPPFLAGS="-I$brew/include"
    LDFLAGS="-L$brew/lib"
fi
[ -n "${CPPFLAGS:-}" ] && options+=("CPPFLAGS=$CPPFLAGS")
[ -n "${LDFLAGS:-}" ] && options+=("LDFLAGS=$LDFLAGS")
if [ -n "${EXTPKGS:-}" ]; then
    case $EXTPKGS in
    /*) ;;
    *) EXTPKGS=$PWD/$EXTPKGS ;;
    esac
    [ -d "$EXTPKGS" ] || failed "EXTPKGS: no directory $EXTPKGS"
    options+=("--enable-extpkgs=$EXTPKGS")
fi
mkdir "$work/build"
(
    cd "$work/build"
    # Portable optimisation flags, as CI builds it: the same build on
    # every host, and one CI caches may run on another processor.
    echo "configure --prefix=$prefix --enable-optimization=-O2 ${options[*]:-}"
    ../hyperion/configure --prefix="$prefix" --enable-optimization="-O2" ${options[@]+"${options[@]}"} \
        > configure.log 2>&1 || { tail -n 20 configure.log >&2 && exit 1; }
    make -j"$cores" > make.log 2>&1 || { tail -n 40 make.log >&2 && exit 1; }
    make install > install.log 2>&1 || { tail -n 20 install.log >&2 && exit 1; }
) || failed "the build failed (logs in $work/build)"

version=$("$prefix/bin/hercules" --version < /dev/null 2>&1 | sed -n 's/.*Hercules version //p' | head -n 1)
hash=$(expr "$version" : '.*-g\([0-9a-f]*\)' || true)
case $version in
*-modified* | *-dirty*) failed "the build calls itself $version, from a tree with changes" ;;
esac
if [ ${#hash} -lt 7 ] || [ "${commit#"$hash"}" = "$commit" ]; then
    failed "the build calls itself '$version', which does not name $commit"
fi
rm -rf "$work"
echo "installed in $prefix: Hercules $version (the pinned commit $commit)"
echo "for the tests of the disk images: FERRITE_HERCULES_BIN=$prefix/bin"
