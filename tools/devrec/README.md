# devrec: devices recorded on Hercules, and Ferrite checked against it

devrec runs the same channel programs on SDL Hercules and on Ferrite and
compares what the program sees and what arrives at the other end of the
line. It is for the devices whose behaviour is Hercules' own rather than a
manual's, such as the CTCI pair, and for lines and consoles whose other end
is a program on the network.

**The references are recordings of SDL Hercules as a black box.** Each file
in `ref/` holds what Hercules did when it ran the programs of this directory:
condition codes, CSWs, interruptions, storage as its console displays it,
and what it sent to the host. No Hercules source is read for them, and none
is here. A reference is recorded once and committed, so that a check needs
no Hercules, no root and no network device: Ferrite and Python 3 are
enough.

| Device | Module | What it is |
|---|---|---|
| `ctci` | `ctci.py` | The CTCI pair, IP packets to and from the host |
| `ctct` | `ctct.py` | The CTCT pair, blocks over TCP |
| `ctce` | `ctce.py` | One side of a channel-to-channel adapter, the other side a Hercules `CTCE` |
| `tcpnje` | `tcpnje.py` | A 2703 BSC line whose other end is NJE over TCP, Hercules' `TCPNJE` |
| `console` | `console.py` | The console printer-keyboards 3215 and 1052 for telnet clients |
| `printer` | `printer.py` | The 3203 printer |

## Use

```sh
cargo build --release -p ferrite
python3 tools/devrec/devrec.py check all target/release/ferrite
```

This runs the six checks side by side, in under three minutes, and ends with
a line `PASS` or `FAIL` for each. A check that is not done after ten minutes is
ended and has failed. The other verbs take one device:

```sh
python3 tools/devrec/devrec.py check ctci FERRITE
python3 tools/devrec/devrec.py run ctci FERRITE OUT.json
python3 tools/devrec/devrec.py compare ctci tools/devrec/ref/ctci.json OUT.json
python3 tools/devrec/devrec.py record ctci HERCULES
```

- **`check`** runs every case on Ferrite and compares it with
  `ref/DEVICE.json`. Every difference must be one that
  `expected/DEVICE.json` lists with its reason and with what Ferrite gives;
  then the exit code is 0.
- **`record`** makes the reference anew. HERCULES is the `hercules` program
  that [`tools/oracle/hercules.sh`](../oracle/README.md) builds. `ctci` needs Linux and root:
  Hercules makes tun0 itself, the tool's peer binds the host's address on
  it, and the guest is reached at its own address. The other devices need
  neither. A new reference is a deliberate step, and its changes are
  reviewed like code.
- **The reference's `provenance`** names Hercules' version, the host, the
  interface, the date and what is left out of the comparison. The references
  are recorded on Linux: on macOS Hercules uses utun, which puts an
  address-family word before each packet.

A run has a directory of its own in the temporary directory
(`devrec-DEVICE-ferrite-*`). It is kept, with what was observed, when the
check fails, and without that when the check is ended before it is done. The
check says where it is.

## What a difference means

The reference is what Hercules does, not what the manual says. Each entry in
`expected/` therefore has a `kind`:

- **`ferrite`**: Ferrite differs from Hercules on purpose. `why` gives the
  reason.
- **`hercules`**: Hercules differs from the manual, which `why` cites by its
  form number and page, and Ferrite follows the manual.

An entry explains one behaviour, not whatever a case may give:

- **`path`** is where in the case it holds: a key or an index and what is
  below it (`ints[1]` is not `ints[10]`), or `*` for the whole case.
- **`ferrite`** is what Ferrite gives there, all of it. Another value fails the
  check, also where it differs from Hercules already.
- **`varies`** names the leaves below it whose value the host decides, such as
  how many datagrams a socket keeps, each with the least and the most it may
  be. Any number between them passes, Hercules' too.

An entry whose difference is gone fails the check too, and is taken out. An
entry with `varies` is never reported as gone, as its leaf may have Hercules'
value in one run and another in the next: whether it is still needed has to
be looked at by hand.

What the manuals ask for is tested in Ferrite's unit tests, for example
`crates/devices/src/ctci/tests.rs`.

The comparison and the driver have tests of their own, which need Python 3
alone:

```sh
python3 -m unittest discover -s tools/devrec
```

## How a case runs

`core.py` is a stand-alone program that both machines load by a
list-directed IPL. The driver (`machine.py`)

1. writes the CCWs, the CAW, the device address and the entry of an I/O
   instruction (SIO, HIO, HDV, TCH) into storage,
2. presses restart,
3. reads back the condition code, the stored CSW and the log of the I/O
   interruptions that the program keeps (old PSW, CSW, TOD clock).

On Hercules it uses the console: `r ADDR=HEX`, `r ADDR.LEN`, `savecore` and
`restart`. On Ferrite it uses the operator commands of `ferrite run --plain`:
`stop`, `alter storage absolute`, `restart` and `display storage absolute`.

Compared as they are:

- the condition codes,
- the CSWs' status, residual counts and CCW addresses,
- which device interrupted, in which order,
- the blocks read, by their structure, with the fields of the IP packets
  that both host sides give the same: length, addresses, the guest's port,
  the UDP length and the data,
- what reached the host or the partner.

Not compared:

- times. For TCPNJE an interruption's time is compared as a bucket (at once,
  after a wait, later): the far station answers an idle turn after about
  3 seconds on Hercules and after 2.5 on Ferrite;
- keys that begin with `_`, kept for reading;
- the IP header fields that tun0 and Ferrite's built-in NAT fill in their
  own way: identification, flags, TTL, checksums and the host's source port.

A race, a datagram against HALT DEVICE, is compared by its outcome alone:
the read got the datagram or the next one did, and none was lost.

### Ports

The checks run side by side, so no two of them draw the same port. Each TCP
check listens in a band of its own (`bands.py`), below Linux's ephemeral
ports:

| Check | Ports |
|---|---|
| `tcpnje` | 12000 to 15999 |
| `console` | 16000 to 17999 |
| `ctct` | 20000 to 24999 |
| `ctce` | 25000 to 29999 |

`ctci` alone uses UDP, 9998 and 19999. A run that would leave its band stops
with an error.

## The devices

### CTCI

The pair 0500/0501. On Ferrite the built-in NAT is the host's side: the
host's peer is on 127.0.0.1, and the guest is reached by a UDP port forward
(19999 to the guest's 9999). The cases: Reads and Writes with their block
rules, the commands by code, chaining, the halts, a queue of datagrams, and
the MTU.

Not covered: a frame queued across a system reset and an IPL, the latency of
a read, and the host's own queue beyond the device's block, which is
compared by its total only.

### CTCT

The pair 0610/0611. Each address has a TCP partner of the tool, which
listens at rport. Each machine gets fresh ports, as Hercules binds lport as
the source port and TIME_WAIT would refuse it. The cases:

- on one machine: Reads (buffer size, counts, data before the Read, each
  address its own stream), Writes (the block rules), the commands by code,
  chaining, HDV, HIO and TCH;
- each on a machine of its own, as Hercules' answer depends on what came
  before in the run: X'27' on a pair just started; a command on one address
  while a Read waits on the other, which Hercules ends only the first time
  in a run; a Read data-chained to a Read; and the connection: no partner at
  the start, a close (FIN) and a reset (RST) by the partner.

### CTCE

Device 0500 as one side of a channel-to-channel adapter. The partner is the
tool's: it listens at rport for the machine's connections and reads their
frames, and it connects to lport with a first hello, so that the machine
renews its connection, as two Hercules do. Ferrite follows the adapter of
GA22-6983, so most differences are Hercules' deviations from it. The cases:

- on one machine: data both ways and incorrect length, the partner's Write
  before the machine's Read and the other way round, Control both ways,
  mismatches, the partner's reset, HALT DEVICE and HALT I/O, chaining, sense
  and Sense ID, blocks of 4096 and 65,519 bytes;
- each on a machine of its own: extended mode and Write End-of-File,
  attention before the first command, Read Backward, a Write of 65,535
  bytes, and the connection: the hellos, a hello with another port, the
  partner's close while the machine reads, and a new connection.

`alter storage` stops Ferrite's CPU. `ctce.py` starts it again after each
alter, so that it takes the interruptions a case waits for, as Hercules does
while its storage is altered.

A partner ends its connection with `shutdown` before `close`: on Linux a
`close` while another thread reads the socket does not end it.

### TCPNJE

Device 0602, a leased 2703 BSC line. On Hercules it is `0602 TCPNJE 2703`,
on Ferrite a line with the far station `tcpnje`. The partner speaks the wire
of the recordings: OPEN, ACK and NAK records of 33 bytes, then blocks of
records. Each case runs on a machine of its own. Ferrite follows the 2703 of
GA27-2703-2, so the differences are the 2703's (DLE ETB stored as ETB,
HALT I/O, a Write on a line not enabled, Disable) and choices about the
connection: when the station notices that it was closed, and that each
transmission of the machine is sent at once in a block of its own. The cases:

- the link: the machine opens it, nobody at the partner's port, the partner
  opens it, an OPEN for other nodes and one while the link is up;
- the signon, and no answer to it; a null block before it;
- an idle link, null blocks between the machine's blocks, two records in one
  block, a record while no Read runs, ENQ and NAK, signoff both ways;
- the partner's close while the machine reads or while no turn runs, and its
  new OPEN, at once or later, with and without SYN NAK;
- Sense, a Write without Enable, HALT I/O, Disable.

On Ferrite the answer to the machine's first block after an idle turn waits
up to 250 ms for a record of the partner. No case sends one within that
time, so the cases do not depend on it.

### Console

A 3215 at 0009 and a 1052 at 000A for telnet clients in line mode. On
Hercules they are `0009 3215` and `000A 1052 noprompt`, on Ferrite the
backend `telnet` on the TN3270 port. The tool's client refuses every option
but the terminal type, which it gives with a suffix (`ANSI@0009`). The
cases, on one machine:

- without a client: a Write, Sense, a No-op;
- a client connects: its interruptions; Writes with and without SLI, lower
  case and NL, 130 characters, a X'00' in the data, the Alarm;
- Reads: a line, an empty line, a line longer than the count, CANCEL by
  Telnet IP and by BREAK;
- a line typed while no read waits, and with the CPU stopped HALT I/O and
  HALT DEVICE with that attention pending;
- Sense ID, and a command that is none of the console's;
- the PCI: a Read with PCI that waits, a No-op with PCI chained to such a
  Read, a Write with PCI, a No-op with PCI alone;
- the 1052 by its number, a read without a prompt, a Write, the client going
  while a read waits, a Write after it.

What a client receives is compared as text, without the telnet commands. The
machines' own lines (Hercules' HHC lines, Ferrite's FE0219I and FE0501I) are
kept for reading only.

### Printer

A 3203 at 000E, on Hercules `000E 3203 FILE`, on Ferrite a model 5 with a
`print-file`. Most differences are Hercules' deviations from the books on
the 3203 and the 3211. The cases, on one machine:

- a No-op, Sense, a Write before any buffer is loaded;
- Load FCB with and without an index byte, without a last line, with a
  channel 13; Read FCB;
- writes with spacing and skipping by the form, channels 9 and 12 on a
  space, a skip to a channel that is not in the form, lines of 132 and 133
  bytes, Read PLB;
- Load UCSB of 239, 240, 303, 304 and 305 bytes, Read UCSB; a code that is
  not on the train, block data check, folding;
- the commands that the 3203 does not have, those Ferrite does not model,
  and Raise Cover; a chain.

Hercules 4.9.1 ends by a floating point exception at a skip after a Load FCB
that it refused, so the form is loaded again before the writes. At the end
the print file is compared.
