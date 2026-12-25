# The hardware template 4381-vm370ce

A 4381 with one S/370 CPU and 16 MiB, the hardware that VM/370 Community
Edition V1R1.2 runs on in its release (`vm370ce.conf`), without the
system. `ferrite cpc new <name> --template 4381-vm370ce` makes a CPC of
it alone; `ferrite cpc new <name> --from vm370ce <directory>` puts
VM/370 CE's packs on it.

- CPU identification `FD09805243810000` (CPUMODEL 4381, CPUSERIAL
  098052, Hercules' version code FD); the four facilities of ECPS:VM
  (`vm-assist`, `vm-timer-assist`, `cp-assist`, `expanded-vm-assist`),
  the release's ECPSVM YES.
- Channel sets: every channel is in channel set 0, connected to CPU 0.
- The IOCDS A0 (`iocds/A0.iocp`): the operator's console 009 (3215),
  the typewriter terminal 00A (1052), the reader 00C, the punch 00D, the
  printers 00E and 00F, the 80 displays at 0C0-0DF, 1C0-1CF, 2C0-2CF
  and 3C0-3CF on 3274 B units (`21B`, as VM/370 CE's CP needs them), the
  tapes 480, 481, 580 and 581, the 3350s 6A0-6A8, 6AC, 6AD, 6B0 and 6B1
  and the 2314s 6D0-6D3.
- `emio.toml` gives the devices without a medium their host side: the
  displays on the TN3270 server (localhost:3270, group `VM`), the 1052
  to a telnet client in line mode on that port, the reader on port
  3505, the print and punch files in `printers/` and `punchcards/`. The
  DASD devices are not attached until a system puts its packs on them;
  the tapes have no tape mounted.
