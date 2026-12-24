# VM/370 Community Edition V1R1.2 on Ferrite

This CPC was made by `ferrite cpc new <name> --from vm370ce
<directory>`: Ferrite's system `vm370ce` for VM/370 Community Edition
V1R1.2 on the hardware template `4381-vm370ce`, and the release's packs.
CE is not Ferrite's: it is published at
<https://www.vm370.org/VM/V1R1.2> under the terms its publisher gives
there. The system holds the names, sizes and SHA-256s of the release
files it uses and what it needs of the hardware, the template Ferrite's
own files for the CPC; the template's README follows this one.

## Making it

`ferrite cpc new VM370CE --from vm370ce --fetch` does steps 1 and 2 in one: it
downloads the release from its publisher, checks it and unpacks what it
needs. By hand:

1. Download `VM370CE.V1.R1.2.zip` from the release's page and unpack it
   with your own tools: it unpacks to `VM370CE.V1.R1.2/`. Its SHA-256,
   when the system was made, was
   `7772e914171409cc50b4e3d28d4fb3970a4d1fb347c43688092b667d35d68c5e`.
2. `ferrite cpc new VM370CE --from vm370ce path/to/VM370CE.V1.R1.2`.
   Each pack of `disks/` that the release mounts is checked by its size
   and SHA-256, all of them before anything is written, and placed as a
   read-only base in the shared media library,
   `$FERRITE_HOME/media/vm370ce-V1R1.2/`. A second CPC of the release
   (`ferrite cpc new OTHER --from vm370ce`) needs no release directory:
   it checks the bases and uses them as well.
3. `ferrite run VM370CE`. The CPC directory is
   `$FERRITE_HOME/cpcs/VM370CE/` (on Linux and macOS `$FERRITE_HOME` is
   `~/.local/share/ferrite` unless you set it).

The packs are never written: each drive writes shadow files of the
image's own in `dasd/` beside this file (`emio.toml`'s `shadow`), or
under the storage root `volumes` where one is set, as the release mounts
them read-only with shadow files. Removing them gives the packs as
released.

## Running it

- The load profile IPLs from 6A1; `ferrite run` loads at its start. CP
  comes up at `DMKCPI966I Initialization complete`.
- The operator's console: the 3215 at 009 is the integrated console of
  `ferrite run`, as the 3215-C on Hercules; the OPERATOR userid logs on
  there. A line that begins with `/` goes to it: `/enable all` (what the
  release's `hercules.rc` gives after the IPL; the displays are enabled
  without it as well), `/shutdown` to bring VM/370 down.
- The displays: TN3270 on 127.0.0.1:3270, group `VM` (80 devices):
  3277s at 0C0-0DF, 1C8-1CF, 2C8-2CF and 3C8-3CF, 3278 model 4s at
  1C0-1C7, 2C0-2C7 and 3C0-3C7, as CP's DMKRIO defines them: `c3270
  VM@localhost:3270`. The VM/370 logo appears on connect; ENTER, then
  `LOGON MAINT` with the password `CPCMS`, as the release's
  `readme-1_2.txt` gives it, which also names `CMSUSER` with the
  password `CMSUSER`.
- The typewriter terminal 00A, a 1052 (`000A 1052 NOPROMPT` in
  `vm370ce.conf`): a telnet client in line mode on the TN3270 port
  reaches it, with the terminal type `ansi@00A` or any that is not a
  3270's (`telnet localhost 3270` usually sends `ANSI` or `XTERM`). CP's
  DMKRIO has 009 and 00A as 3215s on the control unit 008, which take
  the 1052's commands. After `/enable all` CP writes `VM/370 Online`
  there.
- Unit record: the reader 00C takes text decks on port 3505, this host
  only; the punch 00D writes `punchcards/punch.txt`, the printers 00E
  and 00F `printers/print1.listing` and `printers/print2.listing`. The
  release's real punch takes class P, and a user's virtual punch spools
  class A: punch with `CP SPOOL PUNCH CLASS P` first, or the file stays
  in the spool, on Hercules as well.
- The tape units 480, 481, 580 and 581 have no tape mounted, as in the
  release.
- CPU: model 4381, serial 098052, with Hercules' version code FD;
  16 MiB. The release's `ECPSVM YES` is the four facilities of ECPS:VM
  in `cpc.toml`: `CP QUERY SASSIST` gives `SASSIST ON`, `CP QUERY
  CPASSIST` `CPASSIST ON`.

## What differs from the release on Hercules

- The channel-to-channel adapter at 500 (the release's `0500 CTCE 30882
  127.0.0.1 30880`, for XNET to a second system) is left out, as it has
  no other side here. To connect it, add it to the IOCDS (`IODEVICE
  UNIT=CTCA` on a control unit of its own, as DMKRIO's `RCTLUNIT 500
  3088`) and give it the backend `ctce` in `emio.toml`, with `lport`,
  `rhost` and `rport` as the release's ports.
- The CMS/DOS packs (6AE, 6AF) stay out, as the release leaves them
  commented out; `disks/sysres.cckd` and `disks/mcat01.cckd`, which it
  does not mount, are not taken either.
- GCCBRX (6A0), which the release writes in place, has shadow files
  like the other packs.
- The reader 00C reads from a socket: the release's reads
  `io/card.txt`, which it does not ship.
- The 3274s are B units (`cpc.toml`): CP needs them for its displays of
  `MODEL=DYNAMIC` until it takes a D unit's channel end and device end
  of Write Structured Field apart (s390guy/vm370#188).
- The displays are eight in each range of DMKRIO; the release's
  `vm370ce.conf` gives seven of them (`01C8.7`, `01C0.7` and the like).

## Known

- The release's error recording area is full as shipped: every IPL says
  `ERROR RECORDING area full; run CPEREP`, and CP records nothing new
  until MAINT clears it with CPEREP (`PRINT=NO,ACC=Y,ZERO=Y` and a
  FILEDEF of ACCDEV).
