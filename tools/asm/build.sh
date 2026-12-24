#!/bin/sh
# Assembles the bare-metal test programs (tests/baremetal) with ASMA, the
# assembler of SATK, into list-directed IPL directories next to the
# sources: tests/baremetal/<arch>/ipl/<name>/<name>.txt and its image.
# Listings go to target/asm.
#
# SATK is GPL-3.0 and used as an external tool only; the programs use the
# macros in tests/macros. Set SATK to a checkout of the commit in
# tools/asm/satk-commit (default: ../SATK next to this repository).
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
satk=${SATK:-$root/../SATK}
if [ ! -f "$satk/tools/asma.py" ]; then
    echo "build.sh: SATK not found at $satk (set SATK)" >&2
    exit 1
fi
mkdir -p "$root/target/asm"
status=0
for src in "$root"/tests/baremetal/s370/*.asm "$root"/tests/baremetal/s370/interactive/*.asm; do
    name=$(basename "$src" .asm)
    out="$(dirname "$src")/ipl/$name"
    rm -rf "$out"
    mkdir -p "$out"
    log="$root/target/asm/$name.log"
    lst="$root/target/asm/$name.lst"
    if ! MACLIB="$root/tests/macros" PYTHONPATH="$satk/asma" \
        python3 -W ignore "$satk/tools/asma.py" -t s370 \
        -g "$out/$name.txt" -l "$lst" "$src" > "$log" 2>&1 \
        || ! grep -q "NO ERRORS FOUND" "$lst"; then
        echo "build.sh: $name failed:" >&2
        cat "$log" >&2
        grep -A20 "ERRORS FOUND" "$lst" >&2 || true
        status=1
    fi
done
exit $status
