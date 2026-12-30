# The hardware template 3033-mvsce

A 3033 with two S/370 CPUs and 16 MiB, the hardware that MVS/CE 4.1.2
runs on in its release (`conf/local.cnf`), without the system. `ferrite
cpc new <name> --template 3033-mvsce` makes a CPC of it alone; `ferrite
cpc new <name> --from mvsce <directory>` puts MVS/CE's volumes on it.

- CPU identification `FD13400101480000` (CPUSERIAL 134001, CPUMODEL
  0148, Hercules' version code FD); the facilities `tcpip` (X'75'),
  `diag8` (DIAGNOSE X'008', without the host's shell),
  `hercules-370-extension` and `hercules-ipm-dxr` (the instructions
  beyond S/370 that the release has on Hercules).
- Channel sets: the channels 0 to 6 are channel set 0, connected to CPU
  0; CPU 1 has no channel set, as the release runs on Hercules. Channel
  5 has no device, as a channel set's channel numbers are consecutive
  (ICP302I), so that NJE38's line keeps its number 602.
- The IOCDS A0 (`iocds/A0.iocp`): the integrated console 009, the
  readers 00C, 01A and 01C, the punches 00D and 01D, the printers 00E,
  00F (a 3211) and 015, the master console 010 and the 32 displays
  400-41F on 3274 D units, the tapes 100-103 and 310-313, the 3350s
  150-153 and 250-253, the 3380 180 on a 3880, the 3390 190 on a 3990,
  the 2314s 220-225, and the 2703 line 602.
- `emio.toml` gives the devices without a medium their host side: the
  consoles and displays on the TN3270 server (localhost:3270), the
  readers on ports 3505 and 3506, the print and punch files in
  `printers/` and `punchcards/`, NJE38's line on port 1175. The DASD
  devices are not attached until a system puts its volumes on them; the
  tapes have no tape mounted.
