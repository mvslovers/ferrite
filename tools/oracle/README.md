# Running the Hercules oracle

The oracle is SDL Hercules with the **oracle shim**, a loadable module that
serves the protocol in [`docs/oracle-protocol.md`](../../docs/oracle-protocol.md).
The shim and a small patch to Hercules' trace path live in the Hercules fork
`mvslovers/hyperion` (branch `ferrite-oracle`, files
`oracle.c`, `cpu.c`, `hstructs.h`). They are Hercules modifications under the
Q Public License and are **not** part of Ferrite.

## Build Hercules with the shim (Linux, macOS)

Every host builds the same commit of the fork, which
[`hercules.sh`](hercules.sh) pins and builds:

```sh
tools/oracle/hercules.sh $HOME/herc-oracle
```

It clones the fork anew, with its whole history, into a directory of its
own (never into a clone that is already there), checks out the pinned
commit, refuses a tree with changes, builds with the portable flags CI
uses and installs into the prefix; at the end it checks that the build
names the pinned commit. `tools/oracle/hercules.sh --commit` prints that
commit. It needs git, a C compiler, make, libltdl, zlib and libbz2: on
Debian and Ubuntu `apt-get install build-essential libltdl-dev zlib1g-dev
libbz2-dev`, on macOS the Command Line Tools and `brew install libtool`.
`CPPFLAGS` and `LDFLAGS` go to `configure`; on macOS, when neither is
set, the script gives it Homebrew's include and lib directories (`brew
--prefix`, `/opt/homebrew` on AArch64), where libltdl is. `EXTPKGS` names
a directory of Hercules' external packages built for the host
([On AArch64](#on-aarch64)). The fork's tag `ferrite-oracle-1` names the
pinned commit, so that the commit stays reachable if
the branch is ever rewritten; the script checks out the commit itself.

Compare on an x86-64 host. On macOS AArch64 the pinned build answers some
of the instructions beyond S/370 otherwise: the fuzz test `x370_bfp`
differed in 3 of 10 000 cases and `x370_fpx` in 2, roundings of extended
BFP (LDXBR, LEXBR) with an exception trapped, where the result's sign and
exponent bytes differ (Ferrite `A00157FFFFFFFFFF`, the oracle
`CC0157FFFFFFFFFF`).

## On AArch64

Hercules links four external packages of its project, SDL-Hercules-390:
crypto, decNumber, SoftFloat and telnet. The pinned tree carries them
built for x86-64 (Ubuntu's GCC 11.2.0, `-O2`; last changed in the
pin's history in f1de2964, 2025-03-26), so a build on another processor
needs them built for it first, from the same versions, and named to
`hercules.sh` as `EXTPKGS` (`configure --enable-extpkgs`):

| Package   | Version    | Repository                                    | Commit                                     |
|-----------|------------|-----------------------------------------------|--------------------------------------------|
| crypto    | 1.0.0.53   | https://github.com/SDL-Hercules-390/crypto    | `9ac58405c2b91fb7cd230aed474dc7059f0fcad9` |
| decNumber | 3.68.0.103 | https://github.com/SDL-Hercules-390/decNumber | `995184583107625015bb450228a5f3fb781d9502` |
| SoftFloat | 3.5.0.107  | https://github.com/SDL-Hercules-390/SoftFloat | `e053494d988ec0648c92f683abce52597bfae745` |
| telnet    | 1.0.0.64   | https://github.com/SDL-Hercules-390/telnet    | `384b2542dfc9af67ca078e2bc13487a8fc234a3f` |

The host's owner reviews the four repositories at these commits before
anything from them runs; the recipe uses CMake (`brew install cmake` on
macOS) and none of the packages' own scripts. First the clones, into a
new directory, for the review:

```sh
src=$(mktemp -d)
for p in crypto:9ac58405c2b91fb7cd230aed474dc7059f0fcad9 \
         decNumber:995184583107625015bb450228a5f3fb781d9502 \
         SoftFloat:e053494d988ec0648c92f683abce52597bfae745 \
         telnet:384b2542dfc9af67ca078e2bc13487a8fc234a3f; do
    git clone -q "https://github.com/SDL-Hercules-390/${p%%:*}.git" "$src/${p%%:*}"
    git -C "$src/${p%%:*}" -c advice.detachedHead=false checkout -q "${p#*:}"
done
echo "$src"
```

Then the build, into `$HOME/herc-extpkgs`, and the oracle with it. The
packages read the bitness and the build type from the name of the build
directory, `<package>64.Release`:

```sh
for n in crypto decNumber SoftFloat telnet; do
    cmake -S "$src/$n" -B "$src/build/${n}64.Release" -DCMAKE_INSTALL_PREFIX="$HOME/herc-extpkgs"
    cmake --build "$src/build/${n}64.Release"
    cmake --install "$src/build/${n}64.Release"
done
EXTPKGS=$HOME/herc-extpkgs tools/oracle/hercules.sh $HOME/herc-oracle
```

On x86-64 Linux the recipe builds the four packages with Ubuntu's GCC
13.3.0 and CMake 3.28, the oracle built with them calls itself
`4.9.1.11619-SDL-g6c9007d5`, and `x370_bfp`, `x370_bfpe` and `x370_fpx`
pass against it live: the packages from these commits answer as the
shipped ones do there.

The oracle is named by that commit. Hercules' version text, which
`hercules --version` prints and the reply to HELLO carries
(`SDL Hercules 4.9.1.11619-SDL-g6c9007d5 oracle shim`), holds the
commit's abbreviated hash after `-g`; the number before it counts the
commits of the clone the build came from, so it differs between hosts (a
clone of depth 1 gives `4.9.1.0-SDL`, with no hash at all), and a build
from a tree with changes ends in `-modified` (`-dirty` with some git
versions); such a build names no commit.

## Run it

```sh
cd tools/oracle
$HOME/herc-oracle/bin/dasdinit -r dasd.3330 3330 2
$HOME/herc-oracle/bin/hetinit -d -n tape.aws
tail -f /dev/null | FERRITE_ORACLE_PORT=15370 $HOME/herc-oracle/bin/hercules -d -f oracle.cnf | cat
```

The first two commands make the images that `oracle.cnf` attaches: a
3330 of two cylinders with empty tracks, and an unlabeled AWS tape for
the 3420; the programs format or write what they use.

The log shows `HHCOR003I oracle: listening on 127.0.0.1:15370`; without
`| cat` Hercules shows no log on a terminal. It keeps the terminal until
it is ended with Ctrl-C. In another one, run the tests that ask it:

```sh
export FERRITE_ORACLE_ADDR=127.0.0.1:15370
cargo test -p ferrite-oracle -- --test-threads=1
cargo test --release -p ferrite-arch-s370 --test baremetal --test lockstep --test fuzz -- \
    against_hercules --test-threads=1 --nocapture
```

The oracle serves one client at a time, hence `--test-threads=1`. A test
whose variable is not set says so and is skipped. There are four
configurations, each with a port and a variable of its own, and they can
run side by side:

| Configuration       | Port  | Variable                   | Tests                                      |
|---------------------|------:|----------------------------|--------------------------------------------|
| `oracle.cnf`        | 15370 | `FERRITE_ORACLE_ADDR`      | the bare-metal programs, lockstep and fuzz |
| `oracle-ecpsvm.cnf` | 15371 | `FERRITE_ORACLE_VMA_ADDR`  | lockstep of the VM assist                  |
| `oracle-x370.cnf`   | 15372 | `FERRITE_ORACLE_X370_ADDR` | lockstep and fuzz beyond S/370             |
| `oracle-era.cnf`    | 15373 | `FERRITE_ORACLE_ERA_ADDR`  | lockstep of extended real addressing       |

The port is the one that `FERRITE_ORACLE_PORT` gives; those of the table
are the ones used here. `FERRITE_FUZZ_CASES` sets the number of cases of
the fuzz tests (default 3000, of which some take a share),
`FERRITE_FUZZ_SEED` their seed, decimal or hexadecimal with `0x` (default:
a fixed one). A test that fails says with which of the two it is repeated.

The tests of the disk images use Hercules' own programs, without the
oracle: `FERRITE_HERCULES_BIN=$HOME/herc-oracle/bin` tells them where they
are.

`tools/check.sh` does all this by itself when `FERRITE_HERCULES_BIN` names
the build.

`oracle.cnf` configures three devices: a 1403 printer at X'20E' for the
I/O lockstep program "printer" (`crates/arch-s370/tests/lockstep.rs`), a
3330 at X'230' and a 3420 at X'250' for the bare-metal programs
(`tests/baremetal`). The printer output goes to `tools/oracle/print.txt`,
the volumes are `tools/oracle/dasd.3330` and `tools/oracle/tape.aws`;
git ignores them. The oracle
completes I/O on its device threads; STEP with flag bit 0 waits through an
enabled wait state for the interruption (`docs/oracle-protocol.md`).

## The oracle with ECPS:VM

`oracle-ecpsvm.cnf` is the same oracle with Hercules' ECPS:VM on
(`ECPSVM YES`) and no devices, for the lockstep programs of the VM
assist only. The
oracle of the other tests stays without it: there the E6xx instructions
would be valid, and the fuzz test would differ. Run it on a port of its
own and point `FERRITE_ORACLE_VMA_ADDR` at it:

```sh
cd tools/oracle
tail -f /dev/null | FERRITE_ORACLE_PORT=15371 $HOME/herc-oracle/bin/hercules -d -f oracle-ecpsvm.cnf | cat
# in another terminal:
FERRITE_ORACLE_VMA_ADDR=127.0.0.1:15371 cargo test -p ferrite-arch-s370 --test lockstep vm_assist
```

## The oracle with 48 MiB

`oracle-era.cnf` is the same oracle with 48 MiB of main storage and the
1403 at X'20E', for the lockstep program of extended real addressing only:
page frames above 16 MiB lie in its storage and those from 48 MiB on do
not, so the program reaches storage above 16 MiB through the page-table
entries' bits 13 and 14, through a 31-bit IDAW and through the
storage-key-instruction extensions, and finds the addressing exception
beyond. Run it on a port of its own and point `FERRITE_ORACLE_ERA_ADDR` at
it:

```sh
cd tools/oracle
tail -f /dev/null | FERRITE_ORACLE_PORT=15373 $HOME/herc-oracle/bin/hercules -d -f oracle-era.cnf | cat
# in another terminal:
FERRITE_ORACLE_ERA_ADDR=127.0.0.1:15373 cargo test -p ferrite-arch-s370 --test lockstep extended_real_addressing
```

## The oracle with Hercules' S/370 instruction extension

`oracle-x370.cnf` is the same oracle with Hercules' S/370 instruction
extension on (`FACILITY ENABLE HERC_370_EXTENSION`) and no devices, for
the instructions beyond S/370 only: their lockstep programs and fuzz runs
of their own, among them one for the instructions with storage operands of
any length, one for the rest of N3, one for extended-translation facility
2, one for UPT, CFC and CUSE, one for the halfword immediates and the
long-displacement facility's instructions, one for the extended-immediate
facility's, one for the general-instructions extension's and EXECUTE
RELATIVE LONG, one for the distinct-operands facility's, one for the
load/store-on-condition facility's, one for the interlocked-access
facility's, one for COMPARE AND SWAP AND STORE, one for
extended-translation facility 3 and the parsing-enhancement facility, one
for the square-root facility, one for the floating-point instructions with
the registers of the basic floating-point extensions, one for the sign
handling, one for HFP multiply-and-add/subtract, one for the HFP
unnormalized extensions and one for the HFP extensions. The oracle of the
other tests stays without it: there those instructions are operation
exceptions, as on an S/370 without the facilities, and the tests compare
that too. Run it on a port of its own and point `FERRITE_ORACLE_X370_ADDR`
at it:

```sh
cd tools/oracle
tail -f /dev/null | FERRITE_ORACLE_PORT=15372 $HOME/herc-oracle/bin/hercules -d -f oracle-x370.cnf | cat
# in another terminal:
FERRITE_ORACLE_X370_ADDR=127.0.0.1:15372 cargo test --release -p ferrite-arch-s370 \
    --test lockstep --test fuzz -- beyond_s370_lockstep x370_ --test-threads=1 --nocapture
```

IPM and DXR, which Hercules has without the option, are compared against
the first oracle as well (the program "ipm and dxr" and a fuzz run of
their own).

## Recordings

A test can record the oracle's answers and replay them later without
Hercules ([`docs/oracle-protocol.md`](../../docs/oracle-protocol.md)
section 6), when its variable says so:

```sh
FERRITE_ORACLE_X370_ADDR=record:/tmp/rec@127.0.0.1:15372 cargo test --release \
    -p ferrite-arch-s370 --test fuzz -- x370_fuzz_against_hercules --exact
FERRITE_ORACLE_X370_ADDR=replay:/tmp/rec cargo test --release \
    -p ferrite-arch-s370 --test fuzz -- x370_fuzz_against_hercules --exact
```

A recording is written as `<test>.oracle.part` and takes its name when
the test has passed. A replay whose run asks something else than the
recorded run ends with RECORDING DOES NOT FIT: record it again.
