# The hardware template 3033-tk5

A 3033 with one S/370 CPU and 16 MiB, the hardware that MVS 3.8j TK5
update 6 runs on in its release (`conf/tk5.cnf`), without the system.
`ferrite cpc new <name> --template 3033-tk5` makes a CPC of it alone;
`ferrite cpc new <name> --from tk5 <directory>` puts TK5's volumes on
it.

- CPU identification `FD00061130330000` (CPUSERIAL 000611, CPUMODEL
  3033, Hercules' version code FD); the facilities `tcpip` (X'75'),
  `diag8` (DIAGNOSE X'008', without the host's shell),
  `hercules-370-extension` and `hercules-ipm-dxr`.
- Channel sets: every channel is in channel set 0, connected to CPU 0.
- The IOCDS A0 (`iocds/A0.iocp`): the integrated consoles 009 and 01F,
  the 3270 console 010, the readers 00C and 10C, the punches 00D and
  10D, the 3211 002 and the 1403s 00E, 00F and 30E, VTAM's displays
  0C0-0C6 and 3287 0C7, TCAM's model 4 displays 3C0-3C7, all on 3274 D
  units, the tape 480, the CTCs 610 and 611, the 3705 lines 660-66B (not
  modelled: not attached, FE0103W), the 2703's lines 670-673, 680-683
  and 688-68F (2741, Break), the 3390s 190-192, 290-293, 298, 299 and
  390-392, the 3380 380 and the 3350s 248 and 249.
- `emio.toml` gives the devices without a medium their host side: the
  console and displays on the TN3270 server (127.0.0.1:3270, LU
  `CONSOLE`, groups `VTAM` and `TCAM`), the readers on ports 3505 and
  3506, the print and punch files in `printers/` and `punchcards/`, the
  CTCs and the 2703's lines at the release's ports. The DASD devices are
  not attached until a system puts its volumes on them; the tape has no
  tape mounted.
