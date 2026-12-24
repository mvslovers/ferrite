# MVS 3.8j TK4- update 08 on Ferrite

This CPC was made by `ferrite cpc new <name> --from tk4 <directory>`:
Ferrite's system `tk4` for MVS 3.8j TK4- update 08 on the hardware
template `3033-tk4`, and the release's volumes. TK4- is not Ferrite's:
it is published by Jürgen Winkelmann at
<https://wotho.pebble-beach.ch/tk4-/> under the terms its publisher
gives there. The system holds the names, sizes and SHA-256s of the
release files it uses and what it needs of the hardware, the template
Ferrite's own files for the CPC; the template's README follows this one.

## Making it

`ferrite cpc new <name> --from tk4 --fetch` does steps 1 and 2 in one: it
downloads the release from its publisher, checks it and unpacks what it
needs. By hand:

1. Download `tk4-_v1.00_current.zip` from the release's page. Its
   SHA-256, when the system was made, was
   `b38adc4e5f451314e48d5348d9c36070c88da2ea87eb094735feee29ff7d2257`.
   Unpack it with your own tools into a directory of its own, `tk4-/`
   as the release's manual has it: the archive has no directory of its
   own.
2. `ferrite cpc new TK4 --from tk4 path/to/tk4-`. Each volume of
   `tk4-/dasd/` is checked by its size and SHA-256, all of them before
   anything is written, and placed as a read-only base in the shared
   media library, `$FERRITE_HOME/media/tk4-update-08/`. A second CPC of
   the release (`ferrite cpc new OTHER --from tk4`) needs no release
   directory: it checks the bases and uses them as well.
3. `ferrite run TK4`. The CPC directory is
   `$FERRITE_HOME/cpcs/TK4/` (on Linux and macOS `$FERRITE_HOME` is
   `~/.local/share/ferrite` unless you set it).

The volumes are never written: each drive writes shadow files of the
image's own in `dasd/` beside this file (`emio.toml`'s `shadow`), or
under the storage root `volumes` where one is set. Removing them gives
the volumes as released.

## Running it

- The load profile IPLs from 148; `ferrite run` loads at its start.
  NIP asks `IEA101A SPECIFY SYSTEM PARAMETERS` at the integrated
  console (009, the release's 3215-C of `conf/intcons.cnf`): type `/`
  there for an empty reply, the default start with the automated
  operator, which the release's automation gives on Hercules; `/r
  00,cmd=03` stops the initialization for a manual start, as the
  release's manual says. The system is up at `MVS038J`.
- TSO through VTAM: TN3270 on 127.0.0.1:3270 (0C0-0C6): `c3270
  localhost:3270`. The users are in the release's User Manual: HERC01
  and HERC02 with the password CUL8TR, HERC03 and HERC04 with PASS4U,
  IBMUSER with IBMPASS.
- TSO through TCAM: TN3270, group `TCAM` (3C0-3C7): `c3270
  TCAM@localhost:3270`.
- JES2's readers: text decks on port 3505 (00C), this host only; 10C
  reads the empty deck `jcl/dummy`, as the release's does. Printers go
  to `printers/`, punches to `punchcards/`, the hardcopy log (30E) to
  `printers/hardcopy.log`, VTAM's 3287 (0C7) to `printers/prt0c7.txt`.
- The 2703's lines, at the release's ports: RJE over BSC on 670-673
  (37801-37804), TSO on the TWX lines 680-683 (telnet 33351-33354) and
  the 2741s 688-68F (27411-27418).
- MVSDDT's CTCs 610 and 611: the server's ports 17610 and 17611, the
  client's 18610 and 18611, as the release has them.
- TSO's `SHUTDOWN` (HERC01 or HERC02) shuts the system down: its job
  gives `script scripts/shutdown` by DIAGNOSE X'008', and Ferrite runs
  that script, the steps of the release's Hercules scripts in Ferrite's
  syntax (the automated operator's shutdown, `$PJES2`, `Z EOD`,
  `QUIESCE`, then a clear reset), which ends with `quit`.

## What differs from the release on Hercules

- The 3705s 660-66B are in the IOCDS but not attached, as Ferrite has
  no 3705 (FE0103W).
- The DASD's control units are Ferrite's, as `ferrite import hercules`
  gives them for a configuration that names none: the 3350s on a 3880
  (Hercules' default is a 3830), the 3390s on a 3990, and the 3380s 280
  and 281, with 1772 cylinders each, on a 3990, as a 3880 takes them
  only with a feature.
- The CPU's version code is 00: the release names no CPUVERID, and
  Hercules' default, FD, is Hercules' own.
- No web console of Hercules (`HTTP PORT 8038`), and not the release's
  logo (`herclogo.txt`): a display shows Ferrite's connect screen until
  the system writes to it.
- VTAM's 3287 at 0C7 prints to a file: Ferrite has no TN3270E printer
  session yet.
- The hardcopy log is `printers/hardcopy.log` (the release's
  `log/hardcopy.log`). Ferrite appends to the print and punch files,
  where Hercules empties them when it opens them.
- The release's settings of Hercules itself (`S37X`, `DYNCRYPT`,
  `FSYNC`, `GCINT`, `TIMERINT`, the `hao` automation of its scripts)
  have nothing of Ferrite's to set.
