# Bare-metal test programs

Self-checking programs that run on the bare machine. They are written in assembler with
the macros in [`../macros`](../macros) and assembled with ASMA from
[SATK](https://github.com/s390guy/SATK).

| Directory | Architecture | Assembler target |
|---|---|---|
| `s370/` | System/370 (BC and EC mode) | `s370` |

Each `<name>.asm` is assembled into the list-directed IPL directory
`ipl/<name>/` next to it: the control file `<name>.txt` and the image it names. These
directories are committed, so the tests run without SATK or Python; CI
assembles all programs again and fails when the committed images do not
match the sources.

## Running

`cargo test -p ferrite-arch-s370 --test baremetal` loads every program
by list-directed IPL (an initial CPU reset, the images, then the PSW from
location 0) and runs it until it enters a disabled wait:

| Wait code | Meaning |
|---|---|
| `X'AAAAAA'` | all tests passed |
| `X'EEnnnn'` | test `nnnn` failed |
| `X'FFFFFF'` | an unexpected interruption |

The result block at `X'3000'` holds the details; the harness explains it
when a program fails. With `FERRITE_ORACLE_ADDR` set (see
[`tools/oracle`](../../tools/oracle)), every program also runs on the
oracle, which must end with the same PSW, general registers and result
block. Programs therefore leave no clock values in registers.

The same images run on Hercules directly: `ipl ipl/<name>/<name>.txt`.

Programs in `s370/interactive/` need an operator, such as `echo` for the
3278 at X'240'. They are not run by the harness above but by their own
tests, which act as the operator (`crates/arch-s370/tests/console.rs`).

## Building

```sh
git clone https://github.com/s390guy/SATK ../SATK
git -C ../SATK checkout "$(cat tools/asm/satk-commit)"
tools/asm/build.sh          # or SATK=/path/to/SATK tools/asm/build.sh
```

Listings are written to `target/asm/<name>.lst`. Commit the sources and the
changed `ipl/` directories together.

## Licenses

The programs and macros are part of Ferrite (MIT). SATK is GPL-3.0; it is
used as an external tool only, and none of its macros or sources are used in
the programs.
