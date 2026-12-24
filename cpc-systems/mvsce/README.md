# MVS/CE 4.1.2 on Ferrite

This CPC was made by `ferrite cpc new <name> --from mvsce <directory>`:
Ferrite's system `mvsce` for MVS/CE 4.1.2 on the hardware template
`3033-mvsce`, and the release's volumes. MVS/CE is not Ferrite's: it is
published by MVS-sysgen at
<https://github.com/MVS-sysgen/sysgen/releases/tag/v4.1.2> under the
terms its publisher gives there. The system holds the names, sizes and
SHA-256s of the release files it uses and what it needs of the hardware,
the template Ferrite's own files for the CPC; the template's README
follows this one.

## Making it

`ferrite cpc new MVSCE --from mvsce --fetch` does steps 1 and 2 in one: it
downloads the release from its publisher, checks it and unpacks what it
needs. By hand:

1. Download `MVSCE.release.v4.1.2.tar` from the release's page and
   unpack it with your own tools: it unpacks to `MVSCE/`. Its SHA-256,
   when the system was made, was
   `70e394d441f441f3ba90dd1c90fb3fa706f79e4dc484d643a7860033b549678a`.
2. `ferrite cpc new MVSCE --from mvsce path/to/MVSCE`. Each volume of
   `MVSCE/DASD/` is checked by its size and SHA-256, all of them before
   anything is written, and placed as a read-only base in the shared
   media library, `$FERRITE_HOME/media/mvsce-4.1.2/`. A second CPC of
   the release (`ferrite cpc new OTHER --from mvsce`) needs no release
   directory: it checks the bases and uses them as well.
3. `ferrite run MVSCE`. The CPC directory is
   `$FERRITE_HOME/cpcs/MVSCE/` (on Linux and macOS `$FERRITE_HOME` is
   `~/.local/share/ferrite` unless you set it).

The volumes are never written: each drive writes shadow files of the
image's own in `dasd/` beside this file (`emio.toml`'s `shadow`), or
under the storage root `volumes` where one is set. Removing them gives
the volumes as released.

## Running it

- The load profile IPLs from 150; `ferrite run` loads at its start.
  NIP asks `IEA101A SPECIFY SYSTEM PARAMETERS` at the integrated console
  (009) when no 3270 session is connected to the master console: type
  `/` there for an empty reply, which the release's automation gives on
  Hercules.
- Master console: TN3270 on 127.0.0.1:3270, LU `CONSOLE` (device 010).
- TSO: TN3270, group `TSO` (devices 400-41F): `c3270 TSO@localhost:3270`,
  then ENTER for the logon screen. Log on as `IBMUSER`, password `SYS1`
  (the release's README has the users).
- JES2's readers: text decks on port 3505 (00C), EBCDIC on 3506 (01A).
  Printers go to `printers/`, punches to `punchcards/`, the console's
  hardcopy to `printers/mvslog.txt`.
- FTPD over X'75' (`S FTPD`): port 2121, on this host only.
- `S SHUTDOWN` or `S SHUTDOWN,TYPE='SHUTFAST'` shuts the system down:
  its exec gives `CP SCRIPT SCRIPTS/SHUTDOWN.RC` by DIAGNOSE X'008',
  and Ferrite runs that script, Ferrite's own for this release, which
  ends with `quit`. TSO users still logged on lose their sessions: the
  script answers IKT010D with `FSTOP`. The script also ends the
  release's servers FTPD, HTTPD, NJE38 and UFSD, which the release's own
  does not. End what else you have started before the shutdown: while a
  job or a started task runs, JES2 does not stop, and the script gives up
  after 300 s (FE0312E) with the system half down.
- NJE38's line 602: `emio.toml` has the release's settings, which the
  release marks for you to change (the partner's node, address and
  port).

## What differs from the release on Hercules

- No connect screen of MVS/CE's: a display shows Ferrite's own until
  the system writes to it.
- `[diag8] shell` is off in `cpc.toml`. The release enables Hercules'
  `SHCMDOPT ENABLE DIAG8`, with which a guest program runs any host
  command as your user; MVP, the release's package manager, needs it
  and its `MVP/` directory in the CPC directory. Turn it on only for a
  system you trust.
- The 3390 PUB001 (190) is on a 3990, the 3390's storage control; the
  release's `cu=3880` is not Ferrite's.
- The tapes 100-103 and 310-313 and the reader at 01C have no host side
  in `emio.toml`, as the release gives them no file: the tape units are
  attached without a tape and the reader empty.

## Known

- MVS/CE's catalog (on PUB000, the 3380 at 180) sends Set Sector 238 and
  240 to the 3380, beyond its last sector, 221. A 3880 rejects such a
  Set Sector (GA26-1661-9 p. 4-16), and a data set allocation through
  mvsMF, as mbt's deploy makes, then fails. Ferrite accepts it, as
  Hercules does, so that MVS/CE runs as on Hercules; a system that
  relies on the reject does not see it here.
