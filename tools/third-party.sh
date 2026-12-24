#!/bin/sh
# Write the licences of what is linked into ferrite and ferritectl for a
# target to standard output, for the archives given out (tools/dist.sh,
# D252).
#
#   tools/third-party.sh <triple>
#
# First each crate with its version and its licence, by cargo tree, build
# tools and procedural macros left out, then each text once, after the
# crates it belongs to: every licence, copyright and notice file of the
# crate's source in Cargo's registry. A crate without such a file must be
# one that may be taken under Apache-2.0, whose text comes with the Rust
# toolchain; any other ends the script. Last the Rust standard library's
# notices, as the toolchain has them, and for a musl target musl's
# (tools/licenses/musl.txt, its file COPYRIGHT).

set -eu

root="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$root"
[ $# -eq 1 ] || { echo "usage: tools/third-party.sh <triple>" >&2; exit 2; }
target="$1"

fail() {
    echo "tools/third-party.sh: $1" >&2
    exit 1
}

registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"
rust="$(rustc --print sysroot)/share/doc/rust"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/text" "$tmp/of"

cargo fetch --quiet --locked --target "$target"
cargo tree --locked -p ferrite -p ferritectl -e normal,no-proc-macro \
    --target "$target" --prefix none --format '{p}|{l}' > "$tmp/tree"
# Ferrite's own crates have a path, the registry's none.
sed -e 's/ (\*)$//' -e '/ (.*)|/d' -e '/^$/d' "$tmp/tree" | LC_ALL=C sort -u > "$tmp/crates"
[ -s "$tmp/crates" ] || fail "cargo tree names no crate"

# Adds the text file $1 of $2; the same text of several is kept once.
add() {
    tr -d '\r' < "$1" > "$tmp/one"
    sum="$(cksum < "$tmp/one" | tr ' ' '-')"
    if [ -f "$tmp/text/$sum" ]; then
        cmp -s "$tmp/one" "$tmp/text/$sum" || fail "two texts of one checksum: $1"
    else
        cp "$tmp/one" "$tmp/text/$sum"
        echo "$sum" >> "$tmp/order"
    fi
    grep -qxF "$2" "$tmp/of/$sum" 2> /dev/null || echo "$2" >> "$tmp/of/$sum"
}

while IFS='|' read -r package license; do
    name="${package%% *}"
    version="${package#* v}"
    dir=""
    for d in "$registry"/*/"$name-$version"; do
        [ -d "$d" ] && dir="$d"
    done
    [ -n "$dir" ] || fail "no source of $name $version in $registry"
    find "$dir" -type f \( -iname 'licen[sc]e*' -o -iname 'unlicense*' \
        -o -iname 'copying*' -o -iname 'copyright*' -o -iname 'notice*' \) \
        ! -name '*.rs' | LC_ALL=C sort > "$tmp/files"
    if [ -s "$tmp/files" ]; then
        while IFS= read -r file; do
            add "$file" "$name $version"
        done < "$tmp/files"
    else
        case " $license " in
            *" AND "*) fail "$name $version ($license) has no licence file" ;;
            *" Apache-2.0 "*) add "$rust/licenses/Apache-2.0.txt" "$name $version" ;;
            *) fail "$name $version ($license) has no licence file" ;;
        esac
    fi
done < "$tmp/crates"

[ -f "$rust/COPYRIGHT-library.html" ] || fail "no $rust/COPYRIGHT-library.html"

line="------------------------------------------------------------------------"
case "$target" in *-musl) and=", the Rust standard library and musl" ;; *) and=" and the Rust standard library" ;; esac
echo "ferrite and ferritectl for $target contain"
echo "the crates below$and."
echo "Ferrite's own licence is in LICENSE."
echo
sed 's/|/: /' "$tmp/crates"
while IFS= read -r sum; do
    printf '\n%s\n' "$line"
    cat "$tmp/of/$sum"
    printf '%s\n\n' "$line"
    cat "$tmp/text/$sum"
done < "$tmp/order"
case "$target" in
    *-musl)
        printf '\n%s\n%s\n%s\n\n' "$line" "musl, the C library" "$line"
        cat tools/licenses/musl.txt
        ;;
esac
printf '\n%s\n%s\n%s\n\n' "$line" "The Rust standard library ($(rustc -V))" "$line"
# The page as text: its tags out, its entities and blank lines resolved.
sed -e 's/<[^>]*>//g' -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&quot;/"/g' \
    -e 's/&#34;/"/g' -e "s/&#39;/'/g" -e "s/&#x27;/'/g" -e 's/&#38;/\&/g' \
    -e 's/&#60;/</g' -e 's/&#62;/>/g' -e 's/&amp;/\&/g' -e 's/[[:space:]]*$//' \
    "$rust/COPYRIGHT-library.html" | cat -s
