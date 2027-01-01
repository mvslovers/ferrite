# Messages of Ferrite

Every message of `ferrite` begins with its identifier `FEnnnnS`: `FE`, a
number of four digits, and the severity, followed by the text:

    FE0201I CPC MVSCE up; TN3270 on 127.0.0.1:3270 and [::1]:3270, devices CONSOLE 400 401

The first two digits of the number give the part of Ferrite the message
comes from, the last two the message. The severities:

| Letter | Severity | Meaning |
|---|---|---|
| T | trace | for following what the machine does |
| D | debug | for finding errors in Ferrite |
| I | information | |
| W | warning | something is not as configured; the run goes on |
| E | error | a command or an operation failed |
| F | fatal | Ferrite ends |

On a terminal, `ferrite run` shows its messages in its window; otherwise
they go to standard error, and what the integrated console prints goes to
standard output. The numbers are defined in
`crates/command/src/message.rs`, those of the control connection (07) in
`crates/control/src/number.rs`, and the Support Element's (08) in
`crates/se-server/src/number.rs`.

## 00: the command line

| Message | Text |
|---|---|
| FE0001E | An error that ends the command, or its usage; the usage of `ferrite` itself has the build's line first, as FE0004I. At a power-on reset, a base in the shared media library that is not there, as in a CPC directory copied without it: bring the library to that place too, or make the CPC with `ferrite cpc new --standalone`. At a download, `invalid peer certificate`: this host cannot check the certificate of the publisher's server. Get the archive with a browser from the page the message names, compare its SHA-256 with the one `ferrite systems` shows, unpack it, and give the directory: `ferrite cpc new <name> --from <system> <release-directory>` |
| FE0004I | The build, at the start of `ferrite run` and of `ferrite cpc`: `ferrite <version> (<commit>, <target>, rustc <version>)`, as `ferrite --version` prints it; the commit's short hash has `-dirty` after it when a source of the build differed from the commit, and is `commit unknown` without a git checkout |

## 01: the power-on reset

| Message | Text |
|---|---|
| FE0101W, FE0101E | A message of the IOCP compiler, with its own identifier (`ICPnnnI`) |
| FE0102W | A device without an S/370 path (no path with a channel number), not attached |
| FE0103W | A device of a type not modelled yet, not attached |
| FE0104W | A device without its volume or backend in `emio.toml`, not attached; a 2703 line without its terminal (a BSC line without its other end) is attached, and no call comes; a card punch or a printer (2540P, 3525, 1403, 3211, 3287) without its `punch-file`, `socket-punch` or `print-file` is attached and works, and what it punches or prints is lost; an entry with another backend is named, as is a `socket-reader` or `socket-punch` whose device is no card reader or punch, but not one of a type not modelled, which FE0103W names |
| FE0105W | A device with paths in channel sets 0 and 1: attached in set 0 only |
| FE0106W | Devices in a channel set that has no CPU (`cpus` in `cpc.toml`): attached, reachable once a CPU connects the set (CONNECT CHANNEL SET) |
| FE0107I | An installed facility (`facilities` in `cpc.toml`) that Ferrite does not do completely by its manual, by decision, or that fits certain systems only (`cp-assist`): what, in short. [Facilities](reference/facilities.md) has more of it under the facility's name |
| FE0108I | An optional facility installed because an installed one requires it or includes it (`requires` and `members` of the facility catalogue) |
| FE0109W | A facility that an installed one includes is not modelled yet: the installed one is without it, and its instructions are operation exceptions (`members` of the facility catalogue) |
| FE0110I | A DASD image with shadow files (`shadow` in `emio.toml`): the file written, a shadow file, new if the highest one is read-only, while the base and the shadows below it are only read. Several such disks are told in one line, by their device numbers; one that got a further shadow file as its highest is read-only keeps a line of its own |
| FE0111I | The device server of `[device-server]` in `cpc.toml`: its address and the drives it serves to other CPCs, or that it has none (a drive is served with a channel-switch feature of its storage control, or on a 3990; `devices` in `[device-server]` may name the only drives to serve) |
| FE0112I | A standard facility that `facilities` in `cpc.toml` removes (`-id`): the machine is modelled without it |
| FE0113I | A disk, or a tape on a 3803 or a 3480 control unit, on several channels of its channel set: its alternate addresses, one on each channel after the lowest, further channel paths to the drive. An address that comes through another control unit than the primary address's names it: "also at 940 (control unit 090)" |
| FE0114W | A device on several channels whose alternate addresses are not attached, and why: it is on more than one control unit and is the 2314 or 2319 ("no manual at hand describes the 2314's second control unit"), the 2305 ("the 2305 has no alternate control unit") or on two kinds of storage control ("of two kinds of storage control (3830 and 3880), and one drive answering as two is not modelled"), is a tape ("a tape takes further paths on one control unit alone"), or is not a disk drive; it is a disk drive with one path, the 0671 ("the 0671 has one path"), the 3310 ("the 3310 has one path, on the 4331's DASD adapter"), the 9332, 9335 and 9336 ("the 9332, 9335 and 9336 have no channel-switch feature"); it is a tape on a 2803 ("the 2803 has no two-channel switch, A22-6866-4"), on a 3411 ("no source gives the 3411 a channel switch") or on another control unit ("a tape takes further paths on a 3803 or a 3480 control unit"); or it is not a disk drive of this CPC (a drive of another CPC). It answers at its primary address only |
| FE0115W | A disk on several channels whose device number is one of its alternate addresses, on a channel other than the lowest (IOCP's ICP054I): its primary address, on the lowest channel, and that a load of the device number loads from the primary address |
| FE0116I | `ferrite run` built the slot's IOCDS before the power-on reset, and why: there was none, the one there had no header (written by beta.3 or before), or its source has changed since the last build, whose time it names |
| FE0117W | The IOCDS built, or its report, could not be written to the slot (a read-only CPC directory): the power-on reset uses the IOCDS as built, and the slot is as it was |
| FE0118E | The slot's IOCDS was edited by hand (its own checksum differs from its header's): not used; put the change into the source and build it again |
| FE0119E | The slot's IOCDS cannot be read, or is of a format newer than this Ferrite's: not used; build it again |
| FE0120I | The slot's IOCDS has no source beside it: used as it is, with the time it was built |
| FE0121W | Entries of `emio.toml` for devices that no IOCDS of the CPC has, neither a slot's source nor its IOCDS as built: passed over, their devices are not there. Most often the number is mistyped, there or in the IOCP source. A source with errors, and an IOCDS that cannot be read, are named, as they may have them. Nothing is said of an entry whose device another slot's IOCDS has. An entry of an adapter or a line (`ctca`, `ctce`, `ctci`, `ctct`, `telnet-line`, `bsc-line`, `tcpnje`) whose device the IOCDS in use has not refuses the power-on reset instead (FE0001E). Also, with a Support Element, entries for devices that the slot's source has and its IOCDS, built before, has not: build it again |
| FE0122W | A drive that `devices` of `[device-server]` in `cpc.toml` lists and that is not served to other CPCs, and why: it is not in the IOCDS of this power-on reset, or not attached; its storage control has no channel-switch feature (`features` of its `[control-unit."nnn"]`); it has one path only, as every disk with fixed blocks but the 3370; another CPC serves it; it is no disk; or the number is another address of a disk, whose device number belongs there. The other drives of the list are served |

## 02: the run

| Message | Text |
|---|---|
| FE0201I | The CPC is up, with the address its TN3270 server bound (for port 0, the port it was given), both addresses for `localhost`, and the names of its displays |
| FE0202I | A card reader takes decks from a socket |
| FE0203I | The integrated console: lines that begin with `/` go to it |
| FE0204I | The CPC was reset and not loaded (the reset profile's `load = false`, or `--no-load`): `load [profile]` loads, and with which load profile by default |
| FE0205I | 2703 lines take calls by telnet on a port (`telnet-line` in `emio.toml`): their device numbers, the address and the port |
| FE0206I | A 2703 BSC line's other end (`bsc-line` in `emio.toml`): the address and port it takes calls on, the address it calls, whether it makes its Dials' calls |
| FE0207I | A network of CTCI devices (`[network.NAME]` in `emio.toml`): its devices, the guest's and the host's address, the forwarded ports, the name server |
| FE0208W | A forwarded port of a network the host did not let Ferrite bind: the address, port and the host's error; the port is left out |
| FE0209I | Where a card punch with `socket-punch` sends its decks: to an address, or to the clients of a port |
| FE0210W | The CPU entered a disabled wait: the PSW (with more than one CPU, which) |
| FE0211I | The CPU stopped (with more than one CPU, which); at the rate control's instruction-step position (`rate step`) with "instruction step" and the PSW, and in the lines after it what the CPU did in the step: the instruction, the registers it used or changed, the interruptions ([its lines](reference/commands.md#what-an-instruction-step-shows)). Not shown for a stop that FE0236I or FE0237I tells |
| FE0212E | Something not implemented yet ended the run of a CPU |
| FE0213I | The first instruction a CPU executed of a facility that is not installed: an operation exception, and what would make it an instruction (once per facility) |
| FE0214I | A dump at a disabled wait (`[diagnostics] dump_on_disabled_wait` in `cpc.toml`): the CPU and the files |
| FE0215E | A dump at a disabled wait that could not be written: why |
| FE0216W | A CTCI or CTCT Write's block that is not valid, ended with unit check: the device and what is wrong; at most once in 10 s per device, with the count of those not shown |
| FE0217I | A CTCT address's connection: connected to its partner from `lport` (the port as the connection has it), or the first connect failed and it listens on `lport` (it connects again about every second, which is not told until it succeeds), or the partner connected there. A CTCE side's connections: listening on `lport` and connecting to the partner, connected to it, a connection from it accepted. A TCPNJE link (backend `tcpnje`): listening on `lport`, opened by this side (ACK), opened by the partner. A drive of another CPC (backend `ckd-remote`): connected to its device server, the drive's number there and its image's cylinders; on the CPC that serves it, a drive served to another CPC, and that CPC's connection ended, with "its reservation released" when it held one |
| FE0218W | A CTCT address's connection lost, and it listens on `lport` again, and connects again about every second; a connection to `lport` from another address than the partner's, closed; `lport` that cannot be listened on, tried again every 5 s. A CTCE side's connection lost, to the partner or from it; a connection whose hello gives another port than the partner's, closed; a connection without a hello, closed for a new one; `lport` that cannot be listened on. A TCPNJE link's connection lost (also given up because the partner, silent on it, opened the link anew, or because the line was reset, as by an IPL, or no program has driven it for 60 s, or because the partner has not read for 60 s while 16 MiB of its own records wait, or has taken nothing for 300 s); the partner cannot be reached (told once until it is) or refused the OPEN (NAK and its reason); the system answered a record of the partner with NAK, so that the record is lost, with the record's length (at most once in 10 s for a link; then the number of those refused since, also when the connection is lost and at the end of the run; what to look for is in [the reference](reference/devices.md#2703-bsc-line-to-nje-over-tcp-backend-tcpnje)); a connection to `lport` refused (an OPEN for other nodes, while the link has its connection, or while this side opens it); a connection without an OPEN, closed for a new one; `lport` that cannot be listened on. A CTCE or TCPNJE device, or a CTCA with `listen`, whose port cannot take a connection, as without a free file descriptor or a thread: it tries again until it can (told once until then). A drive of another CPC: the connection to its device server lost; the drive is not operational (cc 3) until it connects again; while it does not, why the server gives no connection, once until the reason changes |
| FE0219I | To a telnet client in line mode: the CPC and the 3215 or 1052 it has, as the first line of its session |
| FE0220I | The steps of the run, the instructions that all CPUs executed (an interruption between instructions and a look in the wait state count none), and their rate, at the end |
| FE0221W | A `quit` typed by a person while a system is up: the state of its CPUs; `quit` again ends the run, any other command keeps it running |
| FE0222W | Ctrl-C while a system is up: the run goes on; how to end it |
| FE0223I | A Ctrl-C while no system is up, SIGTERM, SIGHUP or SIGQUIT begins the end of the run, as `quit force`; so does a Ctrl-C while an earlier one has waited 2 s for the loop of the commands, which does not answer |
| FE0224W | A Ctrl-C or signal during the end of the run, or of the CPC process: the end goes on; the disk images it has not closed yet, by address and file |
| FE0225E | Another Ctrl-C or signal during the end: the run, or the CPC process, ends at once, with 128 and the signal's number (130 for Ctrl-C); the disk images not closed, which `ferrite dasd check` checks |
| FE0226W | The CPU entered the check-stop state (with more than one CPU, which): by the operator's `checkstop`, as no hardware fails on Ferrite. The other CPUs get a malfunction alert (X'1200'); a CPU reset (`reset normal`, `reset clear`, a load, SIGNAL PROCESSOR's resets) leaves the state |
| FE0227W | A disk's Diagnostic Control inhibited writes on its storage director: the device, the path the command came on, and the drives: every drive of the storage director, that path to every drive, or the drives of the drive's controller. Writes there end with equipment check and write inhibited until Enable Write. Told once for each change |
| FE0228I | A disk's Diagnostic Control enabled writes on its storage director again: the device and the path the command came on. Told only when an inhibit was in effect |
| FE0229I | `offload`: the disk owes an offload of its usage counts on that path; the next START I/O there meets unit check, the counts in the sense bytes |
| FE0230W | `offload` refused: the 2314 and the 3990 keep no usage counts, a `ckd-remote` drive's are another CPC's, and anything else is not a disk |
| FE0231W | After a system reset (`reset normal`, `reset clear`, a load), which keeps the usage counts: a drive whose counts on a path of this CPC owe an offload, or have a count within reach of its width (1,024 of the seeks or access moves, 16 MiB of the bytes read, 32,768 of an FBA drive's blocks), by its paths' addresses; once per drive. The next START I/O there meets unit check, which the system's error recording logs. Nothing changes for the program |
| FE0232I | `fault`: a fault set on the disk's medium, as the operator gave it: the place, the area, the kind, `times`, and a correctable fault's byte and pattern; "in place of the one there" when it replaced the fault of the same place and area |
| FE0233I | `fault <device>`: the faults set on the disk's medium, or none |
| FE0234I | `fault <device> clear`: how many faults were cleared, all or at a place |
| FE0235W | `fault` refused, with the reason: an operand the command does not take, a place outside the drive, a kind the drive cannot have there (a correctable fault on the 2314, which has no correction data; one in a home address, count or key area where no page gives the drive's correction of it, or in the 3370's ID field, which has a check byte and no correction code; a pattern longer than the drive corrects), the 3390, the 0671, the 3310 and the 933x (not modelled: no page at hand gives their sense for it), a drive of another CPC (`ckd-remote`, `fba-remote`), and anything not a disk |
| FE0236I | A CPU stopped by an address compare: the CPU (with more than one), the compare, the reference (`instruction`, `fetch`, `store`, `implicit-fetch`, `implicit-store`), the address and its kind, the PSW at the reference (for an instruction, that instruction's, the next to be executed) and, where it differs, at the stop; "every CPU stops" for `stop all`. `start` without an address starts the CPUs it stopped. Also, with their number, the stops the CPC did not keep for the console (more than 64 between two looks): their CPUs stopped all the same |
| FE0237I | A channel program's reference matched an `io` compare that stops: the compare, the reference (`io-read`, `io-write`, `ccw`, `idaw`), the device, the absolute address, and the CPU that stops, or every CPU, at the end of its current instruction |
| FE0238I | At the start of `ferrite run`: the file of the run's log, `logs/run.log` of the CPC directory, which has the messages, what the integrated console prints and what is typed, passwords too where they are shown or typed ([commands](reference/commands.md#the-log-of-a-run)). Not with `[diagnostics] run_log = false` in `cpc.toml` |
| FE0239W | The run has no log, or goes on without it, and why: the file cannot be written (the host's error), at the start or later, as on a full disk; the file system refuses it the mode 0600 (`chmod`), which keeps others from reading it; or another run writes it. Said once: the run does not log again, also when the disk has room again |
| FE0240W | A system was still up, with the state of its CPUs, when SIGTERM, SIGHUP, SIGQUIT or a Ctrl-C that the commands did not answer ended the run (FE0223I): the media are written and closed next, but the system may have to recover at its next IPL. The run's exit code is then 4, unless the run ends with an error (1), as when a medium cannot take its changes, or further signals end the run at once (FE0225E) ([commands](reference/commands.md#its-exit-code)) |
| FE0241I | The load at power-on waits for a client (`load_waits_for` in the reset profile): the load profile, the display or console, the address and the LU name to connect with, and what else ends the wait. Nothing is wrong; connect the client, or type `load`. Under `ferrite se` it is a message of the activation's job |
| FE0242I | The load at power-on no longer waits, and why: a client is connected and the load begins; or a `load` came first, a CPU was started, the system was reset, the activation's job was cancelled, or the CPC is powered off, and the load at power-on does not come any more |
| FE0243E | The load at power-on cannot wait for the device that `load_waits_for` names: it is not in the IOCDS, the power-on reset did not attach it, or no client connects to it. The CPC is reset and not loaded: correct the reset profile, or type `load` |
| FE0244W | A port that Ferrite listens on, which the message names (the TN3270 server, the device server, a card reader, 2703 lines or a BSC line): it cannot take connections, and why, as without a free file descriptor or a thread; those that are open go on, and it tries again until it can (told once until then). Or it closed a connection that had nothing yet, no display at the TN3270 server and no request at the device server, to make room for a new one: whose it was, and the address that most of the others come from (at most once in 10 s; the next one has the number of those not shown) ([connections to a port](reference/configuration.md#connections-to-a-port)) |

## 03: the operator's commands

| Message | Text |
|---|---|
| FE0300E | A command failed: why. Under `ferrite se`, a script's command that failed, with the script and the line |
| FE0301I | A CPU started, stopped or restarted, or the interrupt key |
| FE0302I | A load, with its profile; ", clear" for a clear load, ", stopped after the load" for a load and stop; with a profile that has a `script`, ", script F" when the load started it, ", without its script" when the load left it out (`noscript`, a load a script gave, a load from an address of its own) or it did not start: `load by profile default, script ipl.script`, `load by profile default, without its script`; a load through the SE API from an address of its own names its device: `load from device 181 by profile default, clear, without its script` |
| FE0303I | A system reset, normal or clear |
| FE0304I | Each CPU's state, PSW and rate control, `test` while its test indicator is on, and the steps, the instructions that all CPUs executed since the power-on reset (`status`) |
| FE0305I | The commands, or one command with its operands and examples (`help`) |
| FE0306I | Storage, storage keys or a CPU's registers (`display`); the compares' trace (`display trace`) |
| FE0307I | A CPU's status stored at absolute X'D8' to X'1FF' (`store status`) |
| FE0308I | A dump written: storage, keys and states, and the compares' trace with its entries when it has any (`dump`) |
| FE0309I | A command a program gave by DIAGNOSE X'008', before it is carried out; with more than one CPU, which |
| FE0310E | A command DIAGNOSE X'008' may not give: one that controls the machine, or a path that is not relative or leaves the CPC directory; its number the return code |
| FE0311I | A script started, a step of it, its end (`script`); a load script started, with its load profile. Under `ferrite se` its start and end only: each step is its job's progress |
| FE0312E | A script ended early: what a `wait` waited for did not come in time; or a load profile's script did not start (it cannot be read or parsed, or it gives `load` or `script`), and the load goes on without it |
| FE0313I | A host shell command (`sh`) ended: its exit status and output |
| FE0314E | `sh` is off (`[diag8] shell` in `cpc.toml`), or the shell could not be started |
| FE0315I | Storage altered (`alter storage`): per piece the address given, its absolute address and the number of bytes stored, in decimal; the SE says it for `alterStorage` |
| FE0316W | A load script ended early: a new load, a system reset, or the end of the run. Under `ferrite se`, a script ended by its job's cancel or a power off, or a load script by a system reset it gave |
| FE0317I | `compare`: a compare set, with its number, the reference, the address, the kind of address, the action and the CPU it names; one or every compare ended; or the compares set, each with its matches since it was set. The SE says the CPC process's message of a compare ended for `clearCompare` and `clearCompares` |
| FE0318I | `rate`: the rate control of a CPU, or of each, at process or instruction step |
| FE0319I | A CPU did not answer an order within 2 s: it does its part when it answers (FE0320I); until then the commands of standard input and of scripts wait, while a line typed in the window, Ctrl-C and the signals go on |
| FE0320I | A CPU answered late: its part of the order is done, and what the part did follows, a stop's FE0211I; when no CPU has a part pending any more, the commands that waited go on |
| FE0321I | For tests only: `FERRITE_TEST_HOLD` holds a CPU for the milliseconds it gives from the start of the loop of the commands |
| FE0322I | A stopped CPU's registers altered (`alter psw\|gpr\|cr\|fpr\|prefix\|timer\|ckc`): the CPU and the registers altered, each with what it holds after the alter, as the display shows it (the prefix masked, the timers without their low bits); the SE says it for `alterRegisters` |
| FE0323I | Storage keys altered (`alter key`): for each 2K block its absolute address and its key after the alter, as `display key` shows it; the SE says it for `alterKeys`, once for each block |
| FE0324I | The highest rates since the power-on reset, of the instructions of all CPUs and of the I/O operations, each over one second and with the time it was reached (`maxrates`) |

## 04: the media

| Message | Text |
|---|---|
| FE0401I | A deck placed in a card reader |
| FE0402I | A tape mounted, or unloaded by `unmount` |
| FE0403E | A deck from a socket could not be placed |
| FE0404I | A tape drive's message display, as the program's Load Display set it: the 3480's two 8-byte messages |
| FE0405I | The system unloaded a tape: a program rewound it and took it off the drive (Rewind Unload), as MVS does after a job and VM when a drive is detached from a user. The drive and the tape's file; the drive has no tape until the next `mount`. The operator's own `unmount` is FE0402I |
| FE0406I | The other end took a deck of a `socket-punch`: how many cards, and why the deck ended (no card for the pause, 1,000,000 cards, the end of the run) |

## 05: the consoles

| Message | Text |
|---|---|
| FE0501I | A read of the integrated console waits for the operator (PROCEED) |
| FE0502I | A line typed while no read waits: REQUEST pressed, the line goes to the next read. The program gets the attention when the console has been quiet for 50 ms, after 1 s at the latest ([the 3215](reference/devices.md#3215-console-printer-keyboard-unit3215)) |
| FE0503I | The audible alarm of the integrated console; the SE says it too, naming the console |
| FE0504W | A TN3270 client connected with fewer rows or columns than the IOCP's model of its display: the display takes the client's size, and a program that writes the IOCP's size gets operation check; or an `IBM-DYNAMIC` client whose size could not be learned (no query reply within 5 seconds) or used (fewer than 24x80, more than 16384 positions): the display takes the IOCP's model |
| FE0505E | Writing to a device's medium failed (the host's error): the changes stay in storage and are tried again; until a write works, a disk's commands end with equipment check, and a printer or a punch, whose file the message names, is not ready (intervention required); at the end of the run, changes that could not be written, or closing the medium failed: a compressed image may then be left with its option "opened" on. Where the text says that the file could not be synchronized with the host's disk (an FBA image), no write failed: the file has what was written, and only a failure of the host can still take it away. For a `socket-punch`: nobody takes its cards, and the punch is not ready; or a deck is not sent, and which file has it |
| FE0506I | Writing to a device's medium works again |
| FE0507W | Packing the tracks of a device's compressed image failed (the host's error): the image file has the tracks, unpacked, nothing is lost and the device works on; they are tried again, and the message comes once until packing works |
| FE0508E | The file of a device's image could not be synchronized with the host's disk at its interval (`fsync` of the device, the host's error), or, a compressed image without an interval, before its first write: the file has what was written, the host's disk may not, and the host's system may have dropped it; the device works on. Without an interval nothing is tried again, the message comes once, and the run does not close the image (FE0505E at its end): check it. With one, the next interval tries again, and the message comes once until a synchronization works; the tracks written before it are written again at once as the file then has them, but the host's system may have dropped them by then, and a later synchronization that works does not show it: check the host's disk, and the image |
| FE0509W | At the end of the run, bytes the program wrote to a device's connection (CTCT, CTCA, CTCE; TCPNJE's 2703 line, as far as its station decided to send them) were not sent to the partner within 2 s, as a partner that does not read keeps them back: they are lost. The run waits that long at most, for all devices together |
| FE0510I | A line or CANCEL typed at the integrated console while one typed before has not been read: REQUEST pressed again, and it is queued (with the number waiting, it included, and the input of a read that waits among them: one more than the count typed ahead that `console-read` and the consoles list give while a read waits); or CANCEL replaces what is held for the next read, and the message names the line it drops |
| FE0511I | The display of a TN3270 client has no extended attributes (color, highlighting, reply modes), and why: the client's terminal type, TN3270 or TN3270E, and that no query reply came in time, with the first 8 bytes of the first 4 records that came instead (in TN3270E with their header of 5 bytes) and the length of a record without its end; or the codes of a reply without Color (X'86') and Highlighting (X'87'), 16 at most; or that the type is not asked. Or, when no reply came in time, one that came too late, with the seconds since the query: it is dropped, and the display stays as it is. Or the client closed the connection after the server's query, and got no session (without a device number, if it had no display yet): it may not know the query. Where the connection ended by another error, the message gives the error. A client whose display has the attributes gets no message. Each comes once in a session, the same for one terminal type and display once in a minute, and 64 in a minute at most |
| FE0512W | The client of a display, or the telnet client of a 3215 or 1052, does not read, or reads too slowly, and 16 MiB of output wait for it: its session is ended, and the device is not ready until the next client connects. Look at the client, or at the network between |
| FE0513W | A deck sent to a `socket-reader` is not taken, no card of it: it has more than 1,000,000 cards; or its sender sent nothing for 5 minutes and did not close the connection, which it must after the last card (`nc -N`); or it was not complete 10 minutes after the reader began to read it; or the connection broke. The sender's connection is reset. At most once in 10 s for a reader; the next one has the number of those not shown |
| FE0514W | A deck of a `socket-punch` is kept: its connection broke, and it is sent again, which "may arrive twice" where all of it had been sent; or the other end takes nothing more of it, or has not closed the connection after it, for 60 seconds (once for each connection). [What a receiver has to do](reference/devices.md#cards-over-tcp-socket-punch) |

## 06: the import

`ferrite import hercules` ([commands](reference/commands.md)): each
message of a statement names its file and line and shows the statement.
What is for information (I) comes first, then the warnings (W), then
FE0601I. An import that failed ends with FE0001E, which says so, and has
written no CPC, as for a file without a device statement that Ferrite can take
over: most often it is no Hercules configuration.

| Message | Text |
|---|---|
| FE0601I | The last message: the import succeeded, with how many warnings to look at or without any, and the full path of the CPC directory; the devices in the IOCP and with their host side, the directory the configuration's relative paths are from; how many warnings there are of each number and what they tell of, and how many messages for information; the next step, with the `ferrite run` command for the CPC, which holds in any directory that has none of the same name in it |
| FE0602W | A statement or argument that is not mapped: Ferrite has nothing for it, or it is not valid |
| FE0603I | A statement or argument without effect on the machine (Hercules' panel, logging, tuning), not mapped: there is nothing to take over |
| FE0604W | A device of a type Ferrite does not model (yet, or not planned): in the IOCP and not attached (FE0103W at power-on), or a device of Hercules' own, left out |
| FE0605W | A device whose host side Ferrite does not take (yet): a drive of a device server that is not `host:port:devnum`: in the IOCP without it (FE0104W at power-on) |
| FE0606W | A value mapped otherwise than the configuration has it: more storage or CPUs than Ferrite has, another control unit (a 3390 on a 3990), a print file for a socket, a volume larger than Ferrite's model of it |
| FE0607W | A port Ferrite listens on that another device of the import takes as well, or that is not free on this host (`--port-offset <n>` or `--free-ports` moves the ports; FE0838W then tells of the moved ones) |
| FE0608W | A file the configuration names that is not there, or not of the device's type, an image larger than every model of its type, or a missing directory of a volume's shadow files: the device without it (the directory: attached, the first write needs it) |
| FE0609I | A choice of the import that the configuration does not settle: the displays' model 4 and the client it needs, the 3274 D units and how to set a B unit, the facilities of Hercules' S/370, `vm-assist` and `vm-timer-assist` for `ECPSVM YES`, and what to add for the assist of CP (`cp-assist` and `expanded-vm-assist` for VM/370, `cp-assist-vmsp` for a CP of the VM/SP line), `SHRDPORT`'s device server and its channel-switch features, a drive of another CPC's device server and the order of power-on, the binding to `localhost`, the 2703's features, no IPL device, an IPL device without a load at power-on, the scripts of DIAGNOSE X'008', no integrated console, the empty card reader for a configuration without a card reader or a tape; a volume's shadow files (`sf=`): which are read and where the writes go; a volume `ro` without `sf=`, read-only, and for a 3370 that Hercules refuses `ro` there; the CPU version code 00 for `CPUVERID FD` or none, with both values; the 1403's UCS feature; the storage control of a 3350 or a 3390 without `cu=`, where Hercules' default would be a 3830 or a 2107 |

## 07: the control connection

The connection between a Support Element and its CPC process, TCP on the
loopback The CPC's end puts its messages (0701 to 0707) into the events it
serves, to the Support Element connected or kept for the next; the Support
Element's end puts its own into its events, or into an order's refusal.
The CPC process writes its own (0714 to 0716) to its standard error, with
the CPC's messages, and gives 0716 to its Support Element too.

| Message | Text |
|---|---|
| FE0701W | A connection to the CPC closed without an answer: a wrong token, no opening within 5 seconds, or a first frame that is not the opening; or a connection that could not be accepted. It names the peer's port, never a token |
| FE0702I | A Support Element connected, from the port it names |
| FE0703W | A Support Element took the CPC over from the one connected, whose connection is ended: the reply to an order that one waits for is lost; the events go to the new one from then on |
| FE0704I | The Support Element closed its connection, or it ended, without a power-off: the CPC runs on, and keeps its events for the next one |
| FE0705W | The Support Element does not read: more than 64 MiB wait for it, so its connection is ended and the events are kept for the next one |
| FE0706E | The other end sent what is not a frame of the connection, or not one of its kind (not JSON, longer than 64 MiB, cut off, a second opening, a reply to no order out): the connection ends |
| FE0707E | An order, its reply or an event longer than the connection takes (64 MiB): the order is refused ("ask for less"), the event dropped |
| FE0708E | An order or a reply the other end cannot read, of a newer Ferrite: that order is refused |
| FE0709W | The CPC dropped events while no Support Element was connected, the oldest beyond 10,000 (never a DIAGNOSE X'008' that waits, nor a console's last PROCEED): how many |
| FE0710W | An event of the CPC that the Support Element cannot read, of a newer Ferrite: skipped, as are further ones, of which the message is said once a connection |
| FE0711E | The connection to the CPC ended while the order was out: whether it was carried out is not known. An order after the end is refused so too |
| FE0712E | The connection to the CPC ended without a power-off: the CPC may run on; the Support Element decides whether to open it again |
| FE0713E | No CPC answers: its files cannot be read, the connection is refused, or the port gives no opening within 5 seconds (a port a dead CPC left, now another program's), or closes without one (not this CPC's token) |
| FE0714I | The CPC process (`ferrite cpc`) has powered its CPC on by the reset profile and serves it: the port, `run/cpc.port`, and where the token is. Written by the process, not an event |
| FE0715I | The CPC process ends after its power-off, `run/cpc.port` and the token removed. Written by the process, not an event |
| FE0716I | SIGTERM, SIGHUP, SIGQUIT or Ctrl-C has begun the CPC process's end: the CPC is powered off as by its Support Element, writing and closing the media, then the process ends. Written by the process and given to the Support Element connected, whose connection then ends (FE0712E) |
| FE0717I | The CPC process's power-off goes on, writing and closing the media: every 10 seconds while it lasts, how long it has taken and the disk images not closed yet. Written by the process and given to the Support Element, which waits for a power-off that says so |

## 08: the Support Element

`ferrite se <cpc-directory>`, the SE of one CPC, and the SE of
`ferrite run --api`. It writes the messages of its start (0801 to 0804, and
0840 to 0845) to its standard error, under `ferrite run --api` to the run's
screen; the others go into its events and the messages of the job they
belong to. Every message of severity I, W, E or F goes into its log,
`logs/se.log`, and FE0816I there alone; the SE API's token is in none of
them but FE0840I on a terminal; a W, E or F message of the CPC, and 0807,
0808, 0809, 0812, 0817, 0818 and 0848, are hardware messages too, kept until
deleted. 0806 is the `message_id` of a failed power-on reset's problem,
0815E that of a build of an IOCDS with errors, 0824 that of a failed DASD
job's. 0811 is `ferrite run --api`'s.

| Message | Text |
|---|---|
| FE0801I | The SE API listens on the address it names, a loopback one, and a client presents the SE's token: "the SE listens on ADDRESS: a client presents its token", with " (also as NAME, ...)" after the address where cpc.toml's `[se] host_names` lists more names `Host` may give |
| FE0802W | As FE0801I (with the names of `[se] host_names` too), on an address that is not a loopback: the token crosses the network in clear, as there is no TLS yet, so a client of another host reaches the SE through `ssh -L` |
| FE0803E | The SE cannot listen where cpc.toml's `[se] listen` says (an address that does not resolve, a port in use), `[se] host_names` holds what is not a host's name without a port, or the SE cannot write `run/se.port`: it ends, and so does `ferrite run --api`, with failure |
| FE0804I | At its start the SE found its CPC's process running (`run/cpc.port` and its token) and took it over |
| FE0805I | The CPC process that a power-on reset started serves its CPC |
| FE0806E | The CPC process of a power-on reset could not start, ended, or did not serve its CPC within 120 s: the reset failed; the process's messages are in `logs/cpc.log`. Also where a CPC process that this SE does not have runs for the CPC directory, as one still in its power-on reset when the SE started: it is left as it is, and the SE, started again, takes it over |
| FE0807W | The CPC process was killed: its power-off said nothing for 60 s (FE0717I), took longer than `[se] power_off_limit` in all, or lost its connection, or the process did not end within 60 s of its power-off's reply or of that loss. Its media may not have taken their last changes, unless the reply came; the last FE0717I, if any, names the disk images not closed |
| FE0808E | The CPC process speaks a version of the control connection this SE does not know: the CPC is `incompatible`, and power off is the only operation offered. Where the process refused the SE's versions, its answer is in parentheses and names its own. Where the connection ended before that, the message says so, and the version is not known. Mostly the SE still runs in the version before an upgrade: end `ferrite se` and start it again, and it takes the CPC over |
| FE0809W | A CPC process that a power-on reset started did not take a console setting the SE keeps across the reset (the rate control's position, a compare): the CPU runs with the process's own, or without the compare, which the SE no longer keeps, and the SE says which setting and why |
| FE0810E | A command that a program on the CPC of `ferrite se` gave by DIAGNOSE X'008' failed: the CPU, the return code and why. 810: a command other than `script FILE`, which the SE does not carry out, or a script that does not start because another disruptive job runs, which the message names; 300: the script cannot be read or has no steps; 310: its path is not relative or leaves the CPC directory. Also where the CPU's answer failed. `ferrite run` carries out the operator's commands |
| FE0811I | The SE of `ferrite run --api` powered the CPC off, by the SE API's power off: the run ends as after `quit force`, its media written and closed, with failure only if one could not take its changes |
| FE0812W | At its start the SE cannot read `run/settings.toml`, its settings for the CPC: the file cannot be opened, is not TOML, or names no reset profile. The SE holds the defaults (no description, no lockout, the activation profile `default`) until a change through the SE API writes the file again |
| FE0813W | A power-on reset through the SE: the slot's source (`iocds/<slot>.iocp`) has changed since the build whose time it names. The IOCDS as built is used, not the changed source, until the slot is built again (`ferritectl iocds <cpc> build <slot>`, `buildIocds`) and the CPC has another power-on reset; `ferritectl activate` and `por` write it on standard error; `ferrite run` builds it instead (FE0116I) |
| FE0814I | The SE built the slot's IOCDS from its source: by `buildIocds`, or before a power-on reset where the slot had its source alone, or an IOCDS without a header (written by an earlier version), which it names; the latter is a Ferrite extension, as the real power-on reset needs a valid IOCDS in the slot |
| FE0815W, FE0815E | A message of the IOCP compiler in a build through the SE (`buildIocds`, or the build before a power-on reset), with its own identifier (`ICPnnnI`), as FE0101 in `ferrite run`. With an error the IOCDS is not built and the slot is as it was: FE0815E is then the `message_id` of the build's problem, and the job's result has return code 8 |
| FE0816I | In the SE's log alone: an operation through the SE API, and every request that fails (status 400 or above), a GET's too, by its method and target, the client's address, and the status answered (the job's identifier for one that started a job), or that the connection ended before a reply; a line typed at the console on the event stream (`console-input`), without the line. With the request's `Ferrite-Acting-User` and `Ferrite-Request-Id`, when it has them |
| FE0817W | The SE cannot write its log or its hardware messages into `logs/` of the CPC directory: it says so once, and keeps its log, the last 10,000 entries, and its hardware messages in memory until it ends |
| FE0818W | At its start the SE cannot read `logs/hardware-messages.json`, its hardware messages: the file cannot be read or is not JSON. It starts with none kept, and writes the file anew at the next change |
| FE0819E, FE0819W | A power-on reset: the base that a drive's image reads, named by the record of `ferrite cpc new` (`.ferrite-base.toml`), is not as placed: its stamp (`.ferrite-base-stamp.toml`, or the CPC directory's `run/base-stamps.toml`: its size and times, on Unix also its inode) is not the file's, or names another SHA-256 than the record's, or the record cannot be read. The drive is not attached; the other drives are. `ferrite cpc check <name>` hashes the bases in full and stamps them new. Also `ferrite cpc check`'s and the activation's word for a base found changed, or that could not be checked. FE0819W: a system put on its CPC with bases of its own (`--standalone`) found this base of the shared media library changed, and takes the release's file instead of a copy of it |
| FE0820W | A new media file's path on the host has 260 UTF-16 units or more with its end: Ferrite opens it, as std prefixes long paths itself, but Windows programs bound by `MAX_PATH`, Explorer, copy and archivers among them, may not. An event of the upload; a message of the job of `newDasd` and `copyDasd` |
| FE0821I | A line of what a DASD job's tool did (`newDasd`, `checkDasd`, `copyDasd`), as `ferrite dasd init`, `check` or `copy` prints it, each file named by its library's path (`shared:` before a path of the shared library); a check of a volume that a device of this SE's CPC writes says so, and ends with exit code 12 |
| FE0822W | A warning of a DASD check (`checkDasd`), as `ferrite dasd check` prints it: the job's result has exit code 4 |
| FE0823E | An error of a DASD check (`checkDasd`), as `ferrite dasd check` prints it: the job's result has exit code 8 |
| FE0824E | A DASD job's tool failed: the `message_id` of the job's problem, whose detail is the tool's message, the files named by their libraries' paths; `no-space`, with what is free, where the disk is full. An image that `newDasd` or `copyDasd` began may be left; `deleteMedium` removes it |
| FE0825I | At its start the SE removed the temporary file of an upload that never ended, as an SE stopped during an upload leaves it: a dot-file `.ferrite-upload-<pid>-<n>` beside the file uploaded, unchanged for ten minutes and locked by no upload under way, of any of the media libraries, named by the library's path |
| FE0826I | `ferrite cpc new --from` and `ferrite image new`: a file the system needs is checked, before anything is written: a release file by the size and SHA-256 `system.toml` names, or a base already placed in the shared media library by the SHA-256 it was placed with (`.ferrite-base.toml`). Also a base of a CPC's drives as placed: hashed in full by an activation, before the CPC's process or thread starts, where its stamp did not vouch for it, its stamp written new; by `ferrite cpc check`, each base, as placed or not checked as no record names it |
| FE0827I | `ferrite cpc new --from`, `ferrite image new` and the SE's `addImage`: a release file placed as a read-only base in the shared media library, or in `images/<IMAGE>/bases/` with `--standalone`, with the base's SHA-256; a plain image as a compressed copy |
| FE0828I | `ferrite cpc new --from`, `ferrite cpc check` and an activation's check of the bases: the progress of the hashing of a file larger than 256 MiB, after each 256 MiB; through the SE, the progress of the power-on reset's job ("checking the bases") |
| FE0829I | `ferrite cpc new`: the CPC directory is written from the template, with the system as its image or without one, its files checked as `ferrite run` reads them and IOCDS A0 built; with a system, the image's name, the bases' directory, and how many bases were placed now and how many were there already; the places under the storage roots of `ferrite.toml`: the image's shadow files, the print and punch files, and the dumps, made at the first |
| FE0830I | The download of a system's release (`ferrite systems fetch`, `--fetch` or a yes of `ferrite cpc new --from` and `ferrite image new`, and the SE's `fetchRelease` and `addImage` with `fetch`): the archive, its size, the host it is fetched from, the publisher and the page of its terms; then every 64 MiB how much is fetched, on a terminal at least every 10 seconds; then that the archive has the SHA-256 the system names, and the directory the system's files are unpacked to, checked, which may be removed once the bases are placed |
| FE0831E | The check of a system against a CPC's hardware: an error, which refuses the system: another architecture, too few CPUs or too little storage, a model the system does not take, a facility it needs not installed, a device of its volumes or its generation missing from the IOCDS or of another type, a volume's device with a host side already, or a control unit of another model; with the file and statement that would change it |
| FE0832W | The check of a system against a CPC's hardware: a warning, which does not refuse it: more CPUs than the system was accepted with, a facility of its release's configuration not installed, or another processor model than its template's |
| FE0833I | The check of a system against a CPC's hardware: the result, with the IOCDS slot checked and the number of errors and warnings; with an error, the system is refused and nothing is written |
| FE0834I | `ferrite image new` and the SE's `addImage`: the system put on the CPC as its image: the image's name, the CPC and its directory, the system and its release, the number of volumes and where their shadow files go (`images/<IMAGE>/dasd/`, or under the storage root `volumes`), the bases (in the shared media library, or `images/<IMAGE>/bases/` with `--standalone`) and how many were placed now and how many were there already, and the system's files at the CPC's level |
| FE0835I | `ferrite image remove` and the SE's `removeImage`: the image taken off the CPC: the entries of `emio.toml` removed and their devices, `images/<IMAGE>/` removed with the number of its shadow files and of the other files in it, and where they were when under the storage root `volumes`, the bases in the shared media library kept, or those of its own (`--standalone`) removed with it, their number and size, and the system's files at the CPC's level left; where the directory of its shadow files or its bases is a link, that what it leads to is kept; whether `emio.toml` was written again without its comments. Where `images/<IMAGE>` is a link: the directory it leads to kept with what else is in it, or, where that holds no `image.toml` of the image, the link alone removed and nothing it leads to touched |
| FE0836W | A base's stamp could not be taken or written, as where its place cannot be written, or on Windows where another process has the stamps' file open. An activation writes it to the CPC directory's `run/base-stamps.toml` alone, `ferrite cpc new` to the base directory's `.ferrite-base-stamp.toml` alone, and `ferrite cpc check` to the base directory's, else to the CPC directory's; the message names what did not take it. The process that hashed the base keeps the stamp with the SHA-256 as found, the record's or not (another one is FE0819E); the next process hashes the base in full again |
| FE0837I | `ferrite cpc check`: the result, the number of bases of the CPC's drives, as placed, not as placed (FE0819E each, and exit code 1), and not checked as no record names them |
| FE0838W | `ferrite cpc new`, and `ferrite import hercules` with `--port-offset` or `--free-ports`: ports of the new CPC that are not free. One message per CPC under `$FERRITE_HOME/cpcs/` that names some of them as well, with its directory and each port with its place (`cpc.toml [tn3270] port 3270`), and the other CPC's place where it is another key; one for the ports in use on this host now, by a bind tried at once (a CPC that is not under `$FERRITE_HOME/cpcs/`, or another program). The CPC is written all the same: `--port-offset <n>` or `--free-ports` gives a new CPC other ports. Also, after an offset, one per moved `lport` of a ctct, ctce or tcpnje whose partner is not this CPC: the partner names the port as it was as its own `rport`, which is to follow. Nothing names the ports a guest binds itself through X'75' (facility `tcpip`), nor a CPC that is stopped and elsewhere |
| FE0839I | `ferrite cpc new` or `ferrite import hercules` with `--port-offset <n>` or `--free-ports`: the offset, and each port moved, with its place, from and to; with `--free-ports`, the offset is the smallest at which none of the ports is a port of a CPC under `$FERRITE_HOME/cpcs/` or in use on this host now, which is no promise for a later start |
| FE0840I | At each start of the SE, after FE0801I or FE0802W: the file that holds the SE API's token, `se.token` in the CPC directory (on Windows `%LOCALAPPDATA%\Ferrite\tokens\<key>.se.token`), made at the first start and at a start with `--new-token`. The token itself is in it only when standard error is a terminal (`ferrite se`, or `ferrite run --api` on a terminal), and never in `logs/se.log` |
| FE0841E | The SE does not start: its token's file is not 64 hex digits and a line end, has on Unix a group or other permission bit, belongs to another user, or cannot be read or written. The message names the file and the way out: `chmod 600` for one open to others, a start with `--new-token` for a damaged one |
| FE0842W | The SE: an image of the CPC is unavailable: its directory `images/<IMAGE>/` cannot be read, as a link to storage that is not there, whose target the message names, or an entry of `images/` that is no image's directory. Said once each time the image becomes unavailable: at the SE's start, or when a client next reads the CPC or its images, names an image, resets the CPC or activates it. The power-on reset is refused until the storage is back; a CPC that runs goes on. The SE API lists the image with `unavailable`, the reason |
| FE0843E | The SE does not start: another SE runs for the CPC directory, `ferrite se` or that of `ferrite run --api`, and holds the lock on its `run/se.lock`. The running one's token and port are as they were. The lock is tried for a second, and the system releases it at the end of the process that holds it, however it ends; the file itself stays and is not to be deleted |
| FE0844I | The SE starts, but is not recorded as running: the CPC directory's file system has no locks, `run/se.lock` cannot be made or is not the user's alone, the `run/se.address` that an SE killed before left cannot be removed (the SE then runs without the lock), or this one's cannot be written, or the record cannot be written to the user's directory of them ([configuration](reference/configuration.md#where-the-files-are)), which must be the user's alone (0700) and no link, and which a user without a home directory does not have. The message says which and why; a client then does not find the SE by its CPC's name, and needs its address |
| FE0845I | `ferrite run` and `ferrite se` with a CPC's name in place of a directory: the name as given and the directory of `$FERRITE_HOME/cpcs/` taken for it, after the build's line (FE0004I). Not said where the directory itself was given |
| FE0846E | A CPC process that the SE took over at its start (FE0804I) did not end at its power-off, for the reasons and after the times of FE0807W; the SE did not start it and cannot kill it. The job of the power-off fails, or that of the power-on reset, which starts no second process beside it; the CPC is `status-check`. Its media stay in use until the process ends: power the CPC off again, or end the process (`ferrite cpc`) by the host's means. The last FE0717I, if any, names the disk images not closed |
| FE0847W | The TN3270 server, a card reader, 2703 lines or a BSC line with `bind = "localhost"` is not on `::1`, and why: another program has the port there, or the host does not give it. It is on 127.0.0.1 alone, and the CPC runs on. A client that connects to `localhost` may reach the other program: connect to `127.0.0.1`, or choose another port |
| FE0848W | The SE cannot take a client's connection, and why, as without a free file descriptor or a thread; the connections that are open go on, and it tries again until it can (told once until then) |
