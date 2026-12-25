# The hardware template 3033-tk4

A 3033 with one S/370 CPU and 16 MiB, the hardware that MVS 3.8j TK4-
update 08 runs on in its release (`conf/tk4-.cnf`), without the system.
`ferrite cpc new <name> --template 3033-tk4` makes a CPC of it alone;
`ferrite cpc new <name> --from tk4 <directory>` puts TK4-'s volumes on
it.

- CPU identification `0000061130330000` (CPUSERIAL 000611, CPUMODEL
  3033; the release names no CPUVERID); the facilities `mvs-assists`,
  `mvs-assists-3033x`, `hercules-ipm-dxr` and `diag8` (DIAGNOSE X'008',
  without the host's shell).
- Channel sets: every channel is in channel set 0, connected to CPU 0.
- The IOCDS A0 (`iocds/A0.iocp`): the integrated console 009, the
  readers 00C and 10C, the punches 00D and 10D, the 3211 002 and the
  1403s 00E, 00F and 30E (with UCS), VTAM's displays 0C0-0C6 and 3287
  0C7 and TCAM's displays 3C0-3C7 on 3274 D units, the tape 480, MVSDDT's
  CTCs 610 and 611, the 3705 lines 660-66B (not modelled: not attached,
  FE0103W), the 2703's lines 670-673 (BSC, Autocall), 680-683 (TWX) and
  688-68F (2741, Break), and the DASD of every type TK4- uses: 2314,
  3330, 3340, 3350, 3375, 3380 and 3390.
- `emio.toml` gives the devices without a medium their host side: the
  displays on the TN3270 server (localhost:3270, group `TCAM` for
  3C0-3C7), the reader 00C on port 3505 and 10C on the empty deck
  `jcl/dummy`, the print and punch files in `printers/` and
  `punchcards/`, the CTCs and the 2703's lines at the release's ports.
  The DASD devices are not attached until a system puts its volumes on
  them; the tape has no tape mounted.
