# First steps

From nothing to a running MVS 3.8j: Ferrite installed, a CPC made for
MVS/CE 4.1.2 and its system loaded, first with `ferrite run` in one
terminal, then through the Support Element (SE) with `ferritectl`. The
[command reference](reference/commands.md) has the details of every
command here.

## 1. Install

Ferrite is two programs: `ferrite`, the emulator with its SE, and
`ferritectl`, the operator's commands for an SE. An archive of a release
holds both; the [README](../README.md#installing) says what to do with it.
Type every command of this page in a terminal; a double-click on
`ferrite` starts no system.
Or build them (Rust 1.89 or newer and a C compiler):

```sh
cargo build --release -p ferrite -p ferritectl
```

which puts them in `target/release/`. Copy both programs to a directory
on your `PATH`. The system's displays need a TN3270 client, such as
`c3270` or `x3270`.

## 2. Make the CPC

```sh
ferrite cpc new MVSCE --from mvsce --fetch
```

`MVSCE` is the CPC's name, `mvsce` one of Ferrite's systems (`ferrite
systems` lists them). Ferrite ships no byte of a system: `--fetch`
downloads the release (229 MiB) from its publisher, under the
publisher's terms, and checks it. The command then writes

- the CPC directory, `$FERRITE_HOME/cpcs/MVSCE/`: the configuration of a
  3033 with two CPUs and its devices, and in `images/MVS1/` the system's
  README and its own files;
- the 16 volumes as released, read-only, in
  `$FERRITE_HOME/media/mvsce-4.1.2/`, for every CPC of this release.

`$FERRITE_HOME` is `~/.local/share/ferrite` on Linux and macOS and
`%LOCALAPPDATA%\Ferrite` on Windows, unless you set it. What was
downloaded, in `$FERRITE_HOME/downloads/`, is not needed any more.

What MVS writes goes to shadow files in `images/MVS1/dasd/`. Remove
those, with the CPC powered off, and the system is as released again.

Without `--fetch` you download the release yourself: `ferrite systems`
names its page, the archive and its SHA-256. Unpack it and give its
directory instead, `ferrite cpc new MVSCE --from mvsce path/to/MVSCE`.

## 3. Run it

```sh
ferrite run MVSCE
```

powers the CPC on and loads MVS/CE. When the console in this terminal
shows `IEA101A SPECIFY SYSTEM PARAMETERS`, type `/` and Enter, an empty
reply; a line that begins with `/` goes to the system. MVS then says
`IEA000I 400,IOE` and so on up to `41E`: a line for each display that
nobody has connected yet, no fault. When it says `IKT007I TCAS ACCEPTING
LOGONS`:

- **TSO:** `c3270 TSO@localhost:3270` shows Ferrite's own screen, on
  which only Enter works; text typed there locks the keyboard (Ctrl-R in
  `c3270` frees it). Press Enter, then log on on MVS's screen as
  `IBMUSER`, and give the password `SYS1` when it asks for it.
- **The console:** type the system's commands here, as `/D A,L`. MVS/CE's
  master console, `c3270 CONSOLE@localhost:3270`, stays on "This display
  is ready" until you give it to MVS with `/V 010,CONSOLE`.
- **The end:** log off from TSO (`LOGOFF`), then `/S SHUTDOWN`. MVS/CE
  warns its users for five minutes, shuts down and ends the run; `/S
  SHUTDOWN,TYPE='SHUTFAST'` warns for ten seconds. Who is still logged on
  then loses the session. `quit` with MVS up is pulling the plug: it
  warns, and only a second `quit` does it.

`images/MVS1/README.md` in the CPC directory tells the rest: the card
readers, the printers' files, FTP, and what differs from the release on
Hercules.

## 4. Or through the Support Element

`ferrite run` is the CPC and its operator in one terminal. With the SE,
the CPC runs on its own and is operated from any other terminal, as a
real one is. In the first terminal, once the run has ended:

```sh
ferrite se MVSCE
```

In a second one list the CPCs with their state, power MVSCE on and load
its system, and follow its console until you press Ctrl-C; `ferritectl`
finds the SE on the same host by the CPC's name, without a logon:

```sh
ferritectl list
ferritectl activate MVSCE
ferritectl console MVSCE --follow
```

In a third give the empty reply to `IEA101A`:

```sh
ferritectl do MVSCE /
```

and, once MVS is up, a command, with `--show` for what it answers, and
ask for the CPC's state:

```sh
ferritectl do MVSCE --show /D A,L
ferritectl status MVSCE
```

The 3270 displays are the same as above. To end it, log off from TSO and
shut MVS/CE down:

```sh
ferritectl do MVSCE "/S SHUTDOWN,TYPE='SHUTFAST'"
```

The console in the second terminal shows how it goes, for less than a
minute; MVS/CE is down once `ferritectl status MVSCE` says
`not-operating`. The CPC still has its power, which

```sh
ferritectl deactivate MVSCE
```

ends; while a system is up it is refused. Ctrl-C in the first terminal
ends the SE.

## Other systems

A second CPC needs ports of its own, whichever system it runs: add
`--free-ports`, and the command says which it took, so that `c3270` has
the right one. One of MVS/CE needs no download again: `ferrite cpc new
TEST --from mvsce --free-ports`. The other systems of Ferrite are made
and run the same way, by their name in `ferrite systems`:

| System | Command |
|---|---|
| MVS 3.8j TK5 update 6 | `ferrite cpc new TK5 --from tk5 --fetch` |
| MVS 3.8j TK4- update 08 | `ferrite cpc new TK4 --from tk4 --fetch` |
| VM/370 Community Edition V1R1.2 | `ferrite cpc new VM370CE --from vm370ce --fetch` |

Their READMEs in `images/<IMAGE>/` name the users, the consoles and the
shutdown. TK5 takes some 80 seconds to come up, and its displays answer
the first Enter with `INPUT NOT RECOGNIZED`: log on all the same.

Your own Hercules configuration becomes a CPC with `ferrite import
hercules` ([command
reference](reference/commands.md#ferrite-import-hercules-configuration-directory)).
For a system that you install yourself, from a starter tape for instance,
`ferrite cpc new` takes the hardware as options and makes empty disks
([command reference](reference/commands.md#ferrite-cpc-new-name-hardware)).
