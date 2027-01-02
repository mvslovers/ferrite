# Changelog

What is new in each version of Ferrite, the latest first. Versions follow
[Semantic Versioning](https://semver.org/).

## [1.3.0] - 2027-01-02

New commands and hardware: a CPC from options on the command line, a list of
your CPCs, a load that waits for the display, the highest rates, and the 3203
printer. Your CPCs run on as they are. Five changes may need a hand: a 3203 that
an earlier version imported, an FBA image that a second CPC reads during the run,
a disk shared with a CPC whose host sleeps, a script that looks for a display
that is ready, and a file that has one of the new keys and goes back to an
earlier version.

### Added

- `devices` in `[device-server]` of `cpc.toml` names the only disks that a CPC
  serves to other CPCs, as `devices = ["154"]`. Without it every disk that can
  be served is, as before: also one that you did not mean, such as MVS/CE's
  `PUB001` at 190 on its 3990. FE0122W names a disk of the list that is not
  served, and why.
  ([The reference](docs/reference/configuration.md#device-server))
- The load at power-on can wait for a 3270 display. `load_waits_for = "010"` in
  a reset profile loads once a client is connected to the display 010, so that
  MVS finds its console and does not stop with the wait state code 007. The
  message FE0241I says where to connect, and `load` loads at once. Without the
  key nothing changes.
- `maxrates` shows the highest instruction rate and the highest I/O rate since
  the power-on reset, each over one second and with the time it was reached. It
  works in `ferrite run`, in scripts, through DIAGNOSE X'008' and with
  `ferritectl do`. A load and a system reset keep the values. The SE API has
  them as `highest_rates` of an image, and its document is 1.2.0.
- `ferrite cpc new` takes the hardware as options, for a system that you
  install yourself: `ferrite cpc new SYSGEN --model 3033 --display 0C0,8
  --disk 150=3350:WORK01 --tape 180:starter.aws --load 180`. Ferrite writes
  the configuration with its IOCP source, makes the disks as empty volumes,
  and says what to type next.
- `ferrite cpc list` says which CPCs there are: those in Ferrite's data
  directory and those in the current directory, with name, model and path.
  A CPC directory that is itself named `list` is given as `./list` to
  `ferrite cpc`.
- The 3203 printer, models 4 and 5: `UNIT=3203` for the device and for its
  control unit, with a `print-file`. `ferrite import hercules` attaches it;
  until now it was in the IOCDS and not attached (FE0604W, FE0103W). **A 3203 of
  a CPC that you imported before is attached now, and what it prints is lost**
  (FE0104W) until its entry in `emio.toml` names the file:
  `[device."00F"]` with `backend = "print-file"` and `path = "printers/prt00f.txt"`.

### Changed

- `ferrite cpc` takes a CPC by its name, as `ferrite run` and `ferrite se` do.
- The SE API and `ferritectl devices` show a display as ready only once the
  program can write to it, no longer while its client still negotiates.
  `session` tells which displays are free: **a script that takes the first
  display that is not ready has to look at `session` instead.**
- An activation through the SE API is refused with 422 when `emio.toml` has a
  mistake, as two entries for one device. Until now it was accepted, and its job
  failed.
- Ferrite 1.2.2 and earlier refuse a `cpc.toml` with `devices` in
  `[device-server]`, and a reset profile with `load_waits_for` (FE0001E). Take
  the key out before you go back to such a version.
- A TN3270 client that answers the question for its colors late gets them: the
  display has color and highlighting from then on. Until now such a display
  stayed without them for the whole session.
- FE0511I says it more plainly: "the display has no color or highlighting", and
  why. FE0504W for the same client on the same display comes once in a minute.
- A plain FBA image that a read-only device and a writing one have parts of is
  always locked against all other programs, whichever of the two comes first.
  Until now, if the read-only one came first, a second CPC could open the image
  read-only beside the run, and `ferrite dasd copy` or `check` could read it,
  while it was being written. They are refused now as "in use by another
  process", as with every image that a run writes. **If a second CPC reads your
  image this way**, serve the 3370 to it by `[device-server]`, or give it a copy
  of the image. CPCs that only read an image share it as before.
- The ports of the TN3270 server, the device server, `tcpnje`, `ctce` and `ctca`
  with `listen` have places for a number of connections that have nothing yet,
  such as a TN3270 client without a display. One more closes the one that has been
  silent the longest, and a message names it. A session in use is never closed
  for this.
  ([The numbers](docs/reference/configuration.md#connections-to-a-port))
- A terminal at the session menu whose computer sleeps, or whose network is
  down, for more than two minutes is disconnected. One that has a display is
  not.
- A disk of `[device-server]` takes 16 other CPCs at a time.
- A CPC that uses a disk of another CPC **loses its reservation** when its
  host sleeps, or its network is down, for more than two minutes. Before, the
  disk stayed reserved until that host came back. A shorter interruption loses
  it too if an I/O instruction gets no answer within 5 seconds. The CPC connects
  again by itself, **and its programs are not told that the reservation is
  gone**, while the other CPC can write. FE0218W tells the operator that the
  connection was lost.
- While a CPC has a disk of another CPC reserved, it waits up to 5 seconds for
  an answer, so that a short interruption does not cost the reservation. Its
  CPU stands meanwhile. Without a reservation it waits one second, as before.
- A `tcpnje` link whose partner takes nothing of a write for 5 minutes is
  given up (FE0218W). Before, it stood until the partner read again or the
  line was reset. A partner that reads slowly keeps the link.
- FE0244W, and FE0848W for the Support Element, say when a port cannot take a
  connection, as when the host gives Ferrite no file descriptor or no thread.
- `ferrite run`, `ferrite cpc` and `ferrite se` raise their limit of open files
  to 10,240, or to the most that the host allows. macOS starts a program with
  256.
- A drive of another CPC that cannot connect says why, when it connects
  again too.

### Fixed

- Read Multiple Count, Key and Data on a track with no record after R0, or
  after the last record of a track, ends without an error and transfers
  nothing. On a track with no record after R0 it ended with no record found,
  so that the copy of a standalone DDR stopped at the first empty track;
  after the last record it could read the track again from its first record.
- A multitrack read or search on a CE cylinder goes on to the next head. It
  ended with file protected at the second head, so that the drive test of
  ICKDSF's `ANALYZE` failed on a 3350.
- A `ctce` device keeps its port when it cannot take a connection for a
  moment, as when Ferrite has no free file descriptor. Connections of the
  partner that waited then were reset, and the port could be closed for five
  seconds and more.
- CP of VM/370 can load a form into a 3211 or a 3203 (`LOADBUF 00E FCB FCB1`).
  It ended with `BUFFER LOAD FCB1 FAILED`, as the printers rejected the
  commands Diagnostic Gate and Check Read, with which CP first asks for the
  line.
- The 3211 takes a load of its character set buffer with exactly the 432
  characters of the train, or any number up to 512, without incorrect
  length. Until now only 512 passed without the flag that suppresses it.
- On a line with `backend = "tcpnje"` the program gets the records that the
  partner sent before it closed the connection, and then learns of the loss, as
  on Hercules. Up to 16 records that it had not read yet were lost.
- FE0217I no longer tells that a TCPNJE link listens while the link has its
  connection. It came again when the program of an idle link went on.
- The last input of a TN3270 client that goes while 16 of its records wait for
  the CPC reaches the program, as those before it do.
- In a TN3270 client's query reply a structured field with the length 0 reaches
  to the end of the record, as the manual says. It and the rest were not
  understood. A record that holds no query reply is no longer taken for one.
- On Windows a Support Element ends, and a CPC too, when the other of the two
  hangs and does not close their connection. Each waited for the other.
- On Windows several FBA devices can have one plain image, each with its part
  by `origin` and `blocks`, also when they write it. The power-on reset ended
  with FE0001E and error 33.
- A disk of another CPC no longer stays reserved after that CPC did not answer
  for a second, as when its host was busy or the network was interrupted. The CPC
  that uses the disk connected again and left its old connection open. If it
  had the disk reserved, both CPCs found it busy until the one with the old
  connection was ended. This is so for `ckd-remote` and `fba-remote`, in 1.2.2
  and earlier too; the CPC that uses the disk needs the new version.
- A load or a system reset while the CPC waits for a disk of another CPC no
  longer confuses what comes after it. The answer to the command that the reset
  ended was taken for the next command's, and so on: a read could end well with
  the data of the one before.
- A `ctca` over TCP finds out within two minutes that the other side's host is
  gone. The side with `listen` then takes its next connection, which it did
  not while it waited for the one before.
- A `ctce` device sends what the program writes while it makes a new
  connection to a partner that has just come. Such a block could be lost
  though the Write had ended well. Up to 1 MiB waits so; above that, as when
  the partner can connect to Ferrite and Ferrite never to it, Ferrite ends the
  partner's connection and says so with FE0218W.
- Blocks that a program writes back to back to a connected `ctce` device all
  arrive. If the partner's Read and a Write crossed on the network, the next
  Write could replace the block before the other program had it, though the
  first Write had ended well. It concerns two Ferrites, and a Ferrite that
  reads from a Hercules. Between two Ferrites a block can still come twice, or
  rarely be lost, while both sides still connect: use `ctca` there ([the
  reference](docs/reference/devices.md)).
- `ferrite run --api` no longer ends now and then with FE0300E and exit code 1
  after the Support Element's power-off.
- A deck for a `socket-reader` whose end comes just as its 10 minutes run out
  is taken.
- On Windows an idle connection of a TN3270 client, a console by telnet or a
  `tcpnje` link no longer risks the loss of bytes that come just as Ferrite
  looks whether it has ended the connection itself. No such loss was seen; the
  documentation of Windows warns of it.
- On Windows Ferrite ends a connection whose other end takes nothing of what
  it writes, as elsewhere: a `tcpnje` link after a reset of the line or without
  a program that drives it, and the session of a TN3270 client or of a console
  by telnet that does not read. The write went on waiting until the other end
  read again or went, and the link or the display stayed taken.
- FE0218W says that the connection of a `tcpnje` link timed out when the
  partner's host is gone, and no longer that the partner closed it.

## [1.2.2] - 2027-01-02

A repair for VM. It concerns you if your CPC has the facility `cp-assist` under
a CP that is not VM/370's, or if you import a VM/370 from Hercules.

### Changed

- `ferrite import hercules` with `ECPSVM YES` installs `vm-assist` and
  `vm-timer-assist` only. The assist for CP depends on the CP, which the
  configuration does not tell, and the wrong one can damage storage. **For a
  VM/370 imported from now on, add `"cp-assist"` and `"expanded-vm-assist"`**
  to `facilities` in its `cpc.toml`, or CP does this work itself and is a
  little slower. For a CP of the VM/SP line it is `"cp-assist-vmsp"`. FE0609I
  names both. A CPC that you have already stays as it is, and so do the ones
  made with `--from vm370ce` or the template `4381-vm370ce`, which have the
  assist of VM/370.
- FE0107I says at each start that `cp-assist` is for the CP of VM/370 only.
- The User's Guide and the known limits say why a print file can look empty
  in Notepad on Windows while Ferrite runs, and what to do.

### Fixed

- `cp-assist` could store into the storage of a V=R guest under a CP of the
  VM/SP line, for which it is not made: two of its instructions, which those
  CPs also use in places that VM/370 does not have, stored a return address
  there from a register that points to no save area. They leave such places
  to CP now. Its work on the shadow tables of a guest with virtual storage
  is left to CP too where the lengths in CP's control block are not those of
  VM/370: it could fill storage after such a table or keep old entries in
  it. This makes the damage unlikely, not impossible, as the facility still
  does not fit these CPs. **If your CPC has
  `cp-assist` under a CP of the VM/SP line**, as an import with `ECPSVM YES`
  made it until now, put `"cp-assist-vmsp"` in place of `"cp-assist"` and
  `"expanded-vm-assist"` in its `cpc.toml`, then start the CPC and load the
  system anew.

## [1.2.1] - 2026-12-31

Faults and documents. Two changes may need a hand: two entries of `emio.toml` for
one device, and a CPC of MVS/CE that you have already.

### Changed

- Two entries of `emio.toml` for one device, as `[device."E"]` and
  `[device."00E"]`, or `[device."0c7"]` and `[device."0C7"]`, are an error
  that names both. Before, one of the two was taken and the other passed over
  without a word. **A CPC with two such entries started until now and does
  not any more:** remove the one that was passed over, the one with more
  leading zeros (`00E`), or else the one with capital letters (`0C7`).
  `ferrite cpc check` and the `ferrite image` commands refuse such a file
  too, and the Support Element does not take it from a client.
- `ferritectl do <cpc> alter storage` with `--plain` gives the count of bytes
  in decimal, as without it. It was hexadecimal, so that 16 bytes were `10`.
  A script that reads the count has to be changed if it alters 10 bytes or
  more at once.
- A deck sent to a `socket-reader` has to be complete 10 minutes after the
  reader began to read it, beside the 5 minutes that its sender may send
  nothing. The time that a deck waits for its turn or for room in the hopper
  does not count. FE0513W tells of a deck that is not taken for this.
  ([Card readers in the reference](docs/reference/devices.md#card-readers))
- `ferrite` and `ferritectl` without a command, and with `--help`, say their
  version first, in the line of `--version`.
- `ferrite import --help` says what each operand and option is for, with an
  example. A line that is wrong is answered with what is wrong, not with the
  usage alone; `ferrite cpc new` does so too for a `--port-offset` without its
  value.
- The last message of `ferrite import hercules`, FE0601I, gives the full path
  of the CPC directory, and a `ferrite run` command that holds in any
  directory that has none of the same name in it. Both were as typed, such as
  `mvs`.
- `ferrite import hercules` refuses a file that has no device statement which
  Ferrite can take over, with exit code 1, and writes no CPC. A text file made
  a CPC with a card reader alone before, and the import "succeeded".
- The User's Guide tells more of the import from Hercules: all options, where
  the CPC goes, an example for Windows, and why a system whose console is a
  3270 display needs a client at it before the load.

### Fixed

- A CPC made with `--from mvsce` or the template `3033-mvsce` has the
  facilities `hercules-370-extension` and `hercules-ipm-dxr`, as MVS/CE's
  release has on Hercules. Without them IMON/370, a package of MVS/CE's
  package manager, ended with FE0213I at its option R, the CPU's speed.
  **A CPC that you have already** needs both names in its `cpc.toml`,
  `facilities = ["tcpip", "diag8", "hercules-370-extension",
  "hercules-ipm-dxr"]`, and a new start of the CPC.
- `ferrite import Hercules` is taken, as `hercules` in any case.
- On Windows, the `ferrite run` command that ends an import is written so that
  PowerShell takes a path with a comma, `$`, a backtick or `%NAME%` in it.
- `connect` of a `socket-punch` takes the name of an interface in an IPv6
  address in brackets, `[fe80::1%eth0]:3505`. The CPC started with it, and
  the punch never found the address.
- The messages of a `socket-punch` with `connect` write an IPv6 address in
  brackets, also where `emio.toml` has none. So FE0209I shows that
  `fe80::1:2` is port 2 of `fe80::1`.
- A `socket-reader` or `socket-punch` entry of a device whose type Ferrite
  does not model is told of once, by FE0103W, and no longer by FE0104W too.
- FE0808E, for a CPC process of another version than its Support Element,
  no longer says that the process speaks version 0 of the control
  connection. It gives the process's answer, which names both versions, and
  the API's `cpc_protocol` is left out, as the SE does not know it. Where
  the connection ended before an answer, it says that.
- The Support Element's answer 426, to a request for the events or a display
  that asks for no WebSocket, has `Connection: Upgrade` beside `Upgrade`, as
  RFC 9110 asks for.
- A port that cannot accept a connection, as when the host has no file
  descriptor left, waits a quarter of a second before it tries again: that
  of the 3270 displays, the device server, the 2703 lines, the CTCE links
  and the Support Element.

## [1.2.0] - 2026-12-29

### Added

- Short forms of the operator's commands that are typed most, at the prompt
  of `ferrite run`, in scripts, with `ferritectl do` and through DIAGNOSE
  X'008', where those of the refused commands are refused too: `da`,
  `dr` and `dv` display absolute, real and virtual storage, `aa`, `ar` and
  `av` alter it; `d`, `a`, `c`, `s` and `h` are `display`, `alter`,
  `compare`, `start` and `help`; `dk`, `dp`, `dg`, `dc` and `df` display the
  storage keys, the PSW and the general, control and floating-point
  registers. ([Short forms in the
  reference](docs/reference/commands.md#short-forms))
- `display storage` and `display key` take the length after a point,
  `dr 412ac.20`, as well as after a blank.
- `ferrite run` writes a log, `logs/run.log` in the CPC directory: its
  messages, what the integrated console prints and what is typed, each line
  with its time, as the run goes on. `tail -F`, PowerShell's `Get-Content
  -Wait` or Notepad can read it meanwhile. At 8 MiB `run.log` becomes
  `run.log.1`, replacing the one before.
  **A CPC that you have already** writes this log too, from its next start
  on. Passwords are in it where the system shows them on its console or
  where they are typed there: look through it before you give it to
  somebody. On Linux and macOS only its owner can read it. To switch it off,
  write `run_log = false` under `[diagnostics]` in `cpc.toml`. If you keep
  the CPC directory in git: with this log Ferrite makes a `logs/.gitignore`,
  so that nothing in `logs/` gets into the repository. ([The log in the
  reference](docs/reference/commands.md#the-log-of-a-run))
- FE0405I tells when the system unloads a tape, with the drive and the file,
  as when VM/370 detaches a drive from a user or MVS is done with a volume.
  Until now only `unmount` was confirmed. The tape has to be mounted again
  before the drive can read it.
- `help COMMAND` shows one command: its syntax, each operand, its short
  forms and examples to copy, as `help compare` or `help dr`.
  `ferritectl do help` shows the same without an SE.
- An instruction step (`rate step`, then `start`) shows what the CPU did:
  FE0211I has, below the PSW, the instruction with its address, its bytes,
  its name and its operands, the general, control and floating-point
  registers that it used or changed, with the old and the new value, and the
  interruptions that the CPU took. `ferritectl` shows the same after
  `do ... start` and in `status`, and the SE API as `step` of a CPU, in
  version 1.1.0 of its document. ([The lines in the
  reference](docs/reference/commands.md#what-an-instruction-step-shows))
- `alter key ADDR KEY ...`, short `ak`, sets storage keys while every CPU is
  stopped, as `display key` shows them: `ak 20000 F8` gives the 2K block at
  20000 the key F with fetch protection. A KEY has two hex digits, the
  reference and change bits among them; more of them go to the blocks after
  it. `ferritectl do` has it too, and the SE API as `alterKeys`. ([The
  commands in the reference](docs/reference/commands.md#operator-commands-of-ferrite-run))
- `facilities = ["-dual-address-space"]` in `cpc.toml` makes a CPC without
  dual address space, which was an option of the 3033 and the 3031. With
  `model` 3081, 3083, 3084, 3090 or 4381 it cannot be removed. Without the
  entry nothing changes. ([The facility in the
  reference](docs/reference/facilities.md#dual-address-space))
- FE0121W, when a CPC starts, names the entries of `emio.toml` whose device
  no IOCDS of the CPC has, as after a mistyped number. They were passed over
  without a word.
- FE0104W, when a CPC starts, names each card punch and printer that has no
  file in `emio.toml` (or a punch no `socket-punch`): what it punches or
  prints is lost, as before. It also names a `socket-reader` or
  `socket-punch` entry of a device that is no card reader or punch.
- A card punch can send its cards over TCP, as a card reader takes them:
  `backend = "socket-punch"` with `connect`, the address of a program or of a
  second CPC's `socket-reader`, or with `port`, to which a client connects.
  Each connection carries one deck, which ends when no card was punched for 10
  seconds (`pause`). While nobody takes the cards the punch is not ready, and
  a deck whose connection breaks is sent again. What cannot be sent is in a
  file in the CPC directory at the end of the run. `ferrite import hercules`
  maps `sockdev` of a punch to it. New messages: FE0209I, FE0406I, FE0514W.
  ([Cards over TCP in the
  reference](docs/reference/devices.md#cards-over-tcp-socket-punch))
  ([#131](https://github.com/mvslovers/ferrite/issues/131))
- The User's Guide has a section for each kind of device, from its
  statements in the IOCP source to its use: disks, tapes, card readers, card
  punches and printers. New are also the I/O configuration explained from
  the beginning, beside the same devices in Hercules and in VM; two paths to
  a disk; a second CPC and what connects it to the first; the building of
  VM/370's nucleus and its use with a 3274 D unit; a debugging session with
  VM/370; and, for Windows, a CPC in a directory of your choice. A chapter
  on the facilities of the CPU says which there are, how to see and change
  what a CPC has, and what the known systems need.

### Changed

- If you use `ferrite se`: end it, update Ferrite, and start it again before
  you start a CPC. The control connection between the Support Element and its
  CPC has a new version: a Support Element of 1.0.0 or 1.1.0 that still runs
  reports a CPC of 1.2.0 as `incompatible`. One of 1.2.0 can still control a
  CPC that 1.1.0 started, but not alter its keys. ([The versions in the
  reference](docs/reference/commands.md#ferrite-se-namecpc-directory))
- `ferrite run` ends with exit code 4, no longer 0, when SIGTERM, SIGHUP,
  SIGQUIT or a Ctrl-C that the commands did not answer ends it while a
  system is still up, and says so with FE0240W. The disk images are written
  and closed as before, but the system may have to recover at its next IPL.
  A script, a service manager or a container can tell this end from the
  others now. **If yours expects 0 there**, let it
  accept 4 as well, or shut the system down first; for `systemd`, that is
  `SuccessExitStatus=4`. `quit` and `quit force` still end with 0. ([The
  exit codes in the reference](docs/reference/commands.md#its-exit-code))
- `ferrite import hercules` ends with a message that says whether the import
  succeeded, how many warnings there are to look at and what they tell of,
  and what to do next, with the `ferrite run` command for the new CPC. The
  messages that are for information only come first, and the warnings right
  above the end. A failure says that no CPC was written. The exit codes are
  the same. ([The import in the
  reference](docs/reference/commands.md#ferrite-import-hercules-configuration-directory))
- Ferrite limits what waits for the system or for a client over the network
  ([the reference](docs/reference/devices.md)):
  - A deck sent to a `socket-reader` has 1,000,000 cards at most, and the next
    one waits with its sender while so many are in the hopper. **The sender
    has to close the connection after the last card**, as `nc -N` does: one
    that sends nothing for 5 minutes and stays connected loses its deck. The
    new message FE0513W tells of a deck that is not taken, also of one whose
    connection broke, which was dropped without a word before. Ferrite resets
    the connection of a deck that it refuses, so that the sender gets an
    error.
  - A `socket-reader` has 64 connections at most, and the next ones wait. A
    connection has its turn when its first byte is there, so that one that
    sends nothing keeps nobody waiting; it is closed after 5 minutes.
  - A TN3270 client, or the telnet client of a 3215 or 1052, that does not
    read, or reads too slowly, loses its session once 16 MiB of output wait for
    it, and its device is not ready until the next client connects. The new
    message FE0512W names the client.
  - On a line with `backend = "tcpnje"` up to 16 records of the partner wait
    for the system; a partner that sends faster has to wait, and no record is
    lost by that. A reset of the line, and 60 seconds without a program on it,
    close the connection also while the partner does not read.
- `help` alone is a shorter list, about a line for each command. The
  operands are in `help COMMAND`.
- FE0211I has more than one line after an instruction step. A program that
  reads Ferrite's output finds the PSW in the first, as before.
- A CPC named `help` is reached by `ferritectl do` only with `--se` and
  without its name: `do help stop` shows the help of `stop`. A CPC whose name
  is a short form, such as `c`, is reached as before, if the command after it
  is written in full. ([The rules in the
  reference](docs/reference/commands.md#ferritectl-do-cpc-command---showseconds))

### Fixed

- A step whose instruction is the operator command of DIAGNOSE X'008' ends
  with it. The CPU executed one more instruction before it stopped.
- A step in a disabled wait is told by FE0211I each time, as any other is.
- A restart at instruction step is one step for whoever asks: a `status`, or
  the Support Element's answer to the restart, could show the CPU operating
  at the new PSW, just before it executed the step's instruction.
- A CPU that another one starts with SIGNAL PROCESSOR no longer hangs where
  its first instruction is the operator command of DIAGNOSE X'008'.
- `alter storage` gives the number of bytes in decimal: 16 bytes were
  "10 bytes altered".
- After a load that failed, `status` no longer names who had stopped a CPU
  before it: the load has reset that CPU.
- A list-directed load (`ldipl`) checks the PSW at location 0, as a load from
  a device does. If it is not valid, the load fails, and the CPU stays in the
  load state.
- A TN3270 client that closes its connection while 16 of its records wait for
  the system leaves its display within a second, unless it sent more than
  one record beyond these before. The display stayed in use until the system
  took them
  ([#92](https://github.com/mvslovers/ferrite/issues/92)).
- On a line with `backend = "tcpnje"`, FE0218W no longer tells of a record
  refused with NAK where the system had read none, as after a Read that timed
  out, and it no longer misses one where the system writes several times in a
  row. Of many refused records it tells the first, and every 10 seconds the
  number of the others
  ([#86](https://github.com/mvslovers/ferrite/issues/86)).
- Program-event recording: COMPARE AND SWAP, COMPARE DOUBLE AND SWAP, and
  the later instructions that update a word in storage as one, such as ADD
  IMMEDIATE to storage and LOAD AND ADD, have a storage-alteration event for
  every byte of their operand, not only for the first one.

## [1.1.0] - 2026-12-27

### Added

- A 3270 display has the extended attributes of its TN3270 client: a
  program that asks the display what it can do is told of color,
  highlighting, the reply modes and the character sets, where it was told
  of a plain 3278 before. Programs that ask, as IMON/370 on TK5, show
  their colors. Set Reply Mode takes effect in Read Buffer and Read
  Modified.
- A program can load symbol sets into a 3270 display (Load Programmed
  Symbols), if its TN3270 client takes them, as x3270 does not. Symbol sets
  of one color and of three color planes; what the client can take is what
  the program is told. ([The display in the
  reference](docs/reference/devices.md#3278-display-on-a-local-3274-unit3277-3278-3279))
- FE0511I names a TN3270 client whose display has no extended attributes,
  and says why: what the client sent in place of its query reply, what the
  reply names, or how late it came. It also names a client that closes the
  connection when it is asked.

### Changed

- The TN3270 server, card readers that take decks from a socket, and the
  telnet and BSC lines of a 2703 listen on `localhost` by default: on
  127.0.0.1 and, new, on the IPv6 address `::1`, so that a client that is
  given `localhost` reaches them whichever of the two it tries. No other
  host reaches either. A host without `::1` has 127.0.0.1 alone, as before,
  and where another program has the port on `::1`, FE0847W says so and the
  CPC runs on. The templates and `ferrite import hercules` write
  `bind = "localhost"`.
  **A CPC that you have already** keeps its `bind = "127.0.0.1"`, and so
  that address alone: change it to `bind = "localhost"` under `[tn3270]` in
  `cpc.toml`, and at each device in `emio.toml` that has it, and start the
  CPC again. A device without a `bind`, as the card readers of the
  templates, needs no change.
- A 3270 client of the terminal types `IBM-3278-n` and `IBM-3279-n`, with
  or without `-E`, is asked for its query reply when it connects, as an
  `IBM-DYNAMIC` one was before. One that does not answer gets its display
  after 2 seconds, without extended attributes; an `IBM-DYNAMIC` client
  after 5, as before.
- A 3270 display takes attribute orders (SA, SFE, MF) with a type it does
  not know, where a 3274 has an operation check. The client gets them as
  they are, and no read gives them; so it is with the values that a display
  with extended attributes does not know. MVS/CE's ISPF needs it: option
  `M.WW` failed with IKT00405I. A 3287 takes such types too, and prints what
  follows.
- A system reset or a load returns a 3270 display in its alternate size to
  24 by 80, with an empty screen: the last messages of the old system go
  then, not at the next system's first write.
- An FBA disk's file is synchronized with the host's disk when the run ends,
  and a compressed one (CFBA) also before its first write, whatever other
  disks the CPC has. Before, it was also synchronized whenever a CPU waited
  after a channel program, unless a CKD disk of the CPC was compressed or had
  an `fsync` other than `"never"`. No document promised that, but a failure of
  the host can now take more of such a run's writes. A failure of Ferrite
  alone still loses none
  ([#56](https://github.com/mvslovers/ferrite/issues/56)).

### Fixed

- A line typed at the integrated console, or at a 3215 or 1052 over telnet,
  while VM/370 writes to it no longer waits for the next line to be typed,
  and of two lines typed one right after the other the first is no longer
  lost. REQUEST for a line typed ahead of a read is now pressed when the
  console has been quiet for 50 ms, after 1 s at the latest. Before, its
  attention could come right after an operation, where CP clears it. That
  can still happen in output that goes on for more than 1 s without such a
  pause. Many lines pasted at once are read at some 20 a second at most by
  a program that reads one for each attention, and those beyond the 16 that
  can wait are refused sooner than before. ([The 3215 in the
  reference](docs/reference/devices.md#3215-console-printer-keyboard-unit3215))
- A system reset or a load of a CPC with several CPUs resets them all at one
  point. Before, a CPU that was not yet reset could start one that was, by
  SIGNAL PROCESSOR, and that one ran after the reset, or beside the system
  being loaded. A load that is refused for what its profile names, as a
  device that is not in the IOCDS or a file that goes beyond storage, now
  changes nothing. Before, it reset the CPUs other than CPU 0, and a clear load
  cleared the storage as well.
- A load no longer says that CPU 0 stopped (FE0211I) before it loads, as a
  clear or a list-directed one did.
- On macOS an operator's command, an I/O interruption or a SIGNAL PROCESSOR
  order could reach a waiting or stopped CPU up to 250 ms late, now and
  then, soon after the start of a CPC.
- A TN3270 client that goes, or stops answering, while its session is
  negotiated no longer keeps its display in use. Whatever way a session
  ends, its display, or the console of a line-mode client, is free again,
  also on macOS, where more calls fail on a connection that the client has
  reset. The negotiation takes 30 seconds at most, and the query for the
  size of an `IBM-DYNAMIC` client 5, also if the client sends single bytes
  all the time.
- A key that a TN3270 client sends in part before it has its display, and
  the rest after, does not reach the display.
- A script that starts s3270 with the host in its command
  (`s3270 -oversize 100x40 HOST:3270`) no longer waits for ever where the
  client is an `IBM-DYNAMIC` one and the first screen has no input field.
- Erase All Unprotected and Erase Unprotected to Address take a time that
  grows with the size of the display, not with its square. A program that
  sent thousands of them to a large display held it for minutes.
- Telnet lines of a 2703 may be on one port with `bind = "localhost"` and
  with `bind = "127.0.0.1"` or `bind = "::1"`: they are one group, on both
  addresses. Before, a CPC with both did not start where the host's name
  service gave that same address for `localhost`.
- Messages that name an address and a port, as FE0202I, write an IPv6
  address in brackets: `[::1]:3505`.
- `ferrite import hercules` tells (FE0607W) of two listeners on one port
  where one of them is on `::`, or both on one IPv6 address written in two
  ways, and no longer of one on `0.0.0.0` beside one on an IPv6 address.
  It also tells of two on one IPv4 address, one of them written as the IPv6
  address `::ffff:127.0.0.1`: the CPC does not start with both. Where a port
  is not free on the host, it names each listener once, all the telnet lines
  of a group as one, and on a host without `::1` it no longer names telnet
  lines on `::1` that are in a group with one on `localhost`.
- INSERT CHARACTERS UNDER MASK with a mask of zero, which leaves its
  register as it is, is no general-register-alteration event of
  program-event recording (PER). It was reported as one.
- A line of a printer (1403, 3211, 3287) or a card of a punch that the host
  cannot write to its file, as on a full file system, is no longer lost
  without a word. The output is kept, the operator is told (FE0505E), and
  the device is not ready: the system sees intervention required, as with a
  printer that has run out of paper, and goes on when the file can be
  written again. What is still not written when the run ends is lost, and
  FE0505E says so. ([Output that cannot be
  written](docs/reference/devices.md#output-that-cannot-be-written))
- After a failure of the host (a power cut, a crash of its system) a
  compressed disk image (CCKD, CCKD64 or CFBA) could say in its header that
  it was closed and be damaged: with `fsync = "never"`, the default, and
  always for CFBA. The mark "opened" is now on the host's disk before the
  first write to the image, which costs one synchronization for each image
  written in a run. Where the host cannot synchronize the file, the image is
  written as before, without this protection, and FE0508E says so at the
  first write. `ferrite dasd check --repair` synchronizes the file as well;
  where that fails, it now ends with an error and leaves the image marked
  "opened". As before, check an image that was in use when the host failed
  with `ferrite dasd check`
  ([#1](https://github.com/mvslovers/ferrite/issues/1)).
- When the file of an FBA disk cannot be synchronized with the host's disk,
  FE0505E no longer says that the disk's changes are lost, or that its
  commands end with equipment check: the file has what was written, and the
  message says so ([#63](https://github.com/mvslovers/ferrite/issues/63)).
- A record of the partner that the system refuses with NAK on a line with
  `backend = "tcpnje"` is no longer lost without a word: FE0218W names the
  link and the record's length. NJE over TCP does not repeat a record, so a
  file arrives with holes, as when the partner's records are longer than
  the system's Read
  ([#2](https://github.com/mvslovers/ferrite/issues/2)).
- On such a line a record of the partner that is longer than 4,096
  characters on the line reaches the system whole. It was cut, and the
  system's Read then ended with a timeout. Where a system writes several
  times without reading, no record is lost any more, and they stay in
  their order.
- A Support Element that looks for its CPC while a new CPC process replaces
  the files of one that was killed no longer takes the old port with the new
  token: it did not find the CPC then, and sent the token to whatever
  program had that port.
- `ferrite dasd init` and `ferrite dasd copy` did not synchronize the new
  image with the host's disk: a failure of the host (a power cut) soon after
  the command could damage it, also where its header said that it was closed.
  Now the image is on the disk when the command ends, and a compressed one is
  marked "opened" until then. Where the host cannot synchronize the file, the
  command writes the whole image and ends with an error. The same holds for
  new and copied volumes of the Support Element
  ([#46](https://github.com/mvslovers/ferrite/issues/46)).
- What a client sends without an end no longer fills the host's storage. A
  TN3270 client whose record has more than 262,144 bytes, far more than the
  largest display needs, loses its connection. A Telnet subnegotiation of
  more than 1,024 bytes is skipped. Of a line at a 3215 or 1052, 65,535 bytes
  are taken, and of one typed at a 2741 while its keyboard is locked, 2,046
  characters; the bell rings beyond them. A telnet client of a 3215 or 1052
  that does not read what it is answered is not read either, and no more
  than 16 records of a TN3270 client wait for the CPC: one that sends faster
  has to wait.

## [1.0.0] - 2026-12-24

The first release. The [README](README.md) says what Ferrite is and what
runs on it, and [Known limits](docs/known-limits.md) what it does not do.
