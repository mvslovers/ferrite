# Recordings of Hercules' network devices

Four devices of Hercules have no IBM manual, or their other end has none:
`CTCI`, `CTCT`, `CTCE` and `TCPNJE`. Ferrite has them so that programs
written for them run unchanged, and so that Ferrite and Hercules can be
linked. What they do was recorded with Hercules as a black box: programs
ran on it, and what they saw and what crossed the network was written
down. Its source code was not read.

Comments in the code cite this page as [REC]; for `TCPNJE` a number names
the recording. Where a manual describes a device, the manual governs what
the program sees, and the recording only the other end. Where Ferrite
differs from a recording on purpose, the section says so at its end.

## How they were made

- **Hercules:** SDL Hercules 4.9.1 on Linux x86-64, recorded in November
  2026; some cases of `TCPNJE` were added in December 2026.
- **The program:** stand-alone channel programs of our own, in BC mode.
  They issue START I/O, HALT I/O, HALT DEVICE and TEST CHANNEL and log
  the condition code, the stored CSW and the time of each interruption.
- **The other end:** a UDP peer on the host's tun interface (`CTCI`), a
  TCP partner of our own (`CTCT`, `CTCE`, `TCPNJE`), or a second Hercules
  with the TCP between the two captured (`CTCE`, `TCPNJE`).
- **The machine:** mostly a Hercules of its own for each case, so that no
  case sees what another left.

In what follows CE is channel end, DE device end, UC unit check, IL
incorrect length and SLI the flag that suppresses it. "Codes ending in 01"
are command codes by their last two bits.

## CTCI

The device: `0500.2 CTCI 192.168.200.1 192.168.200.2`, a pair of addresses
that carries IP packets between the program and the host. The block format
is also that of nsf370, a TCP/IP stack for MVS 3.8j that uses the device.

Both addresses behave alike and share one queue and one interface. With
Reads waiting on both, a packet goes to the Read that began to wait first,
the next one to the other.

### Commands

| Command | What happens |
|---|---|
| Codes ending in 01 | Write |
| Codes ending in 10, and X'0C' | Read |
| X'03' No-op | CE DE, the count as the residual count |
| X'07', X'0B', X'0F', X'13', X'17', X'1B', X'23', X'27', X'2B', X'43', X'83', X'C3', X'FF' | CE DE, residual 0, nothing sent |
| X'04', X'14', X'34' Sense | CE DE, nothing transferred, also right after a unit check |
| X'E4' Sense ID | `FF 3088 08 3088 01`, 7 bytes |
| X'24', X'44', X'64' | unit check |

X'27' after other commands leaves Hercules' console without answers; on a
pair just started it ends as the table says.

### Read

- With nothing queued a Read waits, without a limit, an attention or a
  timeout. A packet completes it within half a millisecond.
- The block: hwOffset (2 bytes, the block's length), then for each packet
  its length + 6, X'0800', X'0000' and the packet as it came; nothing
  after the last. A UDP packet with 5 bytes of data gives
  `0029 0027 0800 0000 4500 0021 ...`, 41 bytes.
- One Read takes all that is queued, up to a block of 20,478 bytes, X'5000'
  less 2 (20,478 fits, 20,479 does not), whatever its count. What does not
  fit stays for the next Read: 300 packets of 228 bytes came as 87, 87, 87
  and 39.
- The device queues one block; more waits in the host's tun queue, and
  what does not fit there the host drops.
- A count shorter than the block takes its first bytes, residual 0, IL
  without SLI, no unit check. The rest of the block is lost.
- An inbound packet longer than 2048 bytes is cut to 2048, its IP header
  unchanged. Outbound packets are not cut.
- A Read command-chained to a Read waits for new packets. A Read
  data-chained to a Read begins a new one: the first CCW gets the cut
  block, the second waits for new packets.
- A queued packet survives a system reset. A waiting Read is gone after
  one, without an interruption.

### Write

- The segments are taken from offset 2 to hwOffset, and each packet goes to
  the host as it is reached. The type and the reserved halfword are not
  looked at. A trailing X'0000' is not needed; a count beyond the block is
  taken, residual 0.
- Several packets in a block, command-chained Writes and a data-chained
  Write all arrive.
- An empty block ends normally and sends nothing: hwOffset 0 or 2.
- CE DE UC, residual 0: a count of 1, a count less than hwOffset, a segment
  length of 0, 4 or 6, a segment past hwOffset, and a segment header that
  does not fit before hwOffset. The packets before the bad segment have
  gone.

### Halt

- HALT I/O or HALT DEVICE on a waiting Read: cc 1, status zero stored, then
  an interruption with CE DE and the count as the residual (IL without
  SLI). The next Read works.
- A packet just before the halt completes the Read, and cc 1 stores its
  whole CSW; one just after it goes to the next Read. Nothing is lost
  either way.
- With nothing outstanding: cc 1 with the CSW of the device's last ending.
- A waiting Read on one address does not make the channel busy for the
  other.

### Where Ferrite differs

- A packet from the host is queued whole.
- A Read data-chained to a Read carries the block on, as data chaining
  does.
- A No-op ends at START I/O with cc 1 and the CSW stored, and a halt with
  nothing outstanding stores the status alone, zero, as *Principles of
  Operation* has them.

## CTCT

The devices: `0610 CTCT lport 127.0.0.1 rport 1024` and 0611 with ports one
higher, as TK5 has them for MVSDDT; a TCP partner for each. The last
operand is `bufsize`.

It is no channel-to-channel adapter: there is no matching and no
attention. Each address has a TCP connection of its own; Writes go to it
and Reads take what comes on it, in `CTCI`'s block format. Both addresses
behave alike. That MVSDDT reads on the even one and writes on the odd one
is its own convention.

### The connection

- At its start Hercules connects from `lport` to `rhost:rport`. If that
  fails, it listens on `lport` and takes only a partner that connects from
  `rhost:rport`. Before the first connection a Write ends with unit check.
- **The partner closes:** a waiting Read ends at once with CE DE and an
  empty block, `0008 0006 0800 0000 0000` (10 bytes, IL without SLI), and
  so does every later Read. The first Write after the close ends normally,
  its data lost; every later one ends with unit check.
- **The partner resets:** a waiting Read ends with CE DE UC, nothing
  transferred. Later Reads get the empty block, and every Write ends with
  unit check.
- After a loss Hercules neither connects nor listens until it is started
  again.

### Write

- The payloads of the block's segments go into the stream back to back,
  with no framing: "ONE" and "TWO" in two segments arrive as `ONETWO`. The
  type and the reserved halfword are not looked at.
- Ends normally: a block without the trailing X'0000', a count 16 longer
  than the block, a payload longer than `bufsize` (sent whole), a segment
  of 6 bytes (nothing sent), hwOffset 0 with count 2 (nothing sent).
- CE DE UC: a count of 1, a count less than hwOffset, a segment length of
  4, a segment past hwOffset. A good block after a bad one is sent.

### Read

- A Read completes only when `bufsize` bytes of its address's stream are
  there. Data that came before the Read is kept for it. IP packets mean
  nothing to it.
- The block: hwOffset = `bufsize` + 8, one segment of `bufsize` + 6 with
  X'0800' and X'0000', the next `bufsize` bytes, then X'0000': `bufsize` +
  10 bytes, 1034 for the usual 1024.
- A Read data-chained to a Read begins a new block.
- A command on the other address ends a waiting Read with status zero and
  nothing transferred, but only the first time in a run; after that only
  the third such command or refused halt does.

### Halt and the other commands

- HALT I/O and HALT DEVICE on a waiting Read: cc 2. The Read goes on, and
  ends with status zero and its block when its data comes. With nothing
  outstanding: as on `CTCI`.
- X'03' No-op and X'E4' Sense ID: as on `CTCI`.
- X'07', X'17', X'1B', X'23', X'27', X'2B', X'83', X'C3' and X'FF': CE DE,
  residual 0.
- X'14' and X'34': CE DE, nothing transferred.
- X'04', X'24', X'43', X'44' and X'64': CE DE UC, the count taken, storage
  left as it is.

### Where Ferrite differs

- A command on one address never ends a Read that waits on the other.
- A Read data-chained to a Read carries the block on.
- While an address has no connection, Ferrite listens and connects again;
  a new connection ends the state after a loss.
- No-op and a halt with nothing outstanding: as for `CTCI`.

## CTCE

The device: `0500 CTCE` on each of two Hercules, each naming the other,
with the TCP segments between them captured; then one Hercules against a
partner of our own, to learn what it checks.

The program on Ferrite sees the channel-to-channel adapter of GA22-6983.
Only the wire is Hercules'.

### The connections

Each side listens on its `lport` and connects to `rhost:rport`, so there
are two connections. A side sends its frames on the one it made and reads
the other's on the one it accepted. Numbers are little-endian, the order of
the host.

A connection begins with 16 bytes: two flag bytes, the sender's `lport`,
its IPv4 address, X'0010', its device number, `01 00 00 00`. Hercules
checks the port alone, against its `rport`, and closes a connection with
another.

- Flags `00 00`, a first connection: the side that accepts it replaces its
  own connection to the sender by a new one with the flags `01 80`. With
  other flags it does not.
- Hercules tries its connection until it is made.
- Without both connections a No-op ends with status zero, a Read or Write
  with unit check.
- A lost connection leaves a waiting command waiting. When a connection
  that Hercules accepted is closed, it closes its own and starts the device
  again. The close of the one it made goes unnoticed.

### The frames

A header of 16 bytes, then a Write's data:

| Bytes | Content |
|---|---|
| 0 | The command byte |
| 1 | The state: 01 a Control waits, 02 a Read waits, 03 a Write waits, 04 done (matched, or a command that needs no partner), 05 halt or reset |
| 2–3 | The count |
| 4 | A counter of the sender's frames on this connection, from 1 |
| 5–7 | `00 00 01` |
| 8–9 | The frame's length, the header included |
| 10–11 | The sender's device number |
| 12–15 | `01 00 00 00` |

Hercules does not look at bytes 4–7 and 10–15 of what it receives.

- **Write** sends its data at once: state 03, or 04 if a Read waits on the
  other side. It ends when the other side's Read frame comes, with state 02
  or 04.
- **Read** sends one frame: state 04 when a Write's data is there already,
  else state 02. When the data comes while it waits, it ends and sends
  nothing more.
- **Control** sends state 01, and ends when the other side's Sense Command
  Byte (X'14', state 04) has read it.
- **No-op, X'43', X'C3' and Write End-of-File** (X'81' in extended mode)
  send state 04 without data.
- **A halt, a system reset and the device's start** send X'00' with state
  05.
- Commands of the two sides that cross and do not fit: Hercules ends its
  own waiting command with busy and attention, and sends nothing. Ferrite
  keeps its command, so that only one side yields.
- A block over 65,519 bytes wraps the length field, and the Read never
  ends.

### What a program sees on Hercules

It differs from the manual, and Ferrite does not follow it:

- Attention comes only to a side that has executed a command since IPL.
- IL is given only to a reader whose count is larger than the write.
- A Control has no channel end of its own: it ends with CE DE when the
  other side has read it.
- Sense Command Byte that reads a Control stores its whole count.
- A command that does not fit gets cc 0, then busy and attention in an
  interruption.
- X'04' is a sense of two bytes, `41 00` after the other side's halt or
  reset; X'E4' gives `FF 3088 08 0000 01`.
- Write End-of-File ends a waiting Read with CE DE and unit exception; with
  no Read waiting it is lost.
- A halt gives cc 1 with a CSW without status, on an idle device too. On a
  waiting Read an interruption with status zero follows.
- The other side's halt or reset ends a waiting command with CE DE UC in
  compatibility mode too.
- Data chaining on a Read loses the rest of the block, and Read Backward
  gives the data of the Read before it.

## TCPNJE

The device: `0602 TCPNJE 2703`, a BSC line of a 2703 whose other end is NJE
over TCP. NJE38, the NJE for MVS 3.8j, drives it. On Ferrite the line is
the 2703 of GA27-2703, and only the station at its far end is Hercules'.

Three recordings:

1. NJE38 between two MVS/CE 4.1 on Hercules, a file sent each way, with the
   TCP captured and the CCWs of the line traced.
2. Our own channel programs on Hercules against a TCP partner of our own.
3. RSCS as the partner: what it sends and waits for, seen on a
   live link with NJE38 on Ferrite; and a partner of our own that opens the
   link as RSCS does, against Hercules.

### The wire (1)

One TCP connection for a link, used both ways.

- The side that connects sends a control record of 33 bytes: `OPEN` (8
  EBCDIC characters, padded with blanks), its node (8), its IPv4 address
  (4), the other node (8), the other address (4) and a reason byte, 0. The
  other side answers with `ACK` or `NAK` in the same form, its own node and
  address first.
- Then blocks follow: a header of 8 bytes (`00 00`, the block's length in 2
  bytes, big-endian, 4 bytes of zeros), records with a header of 4 bytes
  each (`00 00`, the record's length), and a record header of length zero
  at the end.
- A record is one transmission on the line, from DLE STX to the last byte
  before DLE ETB, without the leading SYN characters, the DLE ETB and the
  CRC; no DLE is doubled. SOH ENQ and DLE ACK 0 are records of 2 bytes.
- A block can carry several records. The program gets each with a Read of
  its own.
- A link starts with SOH ENQ, DLE ACK 0 and the signon records I and J.

### The connection (2)

- Nothing happens before the program's first SOH ENQ: nothing listens, and
  nothing connects at Enable.
- That SOH ENQ makes the device connect to `rhost:rport` and send OPEN. It
  crosses as a record once ACK has come, and the partner's DLE ACK 0 ends
  the program's Read with `10 70`.
- Refused: the Read gets `10 3D` (DLE NAK) at once. From then on the device
  listens on `lport`, and the next SOH ENQ waits for a connection.
- An OPEN with the right nodes gets ACK. NAK has reason 1 for wrong nodes;
  reason 2 when the link has a connection, which is closed too; reason 3
  while the device's own OPEN waits for its answer, and both are closed.
- Disable closes the connection. DLE EOT does not.

### The program's turns (2)

- Before the signon is complete, that is until the record J has crossed, a
  Read with nothing from the network gets `10 3D` after about 3 seconds.
- After it, a record from the network goes to a Read at once, DLE ETB
  added. With none, a Read gets after 2.9 to 3.0 seconds an empty
  transmission made up by the device: DLE STX, X'90', X'8FCF', X'00', DLE
  ETB.
- The program's transmissions are kept, the Read after each getting the
  empty transmission at once, and cross in one block at its next DLE ACK 0
  or null block. A signoff (X'F0', X'C2') crosses at once.
- The program's DLE ACK 0, ENQ and NAK do not cross once signed on. Nor
  does a null block (X'00' alone after BCB and FCS), before the signon
  either. The first transmission that crosses after one has its BCB X'80'
  made X'A0', the reset, with the count of the transmission after it.
- **The partner closes:** the waiting Read gets `10 3D` at once, and every
  turn after it a signoff made up by the device: DLE STX, X'90', X'8FCF',
  X'F0', X'C2', X'00', DLE ETB. Hercules notices the close at the
  program's next turn, and answers an OPEN before it with NAK reason 2. An
  OPEN after it gets ACK, and what the loss still owes the program comes
  before the partner's records.
- A Write on a line not enabled ends with unit check, sense X'80'. HALT I/O
  on a waiting Read: cc 1 with status zero, then CE DE and unit exception.
- A system reset or an IPL keeps the connection.

### RSCS as the partner (3)

- To an OPEN it answers ACK with the nodes swapped and its own view of the
  addresses. A private address in the OPEN does not matter to it.
- When it opens the link itself, it sends `32 3D` (SYN NAK) after the ACK
  and waits for the other side's SOH ENQ. After 60 seconds without one it
  ends the session and deactivates its link.
- It deactivates its link too when a second SOH ENQ comes where it expects
  the signon record.
- A connect that the host refuses it tries again after 1, 2, 4, 8, 16, 32
  and then every 60 seconds.
- It can give a connection up without closing it, and opens the link anew
  then.
- It sends one record in each block. As the program on a line it writes
  null blocks while it has nothing to send, and rests 2 seconds after each
  empty answer.
- On a connection the partner opened, Hercules does not send the program's
  SOH ENQ until the program has read a record of the partner; every later
  one it sends.

### Where Ferrite differs

- It listens while a program drives the line, and after a loss, so that the
  order in which the two sides start does not matter. With no program on
  the line it does not listen, and RSCS tries again.
- After a refused connect the next one waits, from 5 seconds up to 60.
- An OPEN on a link that has a connection leaves that connection alone if
  the partner was heard on it in the last 10 seconds; else the new one
  takes its place.
- No SOH ENQ crosses while a record of the partner waits to be read.
- Once signed on, each transmission of the program crosses at once, in a
  block of its own.
- The empty transmission comes after 2.5 seconds, before the 2703's own
  timer of 3 seconds ends the Read. The answer to the first transmission
  after an idle turn waits up to 250 ms for the partner.
- Disable keeps the connection, as on a leased line. A system reset, a
  load, and 60 seconds without a command on the line close it.
- A Read gets ETB alone at the end of a transmission, as GA27-2703 has it.
