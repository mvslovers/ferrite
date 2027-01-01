# Command reference

The `ferrite` command, the operator's commands of `ferrite run`, the
SE API's client `ferritectl`, and the environment variables. The
completeness tests `bin/ferrite/tests/reference.rs` and
`bin/ferritectl/tests/reference.rs` check that every option of the
command lines and every operator command of `help` is in this file.

## `ferrite run <name|cpc-directory>`

Powers on the CPC of the directory ([configuration](configuration.md)):
the power-on reset with the reset profile, then load during activation as
the profile says. It runs in real time with the TN3270 server.

A CPC of `$FERRITE_HOME/cpcs/` can be given by its directory's name there,
here as for `ferrite se`, `ferrite cpc`, `ferrite cpc check` and `ferrite image`:
`ferrite run tk5` from any directory, in any case of the letters. A
directory that is there wins: only a word without a path separator that is
no directory here is looked up. FE0845I names the directory taken for a
name. Of two directories whose names differ in case only, the one written
as given is taken, or else neither. Where the directory here has no
`cpc.toml` and `$FERRITE_HOME/cpcs/` has a CPC of the name, the error
names that one's path, and nothing is started.
`ferrite iocp build` and `report` and
`ferrite facilities` take the directory alone, not the name.

| Option | Meaning |
|---|---|
| `--reset <profile>` | The reset profile (default `default`) |
| `--load <profile>` | Load with this load profile, whatever the reset profile says |
| `--no-load` | No load: the CPUs stay stopped until the operator's `load` (FE0204I); not with `--load` |
| `--no-script` | The load during activation runs no script, whatever its load profile's `script` says; later loads at the prompt are not affected |
| `--plain` | No window: commands from standard input, the console's output on standard output, the messages on standard error |
| `--api` | Serves the SE API for the run's CPC as well, within the run's process (*The SE API of a run*, below) |
| `--new-token` | With `--api`: the SE makes a new token at this start, in place of the one it kept (*The SE API's token*, under `ferrite se`); not without `--api` |

On a terminal without `--plain`, `ferrite run` opens a window: messages
and the integrated console's output above, the state and the input line
below. The messages are in [`docs/messages.md`](../messages.md).

### The log of a run

`ferrite run` writes what it shows to `logs/run.log` of the CPC directory,
with and without a window: its messages, what the integrated console
prints, and each line as it is carried out, marked with `==> `, whether it
was typed, came from standard input or was given by a script. FE0238I names
the file at the start. `[diagnostics] run_log = false` in
[`cpc.toml`](configuration.md#diagnostics) switches the log off.

The file is written as the run goes on, so that another program can show it
meanwhile: `tail -F logs/run.log` (with `-f` it goes silent at the change of
files, below), or on Windows
`Get-Content logs\run.log -Wait -Encoding UTF8` in PowerShell.
Notepad opens it too, and shows it as it was then.

- The text is UTF-8, with a line feed at the end of each line. A line has
  the host's local time at which it began, `HH:MM:SS`, two blanks, and the
  line as shown; a control character other than a tab is a point. A line of
  the console that has not ended, such as a prompt, is in the file already.
- Lines that begin with `*** ` are the log's own. A run begins with the
  date, the time, the offset from UTC, the CPC and the version, and with a
  warning of passwords; a line with the date and the offset follows when
  either changes.
- A `/` line is in the log twice: as it was given, and as the console
  printed it. A line given to the console through the SE API of `--api` is
  there as the console printed it, without the mark; what the API does
  otherwise is there as far as the run shows it. The output of `sh` is in
  the log as well.
- Runs are appended. At 8 MiB `run.log` becomes `run.log.1`, replacing the
  one before, also during a run; the new file begins with the same head. On
  Windows, where a program that follows the file can keep it from being
  renamed, its text is copied to `run.log.1` instead. Such a program goes on
  with the new text, but can miss the last lines before the change: look for
  them in `run.log.1`.

**Passwords are in the log** where the system shows them on its console or
where they are typed there, as at the logon of VM/370's operator. Ferrite
cannot tell what a password is, and hides none. So look through the log
before you give it to somebody. With the log Ferrite makes a
`logs/.gitignore` with `*`, unless there is one, so that git takes nothing
in `logs/` into a repository. With `run_log = false` it makes none; the
Support Element's logs have no line of the console. For them add `logs/` to
the CPC directory's own `.gitignore`, as new CPCs have it. On Linux and
macOS `run.log` and `run.log.1` can be read by their owner alone (mode 0600, which a file that is there already gets as
well); on Windows the rights of the directory hold. The SE API's token is
taken out, with or without `--api`: FE0840I is there with the name of the
token's file only, and elsewhere `(the SE API's token)` stands for it. It is
found only as it stands: a program in the CPC that has the token, as from
`sh` by DIAGNOSE X'008', and prints it in pieces or changed brings it into
the log.

The log does not hold up the system: a thread of its own writes it. If the
disk is so slow that more than 16 MiB wait for it, lines are left out, and a
line of the log says how many entries. The end of a run waits for its last
lines at most 2 seconds, an end at once 0.2 seconds. What is not written by
then is not in the log. If the file cannot be written, as on a full disk, if
its file system refuses it the mode 0600, or if another run writes it,
FE0239W says so once and the run goes on without the log, up to its end:
also when the disk has room again. The next run logs again.

`ferrite cpc` writes no such log; the SE has [one of its
own](#ferrite-se-namecpc-directory).

### The end of a run

Every end below writes what the devices keep in storage to their media and
closes them (a compressed image's free space and header, its option
"opened" off), except a run ended at once. A system is *up* while the CPC
is loaded and some CPU is operating (an enabled wait counts) or was
stopped by the operator's `stop`; a disabled wait, a stop by the program
and a CPC not loaded are not up.

| What | While a system is up | Otherwise |
|---|---|---|
| `quit` typed by a person (in the window, or with `--plain` on a terminal) | asks once (FE0221W): `quit` again ends the run, any other command keeps it | ends |
| `quit` from a script, a pipe or a file | ends | ends |
| `quit force` | ends | ends |
| Ctrl-C (the window's key, or SIGINT) | does not end the run (FE0222W) | ends (FE0223I) |
| SIGTERM, SIGHUP, SIGQUIT (Ctrl-\ with `--plain` on a terminal) | end as `quit force` (FE0223I) | the same |
| The end of standard input (`--plain`) | the run goes on while a CPU runs | ends when no CPU runs any more; goes on while the load at power-on waits for a client ([`load_waits_for`](configuration.md#profilesresetnametoml)) |

During the end, the first further Ctrl-C or signal names the disk images
not closed yet (FE0224W), and the end goes on. The next one ends the run
at once, without closing them (FE0225E; exit code 128 and the signal's
number, 130 for Ctrl-C); `ferrite dasd check` tells what each needs.
SIGKILL remains the way out if a close hangs.

A Ctrl-C is answered when the run takes it from its input, after what the
CPUs reported before it: a Ctrl-C right after the load does not end a
system the CPUs are running already. While a command is being carried out,
the answer comes after it. If the run has not taken a Ctrl-C for 2 s, the
next one ends the run as SIGTERM does (FE0223I, "the commands do not
answer").

#### Its exit code

| Exit code | When |
|---|---|
| 0 | An end by `quit`, `quit force`, the end of standard input or the SE's power off, whether a system was up or not; an end by a signal or Ctrl-C while none was up |
| 1 | An error: the run did not start, a CPU ended at something that Ferrite does not implement yet, or a medium could not take its changes (FE0505E); also where 4 would hold otherwise |
| 4 | SIGTERM, SIGHUP, SIGQUIT, or a Ctrl-C that the commands did not answer ended the run while a system was up (FE0240W). The media are written and closed, but the system may have to recover at its next IPL |
| 128 and the signal's number | Ended at once, by the second further Ctrl-C or signal during the end (FE0225E): the images are not closed. The first further one (FE0224W) changes nothing |

- **0 does not prove a shutdown.** A system that has crashed into a disabled
  wait or the check-stop state is not up either.
- **4 can come after a shutdown** that leaves the CPU running. MVS does so
  after `Z EOD` until `QUIESCE`, which ends in a disabled wait.
- **What comes first decides.** A signal that comes while a `quit` still
  waits to be carried out, as behind a command, has begun the end: 4.
- `systemd` shows a service that runs `ferrite run` as failed when it ends
  with 4. `SuccessExitStatus=4` in the unit's `[Service]` counts it as
  success.
- On Windows, which has none of these signals, 4 comes only after a Ctrl-C
  that the commands did not answer. Closing the console window ends the
  process at once, without closing the media.

#### Signals of the terminal

SIGHUP comes when the terminal or its connection goes, as when an SSH
session drops: start a long run in `tmux` or `screen` so that it does
not. SIGTSTP (Ctrl-Z with `--plain` on a terminal) stops the run with
its CPUs and devices until it continues (`fg`, SIGCONT); in the window
the terminal is as before until then, and the window comes back. TCP
partners (displays, CTC, NJE) may time out meanwhile. In the window
Ctrl-Z and Ctrl-\ are keys that do nothing. On Windows only Ctrl-C
(and Ctrl-Break) is taken, as Ctrl-C.

### The SE API of a run (`--api`)

With `--api` the run serves the SE API (`docs/se-api/openapi.yaml`) for its
CPC within its own process, as `ferrite se` serves it for a CPC process
(below): on cpc.toml's `[se] listen`, port 0 written to `run/se.port`, with
`[se] host_names`, `[se] allow_origins` and the same rules (`Host` and
`Origin` checked, the SE's token presented; FE0801I, or FE0802W beyond the
loopback, then FE0840I, with the token itself where the run's console is a
terminal). It listens once the power-on reset is done, before the load
during activation; a run whose SE cannot listen ends with failure (FE0803E),
as does one for whose directory another SE runs (FE0843E). The SE is
recorded while the run lasts ([below](#the-record-of-an-se-that-runs)). The
operator and the SE give the CPC orders side by side, numbered by one
counter: what the SE starts or stops, the run shows, and what the run's
commands do, the SE shows. The run carries out a program's commands
(DIAGNOSE X'008') as without `--api`; the SE never sees them. The CPC has
the power-on reset of the run's start: a power-on reset through the SE is
409 `wrong-state`, as it needs `ferrite se`, and so are a load, an
activation and `runScript`: the run loads its CPC, and its load scripts and
scripts drive its console. A power off or deactivate through the SE ends the
run as `quit force` does, once the SE has ended its job (FE0811I); `quit`
and the other ends of the run end the SE with it. The CPC's settings are
`ferrite se`'s (below), kept in the same `run/settings.toml`.

## `ferrite cpc <name|cpc-directory>`

The CPC process of the split mode: the CPC of the directory, powered on by
the reset profile and served to its Support Element over the control
connection, TCP on the loopback. Its Support Element, `ferrite se`
(below), starts it for a power-on reset.

| Option | Meaning |
|---|---|
| `--reset <profile>` | The reset profile (default `default`) |
| `--iocds <slot>` | The IOCDS slot, instead of the reset profile's `iocds` |
| `--as-built` | Internal, the SE's, which builds the slot where it has to before it starts the process: the slot's IOCDS is used as built and never built, so that an empty slot fails the power-on reset and a source changed since the build is not built (the SE says so, FE0813W) |

A power-on reset that fails (a profile or slot not there, an IOCDS that does
not build) ends the process with failure, naming what failed, and writes
neither of the two files below. The process holds `run/cpc.lock` locked from
its start to its end, however it ends; a second one for the directory does
not start. Once the power-on reset is done, it writes `run/cpc.port`, the
port it listens on, and the token a Support Element opens with:
`run/cpc.token`, mode 0600, on Windows
`%LOCALAPPDATA%\Ferrite\tokens\<key>.token` (FE0714I). So the port's file
means that this start's CPC listens: a starter waits for it, then reads the
token. It does not load: the Support Element orders the load.

It runs until its Support Element powers it off. The power-off closes the
media and removes both files before its reply goes out, and the process
ends (FE0715I), with failure when a medium could not take its changes
(FE0505E). A Support Element that leaves without a power-off leaves it
running, its events kept for the next. It takes nothing from standard
input and does not detach itself, which is its starter's. Its messages go
to standard error: the build first (FE0004I), the CPC's messages, which it
gives to its Support Element too, and its own; the control connection's
messages (FE0701W to FE0707E) go to the Support Element alone.

SIGTERM, SIGHUP, SIGQUIT and Ctrl-C end it as they end `ferrite run`, but
for the exit code 4, which it does not have, system up or not: the
CPC is powered off as by its Support Element, the media closed and both
files removed (FE0716I, then FE0715I), and the process ends with success,
or with failure as above. The Support Element connected gets the
power-off's messages, then the end of its connection (FE0712E), without a
reply. During that end the first further Ctrl-C or signal names the disk
images not closed yet (FE0224W), the next ends the process at once
(FE0225E; exit code 128 and the signal's number). On Windows it runs
detached, without a console: only its Support Element's power-off reaches
it.

Killed, or ended at once, it leaves both files, which the next start
replaces; a starter that finds no CPC answering removes them before it
starts one. Such an end does not close the media: a compressed image
stays marked as open until the next clean end closes it, as after a
killed `ferrite run`.

`ferrite cpc new`, `ferrite cpc list`, `ferrite cpc check` and `ferrite cpc
recipes` (below) are not CPC directories: a CPC directory of one of these
names is given as `./new`, `./list`, `./check` or `./recipes`.

## Hardware templates and systems

A CPC is made from a hardware template, with a system on it or without
one.

A **hardware template** is a CPC without a system: `template.toml` (its
name, title, description, architecture and the directories a CPC of it
gets), `cpc.toml`, the IOCP source `iocds/A0.iocp`, `emio.toml` for the
devices that carry no medium (consoles, displays, readers, printers,
punches, lines) and a README that says the hardware and the layout of
its channel sets. Its disks are in the IOCDS without a host side until a
system puts its volumes on them (not attached, FE0104W); its tape drives
have no tape mounted.

A **system** is a release the community publishes, by name, in
`system.toml`: the release (its publisher, page, archive and the
archive's SHA-256), each file of it that the CPC uses (path, size,
SHA-256 and form), the volumes (`volume`: device, type and file), the
other devices of the system's generation (`device`: device, count, type,
and the control unit's model where the system depends on it), what the
system needs of the hardware (`[requires]`: architecture, CPUs, storage
in MiB, facilities, models), the facilities its release's configuration
has beyond them (`[wants]`), the template it was accepted on
(`template`), and the image name it offers (`image`: 1 to 8 letters and
digits, the first a letter, as an LPAR's name; written in upper case).
Its own files are its README, its load profiles and the scripts its
automation has Ferrite run. No byte of the release is in it: get the
release from its publisher, under the publisher's terms.

The templates and systems built into `ferrite`, the ones its tests cover,
are the repository's `cpc-templates/<template>/` and
`cpc-systems/<system>/`. Others are found by their name in
`$FERRITE_HOME/templates/<name>/` and `$FERRITE_HOME/systems/<name>/`,
before a built-in one of the same name; by a path given in place of the name
(one with `/` or `\`, or beginning with `.`); and a system in a release
directory that carries its own as `ferrite-system.toml`, with its own files
in `ferrite-system/`. A name is 1 to 32 lower-case letters, digits and `-`,
the first a letter or a digit; a system's version is 1 to 32 letters,
digits, `.`, `_`, `+` and `-`, not a dot at its end; and no text of
`system.toml` or `template.toml` has a control character. Such a directory
is read strictly: at most 256 files, each UTF-8 text of at most 1 MiB, 16
MiB in all, no symbolic link at any level, every path relative; dot-files,
`run/`, `logs/`, `se.token` and `cpc.token` are left out. A system never
carries a file of the hardware (`cpc.toml`, `emio.toml`, `template.toml`, `iocds/`,
`profiles/reset/`), so that it cannot set a facility, the CPU ID or the host
shell of DIAGNOSE X'008'; and a template from outside the binary cannot set
`[diag8] shell = true`.

### The check of a system against a CPC

Before a system is put on a CPC, it is checked against the CPC's hardware:
its `cpc.toml` and the IOCDS of the slot its default reset profile names.
Each finding is a line: FE0831E for an error, FE0832W for a warning, each
with the file and statement that would change it; then FE0833I with the
count. An error refuses the system, and nothing is written:

- another architecture;
- fewer CPUs or less storage than `[requires]`, or a model not in
  `[requires] models`;
- a facility the system needs not installed;
- a device of the system missing from the IOCDS, or of another type (a
  type is the IOCP's unit, with `-<model>` where the system names one:
  `3278-2`);
- a volume's device with a host side in `emio.toml` already;
- a control unit's model other than the one the system needs (MVS/CE's
  TSO asks its 3274 for a D unit: `cu = "41D"`).

A warning does not:

- more CPUs than the system was accepted with (`cpus.max`; MVS 3.8j
  leaves the others idle);
- a facility of `[wants]` not installed;
- another processor model than the system's template's.

The check never changes the hardware.

## `ferrite cpc new <name> --template <template>`

Writes a CPC directory from a template alone, without a system: the
template's `cpc.toml` (with `name = "<name>"`), `emio.toml`, the IOCP
source, its README and directories, and `images/`, empty: the CPC has no
image yet; IOCDS A0 is built (FE0829I). Its disks have no host side
until a system's volumes are attached, by `ferrite image new` (below),
and it has no load profile, which the system brings: `ferrite run <name>
--no-load` starts it as it is, while `ferrite run <name>` ends at once
with FE0001E, which says so. `ferrite templates` (below) lists the
templates.

## `ferrite cpc new <name> <hardware>`

Writes a CPC directory of the hardware that the options name, without a
template and without a system: for a system that is to be installed, from
its starter tape for instance. Ferrite writes the IOCP source with the
channels and control units that the devices need, builds IOCDS A0, makes
the disks as new and empty volumes, as `ferrite dasd init` does, and says
what to type next (FE0829I). For a 3033 with a display and a tape to load
from:

```sh
ferrite cpc new SYSGEN --model 3033 --console 009 --display 0C0,8 \
  --disk 150=3350:WORK01 --tape 180:starter.aws --reader 00C --printer 00E \
  --load 180
```

| Option | Without it | Meaning |
|---|---|---|
| `--model <model>` | none | The processor model, as `model` and, with the number that the model stores, as `cpu_id`: 3115, 3125, 3135, 3138, 3145, 3148, 3155, 3158, 3165, 3168, 3031, 3032, 3033, 3081, 3083, 3084, 3090, 4321, 4331, 4341, 4361 or 4381. Another one is refused: set it in `cpc.toml` |
| `--storage <MiB>` | 16 | Main storage, 1 to 64 MiB, which is what extended real addressing reaches |
| `--cpus <n>` | 1 | The CPUs |
| `--console <device>[=<type>]` | none | The integrated console, 3215 or 1052; one at most |
| `--display <device>[,<count>][=<type>]` | none | 3270 displays, 3278-2 to 3278-5 (3278-2 where no type is given) |
| `--disk <device>[,<count>]=<type>[:<serial>]` | none | New disks, of a type of [`ferrite dasd init`](#ferrite-dasd-init-file-type-cylindersblocks). Without a serial a volume is `VOL` and its device number, such as `VOL150` |
| `--tape <device>[,<count>][=<type>][:<file>]` | none | Tape units, 3420 (without a type), 3410 or 3480, with the tape of a file mounted to be read only |
| `--reader <device>[,<count>][=<type>]` | none | Empty card readers, 3505 (without a type) or 2501 |
| `--punch <device>[,<count>][=<type>]` | none | Card punches, 3525, each to `punchcards/pch<device>.txt` |
| `--printer <device>[,<count>][=<type>]` | none | Printers, 1403 (without a type), 3203 or 3211, each to `printers/prt<device>.txt` |
| `--load <device>` | none | The load device, for `profiles/load/default.toml`: a tape unit, a disk or a card reader |
| `--load-at-power-on` | the operator's `load` | Load as soon as the CPC runs. Needs `--load`, and something to load on the device |

- `<device>` has three hexadecimal digits and is the first of `<count>`
  devices, a decimal number: `0C0,8` is 0C0 to 0C7. The options of the
  devices can be given as often as needed. What is behind the first colon
  is taken as it is, so a path may have any sign in it.
- A tape's path counts from the directory where the command is typed, and
  is written into `emio.toml` as the full path. The tape stays where it
  is, without a write ring. Other tapes are mounted while the CPC runs, by
  `mount`.
- With `--load-at-power-on`, a display and no console the load waits until
  a client is connected to the first display of the command line, also if
  another one has a lower number, by
  [`load_waits_for`](configuration.md#profilesresetnametoml) in `profiles/reset/default.toml`:
  a system without its console stops early.
- An IOCDS needs a card reader or a tape unit. Where neither is given, an
  empty reader is added, at 0FC if that is free, and the command says so.
- `--dir`, `--port-offset` and `--free-ports` are as for a template. The
  options do not go with `--template`, `--from` or a release directory.
- What cannot be is refused before anything is written: a device number
  given twice, two disks with one volume serial, a tape file that is not
  there, more control units than a channel takes.
- A command that is killed while it makes the disks leaves a CPC directory
  with only some of them: delete the directory and start again.

Everything else is changed in the files afterwards
([configuration](configuration.md)): facilities in `cpc.toml`; channels of
your own, two paths to a control unit and other devices in `iocds/A0.iocp`
and `emio.toml`, with `ferrite iocp build` after it.

## `ferrite cpc new ... --port-offset <n>` or `--free-ports`

The ports a CPC listens on are its template's: `cpc.toml`'s
`[tn3270] port` (3270 where it is not set), the port of `[se] listen`
(`127.0.0.1:9950`) and `[device-server] port`; `emio.toml`'s `port` of a
device (socket reader, telnet line, BSC line), `listen` (CTCA), `lport`
(CTCT, CTCE, TCPNJE), and the host's port of each `forward` of a
`[network.<name>]`, TCP or UDP. Two CPCs of a template have the same
ports, so they cannot run at the same time. Without an option,
`ferrite cpc new` writes the template's ports and names, in FE0838W, each
CPC under `$FERRITE_HOME/cpcs/` that has some of them as well (with its
directory, and each port with its place), and the ports in use on this
host now, by a bind tried at once (for `localhost` at both its addresses); the
CPC is written all the same.

- `--port-offset <n>` adds `n` to each of these ports (FE0839I lists
  them, from and to). `[se] listen` keeps its host (`[::1]`, `0.0.0.0`);
  a port the template leaves to its default is written. A partner's port
  (`rport`, `connect`) moves only where the partner is the CPC itself,
  on a loopback host and at one of its own ports, as two devices of a
  template paired with each other; a moved `lport` whose partner is
  elsewhere is named with the partner (FE0838W), whose own `rport` is
  to follow. Port 0, a port the host picks at each start, stays. A port
  moved past 65535 refuses the CPC, and nothing is written.
- `--free-ports` takes the smallest offset at which none of the ports is
  a port of a CPC under `$FERRITE_HOME/cpcs/` or in use on this host now
  (FE0839I). For `localhost` a port that another program has on `::1` alone
  is in use too, and the ports move, though the CPC would run without `::1`:
  a client of `localhost` could reach the other program. That is what is
  known when the CPC is written, no promise for a later start: a CPC
  elsewhere is seen only while it runs, and another program can take a port
  meanwhile.

A guest's own binds, through X'75' (the facility `tcpip`, as MVS/CE's
FTP server on port 2121), are named by neither file: no offset moves
them, and no check names them.

## `ferrite cpc new <name> --from <system> [<release-directory> | --fetch]`

Writes a CPC directory from a system on a template: the system's template,
or the one `--template` names, the system on it as the CPC's image, named by
the system's `image` or by `--image`. It is `--template` and
`ferrite image new` (below) in one, written whole. The system is checked
against the template's hardware first (above). `ferrite systems` (below)
names each release, its page and its archive; `<release-directory>` is the
directory it unpacks to (`MVSCE` for MVS/CE).
`ferrite cpc new <name> <release-directory>` takes the system the release
directory carries in its `ferrite-system.toml`, as
`--from <release-directory>` does.

Without a `<release-directory>`, where a base is not placed yet, the
release fetched before is taken (`ferrite systems fetch`, below). Where
there is none, `--fetch` fetches it from its publisher; on a terminal the
command asks, naming the archive, its size, the host and the size of what
it unpacks, and fetches it
after a yes; elsewhere it refuses, naming the page. Nothing is fetched
without your word, and nothing where every base is placed. The system is
checked against the hardware before that, and the bases that are there.

Every file the system needs is checked by its size and SHA-256 before
anything is written (FE0826I; a large file's hashing tells its progress,
FE0828I). A file not there, of another size or of another SHA-256 is
named, with the release it belongs to, and nothing is written: a release
that its publisher replaced under the same name is refused, never used
as it is. The files are then placed as read-only bases in the shared
media library, `$FERRITE_HOME/media/<system>-<version>/`
(`mvsce-4.1.2`), each at its path in the release (FE0827I). A compressed
image (CCKD, CCKD64, CFBA) is its base as it is; a plain one is copied
to a compressed base, as `ferrite dasd copy --format cckd` (or `cfba`)
does, after its own SHA-256 is checked. `.ferrite-base.toml` in that
directory records what was placed: per base the release file's SHA-256
and format, and the base's own SHA-256.

The CPC directory, `$FERRITE_HOME/cpcs/<name>/` or `--dir`, must not be
there; it gets the template's `cpc.toml` (with `name = "<name>"`), its
`emio.toml` with a drive for each of the system's volumes, each entry
naming the image (`image = "<IMAGE>"`), the IOCP source, the template's
README, the system's load profiles and the scripts its own automation has
Ferrite run (Ferrite's own, as MVS/CE's `SCRIPTS/SHUTDOWN.RC`), the
directories of its print and punch files, `images/<IMAGE>/` with the
image's record `image.toml` (the system, its release and version, the
release archive's SHA-256, the template it was accepted on, the version of
Ferrite, and the system's files at the CPC's level), the system's README
and `dasd/`, and a `.gitignore` that holds `se.token`, the SE's token, and `logs/`.
Each drive reads its base read-only and writes shadow files of the image's
own in `images/<IMAGE>/dasd/` (`shadow`), so that a base is never written:
two CPCs of a release share its bases, and removing an image's shadow
files gives its volumes as released. The bases are named relative to the
CPC directory (`../../media/mvsce-4.1.2/...`), or by their absolute path
for a CPC directory given by `--dir`. The files are checked as
`ferrite run` reads them, and IOCDS A0 is built from the IOCP (FE0829I),
all in a directory beside the CPC's, `.ferrite-new-...`, that is then
renamed to it: if a check fails, no CPC directory is left, and the bases
stay for the next try.

The storage roots of `~/.config/ferrite/ferrite.toml`
([configuration](configuration.md#ferritetoml)) put these parts elsewhere,
each named by its absolute path: the bases at
`<bases>/<system>-<version>/`, the image's shadow files at
`<volumes>/<name>/<IMAGE>/` instead of `images/<IMAGE>/dasd/`, the
template's print and punch files at `<output>/<name>/` with their paths of
the template, and the dumps at `<dumps>/<name>`, which `cpc.toml` names as
`[diagnostics] dumps` and the SE makes at the first dump. Such a directory
that is there and not empty, another CPC's or image's of the name, is
refused before anything is written, and the directories made outside the
CPC directory are taken back on a refusal. With `--template` the roots
`output` and `dumps` apply. A CPC directory made with a root set is no
longer everything about its CPC in one folder.

`--standalone` writes a CPC directory that needs nothing outside itself:
the bases go into the image's own directory, `images/<IMAGE>/bases/`,
with their record, and `emio.toml` names them there by paths relative to
it; no storage root is used. It can be copied or moved to any place, to
another host too, and run there. Each such CPC has its own copy of the
bases (a few hundred MiB), where the others of a release share one. They
are placed as in the shared library, checked and read-only, and `ferrite
cpc check` checks them as those. Where the shared library has the bases
already, no `<release-directory>` is needed: they are copied from there,
each checked by its SHA-256. While they are placed they are in the hidden
directory `.<name>.bases` beside the CPC directory (for `ferrite image
new` in `images/`), locked by `.<name>.bases.lock`; what a killed command
leaves of both goes with the next for that name.

A copy to another place or host:

- Stop the CPC first. Give the copy's Support Element `--new-token` once:
  `se.token` is copied too.
- The stamps of the bases do not hold for the copy, so its first start
  hashes each base in full, and a base damaged on the way is refused
  (FE0819E). Only a tool that keeps a file's creation time on Windows, as
  `robocopy` does, keeps the stamps: `ferrite cpc check` hashes the bases
  in any case.
- A FAT or exFAT stick in between loses the read-only mode and the exact
  times of the files, and macOS leaves a `._x` beside each file and a
  `.DS_Store`: none of it matters. FAT32 takes no file of 4 GiB.
- Files that come back read-only, as from a CD, run too; the CPC's own
  shadow, print and punch files must be writable once it has run.
- Git and some archives do not keep an empty directory: the power-on
  reset makes the directory of a print, punch or shadow file in the CPC
  directory, where the one above it is there. Git on Windows gives text
  files CR LF at the line ends: they are read as before, the IOCDS too.
- Write paths in `emio.toml` with `/`, which every host reads; Ferrite
  writes them so. One with `\` works on Windows alone. So does a name in
  another case than the file's, on macOS too, but not on Linux.

A second CPC of a release needs no `<release-directory>`: its bases are
there, and each is checked by its SHA-256 as placed. A base that was
changed since, or one that `ferrite cpc new` did not place (not named in
`.ferrite-base.toml`, a plain image's base), is refused with its path;
remove it, or the release's directory in the library, to place it again.

Each base is stamped once it is placed or checked, read-only
(`.ferrite-base-stamp.toml` beside the record): its size and the time of
its last write, on Unix also its ctime, device and inode, on Windows its
creation time, with the SHA-256 it had. An activation (`ferrite run`,
`ferrite cpc <name|cpc-directory>`, a power-on reset through the SE) checks the
bases of the CPC's drives before the CPC starts: a base whose stamp is the
file's is taken unread; one whose stamp is not is hashed in full (FE0826I,
FE0828I for a large one) and stamped new, in the CPC directory's
`run/base-stamps.toml`: an activation writes nothing beside the bases.
Through the SE this is the power-on reset's step "checking the bases",
which a cancel of the job ends. The power-on reset then compares the stamp
alone, with the handle it opened, before a shadow file is opened or made:
a base found changed leaves its drive not attached (FE0819E), the others
are. The stamps are a cache: removing the file means the bases are hashed
again. A base whose drive writes it (writable, without `readonly`, and no
shadow file yet) is not checked by the power-on reset.

## `ferrite cpc list`

Lists the CPCs, one a line on standard output: first those of
`$FERRITE_HOME/cpcs/`, which a command takes by this name from any directory,
then the CPC directories in the current one. A CPC directory is a directory
with a `cpc.toml`; one whose name begins with a dot is left out, as one that
is being written. Where a CPC of the library and a directory here have the same
name, both are listed, and the name takes the one here: give the path for the
other.

    $ ferrite cpc list
    MVSCE  3033  /home/op/.local/share/ferrite/cpcs/MVSCE
    test   -     /home/op/work/test (CPC MYTEST)

The columns are the directory's name, `model` of its `cpc.toml` (`-` where
it has none) and its path; behind it `name` of `cpc.toml`, where that is not
the directory's name in any case. A `cpc.toml` that cannot be read, or a
directory of the library, is told on standard error, the others are listed, and
the exit code is 1; otherwise it is 0, also where there is no CPC, which is told
on standard error. In the current directory a directory that cannot be read is
passed over, as it need not be a CPC's.

## `ferrite cpc check <name|cpc-directory>`

Hashes the bases of a CPC's drives in full against the record of
`ferrite cpc new`, whatever their stamps say, and stamps each new: a
directory that is there is the CPC directory, a name otherwise the CPC
`$FERRITE_HOME/cpcs/<name>`, in any case (as for `ferrite run`). Each base
is read once for all the drives that read it, a large one with its progress
(FE0828I): FE0826I for a base as placed, or not checked as no record names
it, FE0819E for one found changed or that cannot be checked, then FE0837I,
the result. Exit code 0 when no base is changed; otherwise 1, as when the
directory cannot be read. A base found changed stays refused by its stamp at
every power-on reset until it is as placed again, or placed again (remove it
and the release's directory in the library, then `ferrite cpc new`).

What a stamp does not see, and `ferrite cpc check` does: a change written
to the raw device, or by the medium itself; on Windows a write in place
that keeps the time of the last write; and where ctime and inode are not
reliable (some network file systems), a change that keeps the size and
the time of the last write.

| Option | Default | Meaning |
|---|---|---|
| `<name>` | | The CPC's name: 1 to 32 ASCII letters, digits, `-` and `_`, the first a letter or a digit, and no name Windows keeps for a device (`CON`, `LPT1`, ...) |
| `--from <system>` | | The system, by its name in `ferrite systems` or by a path |
| `--standalone` | | Keep the bases in the CPC directory, in `images/<IMAGE>/bases/`, and use no storage root (above) |
| `--template <template>` | the system's | The template, by its name in `ferrite templates` or by a path |
| `<release-directory>` | none | The directory the release unpacked to; not needed when every base is placed |
| `--image <IMAGE>` | the system's `image` | The image's name: 1 to 8 letters A to Z and digits, the first a letter, as an LPAR's; lower case is taken as upper case |
| `--dir <directory>` | `$FERRITE_HOME/cpcs/<name>` | The CPC directory |
| `--port-offset <n>` | 0 | Each port of the template moved by `n`, 0 to 65535 ([above](#ferrite-cpc-new----port-offset-n-or---free-ports)) |
| `--free-ports` | | Each port moved by the smallest offset at which none is another CPC's under `$FERRITE_HOME/cpcs/` or in use now; not with `--port-offset` |

`$FERRITE_HOME` is the environment variable, or where it is not set,
`%LOCALAPPDATA%\Ferrite` on Windows and `~/.local/share/ferrite`
elsewhere, as `ferritectl` takes it. Exit code 0 when the CPC is
written; otherwise 1, with the reason on standard error. How each
system runs is in `cpc-systems/<system>/README.md`, its hardware in
`cpc-templates/<template>/README.md`; the CPC directory gets the
template's as `README.md`, the image's directory the system's.

## `ferrite image`

A system put on a CPC that is there, as its image, and taken off again:
the library that `ferrite cpc new` uses and the SE shares. A CPC is named
by `--cpc`: a directory that is there is the CPC directory, a name
otherwise the CPC `$FERRITE_HOME/cpcs/<name>`. A CPC of S/370 has one
image. A CPC directory without `images/`, one made by hand or by
`ferrite import hercules`, is one image of the CPC's own name, whose
devices are the CPC's: these commands leave it alone. An entry of
`emio.toml` without `image` is the CPC's.

`image new` and `image remove` refuse a CPC that is operating: one whose
CPC process answers on the port its `run/cpc.port` names, or one of whose
drives' own files (a shadow file, or a writable image without shadow
files) another process has locked. Power it off first.

### `ferrite image check <system> --cpc <name|cpc-directory>`

Checks the system against the CPC's hardware (above): its `cpc.toml`,
the IOCDS of the slot its default reset profile names, and the devices
`emio.toml` gives a host side, a volume's device among them an error
(FE0831E, FE0832W, FE0833I). It changes nothing. Exit code 0 without an
error, 1 with one.

### `ferrite image new [<IMAGE>] --cpc <name|cpc-directory> --system <system> [<release-directory> | --fetch]`

Puts the system on the CPC as its image, named `<IMAGE>` or by the
system's `image`. Refused: a CPC that has its image, one that is
operating, one without `images/`, a name that is not an image's. The
system is checked against the CPC's hardware first, and an error
refuses it; then the system's files at the CPC's level (its load
profiles and scripts), each new or there with the system's text, as
`image remove` leaves them; then every release file, or the base
already placed, as `ferrite cpc new --from` checks and places them
(FE0826I to FE0828I), all before the CPC directory is changed. Then it
writes `images/<IMAGE>/` (`image.toml`, the system's README, `dasd/`),
built beside its place and renamed there, the system's new files at the
CPC's level, and `emio.toml` with the image's entries after the CPC's
own, by a new file and a rename, the file it was kept as `emio.toml.1`;
a step that fails, as on a full disk, takes back what it and the steps
before it wrote (FE0834I).
Under the storage root `volumes` the shadow files go to
`<volumes>/<cpc>/<IMAGE>/` instead of `dasd/`, made first and refused
where it holds files, and `image.toml` names it. The result is the CPC
that `ferrite cpc new --from` writes on the same template. A lone argument is the release
directory where it is a directory, the image's name otherwise; a
release directory that carries `ferrite-system.toml` names the system
itself, without `--system`. Without a release directory, `--fetch` or a
yes on a terminal fetches the release where a base is not placed, as for
`ferrite cpc new --from`. With `--standalone` the bases go into
`images/<IMAGE>/bases/` and the shadow files into `dasd/` whatever the
storage roots are, as for `ferrite cpc new --standalone`; the CPC's own
print and punch files and dumps stay where `cpc new` put them.

### `ferrite image remove <IMAGE> --cpc <name|cpc-directory> [--yes]`

Takes the image off the CPC (FE0835I): the entries of `emio.toml` that
name it, the rest of the file kept as written, then `images/<IMAGE>/`
with the shadow files of its volumes. The bases in the shared media
library are kept, and so are the system's files at the CPC's level,
which the message names. Where the image's `dasd/`, or the directory
under the storage root `volumes` that its `image.toml` names, has shadow
files, the changes made to its volumes, `images/<IMAGE>/` has other
files that neither Ferrite nor the system put there, or the image has
bases of its own (`--standalone`), it lists the files, tells the number
and the size of the bases, and asks once on a terminal; elsewhere it
needs `--yes`, and without it removes nothing. Where `images/<IMAGE>` is
a link, the other files in the directory it leads to are kept, but for
those in its `dasd/` and `bases/`, which are asked about too. Where
`dasd/`, `bases/` or the directory under `volumes` itself is a link, as to
a larger disk, the link goes and the files it leads to are kept, which
the message says. The files that a host's file manager writes on its own
(`.DS_Store`, `._*`, `Thumbs.db`, `desktop.ini`) are neither listed nor
asked about. A removal
that was cut off, as by a power failure, is finished by giving the
command again: `image.toml` goes last. The directory under `volumes` goes
with the shadow files, and `<volumes>/<cpc>/` where no other image has
one; one that is not `<volumes>/<cpc>/<IMAGE>`, as an `image.toml` edited
by hand may name, is not touched. Refused: a
CPC that is operating, an image the CPC does not have, a CPC without
`images/`, and an image whose directory cannot be read, as a link to
storage that is not there: bring the storage back, or remove the link
`images/<IMAGE>` and the image's entries in `emio.toml` by hand. A file
whose entries are not tables of their own (an inline table) is written
again from what it says, without its comments, and the message says so.
The file as it was is kept as `emio.toml.1`.

| Option | Default | Meaning |
|---|---|---|
| `--cpc <name\|cpc-directory>` | | The CPC |
| `--system <system>` | the release directory's | The system, by its name in `ferrite systems` or by a path |
| `<IMAGE>` | the system's `image` | The image's name, as `--image` of `ferrite cpc new` |
| `<release-directory>` | none | The directory the release unpacked to; not needed when every base is placed |
| `--fetch` | | Fetch the release from its publisher where a base is not placed and no release is there |
| `--standalone` | | Keep the image's bases in `images/<IMAGE>/bases/` instead of the shared media library |
| `--yes` | | Remove the image's shadow files, and the bases of its own, without asking |

## `ferrite templates`

Lists the hardware templates, one line each: the name for `--template`,
the title, the description, and where it came from (built in, or its
directory). Built in: `3033-mvsce`, a 3033 with two CPUs for MVS/CE;
`3033-tk4` and `3033-tk5`, a 3033 with one CPU for TK4- and for TK5; and
`4381-vm370ce`, a 4381 with ECPS:VM for VM/370 CE. One template for all
four systems is not possible: they put devices of other types on the
same numbers (00F is a 3211 for MVS/CE, a 1403 for the others; 610 a
3088 for TK4-, a CTCA for TK5), and their CPUs, CPU IDs and facilities
differ. A template or system that does not read is named with its error
on standard error, and the exit code is 1.

## `ferrite systems`

Lists the systems, one line each: the name for `--from`, its title and
version, its template, its image name, its publisher's page, the archive
the page offers with its SHA-256 when the system was made (for your own
check of the download), the directory the archive unpacks to, the number
of files it checks, the publisher, the size and the host where Ferrite can
fetch the archive, and where it came from. Built in: `mvsce`, MVS/CE 4.1.2
of MVS-sysgen, `tk4`, MVS 3.8j TK4- update 08 of Jürgen Winkelmann, `tk5`,
MVS 3.8j TK5 update 6 of Rob Prins, and `vm370ce`, VM/370 Community
Edition V1R1.2 of vm370.org. `ferrite cpc recipes` lists the same.

It does not look in the storage root `downloads`: a release there that
carries its own `ferrite-system.toml` is named by its directory's path.
The SE lists those too (`ferritectl systems`, below), as its clients
name no paths.

### `ferrite systems fetch <system>`

Fetches the system's release from its publisher, at the `url` its
`system.toml` names, a built-in system's or that of a system of your own.
Ferrite offers no release itself, and the publisher's terms apply; the
first message (FE0830I) names the archive, its size, the host and the
page. The four built-in systems have an address, 228 to 447 MiB.

The release goes to `$FERRITE_HOME/downloads/<system>-<version>/`, or
under the storage root `downloads`
([configuration](configuration.md#ferritetoml)): the files
the system uses, and nothing else of the archive, each checked by its
size and SHA-256 and written without the archive's mode. The archive
itself is checked by its size and SHA-256 before it is unpacked, and
removed after; it needs its room meanwhile. An archive that the publisher
changed since the system was made is refused: get that release from its
page and make a system of it, or wait for the next Ferrite. Once
`ferrite cpc new` or `ferrite image new` placed the bases, the directory
may be removed.

A release that is there already is refused, and so is a second fetch of
one while the first runs. Where the file system has no room for the
archive and what is unpacked of it together, with 1 GiB left for the
shadow files of the CPCs, nothing is fetched, and the message names what
is needed and what is free; `ferrite cpc new` and `ferrite image new` look
for the room for the bases in the same way, before the release is fetched
and before they are placed, and where the downloads and the bases are on
one file system, for what is unpacked and the bases together (a plain
image, copied to a compressed base, does not count, as its size is not
known before). A fetch that fails leaves nothing, and one that
is killed leaves a hidden part file that the next writes over; none is
resumed. It takes HTTPS only, checked by the host's own certificates,
ends after 60 seconds without a byte or with less than 1 MiB, and goes through the proxy that
`HTTPS_PROXY` names, unless `NO_PROXY` has the host. The request tells the
server Ferrite's version, and nothing of you or the host.

## `ferrite se <name|cpc-directory>`

The Support Element of the split mode: it serves the SE API
(`docs/se-api/openapi.yaml`, 1.2.0) for the CPC of the directory,
on cpc.toml's `[se] listen` (`docs/reference/configuration.md`). Its
messages go to standard error: the build first (FE0004I), the directory
where a CPC's name was given (FE0845I, as for `ferrite run`), then where it
listens (FE0801I, or FE0802W beyond the loopback), then the file of its
token (FE0840I). It ends with failure when it cannot listen (FE0803E),
cannot take its token's file (FE0841E), or another SE runs for the directory
(FE0843E). An image whose directory cannot be read, a link in `images/` to
storage that is not there, does not stop it: FE0842W says so, at the start
or when it goes later, and the power-on reset is refused until the storage
is back.

| Option | Meaning |
|---|---|
| `--new-token` | Makes a new token at this start, in place of the one kept (below) |

### The record of an SE that runs

While it runs, an SE, that of `ferrite run --api` too, is recorded for the
programs of its user on this host: a file `<CPC>-<key>.<host>.toml` in
`~/.local/state/ferrite/run/`, on Windows `%LOCALAPPDATA%\Ferrite\run\`
([configuration](configuration.md#where-the-files-are)), `<key>` the hash
of the CPC directory's path. It holds the CPC's `name`, its `directory`,
the `address` at which a client on this host reaches the SE (the loopback
one where `[se] listen` is every address), the host's identity (`host_id`,
a hash of `/etc/machine-id` on Linux and of the platform's UUID on macOS,
else of the host's name; also the `<host>` of the file's name), and to be
read by the user the host's name (`host`), the process's number (`pid`)
and the version (`ferrite`); never the token. The directory is made 0700
and the file 0600, and neither is taken if its mode has any permission for
others than the user.

The SE also writes the address and the host's identity to
`run/se.address` of the CPC directory (0600), and removes both files
when SIGTERM or Ctrl-C at its terminal ends it (on Windows Ctrl-C or
Ctrl-Break), or at the end of the run. After a hangup or a kill both
stay. That does no harm: the record only leads to the CPC directory, and
whether an SE runs only the lock tells that it holds on `run/se.lock`
there, from before it listens to the end of its process. An SE that has
the lock removes the `run/se.address` it finds before anything else, and
writes its own once it listens. A client that found the SE by its record
connects first, sees then that the lock is held and that
`run/se.address` names the address it is connected to, and only then
presents the SE's token on that connection. A second SE for a CPC
directory does not start while the lock is held (FE0843E); `ferrite run
--api` sees that only when its SE starts, after the power-on reset. A
record whose CPC directory is gone is removed by the next SE of the user
that starts on the host. Without a lock or a record, as on a file system
without locks, the SE runs all the same (FE0844I).

An SE that listens on every address (`0.0.0.0`, `[::]`) listens on the
loopback address first wherever the host is not Linux: on macOS another
program could otherwise take the loopback address of the same port
beside it. Linux refuses such a program by itself.

### The SE API's token

A client presents the SE's token on every request and every WebSocket
upgrade, `Authorization: Bearer <token>`, but `GET /api/version`
(otherwise 401 `unauthenticated`). There is one token per SE, 64 lowercase
hex digits, kept across its starts in the CPC directory's `se.token`, mode
0600 (on Windows `%LOCALAPPDATA%\Ferrite\tokens\<key>.se.token`, beside
the control connection's token). The SE makes it at its first start,
before it listens, and anew at a start with `--new-token`; it never
changes it while it runs. FE0840I names the file at each start, and shows
the token itself where standard error is a terminal; `logs/se.log` never
has it. A file that is not 64 hex digits and a line end (`\n`, or `\r\n`
as an editor on Windows writes it), that has on Unix a group or other
permission bit, or that another user owns stops the start (FE0841E):
`chmod 600 FILE` for one open to others, `--new-token` for a damaged one.

To change the token, stop the SE and start it with `--new-token`; a
token that leaked stays valid until then. A CPC directory copied by hand
carries its token, so two SEs would share it: start the copy with
`--new-token`. Nothing in Ferrite copies a CPC directory: `ferrite cpc
new` and `ferrite import hercules` write a `.gitignore` that holds
`se.token` and `logs/` (a `.gitignore` among the files gets the lines
appended), so that neither the token nor the logs go into a repository with
the directory.

`ferritectl` reads the token of an SE of the user's own that runs on
this host by itself ([above](#the-record-of-an-se-that-runs)); for
another SE the SE's user hands it the token, which [`ferritectl
login`](#ferritectl-login-hostport-cpc---as-alias) keeps in a file that
the SE's entry in `cpcs.toml` names with `token_file`
([configuration](configuration.md#ferritectls-cpcstoml)); or in a file
for `ferritectl --token-file` or, for an address of `--se` or `FERRITE_SE`,
`FERRITE_SE_TOKEN`. It crosses the network in clear, as there is no TLS
yet: a client of another host reaches the SE through `ssh -L` (FE0802W).

In use: start it with the CPC's name, `ferrite se mvsce`, or its
directory, in a terminal of its own or as a service.
[`ferritectl`](#ferritectl) then operates the CPC by the name its
`cpc.toml` gives it, in any case: `ferritectl activate mvsce` powers it
on, resets it and loads it, as `ferrite run` starts; `ferritectl status
mvsce` shows its images and CPUs, `ferritectl console mvsce` the
integrated console's last lines, and `ferritectl load mvsce` loads
again. The CPC process serves the TN3270 displays and the telnet
consoles on its ports, as `ferrite run` does. `ferritectl deactivate
mvsce` powers it off, with `--force` while a system is up. Ending `ferrite se` leaves the CPC running; the next
`ferrite se` of the directory takes it over.

At its start it looks for its CPC's process by `run/cpc.port` and its token,
and takes over one that answers (FE0804I); otherwise the CPC has no power.
Power on only powers the CPC. The power-on reset ends the CPC process that
runs, if any, and starts
`ferrite cpc <cpc-directory> --reset <profile> --as-built` of its own
executable, with `--iocds <slot>` when the request names a slot (1 to 8
letters and digits, else 422; one with neither `iocds/<slot>.iocds` nor
`iocds/<slot>.iocp` is 404), detached: on Unix in a process group of its
own, on Windows without a console, its standard input empty, its output and
errors appended to `logs/cpc.log`. It waits up to 120 s for the process to
serve its CPC (FE0805I, else FE0806E). Power off ends the process by the
control connection, and waits while the process says every 10 s that its
power-off goes on, writing and closing the media (FE0717I); it kills a
process that says nothing for 60 s, whose power-off takes longer than
`[se] power_off_limit` (600 s by default, 0 for no limit), or that does not
end within 60 s of its power-off's reply (FE0807W, naming the disk images
the last FE0717I named). The job ends once the process has ended, by its
lock on `run/cpc.lock`, and its media are free, so that an activation or
`ferritectl images <cpc> remove <IMAGE>` can follow at once. The SE cannot
kill a process that it took over: the job fails after the same times
(FE0846E), and the CPC is `status-check` until it is powered off again. A
process whose version of the control connection the SE does not know leaves
the CPC `incompatible` (FE0808E).

**Different versions.** The SE and its CPC process are always on one host,
but after an upgrade they can be of two versions of Ferrite. An SE knows its
own version of the control connection and the one before; a CPC process has
one.

| SE | CPC process | |
|---|---|---|
| 1.2.0 to 1.3.0 | 1.0.0, 1.1.0 | Works, as after an upgrade with the CPC left on. What is new is refused, such as `alter key` (409 `wrong-state`), up to the next power-on reset, which starts the new version |
| 1.2.0 to 1.3.0 | another of 1.2.0 to 1.3.0 | Works, with all that both have |
| 1.0.0, 1.1.0 | 1.2.0 to 1.3.0 | `incompatible`, as with an SE that was not ended for the upgrade: it starts the program that is in its place now. Only a power off is offered. End the SE and start the new one: it takes the CPC over, with its state |

So restart the SE after an upgrade, before a power-on reset or an
activation. `ferritectl` and the SE can be of different versions, also on two
hosts: an operation that the SE does not have is refused.

It serves the version, the CPC and its settings (below), power on, power
off, deactivate (a power off, its job named `deactivate`) and the power-on
reset, the images and CPUs as the CPC reports them, with each CPU's
instructions, the orders to the CPUs (start, stop, restart, interrupt,
reset, store status, check-stop) and the rate control, the displays (a CPU
with its registers, a set of its registers, storage, the storage keys), the
alter of storage and of a stopped CPU's registers (a set whole, as
displayRegisters gives it, and only with a CPC process of control version
4), the dumps, the address compares, their hits and their trace, the
consoles, the load, activation and scripts (below), the configuration files,
the profiles and the IOCDS slots (below), the devices, their media and the
disks' faults (below), the media libraries and the DASD jobs
([configuration](configuration.md#se)), the jobs and the event stream, the
SE's log and the hardware messages (below): every operation of the document.
While a disruptive job runs on the CPC, the disruptive operations are 409
`object-busy`, whose detail names the job and the way out: wait for its end,
cancel it where it can be cancelled, or power off, which ends it. An order
goes only to a CPC process that serves, else it is 409 `wrong-state`; one
whose connection ends while it is out is 502 `outcome-unknown` (FE0711E),
and a CPU that has not acted within 2 s is `pending` until the process says
it has. The SE keeps the rate control's positions and the compares set
through it across a power-on reset and gives them to the new process, each
compare in its number (FE0809W if it does not take one). A compare is
`compare`'s: set in the first number free (201), refused before the order
where the SE can tell (422), 409 `full` for a ninth; clearing a number not
set is
404. Each stop by a compare comes as a `compare-hit` event (topic `compare`), the first 64 between two looks of the CPC's
console, before its FE0236I or FE0237I and before the stopped CPUs'
`status`; the later ones stop their CPUs all the same, and `listCompares`
counts every hit. The trace is `display trace`'s, the last 50 entries
without `last`, and ends with its process. A display is `display`'s: the
CPUs paused at an instruction boundary, nothing changed. Storage is shown
from the address asked, up to 64K at a time, as JSON or, for
`Accept: application/octet-stream`, as the bytes; a virtual address without
a real one, or the end of storage, ends them, and none at all is 422. An
alter is `alter storage`'s: every CPU stopped (else 409 `not-stopped`), at
most X'1000' bytes, an address the process cannot map refused with nothing
altered (422), and FE0315I for each piece stored. An alter of storage keys
is `alter key`'s: the block that `displayKeys` gives, put back with other
keys, 32 at most; every CPU stopped, all of them set or none, and FE0323I
for each. A CPC process of Ferrite 1.0.0 or 1.1.0 has no such order (409
`wrong-state`). A dump is `dump FILE`'s,
to `dump-NNN` of the CPC's dumps directory (`[diagnostics] dumps`, `dumps/`
of the CPC directory by default, made at the first dump), NNN the next free
number at the time of the order (from 001), which its job's result names; it
is not disruptive. The dumps listed are those of the dumps directory, then
those of `[diagnostics] dump_on_disabled_wait` (`wait-NNN`), each read back
by its parts: storage, keys, cpus (the `.txt`) and, with compares set at its
time, trace. A line typed at the integrated console, by the operation or the
event stream's `console-input`, and CANCEL are `ferrite run`'s `/` line and
`cancel`, for the console the CPC process named; another device is 404. The
console's lines come as `console` events, a carrier return ending each, the
line begun when a read waits (`console-read`); the SE keeps the last 1,000
for `consoleOutput`, also after power off. Its alarm is FE0503I.
`listConsoles` lists the consoles as the CPC process says them: each one's
device, type, backend (`integrated` or `telnet`), whether a read waits, the
lines typed ahead and, for a telnet console, whether a client is connected;
from a CPC process of the previous protocol version, or one whose connection
is lost, the integrated console alone as the SE knows it, and before the
power-on reset none. The CPC's `tn3270` is the address its TN3270 server
bound, and `/cpcs/{cpc}/tn3270` (tn3270Tunnel) carries a TN3270 session to
it over a WebSocket, the bytes unchanged both ways, one binary message each:
the client names its display in its own negotiation, TN3270E's CONNECT or
`@` in the terminal type, as on the TN3270 port, and the server sees the
SE's loopback address as its client's; a text message closes it (1003), the
SE pings a quiet one and closes one silent for 75 s, and either end's close
ends the other. Without a CPC process that serves or a TN3270 server it is
409 `wrong-state`, before the upgrade. se-client's `Client::tn3270` opens
it. Of a program's commands (DIAGNOSE X'008') the SE carries out
`script FILE` alone ([below](#diagnose-x008)). The SE says when a CPU enters
a disabled wait (FE0210W) or the check-stop state (FE0226W). It runs until
it is ended, by Ctrl-C or a signal; the CPC process runs on, and the next
`ferrite se` takes it over.

The CPC's settings (`changeCpcSettings`) are its description, the lockout
of disruptive tasks and the activation profile, the reset profile an
activation without one uses (`default` until set; a name that is not a
profile's, or a profile not found, is 422). A change sets what it gives
(an empty description removes it), is stored in `run/settings.toml` of the
CPC directory before the answer, and comes as a `status` event. The SE
reads the file at its start, so the settings outlive the SE and the CPC
process; one it cannot read leaves the defaults (FE0812W). The SE refuses
nothing for the lockout: each console applies it to its own user's tasks.
`ferrite run --api` keeps them in the same file.

The configuration files are read and written whole: `cpc.toml`
(`getConfiguration`, `putConfiguration`), `emio.toml` (the device map, whole
or by its entries), the reset and load profiles
(`profiles/<kind>/<name>.toml`) and each slot's IOCP source. Each comes as
JSON, by the keys of [configuration](configuration.md), or as the file
stored, comments and all, for `Accept: application/toml`; its `ETag` is the
hash of the stored file, the same for both forms. A write names the version
it replaces (`If-Match`, else 412 for a changed file and 428 without it), or
`If-None-Match: *` for a new file. It is checked as the power-on reset and
the load read it, 422 at the key that fails (a TOML body's detail begins
with its line and column); the paths it names keep the media library's rules
(403, 422), and the IOCP source is checked by its build, not at its write. A
TOML body is stored as sent; a JSON one is written as TOML without the
comments the file had, and the file it replaced is kept as `<name>.1`, which
the answer names. A change takes effect where the machine reads it:
`cpc.toml`, the device map and a reset profile at the next power-on reset, a
load profile at the next load, an IOCP source once it is built (below). The
reset profile `default` and a missing `emio.toml` read as empty; `default`
is never deleted, nor is a profile in use (409 `in-use`): the activation
profile, the reset profile of the last power-on reset while the CPC process
serves, and a load profile such a reset profile loads with. Both kinds have
a `description`, which the reset and the load do not read. A new profile's
name that differs from one there only in case is 422, as is a `name` in
`cpc.toml` other than the CPC's: the API does not rename a CPC.

The IOCDS slots are A0 to A3, as on the real SE, and each other slot the
CPC directory names: by a file of its own in `iocds/`, a reset profile's
`iocds` or its write protection. A file's name is the slot's spelling; a
slot's name that differs from a file's there only in case is 422, as
Windows and macOS take both for one file. Each slot shows its IOCDS's name
(ID MSG1), whether the last power-on reset used it (`active`), its write
protection, when its IOCDS was built and from which source, whether that
source is still the one there (`current`, absent without a source), and
why its IOCDS cannot be used, where it cannot (`unusable`, FE0118E or
FE0119E). The write protection (`changeIocdsSlot`) is stored in
`run/settings.toml` before the answer. `eraseIocds` removes the slot's
IOCDS and report and keeps its source: 409 `wrong-state` for the active
slot, `write-protected` for a protected one. `buildIocds` is a job, as
`ferrite iocp build`: the source compiled and, without errors, the IOCDS
and its report written (FE0814I), the compiler's messages FE0815W and
FE0815E, the job's result its return code (0, 4, 8); with errors it fails
and the slot is as it was. With `check` it writes nothing and its result
holds the report. A second build of a slot while one runs is 409
`object-busy`, a build of a protected slot 409 `write-protected` (not with
`check`). A build of the active slot takes effect at the next power-on
reset. Before a power-on reset starts the CPC process the SE looks at the
slot: one that has its source alone, or an IOCDS without a header, it
builds first (FE0814I), a Ferrite extension, as the real power-on reset
needs a valid IOCDS in the slot; a source changed since the build is said
(FE0813W) and the IOCDS as built is used, where `ferrite run` builds it
again; an IOCDS edited by hand, newer or unreadable, and an empty slot
without a source or write-protected, fail the reset before the CPC process
that runs ends, so that the CPC stays as it was. The CPC process then
takes the slot as built (`--as-built`) and never writes it.

The devices are those of the IOCDS the CPC runs with, as its process reports
them: each with its type, model, control units and paths, its backend of
`emio.toml`, whether it is attached (and why not, `not_attached`), whether
it is ready, a display's `lu` and the address of its client (`session`, there
from the connection on, while the display is ready only once its client has
negotiated: look at `session` for a free display), and its medium: a tape's file while it is mounted, a reader's last deck while
its cards last, a disk's image, named by its media library and path, or as
`host` for a path outside them. The list is empty before the power-on reset;
with the connection to the CPC process lost, the SE gives only what the
IOCDS and `emio.toml` say. `mount` and `unmount` are the operator's: a deck
into a reader's hopper (`binary`; `eof` false where more decks follow) or a
tape onto a drive (`read_only` for one without its write ring). Before the
order the SE checks the file by the media library's rules (403, 422) and
that it is there (404), then the device (404) and that the medium fits it
(422); the CPC's refusal is 409 (`in-use` for a file another process holds
locked, else `wrong-state` with its words, such as a tape already mounted),
and each change comes as a `device` event. `unmount` of a drive with no tape
is 204 too. `offload` and the disks' faults are the operator's `offload` and
`fault`: `setFault` sets one at its place (a track's home address, or a
record's count, key or data area by its place on the track or its ID, or a
block of the 3370), in place of a fault that is there; `clearFaults` clears
those of a place, or all. A drive that keeps no faults is 404, its refusal
(FE0235W) 422, and with no CPC process 409 `wrong-state`. The faults end
with the CPC process. The media library takes a file as in use (409
`in-use`, `in_use_by`) as the devices say: a tape while mounted, a deck
until it is read, a disk's image and shadow files, a printer's or punch's
file.

A load is `load`'s, by a load profile: the request's (a name that is not a
profile's is 422, a profile not found 404), else the one that the last
power-on reset's reset profile names, else `default`. `type`, `stop` and
`script: false` are for this one load; `store_status` stops CPU 0 and
stores its status before a normal load (with a clear load it is 422). Its
job ends when the load has ended and, with the profile's script, when the
script has ended; a load the CPC refuses fails its job. The image's
`loaded_from` names the profile until the next power-on reset or power
off. An activation is `ferrite run`'s start: power on, a power-on reset by
the reset profile (the request's, else the CPC's activation profile)
unless the CPC process that serves was reset by it, then the load during
activation: the request's `load` (a profile, or `false` for none), else
the reset profile's. With a system up it is 409 `system-operating`:
deactivate it first, or power it off with force. `runScript` runs the
steps of its body (`text/plain`, the script named `of job N`) or of a file
of the CPC directory (`{"file": ...}`: a relative path inside it, else
422; not there, 404) as a job; steps that do not parse, or none at all,
are 422.

#### A load that waits for a client

With [`load_waits_for`](configuration.md#profilesresetnametoml) in the reset
profile, the job of an activation goes on after the power-on reset until a
client is connected to that display. Its progress is `waiting for a client on
010`, and its message FE0241I, which `ferritectl activate` shows, has the
address and the LU name.

- **A load takes its place.** `load` is not refused as `object-busy` here. The
  activation's job ends as `cancelled`, FE0242I among its messages naming the
  load's job. A load that is refused (a profile or a file not there, a device
  not attached or in channel set 1, a file beyond storage) leaves it waiting.
- The job can be cancelled while it waits. The CPC is then reset, not loaded.
  A power off ends it as it ends every job, and the start of one CPU
  (`start` with `cpu`) ends the wait too.
- The other disruptive operations, a start, restart or reset of the system
  among them, are 409 `object-busy`, unlike `start`, `restart` and `reset` at
  the prompt of `ferrite run`.
- The wait is the SE's: when `ferrite se` ends, the wait ends, and the CPC
  stays reset.

A script runs in the SE, as `ferrite run`'s do (Scripts and Load
scripts, below), with these differences:

- Each step is its job's progress; FE0311I says the script's start and
  end. A command that fails is FE0300E, naming the line, and the script
  goes on; its job fails at its end, with the first step that failed. A
  wait that times out ends it (FE0312E).
- A wait looks at the SE's events after the last command: the lines the
  integrated console printed (not those typed; the line begun once a
  read waits) and the messages, with their identifiers, but not the
  scripts' own nor those of a program's commands (FE0309I, FE0810E).
- `script` and `sh` fail: the SE runs one script at a time, as a job,
  and runs no host command.
- `quit` ends the script, a load's too, and its job succeeds unless a
  step before it failed. The CPC keeps its power, and FE0311I says so:
  `deactivate` or `power-off` ends it.
- `runScript`'s job can be cancelled at once, a load's once its script
  has started; the cancel and a power off end the script (FE0316W), and
  so does a system reset that a load script gives. While a script runs,
  the CPC is busy with it: another load, an activation, a power-on reset
  and the other disruptive operations are 409 `object-busy`, whose
  detail says that its cancel ends its script.
- A script ends with its SE: when `ferrite se` ends, its scripts end,
  while the CPC runs on, and the next `ferrite se` does not start them
  again.

The SE's log is `logs/se.log` of the CPC directory, JSON lines, one
message per line as `getLog` serves it, but with the host's paths in full,
which no answer of the SE's names: every message the SE says of severity
I, W, E or F, a job's messages as it ends, and an entry of its own,
FE0816I, for each operation (every request but a GET or a CORS preflight,
and a line typed on the event stream) and for each request that fails,
with the client's address, the status answered and the request's
`Ferrite-Acting-User` and `Ferrite-Request-Id`; never a body or a console
line. At 8 MiB `se.log` becomes `se.log.1`, replacing the one before.
`getLog` reads both, oldest first: `since` (RFC 3339 with its offset; `+`
in a query as `%2B`) keeps the entries at or after that time, `severity`
those of that severity or worse (I < W < E < F), `last` the last N of the
rest. Where `logs/` cannot be written, the SE says FE0817W once and keeps
the last 10,000 entries in memory until it ends. The hardware messages are
the W, E and F messages of the CPC's events, a CPU's check-stop state
(FE0226W) and the end of its run (FE0212E) among them, and the SE's own
warnings of the CPC and of itself (FE0807W, FE0808E, FE0809W, FE0812W,
FE0817W, FE0818W, FE0846E), not the messages of a reply or a job, nor a
CPU's disabled wait (FE0210W): each comes as a `message` event, then a
`hardware-message` event with its number. They are kept in
`logs/hardware-messages.json`, at most 1,000, the oldest deleted for a new
one, across a power off and the SE's restart, until
`deleteHardwareMessage` deletes one (404 for a number not kept); a number
is never given twice. The CPC's summary (`listCpcs`) counts them.

## `ferrite iocp`

The IOCP, after GC28-1027-7's WRTCDS= and REPORT=:

| Command | What it does |
|---|---|
| `ferrite iocp <file>` | Compiles IOCP source and prints its messages (ICP*nnn*I) and a summary; writes nothing (WRTCDS=NO) |
| `ferrite iocp <file> --report` | With `--report`: the same, with the listing of the statements and the reports in place of the messages |
| `ferrite iocp build <cpc-directory> [<slot>]` | Builds the slot's IOCDS from `iocds/<slot>.iocp` and writes `iocds/<slot>.iocds` and `iocds/<slot>.report` ([configuration](configuration.md#iocdsslotiocds)); with errors it writes neither and the slot is as it was |
| `ferrite iocp report <cpc-directory> [<slot>]` | The reports of the slot's stored IOCDS, "REPORT SOURCE IS IOCDS A0", with the time it was written |

The slot is the default reset profile's `iocds` (`A0`) unless one is
given. The exit code is 0 without messages, 4 with warnings, 8 with
errors (no IOCDS). The reports are the CHPID summary, the I/O device
report (a line for each control unit and channel path of a device) and
the CHPID report, with the heading lines of GC28-1027-7 chapter 5: the
time and date in UTC as TIME hh.mm DATE yy.ddd, "FERRITE IOCP" and its
version where IBM prints its IOCP's version and level, the report, the
page.

## `ferrite dasd`

The DASD image tools. The types: `2314`, `3330`, `3330-11`, `3340-35`,
`3340-70`, `3350`, `3375`, `3380` (the A04, AA4 and B04), `3380-D`,
`3380-E`, `3380-J`, `3380-K`, `3390` (the model 1), `3390-2`, `3390-3`,
`3390-9`; Hercules' names `3340`, `3340-1`, `3340-2`, `3380-1`, `3380-2`,
`3380-3` and `3390-1` are taken for the 3340-35, the 3340-35, the 3340-70,
the 3380, the 3380-E, the 3380-K and the 3390. A model's full size is its
primary and alternate cylinders (GA32-0099-06, Tables 159 and 162). `check`
takes the model of a 3380 or 3390 image by its size, as `ferrite run` does
([devices](devices.md#dasd)); a 3340 image's data module the same way. A
3375 volume of the full size has 960 cylinders, the alternate cylinder 959
among them, and its format-4 DSCB the device fields that GC28-3830-4 p. 109
prints, but DS4DEVSZ 960 where the book prints the 959 data cylinders.

FBA volumes, sized in blocks of 512 bytes: `3370` (the A1), `3370-A1`,
`3370-A2`, `3370-B1`, `3370-B2`, and Hercules' names `3370-1` and `3370-2`
for the A1 and the A2; the A1 and B1 have 558,000 blocks, the A2 and B2
712,752; `0671` (or Hercules' `0671-1`), `0671-04` and `0671-08` of
574,560, 624,456 and 513,072 blocks; `9332` (the -400), `9332-400`,
`9332-600`, `9335` (or `9335-1`), `9336` (the -10), `9336-10`, `9336-20`
and Hercules' `9336-25` (the -20) of 360,036, 554,800, 804,714, 920,115
and 1,672,881 blocks, and `3310` (or Hercules' `3310-1`) of 126,016
blocks, where Hercules' `dasdinit` makes 125,664. Their formats are `fba`,
a plain image, and `cfba`, Hercules' compressed one, whose header has the
device type X'70' for a 3370, X'71' for an 0671, X'32' for a 9332, X'35'
for a 9335, X'36' for a 9336 and X'10' for a 3310, as the `fba` backend
reads them ([devices](devices.md#3370-disk-unit3370-backend-fba)). A file
that is neither a CKD image nor a CFBA image, and is whole blocks, is
taken for a plain FBA image, as such an image has no header; `copy` makes
a CFBA image of it a 3370's.

### `ferrite dasd init <file> <type> [<cylinders>|<blocks>]`

Writes a new volume; every track has its home address and a standard R0.
Without `--raw` the volume has IPL1, IPL2 and VOL1 on cylinder 0, head 0,
and a VTOC from head 1 on.

An FBA volume is zeros. Without `--raw` its block 1 has the label
identifier VOL1 and the volume serial, in EBCDIC, the rest of the block
zeros, as Hercules' `dasdinit` writes a plain image; the system that uses
the volume writes its own label and VTOC (CP's FORMAT, ICKDSF's INIT,
CMS's FORMAT). A volume is no larger than its model, as `ferrite run`
attaches none larger.

| Option | Default | Meaning |
|---|---|---|
| `<cylinders>` | the device's | The cylinders, alternates included |
| `<blocks>` | the model's | The blocks of an FBA volume |
| `--volser <volser>` | `FERRIT` | The volume serial |
| `--vtoc <tracks>` | `1` | The tracks of the VTOC (CKD only) |
| `--raw` | | No label and no VTOC |
| `--format ckd\|cckd\|cckd64` | `cckd` | The image format of a CKD volume; a `cckd` file, and a `cfba` file, holds less than 4 GiB of compressed tracks, enough for all but a full 3390-9 |
| `--format fba\|cfba` | `cfba` | The image format of an FBA volume |
| `--compress zlib\|bzip2\|none` | `zlib` | The compression of a CCKD or CFBA image |

When the command ends without an error, the new image is on the host's disk,
of whatever format: a failure of the host (a power cut) after that does not
harm it. A compressed image is marked "opened" until all of it is there, so
that one that a failure of the host left half-written does not say that it was
closed. If the host cannot synchronize the file, the command ends with an
error. The file has the whole volume then, and Ferrite takes it, but a failure
of the host can damage it; a compressed one stays marked "opened", unless what
the volume holds was on the disk already. The message ends with the host's
error: "Input/output error" is a fault of the disk, "Invalid argument" or "not
supported" a file system that can synchronize no file, as some that a virtual
machine shares with its host.

### `ferrite dasd copy <from> <to>`

Copies a volume, also into another image format (`--format`, `--compress` as
for `init`). The target must not exist, nor its sidecar or tracks file; `init`
does not overwrite a file either. The sidecar of the home address flags is
copied, without the flags of the CE and SA tracks beyond the image; the tracks
file of those tracks is not, as a volume copied to another drive does not take
that drive's CE and SA cylinders along. With `--shadow <template>` the image
with its shadow files (as `shadow` in `emio.toml`) is copied into one image, as
Hercules' `dasdcopy ... sf=` merges them. An FBA volume is copied group by
group of 120 blocks, a group of zeros left null in a CFBA image; a CFBA copy
keeps the device header and its serial, and a plain image's copy gets the
3370's device type (X'70'), as a plain image does not tell its device. The
copy is synchronized with the host's disk as a new volume of `init` is:
delete the source only when the command has ended without an error. After
one the sidecar may not be copied.

### `ferrite dasd check <file> [--shadow <template>] [--repair]`

Checks an image: exit code 0 for a clean image, 4 with warnings, 8 with
errors, 12 if another process has it locked, as it still has after a
second's tries. A volume with a label, without a VTOC and without data, as
Hercules' `dasdinit` makes it, is a warning; where a track holds data, the
missing VTOC is an error. `--repair` writes the free space and the header of
an image that was not closed, if the check found no errors, and packs the
tracks that the run which did not close it had written and not packed any
more. It takes neither a chain nor a shadow file alone: the next run of the
CPC writes their free space and header as it ends. With `--shadow` the image
is checked with its shadow files, every track as `ferrite run` reads it (not
with `--repair`); a shadow file given alone has its tables checked. The
sidecar and the tracks files beside a CKD image are checked by the power-on
reset's rules, a stray track of a tracks file named by its cylinder and
head. An FBA image has every block read, group by group, and its volume
label told; an image larger than a 3370 is a warning. `--repair` writes the
free space and the header of a CFBA image that was not closed; its groups
are packed as they are written, so none is left unpacked.

`--repair` synchronizes the file with the host's disk before it writes
anything, and again before and after the header, which then says that the
image was closed. If the host cannot synchronize the file, the command ends
with an error, writes nothing and leaves the image marked "opened". If a
later synchronization or a write fails, the repair has begun: check the
image again.

## `ferrite import hercules <configuration> [<directory>]`

Writes a CPC directory from a Hercules configuration: `cpc.toml`,
`emio.toml`, `iocds/A0.iocp` and a profile, which `ferrite run` takes as
they are, and a `.gitignore` that holds `se.token`, the SE's token, and `logs/`. Without
`<directory>`, the configuration's name in the current directory (`tk5.cnf`:
`tk5`); the directory must be new or empty. One in `$FERRITE_HOME/cpcs/`, as
`~/.local/share/ferrite/cpcs/tk5`, is then known by its name, as the CPCs of
`ferrite cpc new` are. Each statement that is not mapped as it is, and each
device Ferrite does not model or cannot attach, is told with its file and
line (FE0602W to FE0609I, [messages](../messages.md#06-the-import)): first
what is for information, its numbers ending in I, then the warnings, W.
The files written are checked as `ferrite run` reads them, without opening
a volume.

The word `hercules` may be in any case. `ferrite import --help` says what
each operand and option is for, with an example; a line that is wrong is
answered with what is wrong and the usage (FE0001E).

The last message says whether the import succeeded. FE0601I: it did, and
with how many warnings, counted by their numbers, and the full path of the CPC
directory; its last line is the next step, the `ferrite run` command for this
CPC, and before it what may keep the CPC or its system from coming up: a port
that is taken, a file that is missing, a device to load from that is missing or
was not named. The command holds in any directory that has none of the same name in
it, as `ferrite run` takes a directory that is there first: it names a CPC of
`$FERRITE_HOME/cpcs/` by its name, another one by its full path, in quotation
marks where the shell would take the path apart. On Windows it is for
PowerShell and cmd.exe; a path with `$`, a backtick, a typographic quotation
mark or more than one `%` cannot be written for both, and the command is then
PowerShell's, and says so. FE0001E: the import failed, no CPC directory was
written, and why; so ends the import of a file that has no device statement
which Ferrite can take over, as one that is no Hercules configuration, with the
devices that were left out and why. The exit
code is 0 without warnings, 4 with them, 1 for a failure.

| Option | Default | Meaning |
|---|---|---|
| `--load <device>` | none | The IPL device, hexadecimal, for `profiles/load/default.toml`; the configuration has no IPL address. `profiles/reset/default.toml` has `load = false`, so `ferrite run` waits for the operator's `load`, as Hercules waits for `ipl` |
| `--load-at-power-on` | off | `load = true` in `profiles/reset/default.toml`: the CPC loads from the IPL device at power-on |
| `--rc <file>` | none | Hercules' run-command file (`hercules -r`): its `facility enable` and `disable` as the configuration's `FACILITY`, its `ipl <device>` (`iplc` a clear load) the IPL device and a load at power-on; `--load` names another device. Its other commands (`hao`, `pause`, `script`, `/`...) are told, not run |
| `--name <name>` | the directory's name in upper case | The CPC's name |
| `--base <directory>` | the configuration's directory or the one above it, whichever more of its files are found from | The directory Hercules runs in: the configuration's relative paths are from it |
| `--port-offset <n>` | 0 | Each port of the CPC moved by `n`, 0 to 65535, as `ferrite cpc new` moves its template's ([above](#ferrite-cpc-new----port-offset-n-or---free-ports)) |
| `--free-ports` | | Each port moved by the smallest offset at which none is another CPC's under `$FERRITE_HOME/cpcs/` or in use now; not with `--port-offset` |

The run-command file of `--rc` is read as Hercules' user documentation
describes it: a console command a line, `#` and `*` lines none, the
configuration's substitution and its `DEFSYM` symbols; its commands
come after the configuration's statements, as Hercules gives them.

The configuration is read as Hercules' user documentation describes it
(`hercconf.html`): `#` and `*` comment lines, a comment after `#` on a
statement; `INCLUDE` (from the base, else beside the file that has it;
eight deep) and `IGNORE INCLUDE_ERRORS`; `DEFSYM` and `$(NAME)` (the
symbol, else the environment variable), `${NAME}`, `${NAME=default}`,
`${NAME:=default}` (the environment variable), `$(CUU)`, `$(CCUU)`,
`$(cuu)`, `$(ccuu)` for each device; device numbers as `0C0`, `0C0.8`,
`0C0-0C7`, `0C0,0D0` and `1:0C0` (channel set 1); `attach` with a device
statement. The volumes, tapes and decks stay where they are: `emio.toml`
names them by their absolute paths, and the volumes are read only to see
their type, heads and cylinders. A CPC directory or a volume that is moved
later needs its paths in `emio.toml` edited. Print and punch files go to
`printers/` and `punchcards/` of the CPC directory.

| Hercules | Ferrite |
|---|---|
| `ARCHMODE`, `ARCHLVL S/370` | the CPC (S/370), by Hercules' names of it `S/370`, `S370` and `370` in any case; another is told, and the last statement counts. An S/370 configuration (or one without the statement) gets the facilities `mvs-assists`, `mvs-assists-3033x` and `hercules-ipm-dxr`, which Hercules' S/370 has without an option |
| `CPUSERIAL`, `CPUMODEL`, `CPUVERID` | `cpu_id` (Hercules' defaults 000001 and 0586); `model` the CPUMODEL. The version code is CPUVERID's, but 00 for `CPUVERID FD` and without CPUVERID (Hercules' default FD), told by FE0609I: FD is Hercules' own, by which a program may use Hercules' interfaces; FF and every other value as given |
| `MAINSIZE` | `storage`, at most 64 MiB, with extended real addressing (Hercules' default 2M) |
| `NUMCPU` | `cpus` |
| `SYSEPOCH`, `YROFFSET`, `TZOFFSET` | nothing: Ferrite's TOD clock is the host's time, its epoch 1900. `SYSEPOCH 1900` and a zero offset are told as of no effect (FE0603I); another epoch, or an offset, also SYSEPOCH's second operand, which Hercules takes as YROFFSET's, is told as not mapped (FE0602W): a system that wants its clock in another year is given the date at its IPL |
| `ECPSVM YES` | `vm-assist` and `vm-timer-assist`, which are not made for one CP. The assist for CP itself depends on the CP, which the configuration does not tell, and the wrong one can damage storage: the import installs none and says (FE0609I) what to add to `facilities` in `cpc.toml`, `"cp-assist", "expanded-vm-assist"` for VM/370, `"cp-assist-vmsp"` for a CP of the VM/SP line (VM/SP, VM/ESA 370); `ECPSVM NO`: none. The 3274s are D units with or without an ECPSVM statement |
| `FACILITY ENABLE` | `HERC_370_EXTENSION`: `hercules-370-extension`; `017_MSA`: `message-security-assist` and `msa-dea`; `HERC_MSA_EXTENSION_1`, `_2`, `076_MSA_EXTENSION_3`, `077_MSA_EXTENSION_4`: `msa-extension-1` to `-4`; `HERC_TCPIP_EXTENSION`: `tcpip` |
| `DIAG8CMD ENABLE`, `SHCMDOPT ENABLE DIAG8` | the facility `diag8`, `[diag8] shell`; a program's `script FILE` then runs a Ferrite script from the CPC directory, and Hercules' scripts (TK5's `scripts/shutdown`) are not converted: told (FE0609I), with a `scripts` directory beside the configuration or in the base |
| `CNSLPORT` | `[tn3270] port`, and `bind` if it names an address |
| `SHRDPORT` | `[device-server]` with its `port` and `bind = "127.0.0.1"`: another Ferrite CPC reaches the CKD drives with `ckd-remote` and the 3370s with `fba-remote`, as Hercules' clients reach its devices; the protocol is Ferrite's own, so Hercules can be neither client nor server. Each storage control of a drive with an image gets a channel-switch feature, so that its drives are served: the 2314's and the 3830's `two-channel-switch`, the 3880's `two-channel-switch-pair` (a 3370's too; not the 0671's or the 3310's, which have one path), the 3990 none (FE0609I) |
| `3215-C`, `1052-C` | the integrated console, a 3215 or a 1052 (the first one); a second one is for telnet clients, as `3215` and `1052` (FE0606W) |
| `3215`, `1052` | the backend `telnet` on the TN3270 port: `prompt = true`, as Hercules prompts, unless `NOPROMPT`; the group name of one console its `lu`, of more their `group`, which a client names by its terminal type's suffix; the client addresses are not mapped |
| `3270` | a 3278 `MODEL=2` on a 3274 D unit, always, an ECPSVM statement or not: VM/370 CE needs B units for its `MODEL=DYNAMIC` displays (with c3270 on a D unit its CP can fail with PRG006), set by hand, `model = "21B"` in `cpc.toml` ([devices](devices.md#3278-display-on-a-local-3274-unit3277-3278-3279)); the display takes its TN3270 client's size, as on Hercules (models 2 to 5 by the terminal type, `IBM-DYNAMIC` by its query reply); MVS/SP's NIP and TK5's TCAM displays (3C0-3C7) need a client of model 4 (`c3270 -model 3279-4`); the IOCP's `MODEL=` in `iocds/A0.iocp` is the size for a dynamic client without a usable size, a smaller client gets FE0504W; the group name of one display its `lu`, of more their `group` |
| `3287` | a 3287 with a `print-file` |
| `3505`, `2501` | `socket-reader` (`sockdev`) or `card-reader`, on a 2821. A configuration without a card reader or a tape, which an IOCDS needs (ICP300I), gets an empty 3505 at 0FC, or at another free address, told by FE0609I; the system need not know it |
| `3525`, `1403`, `3203`, `3211` | `punch-file`, or `socket-punch` (`sockdev`) with its `port`, whose client has to connect again for each deck; `print-file`; the 3211 on a 3811, the 3203 on a 3203 as a model 5; the 1403 with the UCS feature (`ucs = true` in `cpc.toml`, FE0609I) |
| `2314`, `3330`, `3340`, `3350`, `3375`, `3380`, `3390` | `ckd` on the storage control of [devices](devices.md#dasd), or `ckd-remote` for a drive of another CPC's device server, `host:port:devnum` or an address alone (`server` the host and port, 3990 if not given; `device` the drive's number there if it is another); the 3340 on a 3830, on a 3880 with `cu=3880`, the model by the image's size; the 3375 on a 3880; the 3380 on a 3990 with `cu=3990`, more than the model A's 887 cylinders, or as a drive of another CPC's device server without `cu=` (its model is the server's image, which the import does not see, and the 3990 attaches every 3380 model; FE0606W), the 3390 on a 3990 always; a 3330 of more than 411 cylinders `MODEL=11`. Without `cu=`, a 3350's or a 3390's storage control is told (FE0609I), as Hercules then attaches the 3350 to a 3830 and the 3390 to a 2107. `sf=` is `shadow`, `ro` with it `readonly`; `ro` without `sf=` is `readonly` alone, a read-only drive whose image is never written (told by FE0609I). A 3880 has the drives of one of its storage director's options, which "are mutually exclusive on a storage director" (GA26-1661-9 p. 1-2): the 3340; the 3330 and 3350; the 3370; the 3375; the 3380. The power-on reset refuses two options on one 3880 control unit |
| `3370`, `0671`, `9332`, `9335`, `9336`, `3310` | `fba`, the 3370, the 0671 and the 3310 on a 3880, the 9332, 9335 and 9336 on a 6310 (the model by the image): a plain image with Hercules' `origin` and `numblks` as `origin` and `blocks`, several 3370s of one file each with blocks of its own; a CFBA image whole, `sf=` its `shadow` and `ro` with it `readonly`; `ro` without `sf=` `readonly` alone, a read-only 3370, where Hercules refuses `ro` for an FBA device (told by FE0609I); the model by the image's blocks. Not attached, and told (FE0608W): an image larger than the A2 (`numblks` takes a part of a plain one), what Hercules refuses too, `origin` or `numblks` for a CFBA image and `sf=` for a plain one, and a part of a plain image that overlaps another 3370's. `cu=` other than the type's control unit is told (FE0606W). A 3370 of another CPC's device server, `host:port:devnum` or an address alone, is `fba-remote` on its 3880, which needs no feature here (`server` and `device` as for `ckd-remote`; the model by `MODEL=` or the server's blocks). Hercules takes only `host:port` for an FBA device (HHC00501E); Ferrite takes either form, told by FE0609I. The drive's `sf=`, `ro`, `origin` and `numblks` are the server's (FE0602W). The other FBA drives of a device server are not attached (FE0604W) |
| `3420`, `3410`, `3480` | `tape` (`*`: no tape), the 3420 and 3410 on a 3803, the 3480 on a 3480 control unit |
| `CTCE`, `CTCT`, `CTCI` | `ctce`, `ctct` (both addresses of the pair), `ctci` with a `[network]` |
| `2703` | `lnctl=bsc`: `bsc-line` (`dial=no` a leased line); `tele2`: a TWX `telnet-line`; `ibm1`: a 2741 `telnet-line`; `[device."nnn"] terminal_control` |
| `TCPNJE` | `tcpnje` on a leased BSC line |

A disk whose files collide with another disk's is told and left out
(FE0608W), as `ferrite run` would refuse it: a file that one of them
writes and the other opens, by the files `ferrite run` opens for each (the
base, the shadow files read, the one written or made new), such as a base
that both write while it has no shadow file, or a new shadow file of one
template; several 3370s on one plain image write it in parts of their own.

Not mapped, and told: the 3705 (not planned), and the other types Ferrite
does not model are in the IOCP and not attached (FE0604W, FE0103W at
power-on); Hercules' own devices (`SYSG`, `LCS`, `QETH`, `PTP`, the HIM
devices) are left out. A volume with shadow files (`sf=`) is attached with
them, as Hercules has it: the writes go to the highest shadow file there is;
with no shadow file yet, with `ro` to a new one, without `ro` to the base,
as on Hercules. Which shadow files are read, and where the writes go, is
told (FE0609I), and a missing directory of the shadow files (FE0608W). A
drive of another CPC's device server (`host:port:devnum`) is told (FE0609I):
its server is to be powered on first, as the client reads the drive's type
and geometry at its own power-on reset (FE0111I there, then FE0217I here). A
volume `ro` without `sf=` is attached read-only (`readonly`): its image is
read and never written, as Hercules keeps it, and a write is rejected as by
the drive's Write Inhibit switch (FE0609I). A file that is not there or not
of the device's type is told (FE0608W). The choices the configuration does
not settle are told (FE0609I): the displays' model 2 and where MVS/SP and
TK5 need 4, the 3274 D or B units, the facilities of Hercules' S/370, the
assist for CP that `ECPSVM YES` leaves open, the 2703's 2741 Break and Autocall
features where it has 2741 or switched BSC lines (Hercules' 2703 takes Break
and Dial), the binding to `localhost`. The ports Ferrite listens on are tried:
one taken by another device of the import, or not free on this host, is told
(FE0607W); a port of the configuration is kept, else Ferrite's default. With
`--port-offset` or `--free-ports` the ports are tried where they are moved
to: FE0839I lists them, from and to, the SE's own too, and FE0838W names
those that are another CPC's of `$FERRITE_HOME/cpcs/` or not free, and each
moved `lport` whose partner is elsewhere and is to follow. The other
messages name the configuration's ports. A listener binds the address
the configuration names, else `localhost`, which is 127.0.0.1 and `::1`, or
127.0.0.1 alone for a `ctce`, `ctct` or `tcpnje` (Hercules listens on all of
the host's): `[tn3270] bind` in `cpc.toml` and the `bind` of a `socket-reader`,
`telnet-line`, `bsc-line`, `ctce`, `ctct` or `tcpnje` entry in `emio.toml`
widen it.

## `ferrite facilities [<cpc-directory>]`

Lists the facilities, a line for each: its name for `facilities` in
`cpc.toml`, its state (`standard`, `optional` or `absent`), with a CPC
directory whether its `cpc.toml` installs it, and what it is called.
Below it are the facilities it requires, those it includes and those it
cannot be installed with, and with a CPC directory the one that brought
it, where it was installed with another. What each facility is:
[facilities](facilities.md).

## `ferrite --help`

Prints the build's line, as [`ferrite --version`](#ferrite---version), and
below it the commands, on standard output, with exit code 0; `-h` is the
same as `--help`. After a command, `ferrite <command> --help` prints
that command's own lines, for `cpc`, `image`, `templates`, `systems`,
`dasd` and `import`, and the whole for the others. It counts at any
place of the line, and nothing else is then done. A line that is wrong,
as `ferrite` alone, is answered with the same as FE0001E, on standard
error, with exit code 1.

## `ferrite --version`

Prints the build's line and ends; `-V` is the same as `--version`. The
line is the one that `ferrite run` and `ferrite cpc` say first
(FE0004I), so that a log names the binary that wrote it:

```text
ferrite 1.3.0 (43a8c87, x86_64-unknown-linux-gnu, rustc 1.89.0)
```

The package's version, the commit's short hash, the target and the
compiler. `-dirty` after the hash says that a source of the build (a
manifest, the lock file, a build script or a file under a member's
`src`) differed from the commit or was not in it; without a git
checkout, as from a source archive, the hash is `commit unknown`.

## Operator commands of `ferrite run`

Typed at the input line, or on standard input with `--plain`; `help`
lists them, and `help COMMAND` shows one with examples. A CPU address is hexadecimal; without one a command acts as
its line says. What is typed most has [short forms](#short-forms).

| Command | Meaning |
|---|---|
| `/<text>` | A line for the integrated console (a 3215), ended with END; `/` alone: END without text; while a line typed before has not been read, REQUEST is pressed again and the line waits behind it (FE0510I), up to 16 |
| `cancel` | CANCEL at the integrated console: the read that waits ends with unit exception (an asterisk printed); with none waiting, REQUEST is pressed and the next read ends so (FE0502I); over telnet, INTERRUPT PROCESS or BREAK; with a line held for the next read, CANCEL replaces it and the lines behind it stay (FE0510I names the line dropped) |
| `start [cpu]` | Start the CPU; without an address the CPUs the operator stopped (else CPU 0), a compare's stop counting as the operator's. At the rate control's instruction-step position (`rate step`) the CPU stays the operator's, so that the next `start` takes it again. Refused for a CPU in the check-stop state, where the start key is not effective (GA22-7000-10 p. 11-11) |
| `stop [cpu]` | Stop the CPU; without an address all CPUs but those in the check-stop state; refused for one in it |
| `restart [cpu]` | PSW restart (CPU 0 without an address). A CPU stopped at the rate control's instruction-step position (`rate step`) takes the restart interruption and one instruction and stops again |
| `interrupt [cpu]` | The interrupt key: an external interruption (CPU 0 without an address) |
| `checkstop [cpu]` | The CPU enters the check-stop state, as a machine malfunction would put it there (CPU 0 without an address; FE0226W): it executes nothing and takes no interruption, its timers stand, its channel set's I/O goes on, and the other CPUs get a malfunction alert (X'1200'). A CPU reset leaves it (`reset normal`). Not through DIAGNOSE X'008' |
| `load [profile] [clear\|normal] [stop] [noscript]` | Load (IPL) by a load profile; without a name `--load`'s, else the reset profile's, else `default`. `clear` or `normal` presses the load-clear or the load-normal key for this one load instead of the profile's `clear`. Either load also resets every device, as a system reset does: what was typed ahead at a console is dropped, a switched line is hung up, a TCPNJE connection is closed and reservations end; mounted tapes keep their position, a deck its next card, and TN3270 sessions stay. `stop` makes this one load a load and stop, as the profile's `stop`: CPU 0 stopped after the new PSW is loaded, until `start`. `noscript` leaves the profile's `script` out for this one load (below). These words come after the profile's name, in any order, each once; a single word `clear`, `normal`, `stop` or `noscript` is such a word and loads by the default profile, not a profile of that name. The load ends the load script that runs, and starts its profile's, unless a script gave the `load` |
| `reset normal\|clear` | System reset, normal or clear; clear is the clear reset the load-clear key performs too, and makes new wrapping keys of the message-security-assist extension 3. It ends the load script that runs (FE0316W) |
| `mount <device> <file> [binary] [noeof]` | Place a deck in a reader (text or binary) and press End of File (`noeof`: more decks follow) |
| `mount <device> <file> [ro]` | Mount a tape (`ro`: without a write ring) |
| `unmount <device>` | Unload a tape |
| `offload <device>` | The usage counts of the disk at that address owe an offload (FE0229I), as if a count had reached its width: a simulation, not an operator action of the 3830 or the 3880. The next START I/O on that path meets unit check alone, the counts in format 6 in the sense bytes; the counts stay as they are; on the 3310 message 6. An alternate path's address names that path, on the 3880's drives and the 3370; the 3830 and the other FBA drives keep one set for every path. Refused (FE0230W) for the 2314 and the 3990, whose storage controls keep no counts, for a drive of another CPC (`ckd-remote`, `fba-remote`) and for anything not a disk. A system reset (`reset normal\|clear`, a load) keeps the counts and names each drive that owes an offload or has a count within reach of its width (FE0231W). Not through DIAGNOSE X'008' |
| `fault <device> <cyl> <head> ha\|<record> count\|key\|data KIND [times N] [at D] [pattern HEX]` | An error of the medium on the disk at that address (FE0232I): in the home address of the track, or in the count, key or data area of its record, on the physical track, so a fault on a defective track does not act where the storage control reaches the alternate instead. `<record>` is the record's place on the track (0 is R0, 1 the first record after it), or `id HH`: each record of the track whose count area has the record number X'HH' (the R of its CCHHR; one or two hexadecimal digits, written as two), wherever it is on the track, so that the fault goes with the record where a format write moves it. `id 0` is R0 where R0's number is 0; the home address has no ID. Like a fault by place, a fault by ID acts on the track it names only, not on an overflow record's segments on the next tracks; where both name the same area of a record, the one by place acts. This `id` names a record; the 3370's (next row) is a block's ID field. KIND is `correctable` (with `at` the first byte in error within the area, 0 without, and `pattern` the bits in error, X'80' without, at most three bytes on the 3330, 3340, 3344 and 3350, two on the 3375 and four on the 3380 and the 3370), `temporary` (a read of the area fails, the next succeeds) or `permanent`. `times N`: it acts N times (a temporary fault: N failing reads), and is gone; without, until cleared. A fault acts where the drive reads its area, as `docs/reference/devices.md` says per storage control; a new fault at the same place and area replaces the one there. The faults are kept over every system reset and lost at the end of the run. Refused (FE0235W) for a 3390, the 0671, the 3310 and the 933x, a drive of another CPC and anything not a disk, and for a correctable fault on the 2314 or, except on the 3330, 3375 and 3380, outside a data area. Not through DIAGNOSE X'008' |
| `fault <device> block <n> id\|data KIND [times N] [at D] [pattern HEX]` | The same on the 3370, in the ID field or the data field of block `n` (the device's own block numbers, from 0): a data field's fault acts where a Read, Read IPL or Read Replicated reads the block, an ID field's where any read or write reaches the block. A block flagged by Format Defective Block goes to its alternate, so its faults no longer act. `correctable` only in a data field (the ID field has a check byte and no correction code). A block has no record ID: `block <n> id HH` is refused (FE0235W) |
| `fault <device> [clear [<cyl> <head> [ha\|<record> [count\|key\|data]] \| block <n> [id\|data]]]` | Without more, the faults set on the disk (FE0233I); `clear` clears them all, or those at the place given (FE0234I): a record by its place clears the faults set by that place, `id HH` those set by that ID, the track alone both |
| `status [cpu]` | Each CPU's state (`check stop` for the check-stop state), PSW as the CPU holds it (in the BC mode with its interruption code: after a load, the load's I/O address), and rate control (`rate process` or `rate instruction step`), `test` while its test indicator is on (a compare names the CPU, or its rate is step; GA22-7000-10 p. 12-5), and the steps: the instructions that all CPUs executed since the power-on reset, each once, whether it completed or ended in a program interruption. An interruption taken between instructions, the wait state and the stopped state add none, so that a start at instruction step adds one, or none where the CPU is in the wait state. The window's state line shows `(test)` after such a CPU's state |
| `maxrates` | The highest rates since the power-on reset (FE0324I), each with the time it was reached, in the host's time zone: the instructions of all CPUs together, in millions a second, which are the steps of `status`; and the I/O operations a second, the starts of the devices' channel programs, which `io/s` of `ferritectl status` counts. Each is measured over one second, always, so that two runs or two hosts can be compared: the CPC reads its counts once a second from the power-on reset on. Where the host holds the process back or pauses it, that second is longer and the rate is over all of it, so that a pause lowers a rate and never raises it; nor does a computer that sleeps raise one. The second under way counts when it is over. A load and a system reset keep the values; only a power-on reset, a new run among them, begins anew. Where the host gives no thread to measure them, as at its limit of threads, the CPC runs without them and `maxrates` says that it keeps none |
| `compare instruction\|store\|fetch\|any\|io ADDR [logical\|real\|absolute] [stop [all]\|trace] [cpu N]` | An address compare (FE0317I names its number, 1 to 8; GA22-7000-10 p. 12-1). `instruction`: the fetch of an instruction's first byte at ADDR, which must be even; the stop comes before the instruction, and the next start executes it without matching it again. `store` and `fetch`: the CPU's operand references, an operand that an instruction designates by its real address (IPTE's page-table entry, TEST BLOCK's block, DIAGNOSE X'008''s text and response) at that address in every space, and the implicit ones: an interruption's old PSW and codes, store status, the CSW, the stores of a DAS trace entry; the new PSW, the CAW, a DAS trace entry's fetches of the designation and header; the interval timer's update at location 80, a fetch and a store; and the references of the VM, STBA and CP assists to real storage, of CP's and the virtual machine's control blocks and tables too. `any`: all three. `io`: a channel's transfer of data either way, its CCW and IDAW fetches, by the device's channel program (no CPU makes the reference); absolute only. A reference matches when the byte at ADDR is one of those it references; DAT's and DAS's fetches of their tables and the storage keys never match. `logical` (the default but for `io`) is the address as the program uses it, translated where DAT is on; `real` before prefixing; `absolute` after it. ADDR is 24 bits; `real` and `absolute` take 26 where the CPC has extended real addressing. `stop` (the default) stops the CPU that made the reference, at the end of its instruction or unit of operation, or for `instruction` before it; `stop all` every CPU; `io`'s stop stops the CPU of `cpu N`, or every CPU, each at the end of its instruction, the START I/O that runs the program included (FE0236I, FE0237I). `trace` writes an entry to the trace (`display trace`) and goes on. `cpu N`: only that CPU's references (for `io`: the CPU it stops). The compares are kept over every reset, the load's included, and end with the run; a load profile's script may set them before the system's first instruction. Not through DIAGNOSE X'008' |
| `compare off [N\|all]` | End the compare N, or every compare |
| `compare` | The compares, by number, with their matches since each was set |
| `rate step\|process [cpu N]` | The rate control of the CPU, or of each CPU (FE0318I): at `step`, each start function (`start`, SIGNAL PROCESSOR's start) executes one instruction, or one unit of operation of an interruptible one, and the CPU stops again after the pending interruptions are taken, without an instruction in the wait state (GA22-7000-10 p. 12-4); FE0211I then shows the PSW, the instruction and its registers ([below](#what-an-instruction-step-shows)). A CPU takes a change at its next start. Kept over every reset; a load at `step` ends in the stopped state, as a load and stop does. A restart of a stopped CPU at `step` takes the restart interruption, executes one instruction and stops again, as a start does. Not through DIAGNOSE X'008' |
| `display storage absolute\|real\|virtual ADDR[.LEN] [cpu N]` | Storage in hexadecimal and EBCDIC (real: by the CPU's prefix; virtual: by its CR0 and CR1). LEN is hexadecimal, X'40' without one and at most X'1000'; `ADDR LEN` is the same as `ADDR.LEN` |
| `da\|dr\|dv ADDR[.LEN] [cpu N]` | `display storage absolute`, `real` and `virtual`: `da 0.100`, `dr 412ac.20`, `dv 201f0.8 cpu 1` |
| `display key ADDR[.LEN]` | The storage keys of the 2K blocks; LEN is hexadecimal, X'1000' without one, also `ADDR LEN` |
| `display psw\|gpr\|cr\|fpr\|prefix\|timer\|ckc [cpu N]` | A CPU's register (CPU 0 without an address); `psw` as store status stores it, in the BC mode with the interruption code zero, so after a load without the I/O address that `status` shows; `fpr` shows registers 0, 2, 4 and 6, and in three more lines the other twelve when the facility `basic-floating-point-extensions` is installed, and the floating-point-control register in a line `FPC` when `binary-floating-point` is |
| `display cpu [N]` | All of a CPU, or of each CPU |
| `display trace [N]` | The last N entries of the compares' trace (20 without N), oldest first, a line each: the sequence number, over all CPUs and channels; the compare; `CPU n` or `device [s:]ddd` (its channel set where not 0); the reference (`instruction`, `fetch`, `store`, `implicit-fetch`, `implicit-store`, `io-read`, `io-write`, `ccw`, `idaw`); the address in the compare's space; and for a CPU its PSW and general registers before the reference. The trace keeps the last 20,000 entries of the configuration, over every reset, until the end of the run |
| `alter storage absolute\|real\|virtual ADDR HEX [cpu N]` | Store the bytes HEX (hex digits, in one or more words) from ADDR, at most X'1000'; only with every CPU stopped (FE0300E otherwise); not subject to key or low-address protection; real addresses by the CPU's prefix, virtual ones by its CR0 and CR1, each address mapped before a byte is stored, so a command that fails changes nothing; the storage keys stay as they are, and every CPU's TLB is cleared after it; FE0315I gives the number of bytes in decimal |
| `aa\|ar\|av ADDR HEX [cpu N]` | `alter storage absolute`, `real` and `virtual`: `ar 54B200 4040c1d900` |
| `alter key ADDR KEY ...` | Set the storage key of the 2K block that holds ADDR, and with more than one KEY those of the blocks after it, a KEY for each, 32 at most: `ak 20000 F8 F8` sets both keys of the 4K at X'20000'. ADDR is absolute, as for `display key`: with a prefix, a program's page 0 is not absolute 0. KEY is two hex digits, the whole key as SET STORAGE KEY takes it: the access key, then the sum of 8 for fetch protection, 4 for the reference bit and 2 for the change bit (GA22-7000-10 pp. 3-6, 12-2); an odd second digit is refused, as the last bit is no part of a key. Only with every CPU stopped (FE0300E otherwise). A command that fails, as for a block beyond storage, alters nothing; FE0323I shows the keys altered as `display key` does, and the CPUs find them when they start. With the facility `storage-key-4k-byte-block`, one KEY sets its whole 4K block; two KEYs for one 4K block may differ in the reference and change bits, as `display key` can show them, and are refused if they differ in the access key or fetch protection. Not through DIAGNOSE X'008' |
| `alter psw\|gpr\|cr\|fpr\|prefix\|timer\|ckc [R] HEX ... [cpu N]` | Alter a stopped CPU's registers (CPU 0 without an address; FE0300E for a CPU that is not stopped, the check-stop and the load state included), from register R (0 without; for `fpr` in decimal, among those `display fpr` shows), a value for each in turn: 8 hex digits for each GPR and CR and for the prefix, 16 for the PSW, each FPR, the CPU timer and the clock comparator, the 16 also in two words of 8 as `display` shows them. Each register is set as the instruction that sets it: the prefix as SET PREFIX (bits 8-19; FE0300E when its area lies beyond storage), a CR as LOAD CONTROL (the TLB cleared when CR0's translation format changes), the CPU timer and the clock comparator as SET CPU TIMER and SET CLOCK COMPARATOR; the PSW is stored as given, and one that is not valid is an early specification exception at the next start. A command that fails alters nothing; FE0322I shows the registers altered with what they hold after it. `timer` and `ckc` go beyond the manual's list (GA22-7000-10 p. 12-2). Not through DIAGNOSE X'008' |
| `store status [cpu N]` | Store a stopped CPU's status at X'D8'-X'1FF' |
| `dump FILE` | All of storage to FILE, the keys to FILE.keys, the CPUs' states to FILE.txt (`FERRITE DUMP 1`), and the compares' trace, when it has entries, to FILE.trace (`FERRITE TRACE 1`, a comment line, then `display trace`'s lines); FILE relative to the CPC directory |
| `script FILE` | Run the steps of FILE in the background (below) |
| `sh COMMAND` | A host shell command, `sh -c` in the CPC directory, with `[diag8] shell = true` in `cpc.toml`: its output and exit status when it ends (FE0313I); `ferrite run` goes on meanwhile |
| `help [COMMAND]` | The commands, a line each with its short forms; with COMMAND that command's syntax, its operands with what holds without them, its short forms and examples to copy: `help compare`, `help display storage`, `help dr`. A first word that several commands have shows each of them (`help display`). What follows the command is ignored, so that `help` can be put before a line that was refused. A word that is no command is refused (FE0300E). Under `ferrite run` a program may give it too, also for the commands that DIAGNOSE X'008' refuses |
| `quit` | End, closing all media; typed by a person while a system is up, it asks once (FE0221W): `quit` again ends (above) |
| `quit force` | End at once, closing all media, without the question |

### Short forms

| Short | Full | | Short | Full |
|---|---|---|---|---|
| `d` | `display` | | `da` | `display storage absolute` |
| `a` | `alter` | | `dr` | `display storage real` |
| `c` | `compare` | | `dv` | `display storage virtual` |
| `s` | `start` | | `aa` | `alter storage absolute` |
| `h` | `help` | | `ar` | `alter storage real` |
| `dk` | `display key` | | `av` | `alter storage virtual` |
| `dp` | `display psw` | | `dg` | `display gpr` |
| `dc` | `display cr` | | `df` | `display fpr` |
| `ak` | `alter key` | | | |

These operands have one too, each in its place alone, after the full
command or its short form:

| Short | Full | Where |
|---|---|---|
| `s` | `storage` | the first operand of `display` and `alter` |
| `a`, `r`, `v` | `absolute`, `real`, `virtual` | after `storage` |
| `i`, `s`, `f` | `instruction`, `store`, `fetch` | the first operand of `compare` |
| `a`, `r`, `l` | `absolute`, `real`, `logical` | after the address of `compare` |

So `d s r 412ac.20` is `dr 412ac.20`, and `c i 201f08` is
`compare instruction 201f08`. In any other place a letter is what it was:
`da a` shows storage from the address X'A' on.

A short form does what its full form does, with the same messages, also in
a script, in `ferritectl do` and through DIAGNOSE X'008', and in any case
of the letters. The table is fixed: other beginnings of a command are not
taken. The other commands have no short form on purpose, as they end or
disturb a system or are rare; `q`, which is QUERY to CP, is none.

### What an instruction step shows

At the instruction-step position of the rate control (`rate step`) each
start ends with FE0211I. Its first line has the PSW; the lines after it say
what the CPU did in the step:

```
FE0211I the CPU stopped, instruction step, PSW 070C2000 00201F0C
        201F08  5820C010      L     2,16(0,12)
        GPR 2 00000000 -> 00012340  12 00205000
```

- **The instruction:** its address, its 2, 4 or 6 bytes and its name with
  the operands, their numbers in decimal, a byte of the instruction itself
  as `X'40'`. The address is that of the PSW, a virtual one where DAT is on.
  The bytes are those that the CPU executed, also where the program has
  changed the storage since. An operation code that Ferrite does not know
  has `?` for the name, and so has X'83', DIAGNOSE, for which there is no
  mnemonic. X'84' and X'85' are WRD and RDD, but BRXH and BRXLE
  with the facility `immediate-and-relative`. The target of an EXECUTE has a
  line of its own after the EXECUTE, as it was executed, with the bits that
  the EXECUTE changed.
- **The registers** that the instruction used or changed: `GPR`, the general
  registers, `CR`, the control registers, and `FPR`, the floating-point
  registers, each kind on lines of its own, at most four registers to a
  line. A register is its number, in decimal, and its value; one that
  changed has the old and the new value and comes first. A register loaded
  with the value it had is one that was used.
- **The interruptions** that the CPU took, a line each with the new PSW, in
  their order: those that were pending before the instruction, and after it
  its own and those that it let in. The code is the interruption code, that
  of an I/O interruption the device's address:
  `external interruption 1004, new PSW 000C0000 00000300`.
- **No instruction:** `no instruction executed, wait state`, when the PSW is
  a wait state's; an interruption that the CPU took all the same is shown
  before it. It is said too when the fetch of the instruction caused a
  program interruption, or the VM assist reflected the page fault of the
  fetch to a virtual machine. Where it reflected that of an operand, the
  instruction is shown, and `not completed, page fault reflected to the
  virtual machine` after its registers.

The registers used are those that the instruction's fields name, without a
base or an index register 0; the whole range of a LOAD or STORE MULTIPLE
and of a LOAD or STORE CONTROL, both registers of a pair, and those that an
instruction uses without naming them, as TRANSLATE AND TEST does registers 1
and 2. Not shown, unless they changed, are the registers that DIAGNOSE and
the instructions of the assists (operation codes X'E5', X'E6' and X'75')
use beside their fields, and the control registers that take part in the
translation of an address or in an authorization. The contents of storage
operands are not shown; `display` shows them.

With more than one CPU each has its own FE0211I, which names it. A step that
an address compare ends has none of these lines: the CPU stops with FE0236I
or FE0237I, which name the compare.

`ferritectl` shows the same lines below the CPUs, in its answer to `do ...
start` and in `status`, `cpus` and `images`, as long as the CPU is stopped;
the SE API has them as the CPU's `step`.

### Scripts

`script FILE` runs FILE, relative to the CPC directory, a step a line, in
the background: `ferrite run` takes commands meanwhile, and a DIAGNOSE
X'008' that starts a script completes at once. Leading and trailing blanks
are ignored; each step is shown as it begins (FE0311I).

| Step | Meaning |
|---|---|
| a command, or `/text` | As the operator types it; a command that fails is shown and the script goes on. A script may give every command, also those DIAGNOSE X'008' may not |
| `pause N` | Wait N seconds, a decimal fraction allowed |
| `wait TEXT [SECONDS]` | Wait until a line that contains TEXT (ASCII case ignored) has been shown since the last command before it began (before the first command: since the script was started). A pause or a wait between does not move that beginning: a reply to the command counts however soon it comes, and two waits after a command see its lines in either order. What counts is what the integrated console printed (not what was typed) or a message of Ferrite's, but not those of the scripts and of DIAGNOSE X'008'. TEXT in double quotes may end with a number; unquoted, a last word that is a number is SECONDS. Without SECONDS as long as it takes; when SECONDS pass first, the script ends (FE0312E) |
| `reply TEXT ANSWER` | From here to the script's end, while it pauses or waits, answer each question the system asks that contains TEXT (as in `wait`; in double quotes if it has blanks) with ANSWER, the rest of the line: a question MVS numbers, as `*00 IKT010D ...`, gets `/R 00,ANSWER` (FE0311I tells it). For a question that comes only at times, which a `wait` would wait for in vain. It is answered once, and the beginning of a wait stays where it was |
| empty, or `#` first | Nothing |

### Load scripts

A load profile's `script` ([configuration](configuration.md)) is a script
that answers the questions the system asks at its IPL, such as VM/ESA's
"Change TOD clock" and "Start ((WARM|CKPT|FORCE|COLD)...", so that
`ferrite run` alone brings the system up. It is console automation of the
service element's, never of the CPC's: its steps go to `ferrite run` as
the operator's.

- **When:** the file is read for each load that runs it, before the load
  begins (an edit counts at the next load), and the script starts once the
  load has been initiated (FE0311I
  `load profile P: script F started, N steps`). Its waits look at what was
  shown from before the load on, as from a first command, so a question
  the system asks at once counts. A load and stop starts it too; its waits
  wait while CPU 0 is stopped.
- **Which loads:** the load during activation and `load` at the prompt.
  Not with `--no-script` (the activation's load) or `noscript` (one load
  at the prompt); not for a `load` that a script gives, which drives the
  console itself. A load by device number without a profile (none yet)
  runs none either.
- **The steps:** those of `script FILE` (above), but not `load` (the
  load has been initiated when it starts; a load would end it and load
  again) and not `script` (a script it started could load and so start it
  again). A file that cannot be read or parsed, or that has one of these,
  does not start (FE0312E), and the load goes on without it.
- **Its end:** at its end (FE0311I), or when a wait times out (FE0312E):
  the run goes on, and the operator answers at the console. A new load
  ends it before the load begins, a system reset (`reset normal|clear`)
  and the end of the run end it (FE0316W); a line it gave that is still
  on its way then is dropped. The load's own reset does not end the
  script that load starts.
- **A re-IPL the system does itself** (CP's `SHUTDOWN REIPL`, an
  automatic restart after an abend) is no load of Ferrite's: it ends no
  load script and starts none. A load script still waiting then goes on,
  and may answer the new IPL's questions until it ends or a wait times
  out.
- FE0302I tells what the load did with the script: `, script F` when it
  started it, `, without its script` when the profile has one that this
  load left out or that did not start.

Scripts started by `script FILE` or by DIAGNOSE X'008' are no load
scripts: a load or a reset does not end them, and a script that loads
goes on after its own load.

Under `ferrite se`, scripts and load scripts run in the SE as its jobs
(`runScript`, `load` and `activate`; see `ferrite se` above), and end
with it.

### DIAGNOSE X'008'

With the facility `diag8` ([configuration](configuration.md#diag8)), a
program in the supervisor state gives these commands by DIAGNOSE X'008',
as under VM it gives CP's: `83 Rx Ry 0008`, the code the halfword of bytes
2-3. Rx holds the real address of the command text (EBCDIC, commands
separated by X'15'), Ry its length in bits 8-31, at most 240; Ry zero, or
any zero length, is no operation. X'40' in Ry's high byte asks for a
response buffer: its real address in Rx+1, its length in Ry+1, at most
8192; Rx and Ry neither consecutive nor the same nor R15. Otherwise, a
length beyond the limits, or a code other than X'0008', is a specification
exception; the operands are accessed with the PSW key (protection,
addressing).

The commands are carried out in order, each shown first (FE0309I),
until one fails; Ry gets the return code: 0, or the number of the error
message of the command that failed (300 for FE0300E, 310 for FE0310E,
314 for FE0314E), or the exit status of `sh` when it is not 0. With a
buffer, the commands' messages go to it, a line each as `ferrite run`
shows them (`sh`: its output as written), each line ended by X'15', only
whole lines; condition code 0 when all fit, Ry+1 the response's length;
condition code 1 when not, Ry+1 the bytes that did not fit. Without one,
the messages are shown and the condition code is unchanged.

Through DIAGNOSE X'008' the commands that control the machine (`quit`,
`load`, `reset`, `restart`, `start`, `stop`, `interrupt`, `checkstop`,
`offload`, which makes a disk present a unit check, `fault`, which
gives a disk errors of the medium, `compare` and `rate`, which stop
CPUs, and `alter`, which needs every CPU stopped) are refused, by their
short forms too (`s`, `c`, `a`, `aa`, `ar`, `av`),
as Hercules refuses its own (its NODIAG8 group), and a path (`mount`,
`dump`, `script`) must be relative and stay inside the CPC directory
(FE0310E); a script it starts may give them. The CPU waits while the
commands run, and while a shell command runs; meanwhile it takes the
operator's commands for it (`display`, `store status`).

Under `ferrite se` a program gives `script FILE` alone, with which a
system shuts itself down (MVS/CE's `S SHUTDOWN`, TK4-'s and TK5's
`SHUTDOWN`). The SE runs the script as `runScript`'s job, with what a
script may do there (`ferrite se`, above): a program starts only a file of
the CPC directory, which the CPC's user put there, and no host command.
FE0311I names the CPU that started it; the job has no acting user.
DIAGNOSE completes once the job has started, with that message as its
response. The lockout of disruptive tasks does not touch it, as it is no
console's task. Every other command is refused with the return code 810,
and so is a script while another disruptive job runs, as a load whose
script still runs; 300 and 310 are as above, 300 also for a script without
a step. FE0810E says each failure.

## `ferritectl`

The SE API's command-line client: it reads and changes one SE through its
API ([openapi.yaml](../se-api/openapi.yaml)), over TCP to the SE's host
and port. `ferritectl --help` lists the commands, below the line of
`--version`; `ferritectl` alone, a usage error, says that line too, on standard
error. The options stand before
or after the command, as `--name value` or `--name=value`, each at most
once; after `--`, every word is the command's
(`ferritectl do MVS1 -- /D --X`).

The SE is the one `--se` names, else `FERRITE_SE`'s, else that of the CPC
the command names: by the CPC's entry in `~/.config/ferritectl/cpcs.toml`
(on Windows `%APPDATA%\ferritectl\cpcs.toml`;
[configuration](configuration.md#ferritectls-cpcstoml)), then by the
record of an SE of the user's that runs on this host
([above](#the-record-of-an-se-that-runs)), so that a CPC whose SE was
started here needs no entry. There is no default address. Where nothing
names the CPC, the command is not sent (exit code 3), and the message says
where `ferritectl` looked and which CPCs it knows; for a CPC in
`$FERRITE_HOME/cpcs/`, or one whose SE has left a record, that its SE does
not run, and the `ferrite se` command that starts it.

The name is found in any case, `mvs1` for `MVS1`, also by an SE that `--se`
or `FERRITE_SE` names. Only a first word of `do` that can be the command's
too is a CPC as written alone: `do store status` is no CPC `STORE`'s.
The same name at two SEs, two that run here or an entry's and one that
runs here, also where they differ only in case, is refused with both named
(exit code 2): `--se` names the one that is meant. An entry and a record are one SE where they have the same
address or the SE at both says the same instance; an entry's SE that does
not answer while one of that name runs here is not replaced by it (exit
code 3).

The CPC may be left out where no other word follows it:

- With `--se` or `FERRITE_SE` it is the SE's only CPC, which `ferritectl`
  asks the SE for. An SE with several is exit code 2, naming them.
- Else it is the only CPC known, for a command that only reads, and
  standard error says so: `ferritectl: at VM1's SE, the only one known`. A
  command that changes something (`activate`, `do stop`, `do /D A,L`,
  `cancel`) names its CPC or its SE, as does every command where several
  are known (exit code 2).

A CPC that is given with `--se` or `FERRITE_SE` is a check: the SE refuses
one it does not have (exit code 1). `job`, `jobs`, `cancel`, `version`,
`host` and `systems`, which are the SE's own and no CPC's, take a CPC to
name its SE by; with an SE named as well, `ferritectl` asks that for its
CPCs first, so that `cancel MVS1 7` cancels no other SE's job 7.

`cpcs.toml` is read for a CPC's name, and with `--se` or `FERRITE_SE`
where neither `--token-file` nor `FERRITE_SE_TOKEN` gives the token; one
that cannot be read is exit code 2 with its error. An SE not reached
names where its address came from: `ferritectl: not sent, nothing done:
…; the SE 127.0.0.1:40123 is from VM1's entry in
/home/ferrite/.config/ferritectl/cpcs.toml`.

Every request presents the SE's token ([the SE API's
token](#the-se-apis-token)): that of the file `--token-file` names, else
the SE's own, so that no SE gets another's:

- to an address of `--se` or `FERRITE_SE`, `FERRITE_SE_TOKEN`; else the
  `token_file` of the entry in `cpcs.toml` with the same address; else,
  where it is the address of an SE of the user's that runs on this host,
  or `localhost` with its port where it is on a loopback address, the
  token in its CPC directory;
- to the SE of a CPC's entry, the entry's `token_file`, relative to the
  directory of `cpcs.toml`, as
  [`login`](#ferritectl-login-hostport-cpc---as-alias) writes it; without
  one, and where that SE is the user's
  own that runs on this host, the token in its CPC directory; else none;
- to an SE found by its record, the token in its CPC directory.

`FERRITE_SE_TOKEN` is not presented to an SE found by its CPC's name. To
the user's own SE on this host, however it was named, `ferritectl`
connects at the address the SE says, and sends nothing unless the SE
runs there. `localhost` may lead to another program: beside an SE on
`127.0.0.1` one can listen on `[::1]` with the same port.

There is no option that takes the token itself, as a command line is seen
by every user of the host. A token file that cannot be read or holds no
token is exit code 2 for `--token-file` and `FERRITE_SE_TOKEN`, and 3 for
an entry's or a CPC directory's; nothing is sent. An SE that refuses the
token, or its absence (401), is exit code 1, and the message names the
places, and that a start of the SE with `--new-token` makes another token;
for a token that `login` kept, the `ferritectl login` that takes the new
one.

| Option | Meaning |
|---|---|
| `--se <host[:port]>` | The SE; default `FERRITE_SE`, else the CPC's by its entry in `cpcs.toml` or by its record (above). A host alone takes the port 9950; an IPv6 address is written in brackets (`[::1]:9950`) |
| `--token-file <file>` | The file that holds the SE's token, 64 lowercase hex digits (and a line end); default: `FERRITE_SE_TOKEN` for an address of `--se` or `FERRITE_SE`, else the `token_file` of the SE's entry in `cpcs.toml`, else the token in the CPC directory of the user's own SE on this host (above) |
| `--as <alias>` | `login` only: the name to know the CPC by, in place of its own |
| `--user <name>` | The user ferritectl acts for: sent as `Ferrite-Acting-User`, kept in the jobs it starts. Without it, the user of the OS (`USER`, else `USERNAME` as on Windows, else `LOGNAME`); with none set, none |
| `--plain` | The result for a script: a record a line, its fields separated by tabs, no header. An absent field is `-`; a tab or a line end within a field is written as a space |
| `--json` | One JSON object: `outcome` and `exit` (the [exit codes](#exit-codes-of-ferritectl)); `error`, what went wrong; `status` and `problem` of a refusal; `request_id` and `job_id` where the outcome is unknown; and `result`, the SE's answer (also a failed job, and a job still running at `--timeout`). A stream (`events`, `console --follow`) writes one JSON object a line instead, each event or console line as the SE sent it |
| `--image <IMAGE>` | `images <cpc> new` only: the image's name; default the system's |
| `--fetch` | `images <cpc> new` only: fetch the system's release first where the SE needs it |
| `--standalone` | `images <cpc> new` only: keep the image's bases in the CPC directory |
| `--discard-changes` | `images <cpc> remove` only: the image's shadow files go with it, the changes made to its volumes |
| `--no-wait` | `activate`, `load`, `power-on`, `por`, `deactivate`, `images new` and `remove`, `iocds build`, `dasd`, and `do`'s jobs (`load`, `script`, `quit`): end when the SE has started the job, with the job as the SE answered |
| `--timeout <seconds>` | The same commands: wait at most this long for the job's end; default until it ends |
| `--version` | `ferritectl`'s own version, commit, target and compiler, as [`ferrite --version`](#ferrite---version) says them, on standard output; exit code 0. [`ferritectl version`](#ferritectl-version-cpc) is the SE's |
| `--help` | The commands and options, on standard output; exit code 0 |

### `ferritectl login <host[:port]> [<cpc>] [--as <alias>]`

Know a CPC whose SE runs elsewhere by its name. `login` sees that an SE
answers there, asks for its token on the terminal without showing it (or
takes it from `--token-file`, which it needs where standard input is no
terminal), and reads the SE's CPCs with it. The token is the content of
`se.token` in the SE's CPC directory; on Windows, of the file that FE0840I
names at the SE's start. An SE that does not take the token is exit code
1, and nothing is kept. Else it keeps

- the token in `<name>.token` beside `cpcs.toml`, a file of the
  user's alone (0600 on Unix), and
- an entry in [`cpcs.toml`](configuration.md#ferritectls-cpcstoml) with
  the CPC's name, the address as given and that file,

so that `ferritectl status MVS1` then needs neither. The CPC is the SE's
only one; `<cpc>` names it as a check, or one of several, and is exit code
1 where the SE has none of that name. The user's own entries, comments and
order in `cpcs.toml` stay; a file whose CPCs are not written as `[[cpc]]`
tables is refused.

For a CPC known at that SE already it keeps the new token in place of the
old one, as after a start of the SE with `--new-token`. A name that is
known at another address, in any case, is refused, and the message has the
commands: `--as <alias>` knows this CPC by another name, 1 to 32 letters,
digits, `-` and `_`, which every command then takes; `ferritectl logout`
and `login` move it, where its SE has moved. That both addresses may lead
to one SE does not count, as a token is kept only for the address it was
asked for. `login` writes `login = true` in its entries and changes no
other, nor a `<name>.token` that is not such an entry's (exit code 2).
With the first token it writes a `.gitignore` (`*.token`), where the
directory has none. A directory that it makes is the user's alone (0700 on
Unix); one that is there stays as it is.

An SE of the user's own that runs on this host needs no login, and
`login` says so (exit code 2). `login` takes no `--se`, and does not look
at `FERRITE_SE` or `FERRITE_SE_TOKEN`. The token crosses the network in
clear, as there is no TLS yet: to an SE on another host, `login` to the
local end of an `ssh -L`. `--plain`: `name cpc address token-file`.

By an entry the token goes to whatever answers at its address. While an
`ssh -L` is down, another user of the host can listen at its port and get
the token with the next command: no matter on a host with one user, but on
a shared one keep no entry for a loopback port that is not always taken.

### `ferritectl logout <cpc>`

Remove the entry that `login` made for the CPC, with the comment lines
directly above it, and its token's file. Nothing is sent: the token stays
valid at the SE until that starts with `--new-token`. An entry of the
user's own is not removed (exit code 2); a CPC without an entry is exit
code 3. `--plain`: `name cpc address`.

### `ferritectl list`

The CPCs: each one's name, state, whether it has exceptions and how many
hardware messages it holds, `-` where the SE says nothing, and its SE's
address. `--plain`: `name state exceptions messages se`, `exceptions` as
`yes` or `no`.

With `--se` or `FERRITE_SE` they are that SE's CPCs. Without, they are the
CPCs known, those of `cpcs.toml` and those whose SE runs on this host, each
asked of its own SE at the same time. One whose SE is not reached, refuses
or does not have it, has a row with `-`, and standard error says why, and
for one not reached where its address came from: `ferritectl: MVS1: …`; the
exit code is 0 all the same, but 3 where no SE was reached at all. `--json`
has a CPC's `se` and, where it is known by another name than its own, its
`cpc_name`; or its `error`. `--token-file` is one SE's token, and is
refused where several CPCs are known (exit code 2).

### `ferritectl status [<cpc>]`

A CPC, its images and their CPUs: the CPC's state, model, serial and
activation profile, and under `known as` the name of its entry where that is
another than its own (`login --as`); each image's state, mode, load profile
and, where the SE measures it, its devices' starts a second (`12.5 io/s`);
and a column of its CPUs, each one's address, state, utilization in percent
(`UTIL%`) and PSW. The utilization and the I/O rate are the SE's of its last
second (`-` where the CPC does not count). For a CPU that an instruction step has
stopped, [what it did in the step](#what-an-instruction-step-shows) follows
below them. `--plain` writes a record for
each, its first field its kind:

- `cpc name state model activation-profile busy-job serial`
- `image cpc image state mode loaded-from io-rate`
- `cpu cpc image address state wait psw utilization`, `wait` as `yes` or
  `no`, `io-rate` and `utilization` to one decimal

### `ferritectl activate [<cpc>] [--reset <profile>] [--load <profile> | --no-load]`

Activate, as `ferrite run` starts: power on, a power-on reset where one
is needed, and the load the reset profile names. `--reset` takes another
reset profile, `--load` another load profile, `--no-load` none. The SE
runs it as a job, and ferritectl waits for the job's end unless
`--no-wait`, looking at it after 50 ms, then at twice the pause each
time, up to once a second.

The job, for a person:
`job 1 succeeded: activate /api/v1/cpcs/MVS1 (request id …)`; `--plain`:
`id state operation target request-id user`. A job that failed or was
cancelled ends with exit code 1 and its problem on standard error; one
that failed with `outcome-unknown` (the connection to the CPC process
ended while the SE's order was out) with exit code 4. One that succeeded
with an error among its messages (`FE…E`), such as a power-on reset that
left a drive not attached as its base had changed (FE0819E), ends with
exit code 1 (`failed`) too: `ferritectl: job 1 succeeded with FE0819E …`.
So does every command of ferritectl that waits for a job.

Where the I/O configuration's source has changed since the IOCDS was
built, the power-on reset uses the IOCDS as built, as the real machine
does, and a new device is not there. `activate` and `por` then say so on
standard error, `ferritectl: FE0813W IOCDS A0: …`, with the command that
builds it; the exit code is 0. `ferrite run` builds the IOCDS itself.

Activate and load are disruptive tasks: ferritectl reads the CPC first,
and while its disruptive tasks are locked out (`lockout_disruptive_tasks`)
sends neither and ends with exit code 1, `ferritectl: refused, not sent:
MVS1's disruptive tasks are locked out (lockout_disruptive_tasks), and
activate is one`. The SE does not refuse them for it: the lockout is each
console's guard, and the setting is turned off to do the task. Where the
CPC cannot be read, the task is not sent (exit code 3).

### `ferritectl load [<cpc> [<image>]] [--profile <profile>] [--clear | --normal] [--stop] [--no-script] [--store-status] [--address <device>]`

Load an image; without one, the CPC's one image, by the name `getCpc`
gives it. `--profile` names the load profile (without it, as the
operator's `load` without a name), `--clear` or `--normal` the reset
before the load in place of the profile's, `--stop` loads and stops,
`--no-script` leaves out the profile's script, `--store-status` stores
status before a normal load, `--address` loads from that device (its
device number, `0190`, or `1:0E0` with a channel set) in place of the
profile's address or list-directed load, for this one load, without the
profile's script (the request's `address`). A job, as for
`activate`.

### `ferritectl do [<cpc>] <command>... [--show[=<seconds>]]`

A command of `ferrite run`'s console (above), sent as the operation of the
SE API that names it in its `x-ferrite-command`: one vocabulary for the
console, a script and the shell.

The CPC may be left out as for the other commands. A first word that begins
with `/` is the console's text, never a CPC. Any other is the CPC where the
words after it are a command by themselves (`do MVS1 stop`), and where they
are not, the whole line is the command (`do stop`, `do mount 00C a.jcl`).
`do store status` and `do load stop` can be read both ways: with `--se` or
`FERRITE_SE` they are the whole command unless the SE has a CPC `store` or
`load`; without, they are `status` of a CPC `store` and `stop` of a CPC
`load`, and `do MVS1 store status` is what was meant.

The console's [short forms](#short-forms) are taken as well: `do MVS1 dp`,
`do MVS1 dr 412ac.20`. A CPC may have the name of one:

- `do d stop` and `do s status` are commands of a CPC `d` and a CPC `s`, as
  `display stop` and `start status` are no commands. `do d psw` and `do s 1`
  are `display psw` and `start 1`, as `psw` and `1` are none; with such a
  CPC, `do d d psw` and `do s s 1` name it.
- `do s c` and `do c s 1` can be read both ways, as `do store status`
  above: `compare` of a CPC `s` or `start c`, `start 1` of a CPC `c` or
  `compare store 1`. The same rule holds, and `do MVS1 s c` is
  `start c` in any case.
- With a CPC named like a short form, a mistyped command can be read as
  that short form's: with a CPC `A`, `do A stpo` shows the usage of `alter`,
  and after it what is wrong with `stpo`. Nothing is sent.
- Where a line can be read both ways and `--se` or `FERRITE_SE` names the
  SE, the CPC is taken only as its name is written, with its case. For a CPC
  `C`, `do C s 1` starts CPU 1, but `do c s 1` is `compare store 1`: it sets
  a compare, which later stops the CPU that stores at the address 1.
  `do C start 1` can be read in one way only.
- After the full name of a command a short form is its operand:
  `do stop c` stops the CPU X'C', `do script s` runs the file `s`, and
  `do status s` is refused. For a CPC named `stop` or `script`, give
  the command after it in full: `do stop compare`.

The command's words are joined by single blanks and read by the console's
grammar, which checks them before anything is sent: a line it refuses, and
`sh`, which is no operation of the SE API (it has no host shell), are exit
code 2 with nothing sent. A CPU address is checked
against the API's 0 to F; the SE refuses one its image does not have, and
`status N` refuses it as well (exit 1). A device is named by its device
number (`00C`); an I/O address that is no device number of the CPC's IOCDS
is the SE's 404 (exit 1).

`do help` and `do help <command>` show the console's `help`, on standard
output (`--json`: the text in `result`), and ask no SE; with a CPC before
it, `do MVS1 help dr`, it is the same. `help` is never a CPC here, so that
`do help stop` stops nothing; a CPC of that name is reached by `--se`
without its name. `h` after a CPC, `do MVS1 h stop`, is `help`. As the first
word it is a CPC where a whole command follows, as with the other short
forms: `do h stop` is `stop` of a CPC `h`. It is `help` where what follows
names a command and is not one yet, with nothing but words of its syntax:
`do h dr`, `do h display storage real`. With a value among them, as in
`do h start 99`, a line that is refused is an error (exit 2), not the help.

With `/text`, `--show` shows the lines the console writes from then on:
`ferritectl do MVS1 /D A,L --show`. It ends when the console, having
written, has written nothing for a second, and after 10 seconds, or those
of `--show=<seconds>`, in any case. The lines are all of the console's,
other work's among them; the console's own copy of the text is the first
where the system has a read waiting. The exit code is that of the text
sent: 0 also where no line came, or lines still came at the end, which
standard error says. The SE's events are subscribed to before the text is
sent, and where they cannot be had, it is not sent (exit code 3). A stream
lost afterwards is said on standard error. With `--plain` a line is a
record as `console` writes it; `--json` writes the one object of a command,
the lines in `result`. The seconds are given after `=`, as another word
would be the command's.

In a shell, `$`, `&`, `;`, `(`, `*` and others have a meaning of their own:
the JES2 command `$DI` is typed as `ferritectl do MVS1 '/$DI'`, in single
quotes. Without them the shell puts the variable `DI` in its place, and an
empty line goes to the console. Git Bash on Windows may take a word that
begins with `/` for a path and change it; PowerShell does not.

A command goes to the CPC's one image: the one `getCpc` lists, by the name
it gives it, else the CPC's own name, which the SE gives its image in
basic mode. Where the CPC cannot be read, the command is not sent.

| Command | Operation | Answer |
|---|---|---|
| `start [cpu]`, `stop [cpu]`, `restart [cpu]`, `interrupt [cpu]`, `checkstop [cpu]`, `store status [cpu N]` | `start`, `stop`, `restart`, `interrupt`, `checkstop`, `storeStatus`, with the CPU only where the command names one: without, the SE takes the operation's own CPUs | The image's state after it, as `status` writes an image and its CPUs, with what a CPU did in an instruction step |
| `reset normal\|clear` | `reset` | The same |
| `status [cpu]` | `getImage` | The image and its CPUs, or only the CPU named |
| `maxrates` | `getImage`, its `highest_rates` | The console's lines, the times in the time zone of the host where `ferritectl` runs. With `--plain` two records, `instructions mips time` and `io rate time`, the times in UTC and `-` for what nothing was counted of. Exit code 1 where the CPC has no power-on reset, or the SE or the CPC process is of a version before 1.3.0, or the host gave the CPC no thread to measure them |
| `/text` | `consoleInput` at the CPC's integrated console | Nothing; with `--show` the lines that follow |
| `cancel` | `consoleCancel` there | Nothing |
| `mount <device> <file> [binary] [noeof] \| [ro]` | `mount` of the device by its device number: the file in the CPC's library (its directory), `binary`, `noeof` as `eof: false`, `ro` as `read_only` | The device: `device type medium ready` with `--plain` |
| `unmount <device>`, `offload <device>` | `unmount`, `offload`, by device number | Nothing |
| `load [profile] [clear\|normal] [stop] [noscript]` | `load` of the CPC's image | The job, as for `load` |
| `script FILE` | `runScript`, the file the SE's, in the CPC directory | The job |
| `quit [force]` | `powerOff`; refused while a system is up unless `force` | The job |
| `display cpu [N]` | `getCpu` of the CPU N, or of each CPU of the image (`getImage` first) | The console's lines but for the TOD clock and the CPU id, which the SE does not give: the state, the PSW and the prefix, the general, control and floating-point registers, the CPU timer and the clock comparator. With `--plain` a record a register: `cpu set number value` (the number hex for `gpr` and `cr`, decimal for `fpr`, `-` for a set of one) |
| `display psw\|gpr\|cr\|fpr\|prefix\|timer\|ckc [cpu N]` | `displayRegisters` of the set | The console's lines; the records as above |
| `alter psw\|gpr\|cr\|fpr\|prefix\|timer\|ckc [R] HEX ... [cpu N]` | `displayRegisters`, then `alterRegisters` with the whole set, its registers from R replaced by the values (the API alters a set); the CPU stopped | FE0322I's text: the registers altered, as they hold after it. A register R the set does not have, or more values than registers from R, is exit code 1 with nothing altered |
| `display storage absolute\|real\|virtual ADDR[.LEN] [cpu N]` | `displayStorage` | The console's lines of sixteen bytes, in hex and EBCDIC, but for the real and absolute addresses, which the SE does not give; a line `beyond storage` (`, or without a real address` for a virtual one) where the SE's bytes end before LEN. With `--plain` a record a line: `address hex` |
| `alter storage absolute\|real\|virtual ADDR HEX [cpu N]` | `alterStorage`; every CPU stopped | `ADDR  n bytes altered`, n in decimal. With `--plain`: `address count`, the address hexadecimal, the count decimal |
| `display key ADDR[.LEN]` | `displayKeys` | The console's lines, one a 2K block; `beyond storage` where the keys end before LEN. With `--plain`: `address key` |
| `alter key ADDR KEY ...` | `alterKeys`; every CPU stopped | The keys altered, in `display key`'s lines and records |
| `compare` | `listCompares` | FE0317I's lines: each compare with its matches, or `no compare is set` |
| `compare instruction\|store\|fetch\|any\|io ADDR [logical\|real\|absolute] [stop [all]\|trace] [cpu N]` | `setCompare`, the console's defaults applied | FE0317I's text: `compare N: ...` |
| `compare off all`, `compare off N` | `clearCompares`, `clearCompare` | FE0317I's text |
| `rate step\|process [cpu N]` | `setRate` | FE0318I's text; with `--plain` each CPU's rate and state |
| `display trace [N]` | `displayTrace` of the last N entries | The console's lines, oldest first |
| `dump FILE` | `dump`, a job, then `getDumpPart` of each part | The files written, each with its bytes (below) |
| `fault <device>` | `listFaults` of the disk | FE0233I's text: `device 190: faults: ...`, each fault in the words that set it, or `none`. With `--plain` a record a fault: `place area kind times at pattern`, `-` for what it has not |
| `fault <device> <cyl> <head> ha\|<record> count\|key\|data KIND [times N] [at D] [pattern HEX]`, `fault <device> block <n> id\|data KIND ...` | `setFault`, the fault as the API's members: a record by its place or `id <hex>`, `at` and `pattern` of a correctable fault only, with the drive's defaults 0 and `80` | FE0232I's text: `device 190: fault ...` as the drive keeps it; the record as above |
| `fault <device> clear [PLACE]` | `clearFaults`, PLACE as the parameter `place` | `device 190: faults cleared [at PLACE]`: FE0234I's text without its count, which the SE does not give |

`dump FILE` writes the dump where `ferritectl` runs, as `ferrite run`'s
`dump FILE` writes it in the CPC directory: FILE (storage), FILE.keys
(the keys), FILE.txt (the CPUs) and FILE.trace (the trace, only where
compares were set). FILE is relative to the current directory; the SE
keeps the dump as well, `dump-NNN` in the CPC directory, whose name the
answer gives (`dump` with `--json`). `do` writes no file over another:
where FILE or one of its other files exists, or FILE's directory does
not, the dump is not sent (exit code 2), and `--no-wait` is refused as
well, since `do` waits for the job to write the files. A part that
cannot be read or written ends `do` not done, naming the dump the SE
took, and the files it wrote before (`FILE and FILE.keys written,
FILE.txt not: ...`).

`fault` reads its operands as the disk's drive reads them: a line the
drive refuses for its words, a kind it does not know or `at` for a fault
not correctable, is exit code 2 with nothing sent, in FE0235W's words
(`fault 190: "check" is no kind: ...`). What the drive refuses for its
tracks, its model or its correction code, the SE answers with 422 in the
same words (exit 1), and a device that is no disk with 404. The console's
`fault <device>` takes a device number or the address of one of its paths;
`do` sends the API's device number, so the address of another path than
the device number's is the SE's 404. The disruptive commands (`start` and
`stop` without a CPU, `restart`, `checkstop`, `reset`, `load`, `script`,
`quit`; the operations' `x-ferrite-disruptive`) are held by the lockout as
`activate` is, and a job's error messages end `do` as they end `activate`.

### `ferritectl power-on [<cpc>]`

Power on: the CPC has power and is not reset; its process starts with the
power-on reset. A job, as for `activate`; the SE refuses it (409
`wrong-state`) for a CPC that has power.

### `ferritectl por [<cpc>] [--reset <profile>] [--iocds <slot>] [--force]`

A power-on reset with the reset profile `--reset` names (default the
CPC's activation profile), and the IOCDS slot `--iocds` names in place
of the profile's, as the request's `reset_profile` and `iocds`. While a
system is up the SE refuses it (409 `system-operating`) unless
`--force`. A job, as for `activate`, and a disruptive task: the lockout
holds it.

### `ferritectl deactivate [<cpc>] [--force]`

The CPC's images ended and its power off, as `ferrite run`'s `quit`;
while a system is up the SE refuses it unless `--force`. A job, and a
disruptive task, as `por`.

### `ferritectl lockout <cpc> on|off`

The SE's lockout of the CPC's disruptive tasks
(`lockout_disruptive_tasks`, `changeCpcSettings`): `on` holds them at each
console, `off` lets them go. The answer is the CPC's setting as the SE
then has it: `MVS1: disruptive tasks locked out`; `--plain`: `cpc yes|no`.

### `ferritectl console [<cpc> [<device>]] [--lines <n>] [--since <n>] [--follow [--instance <id>]]`

A console's last lines: the console named, or the CPC's only one, or of
several the integrated one. `--lines` says how many (0: all the SE sent).
Without it they are the lines that fit the terminal, a long line counted by
the rows it takes, and 20 where standard output is no terminal and with
`--plain` or `--json`. `--since` leaves out the lines up to that event's
sequence number. For a person the lines' text; `--plain`:
`sequence time device text`.

`--follow` then writes each new line of the console as it comes, until
interrupted: it subscribes to the console events first, reads the last
lines then, and writes no line twice (an event the read already reflects,
by its `Ferrite-Event-Sequence`, is left out). `--json` writes each line
as one object, the API's `ConsoleLine`. A gap (events the SE no longer
has, as `events` writes it) goes to standard error, and the console's
lines are read again, as the SE keeps them longer than its events: those
after the last line written, so that no line is lost or written twice. A
stream ends as `events` does; lost, the event it names to resume after is
the later of the last event seen and the last the read reflects, and the
command it names has `--lines 0`, so that it writes every line after it
and none twice. `--instance` names the SE instance of `--since`, as for
`events`: where the SE has restarted since, standard error has the gap
(`2 gap: events lost (instance)`) and the lines are the console's last as
at a start.

### `ferritectl consoles [<cpc>]`

The CPC's consoles: device, type, backend, whether the PROCEED light is
lit (a read waits), how many lines are typed ahead, and whether a telnet
console's terminal is connected. `--plain`: `device type backend proceed
typed-ahead connected`, `-` where the SE says nothing.

### `ferritectl devices [<cpc> [<device>]]`

The devices of the IOCDS in use: device number, type, model, whether
attached and ready, and the medium's file. `--plain`: `device type model
attached ready medium`. With a device number, all the SE shows of that
device: its control units and paths, why it is not attached, its
backend, a 3270's LU and session, and its medium; `--plain` its record
as above. A device not in the IOCDS in use is the SE's 404 (exit 1).

### `ferritectl cpus [<cpc> [<image>]]`

The CPUs of the image, by default the CPC's one image: each one's address,
state (with `(wait)` or `(disabled wait)`), utilization and PSW, as
`status` writes them. `--plain`: `cpu cpc image address state wait psw`,
as `status` writes them.

### `ferritectl images [<cpc> [check <system> | new <system> | remove <IMAGE>]]`

The CPC's images and their CPUs, as `status` writes them; `--plain` the
`image` and `cpu` records of `status`.

`check <system>` checks a system of `ferritectl systems` against the CPC's
hardware (`checkSystem`), as `ferrite image check` does on the SE's host,
and changes nothing: a line for each finding, its severity (`E`, which
refuses the system, or `W`), what it is about, what the system needs and
what the CPC has, and the statement that would change it; then the system,
its version, the IOCDS slot whose IOCP source was checked and the counts.
`--plain`: `severity code subject text hint` for each finding, then
`check system version slot errors warnings`. A system with an error does
not fit: `failed`, exit code 1. So is one the SE does not list or cannot
use, its 404. The slot is the one of the CPC's activation profile, which a
power-on reset without a profile takes; `ferrite image check` takes the
reset profile `default`.

`new <system> [--image <IMAGE>] [--fetch] [--standalone]` puts a system on
the CPC as its image (`addImage`), as `ferrite image new` does on the SE's
host: the CPC powered off (`deactivate`) and without an image, its name
`<IMAGE>` or the system's own. It is a job, waited for as `activate`'s
(`--no-wait`, `--timeout`): the job's line, then its messages, the check's
(FE0832W, FE0833I) and FE0834I (`--plain`: `message id text`). A system that
does not fit is refused before the job, with the lines `check` writes; so is
one whose bases are not placed and whose release is not on the SE's host,
with what to do. `--fetch` has the job fetch that release first, where the
SE can (`ferritectl systems`); until it has it, `cancel` ends the job, and
not after. `--standalone` keeps the image's bases in the CPC directory, in
`images/<IMAGE>/bases/`, as `ferrite image new --standalone` does.

`remove <IMAGE> [--discard-changes]` takes the image off (`removeImage`),
as `ferrite image remove` does: the CPC powered off, a job as `new`'s,
with FE0835I. An image whose shadow files hold changes made to its
volumes, or with other files in its directory, is refused, the files
listed (`shadow` or `file`, and the path), unless `--discard-changes`
says that they go too. Bases of its own (`--standalone`) go without it, as the release has them.

### `ferritectl messages [<cpc> [delete <number>]]`

The CPC's hardware messages, which the SE keeps until they are deleted:
number, time, message ID and text; `--plain`: `number time id text`.
`delete <number>` deletes one: `message 2 deleted`; `--plain`: `deleted`;
`status` with `--json`. A number the SE does not hold is its 404.

### `ferritectl log [<cpc>] [--since <time>] [--severity <s>] [--last <n>]`

The CPC's log: the entries at or after `--since` (RFC 3339,
`2026-12-14T12:00:00Z`), of `--severity` or worse (`I`, `W`, `E`, `F`; `T`
and `D` as well, in either case), the `--last` of them (1 to 100000). A
line an entry: time, message ID, text; `--plain`:
`time id cpu device user text`.

### `ferritectl events [<cpc>] [--topic <a,b,...>] [--since <n> [--instance <id>]]`

The SE's events as they come, a line each, until interrupted: of the CPC
named, or of all. `--topic` names the topics, separated by commas:
`status`, `rate`, `messages`, `hardware-messages`, `jobs`, `console`,
`devices`, `compare`; default all but `rate`. `--since` resumes after that
event: the SE sends the events after it that it keeps, or a gap.
`--instance` names the SE instance the event is of (`ferritectl version`
names it, and a lost stream); where the SE has restarted since, the events
after it are lost: the stream begins with a gap,
`0 gap: events lost (instance)`, then what comes. Without `--instance`,
the event is of the SE's instance as it is now. For a person
`sequence time cpc type` and a summary of the event (a status's state, a
message's ID and text, a job's state, a console line); `--plain`:
`sequence time type cpc image summary`; `--json` each event as the SE sent
it, one object a line. A gap is a line of its own:
`5 gap: events 2 to 3 lost (expired)`, as JSON
`{"type": "gap", "sequence": 5, ...}`.

A stream is not opened again where it is lost: interrupted (Ctrl-C;
SIGINT, SIGTERM or SIGHUP on Unix) it ends with exit code 0, a second
interrupt at once; an SE never reached is exit code 3; a stream lost
after it was open is exit code 4, standard error naming the last event
seen and the SE's instance, and the command that resumes it: `the stream
was lost (...): last event 17 of SE instance 1f3a...; ferritectl events
--since 17 --instance 1f3a... resumes it`. A subscribe the SE refuses is exit code 1, an
event not of the API exit code 5. Once the stream is open, standard
output has only its lines: how it ended is on standard error and in the
exit code. Standard output closed (a pipe's reader gone) ends it with
exit code 0.

### `ferritectl job [<cpc>] <id>`

A job, whatever its state; exit code 0 when the SE answers with it.
`--plain` as for `activate`.

### `ferritectl jobs [<cpc>] [--request-id <id>]`

The jobs the SE keeps; with `--request-id`, the job of that request, to
find what became of a request whose answer was lost. `--plain` a record
for each, as for `activate`.

### `ferritectl cancel [<cpc>] <job>`

Asks the SE to cancel a running job (202):
`job 4: cancel asked; ferritectl job 4 reads its end`; `--plain`:
`job cancelling`. A job that has ended is the SE's 409 `wrong-state`, one
it does not know its 404. A job whose operation is not cancelled is the
SE's 409 too: power-on, a power-on reset, deactivate, a dump, a build of
an IOCDS, and a load or an activation before its script runs. `deactivate`
and a power off (`do <cpc> quit`) end the disruptive job that runs, as
cancelled.

### `ferritectl config [<cpc> [get | put <file> --if-match <etag>]]`

The CPC's `cpc.toml`. `get` (the default) writes the file on standard
output as the SE stores it, with its comments; `--json` has it as
`result`, the API's `TomlDocument`. A read of a file writes the file's
version, its `ETag`, on standard error as `etag "…"` (`--json`: `etag`).
`put <file>` replaces it with the file (`-`: standard input), sent as it
is: `MVS1: cpc.toml stored`, and where the SE dropped the old file's
comments or kept the old file, that too; `--plain`:
`stored|created comments-dropped kept-as`; the new `ETag` on standard
error as for a read.

A write sends the `ETag` that `--if-match <etag>` gives, the one a read
wrote (quoted or not, as the shell leaves it), as `If-Match`. ferritectl
never reads an `ETag` itself to write over a change it did not see: a write
without `--if-match` is a usage error (exit code 2) with nothing sent, and
so is `--if-match '*'`, and a weak `ETag` (`W/"…"`), which the SE's strong
comparison never matches. A file changed meanwhile is the SE's 412 `changed`
(exit code 1): read it again and write with its new `ETag`. A write that
creates (a profile, a slot's source, a device's entry) takes `--create` in
place of `--if-match`: sent as `If-None-Match: *`, it is the SE's 412 where
the file is there. A file that cannot be read, or is not UTF-8, is a usage
error, nothing sent; an option the verb does not take (`--create` for
`config put`, `--check` but for `iocds build`) is one too.

### `ferritectl profile [<cpc> [list [reset|load] | get|put|delete reset|load <name> ...]]`

The CPC's reset and load profiles. `list` (the default) lists both kinds,
or the one named: kind, name, whether in use, description; `--plain`:
`kind name in-use description`. `get reset|load <name>` writes a profile
as `config` writes `cpc.toml`, its `ETag` beside. `put reset|load <name>
<file>` stores one, with `--if-match <etag>` over the one there or
`--create` for a new one: `MVS1: reset profile night created`. `delete
reset|load <name> --if-match <etag>` deletes one: `MVS1: reset profile
night deleted`, `--plain` `deleted`; the SE never deletes the profile
`default`, nor one in use (409 `in-use`).

### `ferritectl iocds [<cpc> [list | get <slot> | protect <slot> on|off | erase <slot> | build <slot> [--check] | report <slot> | data <slot> | source get|put <slot> ...]]`

The CPC's IOCDS slots. `list` (the default): each slot, its IOCDS's name,
whether it is active (the slot of the last power-on reset),
write-protected, when it was built, whether it was built from the source
as it is now (current), and why it is not usable; `--plain`:
`slot name active protected built current unusable`. `get <slot>` writes
one slot's facts, its source's checksum as well, and its `ETag` on
standard error.

`protect <slot> on|off --if-match <etag>` sets the slot's write
protection with the slot's `ETag`; the answer is the slot as `get`
writes it, its new `ETag` beside. `erase <slot> --if-match <etag>`
erases the slot's IOCDS and report, not its source: `MVS1: the IOCDS of
slot A1 erased, its source kept`; the SE refuses the active slot and a
write-protected one (409).

`build <slot>` builds the slot's IOCDS from its source as a job, waited
for as `activate`'s (`--no-wait`, `--timeout`): the job's line, then
`return code n`, IOCP's. `--check` only checks the source, nothing
written: its report follows the return code (`--plain`: the job's
record). A source with errors, IOCP's return code 8 or more, is exit
code 1 (`failed`): for `--check` a job that succeeded, standard error
`IOCP return code 8: the source has errors`; for a build a job that
failed (FE0815E), its slot as it was, standard error naming the
command whose report shows the errors (`ferritectl iocds <cpc> build
<slot> --check`). A slot without a source is the SE's 404, a
write-protected one its 409 (but with `--check`). `report <slot>` writes the report of the
last build that was written, `data <slot>` the IOCDS as stored (TOML);
neither has an `ETag`. `source get <slot>` writes the slot's IOCP source
with its `ETag`; `source put <slot> <file>` stores one, with
`--if-match` or `--create`, sent as text: `MVS1: the IOCP source of slot
A2 created`.

### `ferritectl devmap [<cpc> [get | put <file> --if-match <etag> | entry get|put|delete <device> ...]]`

The CPC's device map, `emio.toml`: `get` (the default) and `put` as
`config`'s. `entry get <device>` writes a device's entry, its table
`[device.<number>]`, as TOML keys, the map's `ETag` beside: an entry is
read, written and deleted with the map's `ETag`, as `emio.toml` is one
file. `entry put <device> <file>` stores an entry from a file of such keys
(as `entry get` writes them), with `--if-match` (the map's `ETag`) or
`--create` for a device without one:
`MVS1: the entry of device 00E created`; a file that is not TOML is a
usage error, nothing sent. `entry delete <device> --if-match <etag>`
deletes it.

### `ferritectl media [<cpc> [list [cpc|shared|image] | get LIB/PATH --out <file> | put LIB/PATH <file> ... | delete LIB/PATH --if-match <etag>]]`

The files of the media libraries: the CPC's, `cpc`, the shared one,
`shared`, and that of the CPC's image, `image`, `images/<IMAGE>/` of the CPC
directory without its record `image.toml`: the shadow files of its volumes.
A CPC with no system put on it has no image library (the SE's 404). A file
is named by its library and its path in it: `cpc/mvs/MVSRES.cckd`,
`shared/tapes/T1.aws`, `image/dasd/mvsres_1.cckd`. The `host` library (an
absolute path on the SE's host) is the SE's own, not a client's, and no
command names it. `list` (the default) lists each library that is there, or
the one named: the library, the path, the kind (a shadow file with its base,
`shadow of mvs/BASE.cckd`, and before it the base's library where that is
another, `shadow of shared/...`), the size, when it was modified, and who
holds it: the devices that have it attached (`MVS1 0A1`), or `locked` where
another process holds it; `--plain`: `library path kind size modified etag
in-use base base-library`.

`get LIB/PATH --out <file>` writes the file into a new file here as it
comes, never whole in memory: `MVS1: cpc/mvs/MVSRES.cckd written to
res.cckd, 6 bytes`; `--plain`: `written file bytes`; its `ETag` on
standard error, for a later `put` or `delete`. `--out <file>` must not
be there yet (exit code 2, nothing sent), and a file cut off midway is
removed (exit code 1). A volume that a CPC writes is the SE's 409
`in-use`: its copy would be torn.

`put LIB/PATH <file>` stores the file from here, sent as it is read, with
`--if-match <etag>` over the one there or `--create` for a new one, as
the configuration's writes (above): `MVS1: shared/tapes/T1.aws created,
10 bytes` (or `stored`); `--plain`: `created|stored bytes`; the new
`ETag` on standard error. The length goes first, so `put` takes a file,
not standard input. The request's head goes first as well, with
`Expect: 100-continue`: the SE refuses an upload (412, 409 `in-use` or
`object-busy`, 413 beyond its bound of 64 GiB, 507 `no-space` beyond what
is free on its host, 1 GiB less for one of more than 64 MiB, a base as
below, a name it does not take) before a byte of the body is sent. `delete LIB/PATH --if-match <etag>`
deletes a file: `MVS1: cpc/x deleted`; the SE refuses a file in use, a
base that Ferrite placed for a system (409 `wrong-state`: other CPCs may
have shadow files on it, so it is taken away on the SE's host; a base of
an image's own goes with `images <cpc> remove`), another
base image with shadow files (409 `has-shadows`) and a file that a DASD
job holds (409 `object-busy`).

### `ferritectl dasd <cpc> init|check|copy ...`

The volumes of the media libraries made, checked and copied by the SE's
jobs (`newDasd`, `checkDasd`, `copyDasd`), as `ferrite dasd init`,
`check` and `copy` do on the host (above), with their options; each job
is waited for as `activate`'s (`--no-wait`, `--timeout`). A file is
named as for `media`.

| Command | Options |
|---|---|
| `init LIB/PATH <type> [<cylinders>\|<blocks>]` | `--volser <volser>`, `--vtoc <tracks>`, `--raw`, `--format ckd\|cckd\|cckd64\|fba\|cfba`, `--compress zlib\|bzip2\|none` |
| `check LIB/PATH` | `--shadow LIB/TEMPLATE` or `--repair` |
| `copy LIB/FROM LIB/TO` | `--format`, `--compress`, `--shadow LIB/TEMPLATE` |

`init`'s number is the cylinders of a CKD type and the blocks of an FBA
type (the 3310, 3370, 9332, 9335, 9336 and 0671 and their models); a
type ferritectl does not know is a usage error. `check` writes, after the
job's line, the check's exit code as `ferrite dasd check` gives it, and
what it means: `exit code 4 (warnings)`, with `, repaired` after a
repair; `--plain`: `check code meaning repaired` after the job's record;
`--json`: `result.result`. A check that found errors, `ferrite dasd
check`'s 8 or more, is a job that succeeded and exit code 1 (`failed`),
standard error `the check's exit code 12 (locked)`; warnings (4) are
exit code 0. Neither
`init` nor `copy` writes over a file (409 `exists`), and a file that a
job holds is `object-busy` for anyone else while the job runs.

### `ferritectl dumps [<cpc> [list | get <dump> --out <file> [--part <part>]]]`

The dumps the SE keeps of the CPC's image: those that `do <cpc> dump FILE`
took, and those of `[diagnostics] dump_on_disabled_wait`. `list` (the
default): the dump, when it was taken, why (`operator`, `disabled-wait`)
and its size; `--plain` the same fields. `get <dump> --out <file>` writes
the dump's parts into new files here as `do <cpc> dump FILE` writes them:
FILE (the storage), FILE.keys, FILE.txt (the CPUs) and FILE.trace (the
trace, where compares were set), each as it comes;
`--part storage|keys|cpus|trace` writes that part alone into FILE. None of
the files may be there yet (exit code 2, nothing sent); a part that cannot
be read or written ends the command with exit code 1, naming the files
written before it.

### `ferritectl version [<cpc>]`

The SE's API versions, its build (`ferrite`, `commit`), the CPC
protocols it speaks and its instance, which changes when the SE
restarts. `--plain`: `ferrite commit versions instance`, the versions
separated by commas.

### `ferritectl systems [<cpc> [fetch <system>]]`

The systems an image is put on with, as the SE lists them (`listSystems`):
the built-in ones, those of `$FERRITE_HOME/systems/` on its host and the
releases in its storage root `downloads` that carry their own
`ferrite-system.toml`, the later replacing the earlier of the same name.
Each one's name, version, title, hardware template, the image name it
offers, its source (`built-in`, `home`, `release`), whether its bases are
placed, so that it needs no release any more, and whether the SE can fetch
its release. One that cannot be used is listed, and why below the list;
the exit code stays 0. `--plain`: `name version title template image
source placed unusable fetchable`.

`fetch <system>` has the SE fetch the system's release from its publisher
to its own host (`fetchRelease`), as `ferrite systems fetch` does there
and under the publisher's terms: a built-in system's only. The release of
a system of the host's own is fetched there. It is a job, waited for as
`activate`'s (`--no-wait`, `--timeout`): the job's line, then its messages
(FE0830I; `--plain`: `message id text`). `job` shows how much is fetched,
and `cancel` ends it, with nothing left. The CPC has no part in it and may
run.

### `ferritectl host [<cpc>]`

The host the SE runs on (`getHost`), as it tells itself: its name,
operating system and kernel, architecture, processors (logical and, where
it tells, physical), memory and what of it is free, load averages (none on
Windows), the share of all its processors in use over the SE's last sample
second (`cpu busy`), how long it is up, and the size of the CPC
directory's file system and what of it a writer without privileges can
still use, as `df` shows it (`cpc files`). What the host does not tell is
left out; `cpu busy` comes a second after the SE starts, at the end of its
first sample second. Next to `ferritectl status`'s `UTIL%`, a high
`cpu busy` shows a host that starves the CPC. `--plain`: a `host` record,
`name os-name os-version kernel arch logical physical memory-total
memory-free load1 load5 load15 cpu-busy
uptime`, bytes and seconds, `-` for what the host does not tell; then an `fs` record for each file system, `for
total free`, in bytes.

### Exit codes of `ferritectl`

Each says what became of the request; `--json` has it as `outcome` and
`exit`. What went wrong is written on standard error as one line,
`ferritectl: ` and the text.

| Code | `outcome` | Meaning |
|---|---|---|
| 0 | `ok` | Done: read, or the job succeeded (started, with `--no-wait`); a stream interrupted |
| 1 | `refused` | The SE refused the request: an error status, with its problem; for 401, the token not presented or not the SE's, the message names where the token comes from. Or ferritectl did, sending nothing: a disruptive task while the CPC's disruptive tasks are locked out, or a CPC the named SE does not have |
| 1 | `failed` | The job failed or was cancelled; or it succeeded with an error among its messages (`FE…E`), whatever the command; for `iocds build --check` and `dasd check`, also a check that found errors (IOCP's return code 8 or more, `ferrite dasd check`'s 8 or 12) |
| 2 | `usage` | The command line is wrong, or `cpcs.toml` cannot be read where it is, or the SE is not clear: a CPC's name at two SEs, or no CPC named and several known or, for a command that changes something, no SE named either; for `do`, also a command that is no operation of the SE API or not yet `do`'s; nothing was sent |
| 3 | `not-sent` | The request was not sent (no connection, or it failed before the request's first byte); nothing was done, and it may be sent again. A stream: the SE never reached |
| 4 | `unknown` | The request was sent and its answer did not come, or its job's end did not (lost, or not within `--timeout`): whether the SE did it is unknown. ferritectl does not send it again; standard error names the request's id, which `ferritectl jobs --request-id` finds, or the job's. So also where the SE says it does not know (`outcome-unknown`, a 502, or a job failed with it): the state, once the SE has the CPC again, shows whether it was done. A stream lost after it was open: standard error names the last event seen and the SE's instance, and `--since` with `--instance` resumes it |
| 5 | `invalid` | An answer not of the API |

## Environment variables

For users:

| Variable | Meaning |
|---|---|
| `FERRITE_TRACE_IO` | Device numbers whose I/O `ferrite run` traces on standard error, such as `010,150` (a diagnostic aid); the lines of the device's commands, data and status begin with the UTC time of day to the millisecond, `hh:mm:ss.mmm`, to be laid beside another side's trace |
| `FERRITE_DASD_USAGE` | Set: each disk with usage counts (the drives of the 3830 and the 3880, the FBA drives) writes on standard error, when the run ends, its highest counts and the offloads presented, such as `device 190: highest usage counts: read 0 of 4294967295, seeks 1 of 65535; offloads 0` (a diagnostic aid). Every drive starts the run at zero |
| `FERRITE_ASSIST_CHECK` | A file for the compare mode of FIX PAGE and SVC ASSIST (a diagnostic aid for runs of MVS/SP with `mvs-assists`): both instructions take their simplified paths in place of their complete forms, so that the CPU does what it did before those forms became active and MVS's own path runs; for each one executed, the file gets a line with what the complete form would do and what MVS's own path did instead. Unset, or a file that cannot be created: no compare mode. Ferrite writes no message about it |
| `FERRITE_SIGNAL_LOG` | A file for the log of the signals between CPUs (a diagnostic aid for races between the CPUs of a multiprocessor): a line for each SIGNAL PROCESSOR a CPU executes (the order, the CPU addressed, the condition code, the status stored, the PSW after it), for each order of it a CPU performs (start, stop, restart, the resets), for each external interruption (the code, the CPU that signalled, the old PSW) and restart interruption a CPU takes, for each wait PSW a CPU loads, with its CR0 and what is pending then, whatever the masks: in that CPU its own conditions, and in each CPU the emergency signals, the external call and the orders not yet performed; for each program interruption a CPU takes (the code, the ILC, the old PSW, and the translation-exception address for X'10' and X'11'); for each SSK, RRB, SSKE and RRBE a CPU executes (the 2K block's absolute address, its key before and after); for each PTLB and IPTE a CPU executes (IPTE's R1 and R2) and each TLB purge it performs for another CPU's IPTE; for the devices `FERRITE_TRACE_IO` names, each I/O instruction a CPU executes for one (the condition code, the CSW where it stores one, the PSW after it and CR2) and each I/O interruption it takes from one (the CSW, the old PSW and CR2); for each SET CLOCK a CPU executes (`sck E3B46D2F 00000000 at DF15F4, sync control on, cc 0`: the value, the instruction's address, CR0 bit 2 and the condition code) and each start of a clock that SET CLOCK stopped (`clock starts at E3B46D2F 00000000` with `, at the carry of cpu 1's clock` or `, sync control off`); for each SET and STORE CLOCK COMPARATOR and SET and STORE CPU TIMER a CPU executes (`sckc E3B46D2F 12345600 at 0127A4, clock E3B46D2F 12300000, host 2.500 us ahead, due in 69.437 us, cr0 mask on`; `stckc`, `spt`, `stpt` likewise: the comparator or the timer after it, as STORE CLOCK COMPARATOR or STORE CPU TIMER has it; the instruction's address; the CPU's clock as the CPU has it then, with `(not set)`, `(stopped)` and the like for a clock not in the set state; with the host's clock, how much of the host's time has passed that the CPU has not yet read; for the comparator `condition pending`, `due in` the microseconds of the CPU's clock until it arises, or `clock not running`, and for the timer `negative` or `negative in` so many; and CR0's subclass mask, bit 20 or 21). A wait line and a SIGNAL PROCESSOR's line end with the CPU's general registers. Each line begins with the host's time since the log was opened, in seconds to the microsecond, the CPU's address and the instructions it has executed so far; the lines are in the order the CPUs wrote them. The CPU does what it does without the log. Unset, or a file that cannot be created: no log. Ferrite writes no message about it |
| `FERRITE_SIGNAL_WATCH` | With `FERRITE_SIGNAL_LOG`, a logical address in hex (`2CDFCC` or `0x2CDFCC`), rounded down to a word: the word there is watched. The log gets a line for each store a CPU checks that begins in the word's 2K block at or before its last byte (one that may cover it) and each fetch that begins in the word, with the logical and absolute address, the instruction's address and the word before the access (a fetch that the same CPU's same instruction repeats while the word stays the same, as in a loop that waits for the word, gets no line again); and a line for each change of the word, by the CPU that sees it first, at an access to the block, at the end of a run or step, or at a run's look at the other CPUs (a channel's or an assist's store too). The word is compared where it was seen last, at the absolute address of the last access to the block. A line of the watch within a run has the count of instructions of the run's start. The access cache keeps no entry for the block, so that each access to it is checked. Not a hex address: no watch; Ferrite writes no message about it |
| `FERRITE_SIGNAL_STEPS` | With `FERRITE_SIGNAL_LOG`, a number N in decimal: after each malfunction alert, emergency signal and external call a CPU takes (X'1200', X'1201', X'1202'), or after each external interruption whose code `FERRITE_SIGNAL_STEPS_AFTER` names instead, and after each SIGNAL PROCESSOR with the order emergency signal it executes, the log has a line for each of its next N instructions: the instruction's address and bytes, the condition code after it, the general registers it changed (with their new contents), and the real address of each store checked for it (the first byte of an operand stored, and of its part in each further 2K block). A window opened again within one goes on N instructions from there. The line of an instruction comes before the line of a program interruption it causes, and after the line of the SIGNAL PROCESSOR it is. In a window the CPU steps, which makes it slower there; a store that no check of the CPU sees (a channel's, an assist's to real storage, an interruption's) is not in the lines. Zero, unset or not a number: no window; Ferrite writes no message about it |
| `FERRITE_SIGNAL_STEPS_AFTER` | With `FERRITE_SIGNAL_STEPS`, the codes of the external interruptions after which a window opens, in hex and separated by commas, as the CPU stores them (`1004,1202`: the clock comparator and the external call; the interval timer and the interrupt key together are `00C0`). The SIGNAL PROCESSORs with the order emergency signal open one whatever it names; with an empty list no interruption opens one. A window after the clock comparator makes each CPU step through its timer interruption's handler, which may change the timing of a race there. Unset, or a code that is not a halfword in hex: after a malfunction alert, an emergency signal and an external call (X'1200', X'1201', X'1202'); Ferrite writes no message about it |
| `FERRITE_SIGNAL_FROM` | With `FERRITE_SIGNAL_LOG`, a time in seconds (`2.5`): the watch of `FERRITE_SIGNAL_WATCH` and the windows of `FERRITE_SIGNAL_STEPS` begin that long after the log was opened, with a line `from here the watch and the windows`; before, the CPUs run as with the log alone, so that the watch's checks and the windows' steps do not change the timing of what comes before. A CPU looks at the time after its first instructions and then once in 65536; when the time has come, the CPUs' caches of checked accesses keep nothing they had, so that each access to the block of the word watched is checked (by another CPU from the start of its next run, or its next look at the other CPUs within one). Unset or not a number: the watch and the windows begin with the log; Ferrite writes no message about it |
| `FERRITE_SIGNAL_RING` | With `FERRITE_SIGNAL_LOG`, a number K in decimal (at most 67108863): each CPU keeps a ring of its last K entries, the address of each instruction it executes, in runs and in steps, and between them a mark of each interruption it takes (the code, and for an emergency signal or external call the CPU that signalled), of each SIGNAL PROCESSOR it executes (the order, the CPU addressed, the condition code) and of each wait PSW it loads (its instruction address). The ring is written to the log only at the time of `FERRITE_SIGNAL_RING_AT`, or once the file of `FERRITE_SIGNAL_RING_WHEN` exists. It costs each instruction a load and two stores; a ring takes four bytes for each of its places, the power of two next above K (4 MiB a CPU for a million entries). Zero, unset or not a number: no ring; Ferrite writes no message about it |
| `FERRITE_SIGNAL_RING_AT` | With `FERRITE_SIGNAL_RING`, a time in seconds (`8.5`): each CPU writes its ring to the log once, at its first look at the clock that long after the log was opened: a line `ring: the last E entries, I of them instructions`, then a line for each entry, oldest first, `ring 1A2B3C` for an instruction with its own number in the CPU's count of instructions, `ring external 1201 from cpu 0`, `ring program 0011`, `ring svc 0D`, `ring io 00E`, `ring restart`, `ring sigp 03 to cpu 1: cc 0` or `ring wait, psw address 000EEE` for a mark, with the count of instructions before it, as the log's other lines have them; no other line comes between them. A CPU looks at the clock at each step that executes no instruction (in the wait state, which its thread makes each time it wakes, stopped, at an interruption) and when its count passes a multiple of 65536. Each CPU writes only its own ring, which no other CPU changes meanwhile. Unset or not a number: no ring is written; Ferrite writes no message about it |
| `FERRITE_SIGNAL_RING_WHEN` | With `FERRITE_SIGNAL_RING`, the path of a file: each CPU writes its ring to the log once, as with `FERRITE_SIGNAL_RING_AT`, at its first look after the file exists, whatever the time; so a test that sees a hang makes the file (`touch`), and the rings have what each CPU did before it, at the CPUs' full speed. A CPU looks at the same points as for `FERRITE_SIGNAL_RING_AT` (a waiting CPU each time its thread wakes), and the file is looked for at most once in 100 ms; a CPU in a disabled wait that never wakes does not write its ring. With both variables, the ring is written at whichever comes first. Unset: no file is looked for; Ferrite writes no message about it |
| `FERRITE_HOME` | The directory of Ferrite's data: the CPC directories, the media library and the downloads, not its configuration ([configuration](configuration.md#where-the-files-are)); unset or empty: `~/.local/share/ferrite` on Linux and macOS, `%LOCALAPPDATA%\Ferrite` on Windows |
| `XDG_CONFIG_HOME` | On Linux and macOS, the directory of the users' configuration, in which `ferrite/ferrite.toml` and `ferritectl/cpcs.toml` are ([configuration](configuration.md#where-the-files-are)); unset, empty or not an absolute path: `~/.config`. On Windows `APPDATA` names it |
| `XDG_STATE_HOME` | On Linux and macOS, the directory of the users' state, in which `ferrite/run/` has the records of the SEs that run ([configuration](configuration.md#where-the-files-are)); unset, empty or not an absolute path: `~/.local/state`. On Windows `LOCALAPPDATA` names it. The SE and `ferritectl` need the same one |
| `FERRITE_SE` | The SE `ferritectl` talks to, `HOST:PORT` (or `HOST`, with the port 9950), where `--se` names none; unset or empty: the CPC's by its entry in `cpcs.toml` or by its record ([above](#ferritectl)) |
| `FERRITE_SE_TOKEN` | The SE API's token `ferritectl` presents to an address of `--se` or `FERRITE_SE`, 64 lowercase hex digits, where `--token-file` names no file; unset or empty: the SE's own ([above](#ferritectl)). Not another value there: exit code 2. Not used for an SE found by its CPC's name |
| any name | A connect screen's `$(NAME)` that is not one of its variables ([configuration](configuration.md#connect-screentxt)) |

For development (the tests, and `tools/check.sh`, which runs them all):

| Variable | Meaning |
|---|---|
| `FERRITE_ORACLE_ADDR` | The address of the Hercules oracle (`tools/oracle`) for the lockstep and fuzz tests: `HOST:PORT`; `record:DIR@HOST:PORT`, which also records its answers into `DIR/<test>.oracle`; or `replay:DIR`, which answers from those recordings without an oracle ([oracle protocol](../oracle-protocol.md) section 6). The same forms for the four below |
| `FERRITE_ORACLE_VMA_ADDR` | The address of the oracle with ECPS:VM on, for the VM assist's lockstep (`tools/oracle/oracle-ecpsvm.cnf`) |
| `FERRITE_ORACLE_ERA_ADDR` | The address of the oracle with 48 MiB, for the lockstep above 16 MiB (`tools/oracle/oracle-era.cnf`) |
| `FERRITE_ORACLE_X370_ADDR` | The address of the oracle with Hercules' S/370 instruction extension, for the lockstep and fuzz tests beyond S/370 (`tools/oracle/oracle-x370.cnf`) |
| `FERRITE_ORACLE_FACTS` | What a recording is made with and a replay must find in it, as `key=value` pairs separated by `;`, such as a hash of the oracle's configuration |
| `FERRITE_ORACLE_NOTES` | What a recording only notes, the same way, such as the commit, `record`, the command that records again, and `when`, the rule for it; a replay that does not fit names these two |
| `FERRITE_FUZZ_CASES` | The cases of the fuzz test (default 3000) |
| `FERRITE_FUZZ_SEED` | The seed of the fuzz test, decimal, or hexadecimal with `0x`; unset or empty: a fixed one. CI's weekly run, and one started by hand, take the run's number |
| `FERRITE_FUZZ_EXAMPLES` | The failures reported per mnemonic (default 1) |
| `FERRITE_FUZZ_ONLY` | Run one fuzz case only and dump its operands |
| `FERRITE_HERCULES_BIN` | Hercules' binaries: the oracles that `tools/check.sh` starts, and `dasdinit`, `cckdcdsk`, `dasdls` for the image tests |
| `FERRITE_TEST_LOOP_PAUSE` | For tests only: `ferrite run`'s loop of the commands begins this many milliseconds after the load, while the CPUs run, as on a busy host; the tests of Ctrl-C hold it so. Unset or not a number: no pause; a run behaves as without it |
| `FERRITE_TEST_HOLD` | For tests only: `CPU:MS`, the CPU address in hexadecimal and milliseconds: `ferrite run` holds that CPU for so long from the start of its loop of the commands, so that an order meets a CPU that does not answer within 2 s (FE0319I, FE0320I). It says so at the start (FE0321I); a value not of this form is an error. Unset: no CPU is held |
| `FERRITE_TN3270_PIN` | For tests only: `write` makes the pin tests of the 3270 (`crates/tn3270/tests/pins.rs`, `crates/host/tests/screens_pinned.rs`) write their pin files from the code as it is, for a new stream, instead of comparing; a changed pin is a display that answers differently. Unset or another value: the tests compare |
| `FERRITE_STATS` | With the feature `stats` of `ferrite-arch-s370`: the file the instruction counters are written to (the counters of the interpreter's paths, the program interruptions by code and state, the instructions executed by opcode; `crates/arch-s370/src/stats.rs`) |
| `FERRITE_IMPORT_CONFIGS` | Hercules configurations for the test of `ferrite import hercules` (`bin/ferrite/tests/import.rs`), `CONFIGURATION[=IPL-DEVICE]` separated by `;`: each is imported and powered on with empty volumes in place of its own, and what both said is printed |
| `SATK` | The SATK checkout, for the bare-metal images (`tools/asm`; default: `../SATK`) |
| `CHECK_BASE` | The commit a change begins at, for `tools/check.sh`'s look at its commits (default `origin/main`) |

`tools/check.sh` runs every check of a change, as CI does for a pull
request: the commits' sign-off and the test of that check, the format,
clippy (for Windows too), the links of the code's documentation, the
licences of the dependencies, the bare-metal images, all tests and, with
`FERRITE_HERCULES_BIN`, the comparison with Hercules in the four
configurations of `tools/oracle`. It ends with a line per step: `PASS`
or `FAIL` with its seconds, or `SKIP` with what is missing on this host.
The exit code is 1 if a step failed.

| Option | Meaning |
|---|---|
| `--no-skip` | A step that is skipped fails too, as in CI |
| `--comparison` | The comparison with Hercules alone, for a run with more cases (`FERRITE_FUZZ_CASES`) or another seed; it fails without `FERRITE_HERCULES_BIN` |
