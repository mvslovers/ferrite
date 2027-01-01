# How Ferrite is built

This page is for those who want to read or change the code. It names the
parts, says how they work together, and how they are tested. How to use
Ferrite is in the [User's Guide](books) and in the
[reference](reference/README.md).

Ferrite emulates System/370 machines. It is written in Rust, from IBM's
manuals; [CONTRIBUTING](../CONTRIBUTING.md) has the rules for that, and
[sources.md](sources.md) lists the manuals.

## The SE and the CPC

Ferrite is divided as the real machines are:

- The **CPC** is the machine: CPUs, storage, channels and devices. It gets
  a configuration that is ready to use, and orders. It knows nothing of
  profiles or of who operates it.
- The **Support Element (SE)** belongs to one CPC. It keeps the CPC's
  configuration, compiles the IOCP source to an IOCDS, resolves the
  profiles, carries out a power-on reset and a load, and records what the
  CPC reports.

Between them is one interface, the trait `Cpc` in `crates/control`: the SE
gives an order, the CPC answers it, and what the CPC has to say by itself
comes as events. The interface has two implementations, and so there are
two ways to run a CPC:

| Command | What runs |
|---|---|
| `ferrite run <cpc>` | One process. The CPC is in it, and the window or the terminal is its operator's |
| `ferrite se <cpc>` | The SE is a process of its own. At a power-on reset it starts the CPC as another process and gives it the orders over a TCP connection on the same host |

In the second way a power-on reset is a new process, so nothing of the old
machine is left. And the CPC goes on when its SE ends: an SE that is
started again takes it over.

`ferritectl`, and any program of yours, operates a CPC through the SE's
API, HTTP with JSON and WebSocket. Its contract is the
[OpenAPI document](se-api/openapi.yaml); a test compares the document with
the code.

## The crates

The machine:

| Crate | What it has |
|---|---|
| `mem` | Main storage and the storage keys. The only crate with `unsafe` code; all others forbid it |
| `arch` | The set of facilities a CPU has, and what many instructions compute, as functions of their operands |
| `isa` | The catalogue of instructions and facilities, in `catalog/`. The decoder's tables and the disassembler are generated from it |
| `arch-s370` | The System/370 CPU: instructions, address translation, interruptions, timers, the assists, and the channels as the CPU sees them |
| `ccw` | The engine that runs a channel program, and the trait `Device` |
| `devices` | The devices: disks, tapes, displays, consoles, readers, punches, printers, channel-to-channel adapters, communication lines |
| `media` | The files behind the devices: disk and tape images, card decks, code pages |
| `tn3270` | The 3270 data stream and the TN3270 protocol, without any I/O |
| `host` | The host's side of the network: the TN3270 server, the links between CPCs, the sockets |
| `cpc` | The machine put together, and its run loop |

Its operation:

| Crate | What it has |
|---|---|
| `control` | The orders, the replies and the events between SE and CPC, and the connection that carries them |
| `command` | The operator's commands, the load scripts, and Ferrite's messages |
| `se` | The files of a CPC directory: the IOCP compiler, the IOCDS, the profiles, the device map |
| `system` | The hardware templates and the systems that `ferrite cpc new` knows |
| `dasd` | The tools of `ferrite dasd` |
| `se-server` | The SE's process and its API |
| `se-api` | The API's types and operations, shared by both of its ends |
| `se-client` | A client of one SE |
| `http` | HTTP and WebSocket, both ends; a TCP connection that ends although the other end hangs |
| `hmc` | The CPCs that `ferritectl` knows, and how it reaches their SEs |

`oracle` and `se-fake` are for the tests. The two
programs are in `bin/ferrite` and `bin/ferritectl`.

## A CPU, a channel and a device

Each CPU runs on a thread of its own, as fast as the host lets it. The TOD
clock and the timers follow the host's clock. A CPU in a wait state sleeps
until a timer is due or something is pending for it.

An instruction is decoded once and kept, with the version of the storage
line it came from. A store into that line, by a CPU or by a channel, gives
the line a new version, and the instruction is decoded again. All accesses
to storage are atomic, in the order that System/370 asks for, also on hosts
that would order them more loosely.

An I/O operation passes through four layers. Each knows only its own part:

| Layer | Knows | Does not know |
|---|---|---|
| Channel (`arch-s370`) | START I/O and its relatives, CAW and CSW, masks, interruptions | How a device works |
| CCW engine (`ccw`) | CCWs, chaining, indirect addressing, the protection of storage | Which instruction started the program |
| Device (`devices`) | Its commands, its status, its sense bytes | Chaining and storage |
| Medium (`media`, `host`) | Files, sockets | Anything of System/370 |

This is what happens at a START I/O:

1. The CPU finds the device's subchannel and control unit, and gives the
   channel program to the CCW engine.
2. The engine fetches one CCW after the other. For each it has the device
   carry out the command and moves the data to or from storage.
3. The whole program runs on the CPU's thread, within the START I/O. That
   is shorter than handing it to another thread.
4. Its ending becomes pending as an interruption, and the CPU takes it when
   its masks allow, as on the real machine.

Two things do not fit into this and are done otherwise. A command that has
to wait, such as a read from a console, stops the program there; the
device signals when it has its data, and the program goes on from that
command. And work on a disk image that takes the host long, such as
bringing the file to the disk, is done by a writer, a thread for each
storage control that needs one; the program's ending comes when the writer
is done.

There is no lock over the whole machine. A set of channels has one, and so
has each control unit. The CPUs signal each other through atomic values and
queues.

For tests a CPU can also run in virtual time. Its clock then advances with
the instructions, the devices take the time that the real ones take, and
each run is the same as the one before.

## How it is tested

- **Unit tests** are next to the code, with their expectations from the
  manuals.
- **Bare-metal programs** in `tests/baremetal` are written in assembler.
  They run without an operating system, check themselves, and end with a
  wait state that says whether they passed.
- **The comparison with Hercules**, the *oracle*: the same instructions run
  on Ferrite and on Hercules, and after each one the registers, the PSW and
  the changed storage must agree. Some of these programs are written for
  it, others are random (`lockstep.rs` and `fuzz.rs` in
  `crates/arch-s370/tests`). Where the two differ, the manual decides. It
  needs a Hercules with an addition for this purpose
  ([Running the Hercules oracle](../tools/oracle/README.md)).
- **Recordings of Hercules** are the reference for the devices that are
  Hercules' own or have a program on the network at their other end: the
  CTCI, CTCT, CTCE and TCPNJE lines and the consoles for telnet. Ferrite
  runs the same channel programs, and every difference must be a known one
  ([devrec](../tools/devrec/README.md)).
- **Tests of the programs** run `ferrite` and `ferritectl` as a user does,
  with small CPCs of their own.
- **The reference is tested too**: a test fails when a command, a key of
  the configuration or a message is missing in it.
- **Whole systems** are loaded, take work and are shut down again
  (`tools/acceptance/accept.py`): MVS/CE for every pull request, all of them
  before a release.

`cargo test` runs all but the recordings and the whole systems. A test that
needs what is not in the repository is left out.

## Comments in the code

A comment that says why something is as it is cites the manual, by form
number and page. Some have a number such as D150, N103 or H198 as well:
these are entries of the project's internal log of decisions, and the
comment is meant to be understood without them.
