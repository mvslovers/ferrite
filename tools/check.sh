#!/bin/bash
# Every check of a change, on this host: what CI runs for a pull request,
# from the format to the comparison with Hercules. It ends with a line per
# step: PASS or FAIL with its seconds, or SKIP with what is missing here.
#
#   tools/check.sh [--no-skip | --comparison]
#
# The exit code is 1 if a step failed; a skipped step fails with --no-skip
# alone, as in CI. --comparison runs the comparison with Hercules alone, and
# fails if it cannot. The working tree is checked as it is, the commits
# (their sign-off) from the one CHECK_BASE names on.
#
# Everything is compiled with one toolchain, the oldest Ferrite is built
# with (rust-version in Cargo.toml), so that a newer one's lints do not
# decide:
#
#   rustup toolchain install 1.89 --component clippy,rustfmt
#
# What a step needs beside it is said when it is skipped.
#
# Environment (defaults in brackets):
#   CHECK_BASE            the commit the change begins at [origin/main]
#   SATK                  a checkout of SATK at tools/asm/satk-commit, the
#                         assembler of the bare-metal programs [../SATK]
#   FERRITE_HERCULES_BIN  the programs of the Hercules that
#                         tools/oracle/hercules.sh PREFIX builds, PREFIX/bin
#   FERRITE_FUZZ_CASES    the cases of the fuzz test [3000]
#   FERRITE_FUZZ_SEED     their seed, 0x for hexadecimal [a fixed one]
#
# It runs under bash 3.2, macOS's /bin/bash.
set -u
no_skip=0
comparison=0
case "$#${1:-}" in
0) ;;
1--no-skip) no_skip=1 ;;
1--comparison) no_skip=1 && comparison=1 ;;
*)
    echo "usage: tools/check.sh [--no-skip | --comparison]" >&2
    exit 2
    ;;
esac
cd "$(dirname "$0")/.." || exit 1
root=$PWD
out="$root/target/check"
mkdir -p "$out"
rust=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
export RUSTUP_TOOLCHAIN=$rust
if ! cargo clippy --version > /dev/null 2>&1 || ! cargo fmt --version > /dev/null 2>&1; then
    echo "Rust $rust is needed: rustup toolchain install $rust --component clippy,rustfmt" >&2
    exit 1
fi

results=()
failed=0
skipped=0
# left_out NAME: --comparison leaves this step out.
left_out() {
    [ $comparison = 1 ] && [ "$1" != "comparison with Hercules" ]
}
# step NAME COMMAND...: runs COMMAND; its result is a line of the summary.
step() {
    left_out "$1" && return
    local name=$1 t0=$SECONDS result=PASS
    shift
    [ -n "${GITHUB_ACTIONS:-}" ] && echo "::group::$name"
    echo "== $name"
    "$@" || { result=FAIL && failed=1; }
    [ -n "${GITHUB_ACTIONS:-}" ] && echo "::endgroup::"
    results+=("$result  $name ($((SECONDS - t0)) s)")
    echo "== ${results[${#results[@]} - 1]}"
}
# skip NAME WHY: the step cannot run here.
skip() {
    left_out "$1" && return
    results+=("SKIP  $1: $2")
    echo "== ${results[${#results[@]} - 1]}"
    skipped=$((skipped + 1))
}

base=${CHECK_BASE:-origin/main}
commits() {
    # Commits that are in BASE are not the change's.
    [ "$(git rev-list --count --no-merges "$base..HEAD")" = 0 ] || tools/commit-check.sh "$base"
}
if git rev-parse -q --verify "$base^{commit}" > /dev/null; then
    step "commits signed off" commits
else
    skip "commits signed off" "no commit $base (CHECK_BASE)"
fi
step "test of the sign-off check" tools/commit-check-test.sh
step "format" cargo fmt --all --check
step "clippy" cargo clippy --workspace --all-targets -- -D warnings
step "clippy with stats" \
    cargo clippy -p ferrite-arch-s370 --all-targets --features stats -- -D warnings
# ring's C is compiled for a check too.
windows=x86_64-pc-windows-gnu
if ! rustup target list --installed | grep -qx $windows; then
    skip "clippy for Windows" "rustup target add --toolchain $rust $windows"
elif ! command -v "${CC_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-gcc}" > /dev/null; then
    skip "clippy for Windows" "no mingw-w64: apt-get install gcc-mingw-w64-x86-64, brew install mingw-w64"
else
    step "clippy for Windows" \
        cargo clippy --workspace --all-targets --target $windows -- -D warnings
fi
# A link of public documentation to a private item is dead on the page.
# The brackets of a manual's or a machine's number in the text ([3880]) are
# no links, though rustdoc takes them for broken ones: some 400 warnings.
step "rustdoc" env \
    RUSTDOCFLAGS="-D rustdoc::private_intra_doc_links -A rustdoc::broken_intra_doc_links" \
    cargo doc --workspace --no-deps
if command -v cargo-deny > /dev/null; then
    step "licences and advisories of the dependencies" cargo deny check
else
    skip "licences and advisories of the dependencies" "cargo install --locked cargo-deny"
fi
export SATK=${SATK:-$root/../SATK}
images() {
    local changed
    tools/asm/build.sh || return 1
    changed=$(git status --porcelain tests/baremetal)
    [ -z "$changed" ] || { echo "$changed" && return 1; }
}
if [ -f "$SATK/tools/asma.py" ]; then
    step "bare-metal images match their sources" images
else
    skip "bare-metal images match their sources" "no SATK at $SATK"
fi
step "tests" cargo test --workspace --no-fail-fast
# The counters' tests, each in a process of its own.
stats=()
for t in crates/arch-s370/tests/stats*.rs; do
    stats+=(--test "$(basename "$t" .rs)")
done
step "tests with stats" cargo test --no-fail-fast -p ferrite-arch-s370 --features stats "${stats[@]}"

# The comparison with Hercules, the oracle: one for each configuration in
# tools/oracle, on a port of its own (tools/oracle/README.md).
oracles=()
stop_oracles() {
    [ ${#oracles[@]} = 0 ] || kill "${oracles[@]}" 2> /dev/null
}
trap stop_oracles EXIT
trap 'exit 130' INT TERM
# start NAME PORT: Hercules with tools/oracle/NAME.cnf, listening on PORT.
start() {
    local log="$out/$1-$2.log" i
    (cd tools/oracle && FERRITE_ORACLE_PORT=$2 exec "$herc/hercules" -d -f "$1.cnf") \
        < "$out/stdin" > "$log" 2>&1 &
    oracles+=($!)
    for ((i = 0; i < 30; i++)); do
        grep -q HHCOR003I "$log" && return 0
        sleep 1
    done
    echo "$1.cnf does not listen on port $2:"
    tail -n 20 "$log"
    return 1
}
# The tests beyond S/370 are most of the time, which passes in waiting for
# the oracle: they are dealt out to four of them, beside the other tests.
oracle() {
    local pin tests t i n=0 rc=0 jobs shares=()
    pin=$(tools/oracle/hercules.sh --commit)
    if ! "$herc/hercules" --version < /dev/null 2>&1 | grep "g${pin:0:7}" | grep -qv modified; then
        echo "the Hercules at $herc is not the one that tools/oracle/hercules.sh builds"
        return 1
    fi
    (cd tools/oracle && rm -f dasd.3330 tape.aws &&
        "$herc/dasdinit" -r dasd.3330 3330 2 && "$herc/hetinit" -d -n tape.aws) || return 1
    # Hercules ends with its standard input, which this keeps open.
    rm -f "$out/stdin"
    mkfifo "$out/stdin" && exec 9<> "$out/stdin" || return 1
    start oracle 15370 && start oracle-ecpsvm 15371 && start oracle-era 15373 || return 1
    for i in 0 1 2 3; do
        start oracle-x370 $((15374 + i)) || return 1
    done
    tests=$(cargo test -q -p ferrite-arch-s370 --test lockstep --test fuzz -- --list |
        sed -nE 's/^((beyond_s370|x370)_.*against_hercules): test$/\1/p')
    [ -n "$tests" ] || return 1
    echo "random cases: ${FERRITE_FUZZ_CASES:-3000}, seed: ${FERRITE_FUZZ_SEED:-the fixed one}"
    for t in $tests; do
        shares[n % 4]="${shares[n % 4]:-} $t"
        n=$((n + 1))
    done
    FERRITE_ORACLE_ADDR=127.0.0.1:15370 FERRITE_ORACLE_VMA_ADDR=127.0.0.1:15371 \
        FERRITE_ORACLE_ERA_ADDR=127.0.0.1:15373 \
        cargo test -p ferrite-oracle -p ferrite-arch-s370 --test hercules --test baremetal \
        --test lockstep --test fuzz -- --skip smoke --test-threads=1 > "$out/oracle.out" 2>&1 &
    jobs=($!)
    for i in 0 1 2 3; do
        # shellcheck disable=SC2086 # a share is several names
        FERRITE_ORACLE_X370_ADDR=127.0.0.1:$((15374 + i)) \
            cargo test -p ferrite-arch-s370 --test lockstep --test fuzz -- \
            ${shares[i]} --exact --test-threads=1 > "$out/x370-$i.out" 2>&1 &
        jobs+=($!)
    done
    for t in "${jobs[@]}"; do
        wait "$t" || rc=1
    done
    cat "$out/oracle.out" "$out"/x370-?.out
    return $rc
}
herc=${FERRITE_HERCULES_BIN:-}
if [ -n "$herc" ]; then
    step "comparison with Hercules" oracle
else
    skip "comparison with Hercules" "tools/oracle/hercules.sh PREFIX, then FERRITE_HERCULES_BIN=PREFIX/bin"
fi

echo
printf '%s\n' "${results[@]}"
if [ $skipped -gt 0 ] && [ $no_skip = 1 ]; then
    echo "$skipped skipped, which --no-skip fails"
    failed=1
fi
exit $failed
