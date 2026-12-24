#!/bin/sh
# Builds the web form of Ferrite's manuals into OUT: the book as a site
# (guide/), its PDF and a landing page.  Read the Docs runs it with
# OUT=$READTHEDOCS_OUTPUT/html; locally any directory.
#   sh docs/books/web/build.sh /tmp/site
# Needs typst 0.15.1 on the PATH and the bookmaster submodule.
set -eu
out=${1:?usage: build.sh OUTDIR}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
web="--features html,bundle --format bundle --input bm-bundle=1 --root . --font-path bookmaster/fonts"
pdf="--root . --font-path bookmaster/fonts --ignore-system-fonts"
typst compile $web ml12-0001.typ "$out/guide"
typst compile $pdf ml12-0001.typ "$out/ml12-0001-0.pdf"
cp web/index.html "$out/index.html"
cp -R "$out/guide/fonts" "$out/fonts"
cp "$out/guide/bookmaster.css" "$out/bookmaster.css"
