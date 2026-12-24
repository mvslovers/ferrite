# MVS 3.8j TK5 update 6 on Ferrite

This CPC was made by `ferrite cpc new <name> --from tk5 <directory>`:
Ferrite's system `tk5` for MVS 3.8j TK5 update 6 on the hardware
template `3033-tk5`, and the release's volumes. TK5 is not Ferrite's: it
is published by Rob Prins at <https://www.prince-webdesign.nl/tk5> under
the terms its publisher gives there. The system holds the names, sizes
and SHA-256s of the release files it uses and what it needs of the
hardware, the template Ferrite's own files for the CPC; the template's
README follows this one.

## Making it

`ferrite cpc new <name> --from tk5 --fetch` does steps 1 and 2 in one: it
downloads the release from its publisher, checks it and unpacks what it
needs. By hand:

1. Download `mvs-tk5.zip` from the release's page and unpack it with
   your own tools: it unpacks to `mvs-tk5/`. It is the whole system
   with update 6 in it; its SHA-256, when the system was made, was
   `8c5e42f6083fb52c8c9b904a12fbc6a70398ced219134318e49157f327112968`.
   The page's separate update archive is for a system of update 5: its
   volumes are not the ones this system takes.
2. `ferrite cpc new TK5 --from tk5 path/to/mvs-tk5`. Each volume of
   `mvs-tk5/dasd/` is checked by its size and SHA-256, all of them
   before anything is written, and placed as a read-only base in the
   shared media library, `$FERRITE_HOME/media/tk5-update-6/`. A second
   CPC of the release (`ferrite cpc new OTHER --from tk5`) needs no
   release directory: it checks the bases and uses them as well.
3. `ferrite run TK5`. The CPC directory is
   `$FERRITE_HOME/cpcs/TK5/` (on Linux and macOS `$FERRITE_HOME` is
   `~/.local/share/ferrite` unless you set it).

The volumes are never written: each drive writes shadow files of the
image's own in `dasd/` beside this file (`emio.toml`'s `shadow`), or
under the storage root `volumes` where one is set. Removing them gives
the volumes as released.

## Running it

- The load profile IPLs from 390; `ferrite run` loads at its start.
  NIP asks `IEA101A SPECIFY SYSTEM PARAMETERS` at the integrated
  console (009, the release's 3215-C): type `/` there for an empty
  reply, the default start, which the release's automation gives on
  Hercules; `/r 00,cmd=02` is the minimal start (no TCAM, no NCPs, no
  MF1, JRP and SNASOL). The system is up at `MVS038J MVS 3.8j TK5
  system initialization complete`.
- The 3270 console: TN3270 on 127.0.0.1:3270, LU `CONSOLE` (010).
- TSO through VTAM: TN3270, group `VTAM` (0C0-0C6): `c3270
  VTAM@localhost:3270`. The users are in the release's TK5
  Introduction and User Manual: HERC01 and HERC02 with the password
  CUL8TR, HERC03 and HERC04 with PASS4U, IBMUSER with IBMPASS.
- TSO through TCAM: TN3270, group `TCAM` (3C0-3C7). TCAM writes 43x80
  screens, so the client must be a model 4: `c3270 -model 3279-4
  TCAM@localhost:3270`.
- JES2's readers: text decks on port 3505 (00C), EBCDIC on 3506 (10C),
  this host only. Printers go to `printers/`, punches to `punchcards/`,
  the hardcopy log (30E) to `printers/hardcopy.log`, VTAM's 3287 (0C7)
  to `printers/prt0c7.txt`.
- The 2703's lines, at the release's ports: RJE over BSC on 670-673
  (37801-37804), TSO on the TWX lines 680-683 (telnet 33351-33354) and
  the 2741s 688-68F (27411-27418).
- HTTPD and FTPD over X'75': ports 8080 and 2121, on this host only.
  Both, and UFSD, are up after the IPL without a command.
- MVSDDT's CTCs 610 and 611: the server's ports 17610 and 17611, the
  client's 18610 and 18611, as MVSDDT's manual gives them; at the IPL
  Ferrite connects to the client or waits for it (FE0217I).
- TSO's `SHUTDOWN` (HERC01) shuts the system down: its job gives
  `script scripts/shutdown` by DIAGNOSE X'008', and Ferrite runs that
  script, the release's Hercules scripts in Ferrite's syntax, which ends
  with `quit`.

## What differs from the release on Hercules

- The 3705s 660-66B are in the IOCDS but not attached, as Ferrite has
  no 3705 (FE0103W): VTAM's activation of the NCPs N07, N10, N12 and
  N14 fails (`IST609I`), and TCAM's of T07, T10, T12 and T14
  (`IED416I`).
- The 3350s 248 and 249 are on a 3880; the release's `cu=3830` is not
  Ferrite's, which attaches the 3350 to a 3880 only.
- No web console of Hercules (`HTTP PORT 8038`), and no connect screen:
  a display shows Ferrite's own until the system writes to it.
- The hardcopy log is `printers/hardcopy.log` (the release's
  `log/hardcopy.log`).

## Known

- `ferrite dasd check` finds nine tracks of `tk5002.299` (298-299's
  TK5002) with more records than a 3390 track holds (302/0, 302/1,
  304/8, 309/14, 331/1, 338/0, 341/13, 341/14, 384/1), as written on
  Hercules; they are as they were in update 5.
- The instructions beyond S/370 that the release's Hercules has by
  `facility enable HERC_370_EXTENSION` are the facilities
  `hercules-370-extension` and `hercules-ipm-dxr` of `cpc.toml`, as far
  as Ferrite has them: the power-on reset names what is still missing
  (FE0109W).
