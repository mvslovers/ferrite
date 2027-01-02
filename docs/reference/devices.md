# Device reference

Every device type Ferrite attaches: its names in the IOCP, its control
unit, the hardware it takes in `cpc.toml`, its backend in `emio.toml`, and
what of the device is modelled. A device of another type is reported at
power-on reset (FE0103W, "not modelled yet, not attached").

The full description of each device, with every model choice, is in the
notes at the top of its module in `crates/devices/src/`, which cite the
manuals by page; the manuals are listed in `docs/sources.md`. The
completeness test `bin/ferrite/tests/reference.rs` checks that every
`UNIT` name the attach code of `bin/ferrite/src/lib.rs` knows is in this
file.

## Summary

| IOCP `UNIT` | `MODEL` | Device | Control unit | `cpc.toml` hardware | `emio.toml` backend |
|---|---|---|---|---|---|
| `3215` | | 3215 console printer-keyboard | the CPU's console attachment | | `integrated` or `telnet` (required) |
| `1052` | | 1052-7 printer-keyboard, as the 3215 | the CPU's console attachment | | `integrated` or `telnet` (required) |
| `3277`, `3278`, `3279` | `2` (default) to `5` | 3278 display | 3274, local non-SNA | 3274 model (B or D unit) | `tn3270` |
| `3505`, `2540R`, `2540`, `2501` | | 3505 card reader | | | `card-reader`, `socket-reader` |
| `2540P` | | 2540 card punch | 2821 | | `punch-file`, `socket-punch` |
| `3525` | | 3525 card punch | | | `punch-file`, `socket-punch` |
| `1403` | | 1403 printer, model N1, with the UCS feature by `ucs = true` | 2821 | | `print-file` |
| `3203` | `4`, `5` (default) | 3203 printer, models 4 and 5 | 3203 (required) | | `print-file` |
| `3211` | | 3211 printer | 3811 (required) | | `print-file` |
| `3287` | | 3287 printer | 3274, local non-SNA | 3274 model (B or D unit); `[device."nnn"]` settings | `print-file` |
| `2314`, `2319` | | 2314 disk | 2314 storage control | model `1`; `two-channel-switch` | `ckd` or `ckd-remote` (required) |
| `3330`, `3333` | | 3330 disk | 3830 or 3880 | channel-switch features | `ckd` or `ckd-remote` (required) |
| `3330`, `3333` | `11` | 3330 model 11 | 3830 or 3880 | channel-switch features | `ckd` or `ckd-remote` (required) |
| `3340` | `35`, `70` (optional; by the image's size without) | 3340 with the 3348 data module 35 or 70; the 70F by `model = "70F"` in `[device."nnn"]` | 3830 (model 2) or 3880 | channel-switch features; `[device."nnn"]` `model` | `ckd` or `ckd-remote` (required) |
| `3344` | `B2` (optional) | 3344 logical volume, a 3340-70's geometry; the B2F by `model = "B2F"` in `[device."nnn"]` | 3830 (model 2) or 3880 | channel-switch features; `[device."nnn"]` `model` | `ckd` or `ckd-remote` (required) |
| `3350` | | 3350 disk, native mode | 3880 | channel-switch features | `ckd` or `ckd-remote` (required) |
| `3375` | | 3375 disk, an access mechanism | 3880 (required) | channel-switch features | `ckd` or `ckd-remote` (required) |
| `3380` | `A`, `D`, `E`, `J`, `K` (optional; by the image's size without) | 3380 models A04, AA4, B04, D, E, J, K | 3880 (the A04, AA4, B04; the D and E with `3380-extended-attachment`, the D, E, J and K with `3380-aj4-ak4-attachment`), or 3990 when the control unit's `UNIT` is `3990` | channel-switch features and the 3380 attachments (3880) | `ckd` or `ckd-remote` (required) |
| `3390` | `1`, `2`, `3`, `9` (optional; by the image's size without) | 3390 models 1, 2, 3, 9 in 3390 mode | 3990 (required) | | `ckd` or `ckd-remote` (required) |
| `3370` | `A1`, `A2`, `B1`, `B2` (optional; by the image's size without) | 3370 disk, an access mechanism, fixed-block (FBA) | 3880 (required) | channel-switch features | `fba` or `fba-remote` (required) |
| `0671` | `0`, `4`, `8` (optional; by the image's size without) | 0671 disk of the ES/9371, fixed-block (FBA) | 3880 (required) | none | `fba` (required) |
| `9332`, `9335`, `9336` | 9332: `400`, `402`, `40`, `42`, `600`, `602`, `60`, `62`; 9335: `1`, `B1`; 9336: `10`, `010`, `20`, `020` (optional; by the image's size without) | 9332, 9335 and 9336 disks of the 9221's DASD controller, fixed-block (FBA) | 6310 (required) | none | `fba` (required) |
| `3310` | `1` (optional) | 3310 disk of the 4331 and 4361, fixed-block (FBA) | 3880 (required) | none | `fba` (required) |
| `3420`, `3410`, `2401`, `2420` | | 3420 model 8 tape unit, nine tracks | 3803 model 2 | the 3803's `two-channel-switch` | `tape`, or none (no tape mounted) |
| `3480` | | 3480 tape subsystem, the control unit A22 (1 MB buffer) with B22 drives | 3480 (required) | | `tape`, or none (no cartridge) |
| `CTCA`, `3088` | | channel-to-channel adapter (with the backend `ctce` its other side a Hercules `CTCE`), or a CTCI pair with the backend `ctci`, or a CTCT pair with the backend `ctct` | any | | `ctca`, `ctce`, `ctci` or `ctct` (required) |
| `2703` | | a line of the 2703 transmission control: start/stop, TWX or the 2741, or BSC | any (`UNIT=2703`) | `[device."nnn"]`: `terminal_control` (required), `switched`; the control unit's `2741-break`, `autocall` | `telnet-line` (start/stop), `bsc-line` or `tcpnje` (BSC) |

"Required" backends: without one the device is not attached (FE0104W).
Other devices without a backend are attached: a display waits for a
session, a reader is empty, a printer's or punch's output is dropped
(FE0104W), a tape unit has no tape, a 2703 line gets no call (FE0104W). The control unit's `UNIT` in the IOCP is checked
only where the table says "required" or names a choice; the devices are
otherwise attached to any control unit of the IOCP.

## Consoles

### 3215 console printer-keyboard (`UNIT=3215`)

The console of the System/370 models 145 and 155 (GA24-3550-1; GA24-3557-3
pp. 13-20, 47; GA22-6942-1 pp. 30-34; `crates/devices/src/console.rs`), on
the integrated console of `ferrite run`: a line typed with the prefix `/`
is the operator's input, what the device prints goes to standard output
(in the window, above the input line). One 3215 or 1052 at most.

- Commands: Write (X'01'), Write with automatic carrier return (X'09'),
  Read (X'0A'), No-op (X'03'), Alarm (X'0B'), Sense (X'04', one byte).
  Others are rejected with command reject.
- A line has 126 print positions. A read waits for the operator's line
  (END) or ends with unit exception by CANCEL; REQUEST (a line typed while
  no read waits) presents attention.
- Lines typed ahead: a line typed while one typed before has not been read
  waits behind it and presses REQUEST again (FE0510I), and a read that
  leaves lines waiting presses REQUEST for the next one, so that a program
  that took an attention without reading still gets every line, in order. A
  read halted (HALT I/O) after its line came and before it took it leaves
  the line held, with attention. CANCEL acts on the line held for the next
  read: that read ends with unit exception, the line is dropped (FE0510I
  names it), the lines behind it stay. At most 16 wait; a line beyond them
  is refused (FE0300E).
- REQUEST for a line typed ahead is pressed when the device has ended no
  operation for 50 ms, and after 1 s at the latest while the program goes on
  printing; not at all if a read takes the last line before, or the telnet
  client goes. The attention of a REQUEST pressed earlier can meet a TEST
  I/O that a system issues after each interruption, which clears it
  (GA24-3557-3 p. 18): CP of VM/370 then left the line waiting, or dropped
  the line before it. That can still happen in output that goes on for more
  than 1 s without a pause of 50 ms: a line then held goes to the program
  when the next one is typed. Lines typed ahead of a program that reads one
  line for each attention are read at some 20 a second at most, so that of
  many pasted at once those beyond 16 are refused.
- Model choices: no print time; a whole line goes to storage at once; up
  to 16 lines may be typed ahead of the reads; when REQUEST is pressed for
  them, with its 50 ms and 1 s.
- The characters: what the device prints is the code page 037 for the 95
  printable ASCII characters; the 3215's other graphics (¢ X'4A', ¬ X'5F')
  and every code without an ASCII character print as a period. What the
  operator types goes to storage by the same code page; a byte that is no
  printable ASCII character is stored as X'6F' (`?`). The same on both
  host sides.
- The telnet backend: the device is reached by a telnet client in line mode on
  the TN3270 port (`[tn3270] port`): a client whose terminal type is no 3270's
  (`IBM-327x`, `IBM-DYNAMIC`) gets the 3215 or 1052 its terminal type's suffix
  names (`ansi@00A`: the device number, or its `lu` or `group`), or the first
  free one by device number that has no name of its own. It is sent FE0219I.
  Without a client the device is not ready (commands other than No-op, Alarm
  and Sense end with unit check, intervention required); a client that
  connects makes it ready (device end alone); when it goes, a read that waits
  ends with unit check and what was typed ahead is dropped. The client edits
  and echoes its line; CR LF, CR NUL and LF end it (END), Telnet INTERRUPT
  PROCESS and BREAK are CANCEL, a line while no read waits is REQUEST and the
  next read's input, further ones meanwhile wait behind it as at the
  integrated console, and one beyond 16 is refused with the bell. A line has
  65,535 bytes at most, as the client sends them; beyond them the bell rings
  once, and the rest until its end is not taken. The device's output goes to
  the client with CR LF; the alarm is the bell; `prompt = true`
  sends FE0501I when a read begins to wait. A client without a terminal type
  is told so and closed. One that does not read, or too slowly, loses its session once 16 MiB
  of output wait for it (FE0512W); the system never waits for it.

### 1052 printer-keyboard (`UNIT=1052`)

The 1052 Model 7 is the 3215 above. No manual at hand describes the 1052-7
itself; the 370 consoles' manuals define themselves by it: "The console
I/O unit performs the same command operations as the IBM 1052-7 on
System/360" (GA22-6942-1 p. 31), and "Except for transfer-in-channel,
printer-keyboard operations written for the 3210 and 3215 are compatible
with programs written for the 1052 Model 7 Printer-Keyboard.
(Transfer-in-channel is not defined for the 1052 Model 7.)" (GA24-3557-3
p. 15).

- Transfer in channel is the channel's, for the 1052 as for every device:
  a TIC in a chain goes on at its address, and a TIC as the first CCW is
  a program check, by Ferrite's channel for every device, as Hercules has
  it too (`bin/ferrite/tests/console1052.rs`).
- Model choices: the line of 126 print positions, the 3215's standard
  platen (no manual at hand gives the 1052-7's); Sense ID (X'E4') is
  rejected with command reject, as by the manuals' "any other command
  code" (Hercules answers `FF 1052 00 1052 00`).
- The host side as the 3215's: the integrated console of `ferrite run`
  (one 3215 or 1052 at most), or the telnet backend.

## Displays

### 3278 display on a local 3274 (`UNIT=3277`, `3278`, `3279`)

GA23-0061-2, GA23-0059-4; `crates/devices/src/display.rs`, the data
stream in `crates/tn3270/src/ds3270.rs`.

- The display takes the size of its TN3270 client when the client
  connects, as on Hercules: 24 by 80 and the alternate size of the
  client's model 2 to 5 by its terminal type (`IBM-3278-n`, `IBM-3279-n`,
  with or without `-E`; another, model 2). An `IBM-DYNAMIC` client
  (x3270's `-oversize`) is asked its size by the server before it gets the
  display: one Read Partition Query (5 seconds), the alternate size of its
  Implicit Partition, else of its Usable Area. That size needs at least 24
  rows and 80 columns and at most 16384 positions; without one the display
  takes the IOCP's. A new client is a new power-on, its size from then on.
- A client that sends a record of more than 262,144 bytes, which no display
  needs, loses its connection (Ferrite's own limit; no RFC names one). Up to
  16 records of a client wait for the CPC; one that sends faster has to wait.
  If it closes its connection meanwhile, the display is free within a second,
  or, if it sent more than the host could take in at once, when the CPC has
  taken enough of it; the CPC gets all that the client sent. If the
  connection breaks meanwhile, the CPC gets what Ferrite had read: the 16 and
  at most 4096 bytes more.
- A client that does not read what the system writes, or too slowly: up to 16
  MiB of output wait for it, and the system never does. With more, its session
  is ended, the display is not ready until the next client connects, and
  FE0512W names the client (Ferrite's own limit, too).
- **A system reset**, a load's too, returns a display in the alternate size
  to 24 by 80 (p. 1-20). Its buffer is empty then, and Ferrite sends the
  client an Erase/Write without data, so that it shows the same (a model
  choice); what a program left on the screen is gone. A Write without an
  erase, the next program's first command, finds the empty screen of 24 by
  80. A display in the default size keeps its contents, and the client gets
  nothing. The keyboard stays as it is.
- `MODEL=2` to `5` in the IOCP names what the system was generated for:
  the size for a dynamic client without a usable size, and FE0504W for
  a client with fewer rows or columns than it. Other or no model, model
  2.
- **Extended attributes.** Each client of the terminal types `IBM-3278-n`
  and `IBM-3279-n`, with or without `-E`, and `IBM-DYNAMIC` is asked by the
  server for its query reply before it gets the display. If the reply names
  Color or Highlighting, the display has an extended attribute buffer. A
  client whose whole reply is not there within 2 seconds (`IBM-DYNAMIC`:
  5 seconds) gets a display without one. A key pressed before the client
  has its display is dropped. FE0511I says
  which client got a display without the buffer and why: no reply and what
  came instead, a reply without Color and Highlighting, or a type that is
  not asked; and it names a reply that came late, and a client that
  closed the connection after the query. The reply does not change the size
  of a client whose type names a model. The query follows an Erase/Write
  without data, as the script of a client may begin at the first write
  (s3270 with the host in its command).
- **A reply that comes late** still counts (a model choice; the manuals have no
  display whose attributes change while it is on). From its next command on the
  display has the extended attribute buffer: a program learns of it by its next
  Read Partition Query, and no device end is presented. The screen stays; what
  was written before reads with the default attributes until it is written
  again, though the client may show its colors. From then on a Graphic Escape
  before a code outside X'40' to X'FE' is an operation check, as on each
  display with the buffer whose client takes Graphic Escape. The display keeps
  its size, as a real one's changes at a power-on alone: an `IBM-DYNAMIC`
  client has its own size on the next display that it takes at the session
  menu, or in a new connection if its reply is in time then. On a 3274 B unit
  nothing changes.
- The D unit answers Read Partition Query itself, with the display's size
  (GA23-0061-2 pp. 1-49 to 1-58); the client's reply is not passed on.
  - Without the extended attribute buffer: Usable Area and Implicit
    Partition.
  - With it: Color, Highlighting, Usable Area, Reply Modes, Symbol Sets and
    Implicit Partition; no Summary, which the 3274's list does not have.
    Color is the 3279's if the client shows colors, else the 3278's.
    Symbol Sets names the base set, the APL/Text set if the client takes
    Graphic Escape, and the storages for loadable sets if the client takes
    Load Programmed Symbols.
  - The physical values of the Usable Area are those of p. 1-54 for the
    models of the 3278, and for another size Ferrite's own. A client with
    colors has the 3279's at every size (a model choice: the page has the
    models 2 and 3 only).
- With the extended attribute buffer the display knows these values of
  highlighting (X'41'), color (X'42') and character set (X'43') in SA, SFE
  and MF: the default, the 3274's own, and the highlighting and colors that
  the client's reply names. The APL/Text set (X'F1') is known in SA only, a
  loadable set only while a storage holds it.
- **Not as the 3274:** an attribute type or value that the display does not
  know is no operation check (pp. 1-40 to 1-42 have one). The client gets
  the order as it is. In the display's buffer an unknown value is the
  default of its type (X'00'), and an unknown type has no effect, so that no
  read gives either. Programs send such orders: ISPF of MVS/CE has a blank
  as the highlighting, and a field of X'28', the code of SA, that reads as
  orders. An order cut short, MF at a position without an attribute, and
  the other errors of the data stream are operation checks.
- **Not as the 3274:** background color, transparency, field validation and
  field outlining (types X'45', X'46', X'C1', X'C2'), which the manual
  refuses (p. 1-42), are taken and passed on, and never returned inbound.
- **Set Reply Mode** (p. 1-34) takes effect on a display with the extended
  attribute buffer, and is passed on to the client. Read Buffer gives SFE
  orders in extended field mode and in character mode, and in character
  mode both reads give SA orders for the attribute types asked for. CLEAR,
  Erase/Reset, and an Erase/Write or Erase/Write Alternate whose WCC has the
  reset bit (X'40'), set field mode again; so does a system reset (a model
  choice). An attribute type other than X'41', X'42' and X'43' is an
  operation check; one named more than once counts once. Without the buffer
  the order is taken without effect.
- **Load Programmed Symbols** (X'06', pp. 1-29 to 1-33), if the client's
  Symbol Sets reply says that it takes symbols of 18 bytes (type 1) and
  names a loadable storage, X'02' to X'07'. The client says too which
  storages have three planes, and whether it takes the extension and
  compressed symbols (type 2). x3270, c3270 and s3270 take no Load
  Programmed Symbols: it is an operation check then, as on a display
  without the extended attribute buffer.
  - The control unit checks the field, and keeps which set is in which
    storage: the next query reply names it. A set is in one storage; loading
    it into another frees the first. The symbols are the client's: the field
    is passed on to it.
  - A symbol that is not whole, or one beyond code point X'FE', is an
    operation check after the symbols before it are loaded.
  - CLEAR, Erase/Write, Erase/Reset and a system reset leave the sets; they
    are gone when the client disconnects, and are freed at a client that goes
    back to the session menu. A character keeps the number of its set when
    the set is freed or replaced.
  - Every storage is free to the program when a client connects, also if the
    client's reply names a set in it.
  - **Not as the 3274:** compressed symbols go to the client unchecked, so
    an error in them is not reported; only a field of more than 65,535 bytes
    is an operation check. A field that frees a storage (set X'FF') may have
    symbols, which are passed on.
- A character of the APL/Text set comes back with Graphic Escape (X'08') in
  every reply mode, if the client takes Graphic Escape; else, and on a
  display without the buffer, X'08' is taken and not returned.
- The B unit does not take structured fields, so its display is one without
  the extended attribute buffer to a program.
- Inbound addresses (the cursor, SBA in Read Buffer and Read Modified) are
  14-bit binary for a buffer of 4096 positions or more in its size in
  effect, else 12-bit coded (GA23-0059-4 p. 4-4; 4096 itself is a model
  choice). The B unit takes the client's size as the D unit.
- The control unit is a 3274 D unit unless its
  `[control-unit."nnn"] model` in `cpc.toml` names a B unit: `1B`, `21B`;
  `1D`, `21D`, `31D`, `41D`. They differ in Sense ID (X'FF3274' then X'1B'
  or X'1D') and Select; the D unit takes Write Structured Field.
- **VM/370 CE needs B units** for its `MODEL=DYNAMIC` displays (0C0-0DF in
  its DMKRIO) until its HDKD8C takes a D unit's separate channel end and
  device end of Write Structured Field (GA23-0061-2 Fig. 3-5;
  s390guy/vm370#188): it expects them together, as Hercules gives them, and takes
  the device end for the attention of the query's reply. With c3270 on a D
  unit CP fails with PRG006 in some runs, right after the first display
  connects (`DMKDMP908I SYSTEM FAILURE; CODE PRG006`). MVS, VM/SP and VM/SP HPO want the default D unit:
  they use Write Structured Field, and an MVS guest's TSO through a display
  dialed to it fails on a B unit (VM/SP HPO: DMKVER575I).
  `ferrite import hercules` makes every 3274 a D unit. A B unit is set by
  the 3274's control unit (its `CUNUMBR` in the IOCP) in `cpc.toml`:

  ```toml
  [control-unit."002"]
  model = "21B"    # a B unit; "41D" or no model is a D unit
  ```
- Commands: Write (X'01'), Erase/Write (X'05'), Erase/Write Alternate
  (X'0D'), Erase All Unprotected (X'0F'), Read Buffer (X'02'), Read
  Modified (X'06'), No-op (X'03'), Select (X'0B'), Sense (X'04', one
  byte), Sense ID (X'E4'); on the D unit Write Structured Field (X'11')
  with 3270DS, Erase/Reset, Load Programmed Symbols, Set Reply Mode and
  Read Partition Query, and
  Select RB (X'1B'), RMP (X'2B'), RBP (X'3B') and WRT (X'4B').
- The D unit's Selects: channel end, device end later, as Select RM. Each
  expects the next command of its chain: RB a Read Buffer; RMP and RBP a
  Write of four bytes (WCC, SBA) and then Read Modified or Read Buffer
  from that address; WRT a Write or Write Structured Field. Another
  command, or a Write of another count, ends with channel end, device end
  and unit check, sense operation check (X'01'; GA23-0061-2 pp. 1-71,
  1-72, 1-74).
- An operation check in the data stream of a write command is ending
  status on a B unit, and on a D unit device end and unit check after
  channel end (GA23-0061-2 p. 1-77, Figs. 3-5, 3-6); a B unit also refuses
  the WCC X'88'.
- Host side: a TN3270 or TN3270E session; without a session the display is
  not ready (unit check, intervention required), and device end comes when
  a session connects.
- Not modelled: the 3174. The 3274's 3287 printer is under
  [printers](#3287-printer-on-a-local-3274-unit3287).

## Card readers

### 3505 card reader (`UNIT=3505`, `2540R`, `2540`, `2501`)

The 3505, unformatted, without read column eliminate and optical mark read
(GA21-9124-5 pp. 64-95; `crates/devices/src/reader.rs`). The 2540 reader
and the 2501 are modelled by it.

- Commands: Read, Feed, Select Stacker in data mode 1 (X'02', X'42',
  X'82', X'C2'; 80 bytes of EBCDIC), Feed, Select Stacker (X'23', X'63',
  X'A3'), No-op (X'03'), Sense (X'04', four bytes). Data mode 2 (card
  image) and the other commands are rejected.
- An empty hopper: unit exception when End of File was pressed, else unit
  check with intervention required. A reader that gets cards presents
  device end.
- Host side: a deck from a file at power-on reset (`card-reader`), decks
  from TCP connections (`socket-reader`), or the operator's `mount`.
- `socket-reader`: a connection sends one deck, which goes to the hopper when
  the sender closes the connection, as `nc -N` of Debian and Ubuntu does
  after the file. A deck has 1,000,000 cards at most. The reader takes one deck after the
  other; the next sender waits until the deck before is in the hopper and
  the hopper has fewer than 1,000,000 cards. A connection has its turn when its
  first byte is there, so that a `socket-punch` whose deck is still open keeps
  nobody waiting. A connection without a byte is closed after 5 minutes; the
  punch makes another. A reader has 64 connections at most, and the next ones
  wait. A deck that is longer, whose
  sender sends nothing for 5 minutes with the connection open, that is not
  complete 10 minutes after the reader began to read it, or whose
  connection breaks, is not taken, no card of it, and FE0513W says why (once
  in 10 seconds for a reader; the next one has the number of those not
  shown). The connection of a deck that Ferrite refuses is reset, so that
  the sender gets an error and no orderly end. A sender that is killed does
  not always break its connection: its host can end it as after the last
  card, and the reader then takes the cards that came as the deck. (A
  `socket-punch` sees to it that its connection breaks.) A connection
  without a byte is no deck, and nothing is said of it. The limits are
  Ferrite's own.

## Card punches

### 2540 card punch (`UNIT=2540P`) and 3525 card punch (`UNIT=3525`)

The punch function only (GA24-3312-9, A21-9033-1, GA21-9124-5;
`crates/devices/src/punch.rs`).

- Write, Feed, Select Stacker punches up to 80 bytes, the columns not
  transferred blank; channel end after the data, device end when the card
  is punched and stacked.
- 2540: one sense byte; punch-feed-read and column binary act as without
  the features; Read, No Feed (X'C2', X'E2') reads back the card punched
  last; device end 175 ms after channel end (300 cards a minute).
- 3525: four sense bytes; stacker 2 by the stacker bits; data mode 2 and
  the read and print features are not modelled and rejected.
- Not ready (hopper empty, stacker full): unit check with intervention
  required; device end when ready again.
- Host side: `punch-file`, text or binary. While it cannot be written the
  punch is not ready ([below](#output-that-cannot-be-written)). Or
  `socket-punch`, over TCP.

#### Cards over TCP (`socket-punch`)

The counterpart of `socket-reader`: a connection carries one deck, and the
punch closes it after the last card. With `connect` the punch connects to an
address, such as the `socket-reader` of a second CPC or a program that listens;
with `port` a client connects to the punch, one for each deck. Whoever connects
to that port gets the output, and nothing is encrypted; it is on `localhost`
unless `bind` says otherwise.

**The end of a deck.** A punch gives no sign of it: end of file is for a reader, or
for a punch that reads (GA24-3312-9 p. 22, GA21-9124-5 p. 90). So a deck ends
when no card was punched for `pause` seconds. That time runs only while a CPU
is not stopped, the punch is ready and it does not wait for a connection, and
begins anew after each. A deck ends too with 1,000,000 cards, and with the run. FE0406I names each deck that
was taken, with its number of cards and why it ended. The pause has two limits:

- What is punched without a pause between is one deck. For JES2 two jobs in a
  deck are two jobs. CP looks for a user on the first card alone
  (SY20-0886-1 p. 1-143): of two files in one deck the first user gets both.
  Punch files for CP's reader one by one, with the pause between them. (CP
  itself, with its punch started by `START 00D CLASS * NOSEP`, asks for a
  START before each file.)
- A program that punches without a spool, and computes for longer than the pause
  between two cards, has its deck cut in two. Give a longer `pause` there.

**The connection** is made with the first card, and the cards are sent when the
deck has ended, all at once. So a receiver never takes a part for the whole:
if the run is killed before the last byte is sent, the connection breaks. While
nobody is there the punch is not ready. It waits a second before that if a
connection has just ended, so that the next receiver can come, or if an
attempt to connect gets no answer. The cards punched meanwhile are kept: a
short job can be over for the system before anybody has its cards. While
the punch is not ready, every command but Sense gets intervention required,
and FE0505E says why. It is
tried again about every second; then the punch presents device end, and
FE0506I comes.

**Each deck arrives at least once.** The punch keeps it until the other end has
closed the connection after the punch has. If the connection breaks before,
the deck is sent again on a new one (FE0514W), after 1 second, then 2, 4 and so
on up to 60; from the second break in a row on the punch is not ready until
there is a connection again. Where all of it had been sent already, it may arrive twice, and the
message says so. One deck is on its way at a time, in order. A receiver that
does not close, or takes no more, for 60 seconds is told of once by FE0514W; the
decks after it wait. With 1,000,000 cards kept, in all decks, the punch is not
ready. **A receiver has to**

- read to the end of the connection and close it then, not before: a client
  that closes its sending side at once has given up. `ncat` does so when its
  input ends, as under `cron`: use `ncat --recv-only`;
- drop what it has if the connection breaks.

**What is not sent** is written to a file of its own in the CPC directory,
`00D-not-sent-<date>-<time>.txt` (`.bin` for `binary`), and FE0505E names it.
It can be sent by hand, `nc -N host port < file`. These are:

- a deck that was still open at a system reset, a load, or a CLEAR CHANNEL;
- a deck that was still open at the end of the run, if a CPU was operating
  or stopped by the operator: it may be half a job. Without a system up it is
  complete, and is sent;
- a deck that nobody has taken, or confirmed, 2 seconds after the end of the
  run began.

With such a file from the end of the run the run ends with failure. A run
that is killed, or ended at once by a second signal, leaves no file: its decks
not yet taken are lost.

For a second CPC use `format = "binary"` on both sides. In a text deck every
code without an ASCII character is lost, and nothing notices that the two
sides differ.

## Printers

### 1403 printer (`UNIT=1403`)

Model N1 on the 2821, with the universal character set feature by
`ucs = true` in its `[device."nnn"]` of `cpc.toml`, without it by default
(GA24-3312-9 pp. 34-37, 45-53, 58-59; GA24-3073-8;
`crates/devices/src/printer.rs`).

- Write prints up to 132 bytes and moves the carriage as the command's
  modifier bits say; immediate space and skip. The carriage tape gives the
  lines of channels 1 to 12; a space that senses channel 12 ends with unit
  exception, channel 9 with unit check.
- Times of the 1100 lines-a-minute model.
- With the UCS feature: the gate X'EB', first in its chain, conditions the
  printer for one load, also in a later channel program; loads X'FB' and
  X'F3' (folding: the compare ignores bits 0 and 1) write the UCS storage
  of 240 positions from the first. Once loaded, a code of a line that is
  not in the storage prints nothing, with unit check and data check (sense
  X'08'), unless block data check X'73' is in force (reset by X'7B'); null
  and blank never, nor X'80' and X'C0' with folding. Block and its reset
  alone, first in a chain, or after the chain's gate with no write, skip,
  space or load between. Model choices: the storage prints every code
  until a load; a load whose count is not 240 gets incorrect length unless
  SLI; a reset keeps the storage, folding, block and conditioning.
  Hercules' 1403 differs.
- Not modelled: the diagnostic commands (command reject); without the
  feature, the UCS commands too.

### 3211 printer (`UNIT=3211`)

On the 3811 printer control unit, which the IOCP must give as the
control unit's `UNIT=3811`; with print position indexing (GA24-3543-0;
`crates/devices/src/printer/ibm3211.rs`).

- Write into the print line buffer, immediate carriage commands; the forms
  control buffer (Load FCB) and the universal character set buffer (Load
  UCSB, 432 characters), fold, Read PLB.
- Load UCSB takes up to 512 bytes without incorrect length, the length of
  IBM's UCS images for the 3211, which JES3's writer loads with that count
  and no SLI; the 432 of the train are the UCSB, the rest is not used.
  This is a choice of Ferrite's: GA24-3543-0 (1970, p. 14) gives incorrect
  length beyond 432, so from 433 to 511 bytes too.
- Until a UCSB is loaded every code prints; until a FCB is loaded the form
  is 66 lines at 6 lines an inch, channel 1 on line 1, channel 12 on line
  60.
- Check Read (X'06') gives a byte for each position of the last line: X'04'
  for a character that was on the train, a blank or a null code, else zero.
  After Diagnostic Gate (X'07') it gives the forms control address register
  (GA24-3543-0 p. 16), which CP of VM/370 reads before it loads a form
  (`LOADBUF`). The book does not say how the register counts. Ferrite does as
  that CP expects it: the line plus 1, the low-order bit first, so X'40' at
  line 1. The gate's other uses, all measurements, are not modelled: it
  leaves the next command as it is.
- Not modelled: Diagnostic Write and Raise Cover (command reject).

### 3203 printer, models 4 and 5 (`UNIT=3203`)

The model 5 has its control unit in it (GA32-0039-2 p. 8-3203-2); the model
4 was on a processor's integrated attachment (same page), and that it has
one of its own here too is a choice of Ferrite's. The IOCP must give it as
the control unit's `UNIT=3203`; `MODEL=4` or `MODEL=5`, without it the
model 5 (`crates/devices/src/printer/ibm3211.rs`). The printer's own
manuals (GA33-1515, GA33-1529) are not at hand; the sources are GX20-0406-0
p. 39, SC33-6329-00 (B.2), SC26-4567-02 (11.2.1), GC26-4056-1 pp. 172, 173
and SC24-5285-0 p. 195.

- Programs drive it as a 3211: the same writes, carriage commands, buffers
  and sense bytes. Skip to Channel 0 (X'83') and Diagnostic Write (X'05')
  get command reject, and Raise Cover (X'6B') does nothing.
- No print position indexing: Load FCB accepts an index byte and discards
  it. The books say so of the model 5; that the model 4 does the same is
  inferred. Any first byte with bit 0 on is taken as one, also X'80' and
  those above X'A0', which the 3211 refuses with load check; that is a
  choice of Ferrite's.
- The universal character set buffer has 304 bytes, the 240 characters of
  the train, as the 1403's, and an associative field of 64 bytes. Ferrite
  keeps and reads back the field and does not use it, a choice of its own:
  a character is compared with the train alone. Load UCSB with fewer than
  304 bytes gets load check and incorrect length, with more incorrect length
  alone. A model 4 takes 240 to 304 bytes; the positions after a shorter
  load are X'00'.
- 1,200 lines a minute with up to 48 different characters on the train.
- Model choices, as for the 3211: until a UCSB is loaded every code prints;
  until a FCB is loaded the form is 66 lines at 6 lines an inch, channel 1
  on line 1, channel 12 on line 60.
- Check Read and Diagnostic Gate as on the 3211.
- Not modelled: the models 1 to 3, which have other sense bytes.
  A 3203 with another `MODEL`, or on a control unit of another type, is not
  attached (FE0103W).

### 3287 printer on a local 3274 (`UNIT=3287`)

GA23-0061-2 (chapter 2 and the printer columns of chapter 3), GA23-0059-4
chapter 8; `crates/devices/src/printer/ibm3287.rs`. The 3287's own manuals
(GA27-3153, GA27-3229) are not at hand.

- On the 3274 B or D unit of the control unit's `model`, as the displays;
  the settings in `[device."nnn"]`
  ([configuration](configuration.md#devicennn)): buffer size, maximum print
  line, lines of a form.
- The program writes the 3270 data stream into the printer's buffer as
  into a display's: Write, Erase/Write, Erase/Write Alternate, Erase All
  Unprotected, Read Buffer, Read Modified (AID X'E8'), No-op, Select,
  Sense (one byte), Sense ID (X'FF3274' then X'1B' or X'1D'); on the D
  unit Write Structured Field with 3270DS, Erase/Reset and Set Reply Mode.
- The WCC's Start Print bit prints the buffer, which keeps its contents.
  Its print format bits give 40, 64 or 80 characters a line (formatted:
  lines of nothing are not printed), or 00 for NL, EM and CR with the
  maximum print line (unformatted, to the end of the buffer or an EM).
  FF in a line's first position feeds the form.
- A write with Start Print chained to another command prints nothing and
  ends with unit check, operation check. A B unit refuses the WCC X'88'
  with operation check, displays too.
- The attributes of SA, SFE and MF have no effect, but for the field
  attribute of SFE and MF. **Not as the 3287:** a type that the order does
  not have is taken, as on the displays; what follows is printed.
- Model choices: no print time, also in virtual time; the printer is not
  ready only while its print file cannot be written; in an unformatted printout every buffer position takes a
  print position, a null printing as a blank; a carrier return becomes a
  carriage return in the print file. Not modelled: the TN3270E printer
  session, SCS, local copy and the printer authorization matrix (a printer
  is in system mode, as without a matrix).

The 1403, 3203, 3211 and 3287 give their lines to a `print-file` as text, a
form feed as `\f`.

### Output that cannot be written

When the host cannot write to a `print-file` or a `punch-file`, as on a full
file system, the printer or punch is not ready, as a real one that has run
out of paper or cards:

- The command whose output the file did not take ends as it does otherwise.
  Its output is kept, and tried again about every second.
- Every further command but Sense ends with unit check, intervention
  required (GA24-3312-9 pp. 23, 24, 37, 38, 43; GA24-3543-0 pp. 17, 18;
  GA23-0061-2 Figure 3-4). MVS tells its operator `IEA000A ...,INT REQ` and
  waits.
- Once the file has the kept output, the device is ready and presents device
  end, and the system goes on. No line or card is lost or written twice.

FE0505E tells the operator the device, the file and the host's error,
FE0506I that writing works again. What is still not written when the run
ends is lost; FE0505E says so, and the run ends with failure. The file can
then end within a line or a card, and the next run appends right behind it.

Make room by removing other files, or by emptying the print or punch file
itself (`truncate -s 0`), once its contents are saved elsewhere. Deleting
that file frees nothing while Ferrite has it open, and what is printed after
that is lost with it. (On Windows no other program can empty or delete it
meanwhile.) An error that does not go away, such as that of a defective
medium, leaves the device not ready until the run ends.

## DASD

CKD disks on their storage controls (`crates/devices/src/dasd.rs`), on
Hercules CKD, CCKD and CCKD64 images (`ckd`; `ferrite dasd init|copy|check`
makes and checks them, [commands](commands.md)). The images' tracks are
cached in storage. What a channel program changed is in the image file
before the program's ending is presented: a compressed image's tracks
unpacked, to be packed when they were not written for a second, so a run
that is killed loses nothing a program was told is written, and leaves the
image open with tracks unpacked (Ferrite reads it as it is and packs those
tracks in its next run, `ferrite dasd check --repair` closes it and packs
them, and Hercules reads it after its `cckdcdsk -f`). A write to the file
that fails gives unit check in that program's ending, equipment check in
the sense, and FE0505E; packing that fails loses nothing (FE0507W). The
image is locked while open.

What a channel program wrote is with the host's system when the program
ends. A failure of the emulator cannot take that back; a failure of the
host can (a power cut, a crash of its system), until the file is
synchronized with the host's disk. `fsync` of the device in `emio.toml`
says when that is done ([configuration](configuration.md)):

| `fsync` | The file is synchronized | After a failure of the host | Cost |
|---|---|---|---|
| `"never"` (the default) | when the image is closed at the end of the run; a compressed one also once before its first write | the image can lack any of the run's writes, and a compressed image that the run wrote can be inconsistent, but then its header does not say that it was closed (but for the exception below): check it (`ferrite dasd check`) | one synchronization a run for a compressed image that is written: the first program that writes waits for it, and so does its CPU |
| a number of seconds | by the storage control's writer, at most so long after a write; earlier when much space of a compressed image waits to be free | no track is harmed but those written since the last synchronization. Such a track of an uncompressed image is as before or as written. One of a compressed image can also be unreadable (its table entry is on the disk without its data: the drive answers equipment check, and `ferrite dasd check` names the track), or read as an earlier version of itself; never as another track | one synchronization an interval |
| `"always"` | at the end of every channel program that wrote, before its ending is presented; a compressed image's track data first and its table entries after, each synchronized | every track is as a program that ended left it; a track of a program that had not ended is as before or as written | one synchronization for each program that wrote, two for a compressed image. The storage control's writer makes it: the program's ending waits for it, the CPU that started the program does not (below) |

At the end of a run (`quit`, `quit force`, the end of the input, Ctrl-C
while no system is up, SIGTERM, SIGHUP or SIGQUIT) every image is written
and closed: a compressed image's free space and header, its option
"opened" off, so that the file is whole without Ferrite. "At once" in
`quit force` skips only the question of a typed `quit`, never this. A
Ctrl-C or signal during the end names the images not closed yet (FE0224W),
and the end goes on. A run ended at once (a second one during the end,
FE0225E, or SIGKILL, which remains the way out if a close hangs) leaves a
compressed image it wrote with the option on, as a failure of the emulator
does: Ferrite works out the free space from the tables when it opens it,
and `ferrite dasd check --repair` closes it.

Whatever `fsync` says, and for CFBA images too, a run has a compressed
image's option "opened" on the host's disk before the first write that
follows, and takes it off only once all else is on the disk; so does
`ferrite dasd check --repair`. An image that says it was closed is then
whole after a failure of the host. That holds for a new image too: one that
`ferrite dasd init` or `copy` writes is marked "opened" until all of it is on
the disk
([commands](commands.md#ferrite-dasd-init-file-type-cylindersblocks)).

The exception is a host or a file system that cannot synchronize the file.
With `"never"`, and for a CFBA image, the image is written all the same when
the synchronization of the option fails, and the operator is told at once,
once for each image (FE0508E). From then on a failure of the host can leave
an image that says it was closed and is damaged: check it. The run does not
close such an image (FE0505E at its end), nor does `--repair`, which ends
with an error and changes nothing where the host cannot synchronize the
file; if that fails only later in the repair, check the image again.
Ferrite opens the image in that state as well. With a number of seconds or
`"always"` the write fails instead: equipment check, and FE0505E.

With a number of seconds or `"always"`, a compressed image is moreover kept
so that this holds: the space a table entry gives up is used again only
after a synchronization, a new table is on the disk before the entry that
points to it, and what the writer packs gets its entry after its data. The
tables it makes lie at multiples of their entry size, so that no entry
crosses a sector of the disk (tables the image had before stay where
they are). A
synchronization that fails at an interval is told once until one works
(FE0508E): what was written before it may not be on the disk. The tracks
are written again at once as the file then has them, for the next
synchronization; whether the host's system still had them is not known,
so check the image. With `"always"` it is the program's unit check, equipment
check in the sense, and the tracks are written again and synchronized
when the next write is tried. The synchronization is `fdatasync`, on
macOS `F_FULLFSYNC`, which also empties the drive's own cache.

Measured on a Mac with its internal solid-state disk (MVS/CE with one
CPU, its volumes CCKD, `fsync` on all of them; a copy of a million
records, which is about 100,000 channel programs that write, and an
assembly):

| `fsync` | The copy | The assembly | Both at once |
|---|---|---|---|
| none | 10 s | 2 s | 12 s |
| `5` | 10 s | 2 s | 11 s |
| `"always"` | 777 s | 11 s | 751 s |

So an interval costs nothing that can be measured, and `"always"` about 7.5
ms for every channel program that writes to a compressed image. These times
are from an earlier version: the synchronization was then made on the thread
of the CPU that started the program, which did not run meanwhile, and MVS
counted the time as the job's CPU time (770 s of the copy's 777 s).

Now the writer of the drive's storage control makes the synchronization.
The channel program has run to its end, the CPU that started it goes on
with other work, and the program's ending is presented when the file is
synchronized: until then the subchannel is working (START I/O and TEST I/O
to the drive give condition code 2), and the other drives of the storage
control are not held up. A job that writes still waits for each of its
programs, so `"always"` stays a setting for a volume that is written
seldom and must not lose a write, not for work volumes; but the wait is
I/O time now, and other work runs in it. A storage control with such a
volume has a writer, whether the image is compressed or not. On the cloud
host, whose disk synchronizes in about 0.13 ms (MVS/CE, CCKD volumes, the
setting on all of them, the copy of a million records, times of several
runs):

| | The copy | Its CPU time by MVS | The assembly beside it |
|---|---|---|---|
| one CPU, before | 49 s, 51 s | 47 s, 48 s | 7 s, 9 s |
| one CPU, since | 53 s, 54 s | 20 s, 21 s | 9 s, 9 s |
| two CPUs, before | 52 s, 52 s, 52 s | 36 s, 38 s, 37 s | 12 s, 13 s, 13 s |
| two CPUs, since | 55 s, 58 s, 61 s | 21 s, 22 s, 24 s | 8 s, 8 s, 8 s |

The copy itself takes some seconds longer: each of its 116,000 commits
is handed to another thread, which then wakes the CPU, some 30 µs to
80 µs on that host. Against a synchronization of milliseconds on a real
disk that is little.

On a Mac with its internal solid-state disk (a synchronization about
3 ms, one run each): with one CPU the copy took 777 s before, 770 s of
them CPU time by MVS, and 654 s since, with 33 s of CPU time; with two
CPUs an assembly beside the copy takes 13 s in place of 71 s.

The copy's CPU time stays above the 8 s it has without the setting.
That is no loop: the guest executes about 6 % more instructions for a
program whose task now waits and is dispatched again. The rest is the
host's: instructions that run in short bursts after a sleep take it
longer, and MVS's clocks follow the host's.

| Device | Cylinders (with alternates) | Heads | Storage control | Manuals |
|---|---|---|---|---|
| 2314, 2319 (A series; model 1 by the control unit's `model = "1"`, other seek times) | 203 | 20 | 2314 storage control | GA26-3599-6 |
| 3330 | 411 | 19 | 3830 or 3880 | GA26-1592-5, GA26-1615-3, GA26-1661-9 |
| 3330 model 11 (`MODEL=11`) | 815 | 19 | 3830 or 3880 | GA26-1615-3, GA26-1661-9 |
| 3340 with the 3348-35 (`MODEL=35`) | 349 | 12 | 3830 model 2 or 3880 | GA26-1619-4, GA26-1617-3, GA26-1661-9 |
| 3340 with the 3348-70 (`MODEL=70`) | 698 | 12 | 3830 model 2 or 3880 | GA26-1619-4, GA26-1617-3, GA26-1661-9 |
| 3340 with the 3348-70F (`model = "70F"`) | 698 | 12 | 3830 model 2 or 3880 | GA26-1619-4, GA26-1617-3, GA26-1661-9 |
| 3344 B2, B2F (`model = "B2F"`), a logical volume | 698 | 12 | 3830 model 2 or 3880 | GX20-1979-0, GA26-1619-4, GA26-1661-9 |
| 3350 | 560 | 30 | 3880 | GA26-1661-9, GX20-1983-0 |
| 3375 | 960 | 12 | 3880 | GA26-1666-2, GA26-1661-9 |
| 3380 A04, AA4, B04 (`MODEL=A`) | 886 | 15 | 3880 or 3990 | GA26-1664-3, GA26-1661-9, GA32-0099-06 (on the 3990) |
| 3380 D, J (`MODEL=D`, `J`) | 886 | 15 | 3880 with an attachment feature, or 3990 | GA26-1661-9, GA32-0099-06 |
| 3380 E (`MODEL=E`) | 1,771 | 15 | 3880 with an attachment feature, or 3990 | GA26-1661-9, GA32-0099-06 |
| 3380 K (`MODEL=K`) | 2,656 | 15 | 3880 with feature 3005, or 3990 | GA26-1661-9, GA32-0099-06 |
| 3390 model 1 (`MODEL=1`) | 1,114 | 15 | 3990 | GX26-4577-0, GA32-0098-1, GA32-0100-1, GA32-0099-06 |
| 3390 model 2 (`MODEL=2`) | 2,227 | 15 | 3990 | GA32-0099-06 |
| 3390 model 3 (`MODEL=3`) | 3,340 | 15 | 3990 | GA32-0099-06 |
| 3390 model 9 (`MODEL=9`) | 10,020 | 15 | 3990 | GA32-0099-06 |

The model of a 3380 or 3390 is IODEVICE's `MODEL=`, or else the image's
size: the smallest model whose cylinders through its last alternate,
diagnostic or device-support cylinder (GA32-0099-06, Tables 160 and 163)
hold the image: up to 887 cylinders the 3380 A, up to 1,782 the E, up to
2,670 the K; up to 1,155 the 3390 model 1, up to 2,267 the model 2, up to
3,355 the model 3, up to 10,065 the model 9. So Hercules' images with
alternate cylinders (1,772 cylinders for its 3380-2, 2,658 for its 3380-3)
are an E and a K. The D and the J have the A's size and are chosen by
`MODEL=` alone. An image larger than its model, or than every model, is
refused at the power-on reset (it was once cut to the 3380 A's or the 3390
model 1's cylinders without a word). An image smaller than its model is a
smaller volume: Sense ID and Read Device Characteristics give the model's
values, and a seek beyond the image is rejected, but to a CE or SA cylinder
(below). A program reaches the cylinders of normal access authorization
(Tables 161 and 164): on the 3380 through the alternate cylinder, on the
3390 the primary cylinders only, so that a seek to a 3390's alternate
cylinder is rejected though a full image has it. The 3380 D, E, J and K
attach to the 3990, or to a 3880 with an attachment feature.

**The 3880's storage directors** (GA26-1661-9 pp. 1-2 to 1-4, 1-9, Fig.
4-3). A control unit of `UNIT=3880` is one storage director, and its disks
are of one disk storage option: the 3340 and the 3344; the 3330, the 3333
and the 3350; the 3370, with the 0671 and the 3310 (a model choice, as p.
1-2 lists the 3370 alone); the 3375; or the 3380. "The five disk storage
options listed above are mutually exclusive on a storage director" (p.
1-2): two of them on one control unit are refused at the power-on reset.
The 3880's `model` in `cpc.toml`, 1 to 4, is checked against the
director's disks and features
([configuration](configuration.md#control-unitnnn)): the model 1 attaches
all but the 3380, the model 2 any option (its 3380s the A), the model 3
the 3380 only, the model 4 the 3370 and the 3375 only. Model choice:
Ferrite does not join two control units into one 3880, so a model 2's
director takes either kind, and the model 4's single director is not
checked against another. The model is a check of the configuration only,
and changes nothing a program sees: Sense ID byte 3 is `01` for the models
1, 2 and 4, and `03` for the 3380 on a model 2 or 3 (Fig. 4-3, note 1), as
without a model; the speed matching buffer sets its own (`C1`, `C3`,
below). A refusal ends the power-on reset with its text (FE0001E), as the
other checks of a disk's control unit do. Not modelled: the models 11, 13,
21 and 23, the number of strings and drives a director takes (pp. 1-7 to
1-9), the A04 apart from the AA4 (p. 1-8), and the channels' data rates.

**The storage director's ID** (GA26-1661-9 pp. A-7, 7-6, 7-7, 8-7, 8-9,
8-14, 9-7, 9-9, 9-15, 9-17, 10-7, 10-8, 10-15, 11-7, 11-9, 11-14, 11-16,
11-20, 11-24, 12-9, 12-11, 12-18, 12-25, 12-30). Each control unit of
`UNIT=3880` has a one-byte ID, given at the power-on reset: the CPC's 3880
control units in ascending `CUNUMBR` take X'02', X'04', X'06' and so on,
never X'00' or X'01' ("Numbering should not begin with X'00' and X'01'",
p. A-7). The even IDs are 127, so a power-on reset whose IOCDS has a 128th
3880 control unit is refused. The sense bytes carry the ID of the director
they are transferred through: the Sense's path, or for format 6 the
interface whose counts they hold, so a disk on two control units tells
which one a path came through, and a drive served to another CPC gives its
own control unit's.
- Byte 21 of format 0 on every drive of the 3880 and the 3370; on the
  3350 only in the Sense of a unit check ("a contingent connection
  exists", p. 9-9), zero otherwise.
- Byte 21 of format 1 on the 3350, the 3375 and the 3380; of format 2
  on every CKD drive of the 3880; of format 4 on the 3375 and the 3380;
  none in format 5.
- Format 6 (Read and Reset Buffered Log and the offload): byte 6 on
  every drive of the 3880 and the 3370, and byte 21 too on the 3375 and
  the 3380.

The 3830's drives, the 3990's (its bytes 20-21 are the subsystem
identifier), the 0671, the 3310, the 933x and the 2314 have no such byte.
Not modelled: the 3375's and 3380's controllers' physical IDs (p. A-8) and
the 3344's physical drive identification in format 1 byte 21; a
`director-id` key for a real installation's IDs.

**The 3330 and 3333 on the 3880** (GA26-1661-9 pp. 1-7, 4-6, 4-9, 4-14,
4-57, 4-59, 4-72, 8-6, 8-7). A 3330 or 3333 is a 3880's drive when its
control unit's `UNIT` is `3880`, and a 3830's when it is `3830`; another
control unit is refused at the power-on reset. The 3333 is a 3330: Fig.
4-3 has no row for it, and its drives answer as the 3330's model. The
device is the same on both: its cylinders, heads, capacity and sector
formulas, the end-of-file byte. On the 3880 it has the 3880's command set,
as the 3340 and the 3350 have:
- Sense ID is `FF 3880 01 3330 01` for the models 1 and 2, and
  `FF 3880 01 3330 11` for the model 11. Byte 3 is `01`, as on the 3880
  models 1 and 2 that attach it (Fig. 4-3, note 1), with a `model` in
  `cpc.toml` or without.
- The seek ends with channel end and device end together. Read Multiple
  Count, Key and Data is accepted. Read Sector after a Set Sector with no
  record processed gives the sector set minus 4 (minus 3 on the 3830 model
  1; 0 on the 3830 model 2, where the 3330 attaches via a 3333, and for
  the model 11, which only the model 2 attaches).
- Set File Mask's bit 5 reaches no further: the seek chart has no CE or
  SA cylinder for the 3330, so cylinder 410 (814 on the model 11) and
  head 18 are the last whatever the mask says. Bit 7, PCI fetch mode, is
  accepted and changes nothing.
- Write Home Address must be chained from a satisfied Search Home
  Address Equal of four bytes or more, with no exception for a defective
  track (p. 4-72 names one for the 3340, 3344 and 3350 only). Otherwise
  it is command reject, invalid sequence (format 0, message 2), and
  nothing is written. The address is not checked against the track. On
  the 3830 Write Home Address is as before.
- Sense byte 4 has the drive's code in bits 2-7, A `111000` to H
  `000111`, as on the 3830 (p. 8-6). Model choice: bits 0-1, "the
  physical controller selected", are zero. Byte 6 has the cylinder's 256
  in bit 1, on the model 11 its 512 in bit 1 and 256 in bit 2, and the
  head in bits 3-7 (p. 8-7).
- Read Device Characteristics, Read Special Home Address and Write
  Special Home Address are rejected.

Not modelled: the string rules of p. 1-7 (a 3333 first, at most three
3330s on it) and the remote switch. The string switch is a 3330 on two
control units (below).

**The 3380 on the 3880** (GA26-1661-9 pp. 1-8, 1-9, 4-14, 4-15, 4-58,
4-59, 4-69 to 4-71). A 3880 model 2 or 3 takes the 3380 A04, AA4 and B04.
With the control unit's feature `3380-extended-attachment` (#8173 with
#9208) it takes the D and the E as well. With `3380-aj4-ak4-attachment`
(feature 3005) it takes the D, E, J and K. Given both, feature 3005 rules:
Sense ID byte 3 and Read Device Characteristics byte 2 are X'05'. Without
a `model` in `cpc.toml` either feature stands for a model 3; with one, the
features are the model 3's. A model the attachment does not carry is
refused at the power-on reset. Model choice: with feature 3005 the A is
refused, since Fig. 4-4 gives it no values with the feature ("N/A") and p.
1-9 continues the AD4 and AE4 only.

- Sense ID is `FF 3880 03 3380` and the model's byte: `02`, `06`, `0A`,
  `16`, `1E` for the A, D, E, J, K. Byte 3 is `05` with feature 3005 (Fig.
  4-3, note 3). Model choice: the J and K have `16` and `1E`, as Fig.
  4-4's byte 5 and the 3990's Table 34 print them; Fig. 4-3's note 5
  prints `12` and `1A`. Byte 6 X'02' (with the model's bits) announces
  dynamic path selection, so the drive takes the path group commands
  (below).
- Sense byte 4 follows chapter 12 (pp. 12-7, 12-8). On the A, D and E: bit
  0 one (the dynamic path selection function), bit 1 one on the D and E,
  bits 2 and 3 zero, and bits 4-7 the spindle and the actuator, the device
  address's low four bits. On the J and K: bits 0-1 the controller path,
  zero, bit 2 the string address, the device address's X'10' bit, bit 3
  zero and bits 4-7 as on the A (model choices).
- Read Device Characteristics needs either feature, and gives the 64
  bytes of Fig. 4-4 for the model. Byte 2 is `03`, or `05` with feature
  3005, which also sets byte 42 to `09` and bytes 44-45 to `BB74`. It has
  no chaining requirements and resets the orientation. Without a feature
  it is command reject, as before.
- With feature 3005, Set File Mask's bits 5 and 6 are the access
  authorization (Fig. 4-2):
  - `00` is normal access, through the alternate cylinder;
  - `01` reaches every cylinder the image has;
  - `10` reaches the diagnostic and device-support cylinders of the D
    and E, and only the diagnostic (CE) cylinder of the J and K;
  - `11` reaches what `01` reaches, and "retry and correction of data
    checks is inhibited" except during a read command other than Read Home
    Address (below).

  A seek the mode does not permit is rejected, as a seek beyond the
  normal cylinders is.
- On the D and E, mode `10` restricts the seeks only ("may only seek
  to"). A track sought before the mask keeps its data transfer until the
  next seek. This is a model choice: note 1, which the manual says of
  the AE4, read this way, and applied to the D as well.
- On the J and K the restriction holds "regardless of whether the seek
  precedes or follows the Set File Mask". A read or a write on any other
  track is file protected (model choice).
- Without feature 3005, bit 6 is rejected as before (Hercules accepts it),
  and bit 5 lets a seek reach the CE and SA cylinders (below).

Dynamic path selection's path groups are below. Not modelled: reconnection
on another path, which S/370 does not have, device level selection. ECC
correction, retry and its inhibition are below. The attachment features are
no channel switch: Device Reserve and the device server still need a switch
feature. The speed matching buffer of the A04, AA4 and B04 is below.

**The speed matching buffer** (GA26-1661-9 pp. 1-4 to 1-6, 4-23 to 4-32,
4-56, Figs. 4-3 and 4-4, pp. 11-5, 12-5). The control unit's feature
`speed-matching-buffer` gives a 3880's director of 3375s, or of 3380 A04,
AA4 and B04, the speed matching buffer for the 3375 or the 3380
([configuration](configuration.md#control-unitnnn)). It is refused on a
director of another option, with either 3380 attachment feature ("cannot
be used with the 3380 Extended Attachment on the Model 3 or if the 3380
AJ4/AK4 Attachment (Feature 3005) is installed", p. 1-5), and on a
model 4. With it:

- Sense ID byte 3 is `C1` for the 3375 and `C3` for the 3380 (Fig.
  4-3, notes 2 and 3). Model choice: the Channel Speed Control switch is
  set for high speed. A real 3880 on the channel of a 158 or a 168, the
  processors that need the buffer, would be set for low speed and give
  `E1` and `E3`; Ferrite's channels have no data rate, and `E1` and `E3`
  are not offered.
- The 3380 answers Read Device Characteristics with Fig. 4-4's column of
  the A04/AA4/B04 "With SMB": the column without it, with byte 2 `C3`.
  Model choice: the figure over p. 4-69's text, which has the command
  "supported only by the 3380 Extended Attachment feature and the 3880
  Model 3 with the 3380 AJ4/AK4 Attachment (Feature 3005)"; the
  alternative is command reject, as without the buffer. The 3375 rejects
  it: Fig. 4-4 has no 3375.
- Define Extent (X'63') and Locate Record (X'47') are accepted, and Write
  Update Data (X'85'), Write Update Key and Data (X'8D') and Write CKD
  Next Track (X'9D') in a Locate Record's domain, as on the 3990 with the
  3880's differences:
  - Define Extent must not follow a Define Extent, Set File Mask or
    Space Count in the chain, and Set File Mask and Read IPL must not
    follow it (command reject, message 2). Byte 0 bits 2 and 6, and
    bytes 4 to 7, must be zero, and byte 1 must be X'C0' (message 4).
    The blocksize is taken as given, zero included: the manual names no
    limit and no meaning of zero (model choice). An extent that includes
    a CE or SA cylinder (the 3380's 886 and X'FFFD', the 3375's 960 and
    961) needs byte 0 bit 5. X'FFFD', "interpreted as a large positive
    value", is accepted in the extent's end only.
  - Locate Record's operations are Orient, Write Data, Format Write,
    Read Data and Write Track; Read Tracks and Read are rejected
    (message 4). Byte 0 bit 0, "previous", is the 3990's data
    orientation, with Orient and Read Data only; bit 1, "search
    modifier", is its home address orientation, with Orient, Format
    Write and Read Data only; not both. Byte 1 has bit 0 only, the
    transfer length factor, with no upper limit: there is no Read Count
    suffix. Write Track ignores the sector.
  - A transfer length factor is retained for the chain. It "replaces
    the block size value retained from the Define Extent parameters or a
    transfer length factor value retained from a previous Locate Record
    parameter", and a later Locate Record without one takes it.
  - An Orient's search is made by the next command unless it is a
    control command other than Space Count, a sense command, Read Sector
    or Read IPL (p. 4-27): a write after it writes the record found. A
    search on the home address counts as a Search Home Address Equal for
    a Write Home Address after it.
  - With a Define Extent before them, a Seek outside the extent, and a
    Recalibrate when cylinder 0 head 0 is outside it, are file protected
    (pp. 4-4, 4-6), as on the 3990.
  - Read IPL acts as a Define Extent with mask X'00', global attributes
    X'C0', blocksize zero and the whole volume (p. 4-56), for a Locate
    Record after it. An update write then needs a transfer length
    factor.
  - Unit check with intent violation (sense byte 2 bit 4) ends:
    - an update write whose record's length is not the blocksize or the
      transfer length factor;
    - Write Track on an R0 whose data is not 8 bytes;
    - a head switch of X'85', X'8D' or X'9D' to a track with no record
      after its home address.

    Model choice: with invalid track format (byte 1 bit 1), as the 3990
    has it for the record's length; the manual names only byte 2 bit 4.
    Write CKD Next Track at the extent's end is file protected (model
    choice, as on the 3990).
  - Locate Record Extended (X'4B') and Read Track (X'DE') are not the
    3880's (Fig. 4-1): invalid command.
- Without the buffer, with feature 3005 too, these commands are invalid
  commands, as before: the manual makes each "valid only when the speed
  matching buffer for the 3375 or 3380 feature is installed".

VM's CP copies Sense ID byte 3's high nibble into RDEVMDL, and with the
buffer uses Define Extent and Locate Record on the 3880. Not modelled:
- the buffer's timing, and the revolution lost on writes without Locate
  Record;
- the channel's CCW address running ahead and PCI at other times (p.
  5-18), so byte 2 bit 5 (imprecise ending) is never set and byte 3 is
  zero;
- data chaining in X'0D' and X'8D', which "should not be attempted" and
  works here as without the buffer;
- command retry;
- the rule that both paths of a device have the buffer or neither (p.
  5-17), which needs multipath;
- Diagnostic Control, which is not valid on a 3380 with the buffer (p.
  4-91) and not on the 3375.

Hercules has no speed matching buffer. Its 3880 rejects Define Extent,
as Ferrite's does without the feature, so there is no H row and no
oracle.

An end-of-file record (data length 0) takes room on the track for the data
area its storage control writes: one byte of zeros on the 3330, the 3340
and the 3350 (GA26-1592-5 p. 68; GA26-1661-9 pp. 5-6, 5-7, whose note
raises the 3330's overhead of 135 by one for each end-of-file record), 32
bytes on the 3375 and 20 on the 3380. The 3340 on the 3830 model 2 takes
the byte as on the model 1, inferred: GA26-1617-3 cannot be searched here,
and GA26-1619-4 does not say. The 2314 writes only its four check bytes
(GA26-3599-6), which its overhead covers. Nothing of the data area is
stored or read, and the sector formulas do not count it. A format write
whose records do not fit with it is an invalid track format; Hercules
takes records up to its track image.

The commands of the CKD set: Seek, Seek Cylinder, Seek Head, Recalibrate, Set
File Mask, Set Sector and Read Sector (not on the 2314), the searches, the
reads and the writes, Read IPL, Sense, Read Multiple Count, Key and Data (3880,
3990), Read and Reset Buffered Log (3830 and 3880 with the usage counts, below;
3990 with zero counts), Read Device Characteristics (X'64', the 3990, and the
3880 of a 3380 with an attachment feature), Read Special Home Address and Write
Special Home Address (the 3375 and the 3380 on the 3880, below), the diagnostic
commands of the 3830 and the 3880 (below), and on the 3990 Define Extent,
Locate Record, Locate Record Extended and the commands of their domain (below).
Record overflow where the device has it, the file mask, and seek times that
grow with the distance (linearly; the 2314 model 1 by the curve of its manual).
Set Sector does not wait for the track to turn, but leaves the heads where it
would have turned to: the next count area is that of the first record whose
sector is the one set or a later one, so that the search of the record whose
sector was set is satisfied the first time; a search from any other sector
finds its record after the index point. The 3390's sector of a record is
`(1428 + 238 + bytes of the records before it) / 272`, the 3990 reference's
formula with the factors that Read Device Characteristics gives.

Read Sector gives the sector of the record processed last; after a Set
Sector with no record processed since, the sector set less the drive's own
amount, given with each drive below. Where it stops depends on the storage
control:
- On the 3830 model 2 a 3330's (the models 1, 2 and 11) gives zero
  after any of the seek commands (Seek, Seek Cylinder, Seek Head,
  Recalibrate) or a Set Sector, until a record is processed again
  (GA26-1617-3 p. 40). The 3340 on the model 2 keeps its record over a
  seek, as do the drives of the 3830 model 1 and of the 3880.
- A system reset makes it give zero on the 3830 model 2's 3330, on the
  3880 (GA26-1661-9 p. 4-57) and on the 3990; the 3830 model 1's 3330
  and the model 2's 3340 keep the value. A system reset of another
  interface, while the drive is in a chain of its own interface,
  leaves that chain's value alone.

A write the file mask inhibits is not executed: unit check in its initial
status, with the sense its storage control's manual gives. On the 2314
that is command reject and file protected (GA26-3599-6 pp. 25, 26, 29). On
the 3830 and 3880 it is command reject alone, with no format 0 message:
their file protected is for seeks, multitrack operations and overflow only
(GA26-1592-5 folios 28, 88, 89; GA26-1617-3 folios 20, 74, 75, 82, 83;
GA26-1661-9 pp. 4-13, 8-1 to 12-4). On the 3990 it is command reject with
format 0, message 2 (GA32-0099-06 4.9.2 to 4.9.7; for the update writes a
model choice). The mask is checked when the write command arrives, before
its sequence. A seek the mask inhibits is file protected alone on all of
them. Hercules gives command reject alone on the 2314, and file protected
without command reject for a Write Home Address or Write R0 the mask
inhibits.

The head switch of a multitrack operation where the mask's bits 3-4 are
`11` is file protected alone too, in its ending status with channel end
and device end (GA26-1592-5 folios 28, 66, Fig. 24; GA26-3599-6 folios 29,
59, Fig. 47); in record overflow with operation incomplete. Hercules ends
a multitrack Read Count so on the 3330 and the 2314 alike. OS/VS1's and
SVS's IEHATLAS meet it by design.

Read Multiple Count, Key and Data starts at the next count area after R0 and
ends at the end of the track. Where the index point comes first, as on a
track with only R0 or after the count of the last record, it ends with
channel end and device end and transfers nothing (GA26-1661-9 p. 4-54;
GA32-0099-06 4.7.8), with or without track orientation.

The 2314's file scan (GA26-3599-6 pp. 27, 36-38, 49-51, 66): Search Key
and Data compares its argument with the key and data areas of a record and
its overflow segments, an argument byte X'FF' not compared. When overflow
incomplete stops it at a head switch, sense byte 5 names the Continue Scan
command that resumes it: X'25' Search Equal, X'45' Search High and X'65'
Search High or Equal while the comparison is equal so far, X'55' Not Set
Status Modifier once it is decided unsatisfied, X'75' Set Status Modifier
once it is decided satisfied. A Continue Scan works "like a read data
command, except that data is searched rather than read" (p. 50): it
compares its argument with the data area of the record Read Data would
take and of its overflow segments, with no key, under the file mask as
Search Key and Data, and has no chaining requirements. Model choices:
X'35', which App. B also names Set Status Modifier and sense byte 5 never
gives, as X'75'; Fig. 44's "If CCW count equals key length, command is
effectively a 'Search Key'" as said of the Search Key and Data being
continued; the multitrack forms X'A5' to X'F5' as the multitrack Read
Data. No system issues them, and Hercules rejects Search Key and Data and
Continue Scan.

Set Sector beyond the last sector of the track is accepted like X'FF', as
on Hercules, where the manuals reject it. The times are taken in the
deterministic mode with virtual time only: in the real-time mode of
`ferrite run` no device takes its mechanical times.

| | 2314 | 3830 | 3880 | 3990 |
|---|---|---|---|---|
| Sense bytes | 6 | 24 | 24 | 32, in the 24-byte compatibility format |
| Sense ID | rejected | rejected | yes | yes, seven of its twelve bytes |
| Read Device Characteristics | rejected | rejected | for a 3380 with an attachment feature, else rejected | yes |
| Rotational position sensing | no | yes | yes | yes |
| Space Count | yes | yes | yes | rejected |
| Search Key and Data | yes | rejected | rejected | rejected |
| Continue Scan (X'25' to X'75', X'A5' to X'F5') | yes | rejected | rejected | rejected |
| Device Reserve, Device Release | with `two-channel-switch`, which also stands for the 2314/2844 configuration | with a channel-switch feature | with a channel-switch feature | yes |
| Unconditional Reserve | rejected | rejected | with a feature, for the 3350, 3375 and 3380 | yes |
| Read Special Home Address, Write Special Home Address (X'0A', X'09') | rejected | rejected | the 3375 and the 3380 | rejected |
| Write Home Address only after a satisfied Search Home Address Equal of four bytes or more | no | the 3340, unless it flags the track defective (GA26-1617-3 p. 46) | the 3340 and 3350, unless it flags the track defective; the 3330 always; the 3375 and 3380 always, with the track's own cylinder and head (GA26-1661-9 pp. 4-71, 4-72) | outside a Locate Record's domain, after a satisfied Search Home Address Equal, with five bytes, the accessed track's address and flag bits 0-5 zero (GA32-0099-06 4.9.3) |

The 3340 has the data module 3348-35 or 3348-70, by IODEVICE's `MODEL=` or
the image's size (up to 351 cylinders the 35, up to 701 the 70; Hercules'
images of 349 and 698 cylinders): 12 heads, 8,535 bytes a track with an
overhead of 167 bytes a record and 242 with a key (GA26-1619-4 p. 9), record
overflow, a home address of seven bytes with its skip displacement. A
program reaches the cylinders of data and of alternate tracks (0-348 and
0-697, GA26-1617-3 pp. 16-18); the CE and SA cylinders (349 and 350, 698
to 700) on the 3880 only with Set File Mask bit 5, from the image or beside
it (below). It has the RPS feature: 64 sectors, the sector of record n
`(353 + Σ(KL + DL + C)) / 140` (GA26-1617-3 p. 63), and Read Sector after a
Set Sector with no record processed gives the sector set minus 3. On the
3830 model 2 it has Read Multiple Count, Key and Data (GA26-1619-4 p. 30)
and no Sense ID; on the 3880 Sense ID gives `FF 3880 01 3340` and `01` or
`02` for the module. Its sense byte 2 has the RPS feature and the module
(`81`, `82`), byte 4 a bit for the drive. Write Home Address follows a
satisfied Search Home Address Equal of four bytes or more unless it flags
the track defective.

**The 70F and the 3344**. The 3348 data module 70F is a 70 with cylinders
1-5 under fixed heads; the 3344 presents each of its drives as four
logical volumes of a 3348-70's geometry and image (GX20-1979-0, cited
[1979]; GA26-1619-4, [1619]; GA26-1661-9, [3880]). IOCP's `MODEL=` has one
or two characters (GC24-3964-3 p. 2-13; GC28-1027-7 pp. 2-18, 3-23), so
`model` of the device's `[device."nnn"]` in `cpc.toml` names the 70F and
the B2F: `35`, `70` or `70F` on a 3340, `B2` or `B2F` on a 3344.
IODEVICE's `MODEL=` is documentation for these two, as the IOCP does not
validate it (p. 2-13); given with `model`, it must be the same or its
first two characters (`MODEL=70` with `70F`, `MODEL=B2` with `B2F`), else
the power-on reset refuses it, naming the device, both values and the
valid ones.
- **Fixed heads.** A seek to a cylinder under them, 1-5 of the 70F
  ([1619] pp. 3, 6, 16) and 1-10 of a B2F's primary address ([1979] p. 2;
  [1619] p. 3), needs no access motion: on the 3830 it ends with channel
  end and device end together; on the 3880 every seek ends so already.
  Model choice: the arm stays where it was, and the next seek under the
  moving heads is timed from there. A B2F's secondary addresses have no
  fixed heads.
- **The 3344's addresses.** The unit address's bits 2-7 are the logical
  volume, bits 0-1 the storage director ([1619] p. 16): a 3344 range of
  the IOCP aligned to 64 addresses decodes as [3880] Fig. A-3 has it,
  one not aligned decodes per address all the same. On string 0 the
  primary addresses are X'02'-X'07' (drives C-H), on string 2 X'10',
  X'11' and X'14'-X'17'; the secondaries are X'20'-X'37' and on string 2
  X'1C'-X'1F' and X'38'-X'3F'. A `UNIT=3344` at another address, a
  3340's, is refused at power-on, naming the string's 3344 addresses.
- **Sense ID**, on the 3880: `FF 3880 01 3340 02` for the 70F (Fig.
  4-3 has the 35 and the 70 MB module only; the 70F is a 70 MB module),
  `FF 3880 01 3344 00` for the 3344. On the 3830 model 2 none, as for
  the 3340.
- **Sense byte 2**: bit 0 RPS (always installed on the 3344), bit 4 on
  the 3344 (the 3880's drive type; on the 3830 [1619]'s "Compatibility
  Mode", on by model choice: "The 3344 always operates in 3340
  compatibility mode", [1979]), and in bits 5-7 the module: 001 the 35,
  010 the 70 and the 3344, 110 the 70F and a B2F's primary address
  ([3880] p. 10-5: "Presented only on this primary logical volume of the
  3344"). Model choice: GA26-1617-3 p. 84 prints 101; 110 is a 70 MB
  module (bit 6) with fixed heads (bit 5), by format 1 byte 9's weights
  ([3880] p. 10-10; [1619] p. 37). So: `82` the 70, `86` the 70F, `8A`
  the 3344, `8E` a B2F's primary.
- **Sense byte 4** of the 3344: on the 3880 the string in bits 0-1 and
  the drive in bits 5-7 ([3880] p. 10-6); on the 3830 the drive's bit
  A-H as a 3340's, as [1619] p. 35 prints only "PHYSICAL DRIVE
  IDENTIFICATION" (model choice). Byte 6 on the 3880 carries the seek
  argument's 1,024 in bit 0 and 2,048 in bit 3 ([3880] p. 10-7).
- **CE and SA cylinders** of the 3344, on the 3880 with Set File Mask bit 5:
  2,800-2,804 and 2,805 ([3880] pp. 4-6 to 4-10). Model choice: each logical
  volume's image holds them after its 698 cylinders, image cylinders
  698-703, and those the image lacks are kept beside it (below); a seek to
  698-2,799 is an invalid argument (command reject, message 4). Not on
  the 3830.

No system tells a 3344 or a 70F apart: MVS generates a 3344 as
`UNIT=3340`, and Hercules has neither (dasdinit: "HHC01462E devtype 3344
not recognized"). The unit tests and their mutations are the only check
of these rules; no system has exercised the fixed heads, the arm left in
place, the 3344's addresses, its CE and SA cylinders, or the sense bytes
above. No listing of the devices shows `model`, as Ferrite has no
`display device`. Not modelled: the four logical volumes' shared access
mechanism and the drive busy between them (each address has an arm of
its own), the 3344's physical cylinders, the PA bytes and seek
verification, its Read Only switch per drive (per address here), a 70F
on a drive without the fixed head feature, the IFA's addresses, and the
string rules. A 70F or 3344 volume is made with `ferrite dasd init
<file> 3340-70`; one of 704 cylinders holds the 3344's CE and SA
cylinders.

The 3375 attaches to the 3880 only. Each of the two access mechanisms of its
HDA is a device with an address and an image of its own (GA26-1666-2 folios
26, 27): 12 heads, the data cylinders 0-958 and the alternate cylinder 959,
which a program reaches, in an image of 960 cylinders (images of up to 962
are taken, Hercules' `dasdinit -a`; a larger one is refused). The CE and SA
cylinders 960 and 961 are reached with Set File Mask bit 5, from the image
or beside it (below). A track holds 35,616 bytes in 1,125 segments of 32
bytes: a record takes 12 segments, 17 with a key, and its key and data
rounded up to segments (folio 7); an end-of-file record takes a segment of
data, the 32 bytes of zeros the 3880 writes (GA26-1661-9 pp. 5-6, 5-7). No
record overflow, so Write Special Count, Key and Data is rejected; a home
address of five bytes. 196 sectors, the sector of record n
`(832 + Σ(KL* + DL* + C)) / 192` with the lengths rounded up to 32 and C 384
or 544 (p. 5-10); Read Sector after a Set Sector with no record processed
gives 0, which the manual leaves unpredictable. Sense ID gives
`FF 3880 01 3375 00`. Sense byte 4 has the controller of the string (the
address's bits 3-4) in bits 3-4 and the access mechanism (bits 5-7) in bits
5-7; byte 6 the cylinder's 512 and 256 in bits 0 and 1 and the head in bits
4-7 (chapter 11). Write Home Address follows a satisfied Search Home Address
Equal of four bytes or more, with no exception for a defective track, and
must give the track's own cylinder and head (pp. 4-71, 4-72). Seeks take
from 10 ms for one cylinder to 37 ms for the full stroke, 19 ms over a third
of it, the average of folio 1. Its channel-switch features are the 3880
Model 4's `two-channel-switch` and the pairs, but not both on one control
unit (p. 1-4).

**Read and Write Special Home Address, and Set File Mask bit 5**
(GA26-1661-9 pp. 4-6, 4-48, 4-74, 4-75, Fig. 4-2; the message tables pp.
11-9, 12-11, 12-12). The 3375 and the 3380 on the 3880 have both commands.
Every other drive, and the 3380 on the 3990, rejects them as invalid
commands.

- **Who may issue them.** A Set File Mask earlier in the chain with bit 5
  on; with feature 3005, any access authorization but normal (`01`, `10`
  or `11`). The latter is a model choice: Fig. 4-2 names none. `10` is the
  diagnostic authorization; `01` reaches the data tracks whose surface
  defects Write Special Home Address defines; `11` acts as `01`. Otherwise
  it is command reject with message 5 ("Diagnostic read or write command
  not permitted by the file mask") in initial status.
- **Read Special Home Address** (X'0A') transfers 27 bytes on the 3375 and
  28 on the 3380, in p. 4-75's layout: skip control, segment number,
  physical address, flag, cylinder and head, four bytes not used. Model
  choice: every byte is zero but the flag's bits 6 and 7 (below) and the
  cylinder and head (bytes 19-22 on the 3375, 20-23 on the 3380). The
  image records no skip control, segment number or physical address.
  Hercules gives the same bytes for a track not flagged. The command reads
  from the index point, as Read Home Address does, and leaves the heads
  after the home address, so Read R0 may follow. Another count gets the
  channel's incorrect length unless SLI is on. With feature 3005 a Seek,
  Seek Cylinder, Read IPL or Recalibrate must come earlier in the chain,
  else message 2 (model choice: not necessarily just before it, as the Set
  File Mask must precede it too).
- **Write Special Home Address** (X'09') also needs the mask's bits 0-1
  `11`; without them it is a write the file mask inhibits, command reject
  alone. A count shorter than 27 or 28 gets message 3. The manual checks
  the values "for validity" without saying what is valid. Model choice:
  the skip control, segment number and physical address must be zero, and
  the cylinder and head the track's own; else command reject with message
  4 in ending status, and nothing is written. So a defect definition is
  refused, not silently lost. The flag's bits 6 and 7 are kept beside the
  image (below). The rest of the track is erased. Write R0 may follow; any
  other command chained from it finds the heads at the index point ("the
  next command will not be oriented"). Hercules rejects the command as
  invalid.
- **Bit 5 without feature 3005** also lets a seek reach the CE and SA
  cylinders of p. 4-6's chart: the 3340-35's 349 and 350, the 3340-70's
  698 to 700, the 3344's 2,800 to 2,805 (image cylinders 698-703), the
  3350's 1,024 and 1,025, the 3375's 960 and 961, the 3380 A's and D's 886
  and X'FFFD', the E's 1,771, 1,780 and 1,781. Those the image lacks are
  kept beside it (below). Without bit 5 every cylinder beyond normal
  access is rejected as before, as is a seek beyond the image to any other
  cylinder: command reject, message 4, in ending status. The 3340 on the
  3830 model 2 keeps its rules.
- Read R0 on a track that has no R0 (erased by Write Home Address or
  Write Special Home Address, and nothing written after) is no record
  found at the second index point.

Command retry, its inhibition by bit 5 and the data checks are below. Not modelled: the correction code bytes.

**The CE and SA tracks beyond the image**. A real drive has its CE and SA
cylinders whatever a program wrote on its data cylinders; an image has no
place for those beyond its last cylinder. ICKDSF's `INSPECT ... PRESERVE`
reads the SA cylinder's skip displacement map and keeps its backup track
on the CE or SA cylinder (GC35-0033-32 topic 2.9.9). So the chart's
cylinders that the image lacks, reached with bit 5 (or, with feature 3005,
authorization '10'), are kept in a file beside the image,
`<image file>.ferrite.tracks`, which only Ferrite reads and writes: each
track written, by cylinder and head, in the image's own track format. A
track never written has its home address (flag '00') and a standard R0,
nothing after, as `ferrite dasd init` writes one; ICKDSF then defaults the
skip displacement data (ICK11392I). The file is written whole, a new file
renamed over the old, when the image's tracks are written: at the end of
the channel program that wrote a track, on the CPU's thread and not by the
storage control's writer, and when the image is closed, synchronized as
`fsync` says. So a backup track is as durable as the image's own tracks. A
file that cannot be written ends the program with unit check and equipment
check. With `shadow` each file of the chain has its own, a track read from
the highest file that has it and written to the file the writes go to. A
read-only drive reads them and writes none; a served drive has the
server's. Their home address flags are kept in the sidecar (below). The
tracks are no part of the image: not in its size, its header, Read Device
Characteristics or the format-4 DSCB. A file Ferrite cannot read, a track
that is no CE or SA track beyond the image, and a file at the name of the
next shadow file to be made are power-on errors that name the file;
`ferrite dasd check` checks by the same rules, `init` and `copy` refuse a
target with such a file, and `copy` does not take it along. Hercules
rejects any seek beyond the image.

A multitrack read or search on a CE or SA cylinder that the file mask opens
goes on from head to head as on any other, whether the image has the
cylinder or not, and ends with end of cylinder after the last head. The
drive test of ICKDSF's `ANALYZE` does this on the CE cylinder of a 3344,
3350, 3375 or 3380 (GG22-9216-0 p. 12). Where the mask does not open the
cylinder, the head switch is file protected.

A compressed image can have shadow files, as Hercules' `sf=` (`shadow` in
`emio.toml`): the base and up to eight shadows, a track read from the
highest file that has it, writes only to the highest, and to a new shadow
if that one is read-only. So a release whose base volumes and shadows are
read-only, such as VM/370 CE's or TK4-'s, stays as shipped.

**Read-only drives**. `readonly = true` without `shadow` makes the drive
read-only, as Hercules' `ro` without `sf=`: its Write Inhibit switch in
the Read-Only position, or what stands for it. The image is opened to be
read and locked shared. Ferrite never writes it: not its tracks, not a
compressed image's tables, not at the end of the run. Reads, searches,
Read IPL and Sense are as on a writable drive. How a write is rejected
follows each drive's manual:
- **The 3330 and 3333, the 3340 and 3344, the 3350 and the 3375** have
  the switch (GA26-1617-3 pp. 74, 75, 82, 83; GA26-1661-9 pp. 8-1, 8-4,
  9-1, 10-1, 10-4, 10-24, 11-1, 11-4). The 3375's manual says: "When the
  switch is set to Read Only, any write command is rejected" (GA26-1666-2
  p. 43). Every write command ends with unit check in its initial status,
  and nothing is written. The sense has byte 0 bit 0 (command reject)
  and byte 1 bit 6 (write inhibited). The commands are Write Home Address,
  Write R0, Write Count, Key and Data, Write Special Count, Key and Data,
  Erase, Write Data, and Write Key and Data. The switch is checked before
  the command's sequence and the file mask, so a write out of sequence
  also gives write inhibited.
- **The 2314** has no switch, only the file mask (GA26-3599-6 p. 29). A
  read-only 2314 takes every write as a write its file mask inhibits:
  command reject and file protected (byte 1 bit 5), a model choice. Seeks
  are not inhibited.
- **The 3380 and the 3390** have no switch either. Their storage controls
  inhibit writes on a data path, set by the Diagnostic Control command,
  and report a write there as an equipment check. GA26-1661-9 p. 12-4 has:
  "Bit 6 is set to indicate that the Diagnostic Control command has
  inhibited write operations on this data path. Byte 0, bit 3 (equipment
  check) is also set"; for the 3990, GA32-0099-06 5.2.1, 6.2.2 and 7.1. A
  read-only 3380 or 3390 is in that state on every path, a model choice. A
  valid write command, after the checks of its sequence and the file mask,
  gets sense byte 0 bit 3 (equipment check) and byte 1 bit 6 (write
  inhibited). On the 3880 it ends with channel end, device end and unit
  check, format 2, message 8, as a write on a path Diagnostic Control
  inhibited (below), and Enable Write does not end the state. On the 3990
  it ends with unit check in its initial status, format 0 and message 0.
  That this differs from the drives above is the manuals' doing: a drive's
  switch rejects the command, while the control unit's inhibited path is
  an equipment check.

Hercules gives equipment check and write inhibited on every CKD type, with
channel end, device end and unit check and byte 7 X'10'. The 3340's sense in
format 1 has byte 9 bit 4, Write Enabled, off for a read-only drive
(GA26-1619-4 pp. 44, 47). Ferrite presents no format-1 sense yet, so the bit
shows nowhere.

Several drives may have one read-only image. A drive that writes the image
is refused beside them at power-on. A compressed image that a killed run
left open is read as it is, and stays open: a read-only run never closes
it. `ferrite dasd check --repair` closes it, run on a copy of the image,
or on the image while no drive has it `readonly`.

**The diagnostic commands** (GA26-1661-9 Fig. 4-1, pp. 4-88 to 4-94;
GA26-1592-5 Fig. 12, folios 28, 53). "The Diagnostic commands are used for
maintenance purposes only" (p. 2-14); recovery programs issue Diagnostic
Control. They are valid on these drives, and elsewhere command reject,
message 1, in initial status, as every command a drive does not have:

| Command | On the 3830 | On the 3880 |
|---|---|---|
| X'44' Diagnostic Sense | 3330 | 3330, 3340, 3344, 3350 |
| X'53' Diagnostic Load | 3330 | 3330, 3340, 3344, 3350 |
| X'73' Diagnostic Write | 3330 | 3330, 3340, 3344, 3350 |
| X'F3' Diagnostic Control | none | 3330, 3350, 3380 without the speed matching buffer |
| X'C4' Diagnostic Sense/Read | none | every drive |

The 3340 and 3344 on the 3830 keep message 1 until GA26-1619's command
list is at hand. Ferrite's storage director has no diagnostic diskette and
no ROS device, keeps no microcode trace and finds no data checks:
- Diagnostic Load takes its byte, then ends with channel end, device end
  and unit check: intervention required, format 0, message 8 ("the IML
  device was not ready", on the 3830 "23FD Not Ready").
- Diagnostic Write without the file mask's bit 5 is not executed:
  command reject, message 5, in initial status. With it, on the 3880
  command reject, message 2, in initial status, as no Diagnostic Load
  loaded a test; on the 3830 it takes the 512 bytes and ends with
  channel end, device end and unit check, command reject, message D
  ("Diagnostic Write Code Mismatch"), or message 3 when the count is
  less than 512.
- Diagnostic Sense transfers 16 zero bytes: no error code was
  accumulated.
- Diagnostic Control checks the file mask's bit 5 (message 5), its count
  of 4 (message 3) and its four bytes (message 4), in this order, each
  with channel end, device end and unit check. Valid are Locate Data
  Checks `01000000` (the 3380 with feature 3005), Inhibit Write
  `02800000`, `02400000` and `02200000`, and Enable Write `08000000`.
- Diagnostic Sense/Read transfers the trace/dump buffer, zeros: 4,092
  bytes, 5,632 on a 3380 with the speed matching buffer. After Locate
  Data Checks in the chain it must be chained from a read, and
  transfers 1,024 zero bytes; otherwise command reject, message 2.

Inhibit Write's modifier says which writes the storage director inhibits.
A 3880 control unit is one storage director, and its drives share the
state. The modifiers are:
- X'80': every write on the storage director.
- X'40': every write that comes on the interface the command came on. That
  is the CPC's lowest channel path to the drive, a further path, or
  another CPC's connection. If another interface is inhibited already,
  every write on the storage director is inhibited instead ("If so, all
  write operations are inhibited on the selected storage director", p.
  4-93).
- X'20': every write on the drives of the drive's controller. Ferrite
  models one controller per storage director for the 3330, 3350 and 3380,
  the drives that take Diagnostic Control, so X'20' reaches the drives
  X'80' reaches.

A write command there, after the checks of its sequence and the file mask,
ends with channel end, device end and unit check, equipment check and
write inhibited, and nothing is written (p. 4-92). The format is format 2,
message B on the 3350 ("The Diagnostic Control command has inhibited write
operations on this data path", p. 9-16), message 8 ("No message") on the
others. Enable Write, from any interface, cancels every inhibit of the
storage director; a read-only drive stays read-only. The state lasts until
Enable Write or the end of the run. A system reset or an interface's reset
leaves it; a new power-on reset starts without it. The operator of the CPC
that owns the drive is told when an inhibit takes effect (FE0227W) and
when Enable Write cancels one (FE0228I), with the path the command came
on: its first channel path, a further one, or another CPC's connection,
whose own operator is not told. Hercules rejects all five commands and
never inhibits a write.

The 3990 is a model 2 in synchronous mode, the model without cache on
parallel channels. Sense ID gives twelve bytes: `FF 3990 C2`, the device's
type and model (`3380 02`, `06`, `0A`, `16`, `1E` for the A, D, E, J, K;
`3390 02`, `06`, `0A`, `0C` for the models 1, 2, 3, 9; Table 34), a zero
byte and `40FA0100`, the command information word of Read Configuration
Data (4.10.2). With a count of 7, the seven bytes of earlier programs, the
channel shows incorrect length unless SLI is on. Read Device
Characteristics gives the 64 bytes of the 3990 reference's Appendix A
(GA32-0099-06, Table 159 for the 3380, Table 162 for the 3390), also the
bits for reads in a Locate Record domain and for Reset Allegiance, both of
which Ferrite has.

Its 32 sense bytes are in the 24-byte compatibility format, sense byte 27
bit 0 on (GA32-0099-06 5.0, 5.2). That format reports every condition
Ferrite's 3990 presents: the program checks of format 0 on every device
address, the storage control's checks, and here also the 3390's own
equipment checks, which a real 3990 reports in the ECKD 32-byte format.
After a unit check:

- byte 4 has the device address by Tables 75 to 77: on the 3390 and the
  3380 J and K the unit address's low six bits; on the 3380 A, D and E the
  low four bits, with bit 0 on and bit 1 on for the D and E;
- bytes 5 and 6 have the cylinder's bits 128 to 1 and 2048 to 256 and the
  head (X'FF' for the 3390 model 9, whose cylinders do not fit), and bytes
  29 to 31 the cylinder and the head for every model;
- in format 0, bytes 15 to 19 have the storage control's serial number,
  byte 20 the controller ID (zero on a 3380, X'FF' on a 3390) and byte 21
  the low byte of the subsystem identifier (Table 83);
- byte 27 is X'E0': the format, byte 4 valid, bytes 29 to 31 valid.

A Sense with no unit check before it gives zeros but for the subsystem
identifier in bytes 20 and 21 and X'80' in byte 27 (4.10.1); so do Device
Reserve and Device Release. Read Device Characteristics byte 9 bit 7 is
on for the 3380 and off for the 3390, as the reference's tables print it.

The 3990 has its own commands for the 3380 and the 3390 behind it
(GA32-0099-06 3.3, 4.6.1 to 4.6.3). VM/ESA 370's CP pages, dumps and
checkpoints with them on a control unit that answers Sense ID byte 3
X'C2'.

- **Define Extent** (X'63', 16 bytes) sets the file mask as Set File Mask
  does, the global attributes, the blocksize (0 for the largest record) and
  the extent, the first and last track a program reaches. Outside the extent
  a seek, a Locate Record or a head switch is file protected. It is rejected
  with message 2 after a Define Extent or Set File Mask in the chain, and on
  a 3390 after Read IPL; a parameter out of range with message 4, in the
  order of the manual's table. The access authorization (byte 0 bits 5-6)
  reaches the cylinders that the image has.
- **Locate Record** (X'47', 16 bytes) needs a Define Extent or a Read IPL
  before it in the chain (after Read IPL alone, the extent is the whole
  volume for normal access). It seeks, and makes a domain of its count of
  records for one operation: Orient, Write Data, Format Write, Read Data,
  Write Track, Read Tracks or Read, with count, home address, data or index
  orientation, the transfer length factor and the Read Count suffix. A write
  the Define Extent's mask inhibits is rejected at the Locate Record with
  message 2.
- **Locate Record Extended** (X'4B', 20 bytes) is Locate Record for the
  operations Write Data, Format Write, Write Track, Read Tracks and Read.
  The extended operations (X'3F') need a nonsynchronous channel and are
  rejected with message 4.
- **In a domain** the search and the orientation run with the domain's
  first command, and a record not found ends that command. Only the
  operation's own sequence of commands is taken, any other command is
  rejected with format 0, message 2; a record counts when the command that
  finishes it ends. Read Track (X'DE'), Write Update Data (X'85'), Write
  Update Key and Data (X'8D') and Write CKD Next Track (X'9D') are taken
  only in a domain. Multitrack operations go on to the next cylinder
  within the extent; with CKD conversion mode they stop at the cylinder's
  end. An update write's record must be as long as the transfer length
  factor or the blocksize, else invalid track format and the record is not
  written. A domain left short is not reported, as on a synchronous 3990.

Three commands report on the subsystem and its paths (4.11.5, 4.12.4,
4.13.3):

- **Read Configuration Data** (X'FA', 256 bytes) gives four node element
  descriptors (the device, its string, the storage control, the subsystem)
  and the node element qualifier (Tables 40 to 45). The values a manual
  cannot give are Ferrite's own: the device number, the unit address and the
  subsystem identifier, the lowest device number on the drive's control
  unit.
- **Sense Subsystem Status** (X'54', 40 bytes) must be the first command,
  or chained from Read Device Characteristics or Read Configuration
  Data; a command chained from it is rejected with message 2. On a model
  2 the cache fields are zero; bytes 38-39 are the subsystem identifier.
- **Reset Allegiance** (X'44', 32 bytes) must be the first command, or
  chained directly from a Suspend Multipath Reconnection that was. As the
  first command it runs also while another interface holds the drive,
  unless that one's ending is being written; a Suspend Multipath
  Reconnection is busy then (GA32-0099-06 2.3.5, Table 7), so only a Reset
  Allegiance that comes first breaks another's hold. It reports in byte 0
  what it found and reset: a reservation to this or to another interface,
  an implicit or a contingent allegiance. Reserved to another, it gives in
  bytes 5-15 the path group ID of the channel path or path group the drive
  is reserved to, zeros if that has none, resets nothing, and a command
  chained to it is rejected with message F. Otherwise it ends another
  interface's program or replaces its pending sense; that interface sees
  equipment check, format 3, message F. A command chained to a Reset
  Allegiance that reset nothing because another interface holds a
  reservation gets message F with reason code X'2F'. A reservation to the
  interface's path group counts as its own.
- **Perform Subsystem Function** (X'27') takes the orders a model 2
  without cache has (4.13.2). Every other order is rejected with
  message 4. A count too short for the order gets message 3.
  - Prepare for Read Subsystem Data (X'18', 12 bytes) takes suborder X'00'
    (the storage path status, 16 bytes) and X'03' (the message buffer,
    always "no message" with the identifier asked for, 9 bytes).
  - Set Special Intercept Condition (X'1B', 2 bytes) must be the first
    command, or chained directly from a Suspend Multipath Reconnection
    that was. On an interface that has established a path group on the
    drive it ends with channel end and device end; on any other, with or
    without an ID, with message F, reason code X'29'. It keeps no
    condition: only cached models reject the commands it names, and a
    model 2 has no cache.
  - Set Interface Identifier (X'B0', 4 bytes) prepares the node descriptor
    and node qualifiers, 96 bytes, or with node selector '01' the node
    descriptor of one interface, 32 bytes.
- **Read Subsystem Data** (X'3E') reads what the Perform Subsystem
  Function chained right before it prepared, as far as its count goes
  (4.13.4). After a Perform Subsystem Function that prepared data only
  Read Subsystem Data is taken, and after it only Prepare for Read
  Subsystem Data; any other command gets message 2.
- **Read Message ID** (X'4E') is always rejected with message 2: no
  command can ask a model 2 for a message (4.13.5).

The channel-switch features are listed in
[configuration](configuration.md#control-unitnnn). The 3990 takes the
reserve commands without a feature (GA32-0099-06 4.12.1-4.12.3). Within
one CPC a disk on several channels answers at each channel's address, and
a reservation through one is seen at the others (below).

**Shared DASD**. A CPC serves its drives to other Ferrite CPCs with
`[device-server]` in `cpc.toml`. Another CPC reaches a CKD drive with the
backend `ckd-remote` in its `emio.toml`, a 3370 with `fba-remote`
([configuration](configuration.md)). A drive is served when its storage
control has a channel-switch feature, or is a 3990; of the FBA drives only
the 3370 has one (below). `devices` in `[device-server]` names the only
drives to serve. `ferrite import hercules` puts a served 3380 on a
3990 unless `cu=` says otherwise: the model is the server's image, and the
3990 attaches every 3380 model (a 3880 the larger ones only with a feature,
which a Hercules configuration does not name). The CPC that has the image
holds it, with its cache, its writer and its state. Each other CPC is
another interface of the drive. Its channel does its own storage side (the
CCWs, data chaining, IDAWs, incorrect length) and sends each command and its
data over the connection. A drive has at most 16 such CPCs at a time; one more
is refused, with the reason. The server's host probes a connection that idles:
a CPC whose host sleeps, or that the network has cut off, for more than two
minutes has lost its connection. That is a system reset of its interface
(below): its reservation ends, and its drive is not operational until it
connects again.

By the storage controls' manuals (GA26-1592-5 p. 74, GA26-1617-3 pp. 67,
68, GA26-1661-9 pp. 2-8, 2-9, 4-65, GA32-0099-06 2.3.3, 2.4, 2.7):

- **Busy to every other interface.** A drive is busy to every other
  interface in four cases:
  - while one interface's channel program runs on it;
  - while it is reserved to one;
  - after a unit check on one, until that interface's next command other
    than TEST I/O and No-op (contingent allegiance);
  - while one interface's ending is written.

  Busy is presented alone. START I/O and TEST I/O give cc 1 with busy in
  the CSW, and HALT I/O answers as for a working device.
- **Device end.** Each interface that was presented busy is owed one
  device end, presented when the drive becomes free.
- **Control-unit busy**. After a unit check, the 3830's storage control
  and the 3880's storage director that presented it stay with that drive
  and interface until the sense is read ("During the contingent connection
  state, the storage control appears busy to all other addresses except
  the one with the unit check", GA26-1592-5 p. 15; GA26-1661-9 pp. 2-7 to
  2-11):
  - Every other address of the storage director, on every interface, and
    the same drive through another interface, get busy and status
    modifier: START I/O and TEST I/O give cc 1 with X'50' in the CSW, and
    nothing is started or cleared (GA22-7000-10 pp. 13-29, 13-34,
    13-66).
  - The drive's interface works on: its next command other than TEST
    I/O and No-op ends the connection, a chained one too ("It lasts until
    a command other than Test I/O or No-Operation receives an initial
    status byte of zero", p. 2-9), a Sense too (with zero initial
    status, p. 2-8), and so do a system reset of that interface and
    every reset that ends the drive's contingent allegiance.
  - Each interface presented busy and status modifier is owed one
    control-unit end, alone, at the address that last got it; START I/O or
    TEST I/O there before the interruption finds it pending (cc 1, busy
    and control-unit end) and clears it. A system reset of the interface
    clears it too.
  - The 2314 with `two-channel-switch` stays with its channel: the other
    channel gets busy and status modifier at every address of the 2314,
    the same channel's other drives start (GA26-3599-6 p. 52).
  - The 3990 stays with the drive (GA32-0099-06 2.4): only the drive with
    the unit check is busy to the other interfaces. A drive's other
    storage director sees the drive's busy alone. A 3370 on the 3880 holds
    its storage director in the same way.
  - A drive served to another CPC holds the server's director: a client's
    START I/O gets X'50' and later its control-unit end (protocol version
    4).
  - Hercules has no control units and gives neither.
- **Status.** The status of a program goes only to the interface that
  started it.
- **Reserve and Release.** Device Reserve reserves the drive to the
  interface that gives it, and Device Release by that interface ends the
  reservation. While the drive is reserved to another interface, Reserve
  and Release are busy.
- **Unconditional Reserve**. It moves the reservation to the interface
  that gives it, from any other. A program of another interface between
  its commands loses its interruption ("If the device is disconnected
  between chained commands, an interrupt will be lost", GA26-1661-9 p.
  4-67; GA32-0099-06 4.12.3). Its next command gets no status, and the
  program waits at that command, its subchannel working, until HALT I/O,
  HALT DEVICE, CLEAR I/O, a system reset of its interface, or the end of
  its connection. Only that subchannel waits, not its channel. A system
  without a missing-interruption handler waits there, as on the drive. On
  the 3990, an interface whose program, reservation or contingent
  allegiance it ends gets unit check alone at its next command, Set and
  Sense Path Group ID excepted: equipment check, format 3, message F (byte
  7 X'3F', "Chain UR-ed", 2.3.5). A Sense reads it, and a path group gets
  it once. The 3880 gives the other interface no unit check. While another
  interface's ending is written, Unconditional Reserve is busy.
- **System reset.** A system reset of an interface releases its
  reservation and ends its program, and only those. This covers the CPC's
  load, `reset normal` and `reset clear`, a program reset of its CPU, and
  its power-off. The loss of its connection counts as one.
- **Load.** A CPC loads from a drive it reaches through a server as from
  its own. The load's first command is answered at once, the others and
  the program's ending come from the server. The load waits for them, at
  most ten seconds in all, and then fails as from a device that waits
  (FE0300E "Waits").

**Further channel paths in one CPC**. A disk whose control unit has paths
on more than one channel of its channel set answers at each of those
channels' S/370 addresses: the channel number, then the unit address.
`CNTLUNIT PATH=(01,05)` with channels 1 and 5 puts the drive at 150 and
at 550. The device number of `IODEVICE` is its primary address, on the
lowest channel ("the primary channel address", GC28-1027-7 p. 1-15). The
others are its alternate addresses, which FE0113I lists at the power-on
reset. A device number on another of its channels, `IODEVICE ADDRESS=6A1`
with `CNTLUNIT PATH=(05,06)`, is one of them: the primary address is still
the lowest channel's, 5A1 (IOCP's ICP054I), and a load of 6A1 loads from
5A1, with FE0115W at the power-on reset. A system generated for 6A1 then
finds its load device at another address; VM/370 CE so configured loaded
from 5A1 and stopped in a disabled wait (in a run). Give such a device the
number on its lowest channel. In S/370 mode the control program chooses
the path; 370-XA made the choice "a hardware function rather than a
control-program function" (GA22-7088-4 p. 2-3). MVS's `OPTCHAN` and VM's
`ALTCH` generate such addresses ("the alternate channel address 69A is
generated in addition to the primary address", GC26-3792-8 p. 64).

Each address is an interface of the drive, as another CPC is, with the
rules above: busy to the others, the device end owed to each address
given busy, the status of a program to the address that started it
(GA22-7000-10 p. 13-63), Device Reserve and Device Release per address
("individual drives may be reserved for the exclusive use of any of the
channels", GA26-1661-9 p. 5-13), and TEST I/O and HALT I/O as for a
served drive. A storage control attaches to as many channels as its
channel-switch feature allows ([configuration](configuration.md#control-unitnnn));
more are refused at the power-on reset. IOCP refuses an alternate
address that another device has (ICP305I: two devices with one unit
address on a channel path).

- **Resets.** A system reset of the CPC resets every one of its
  interfaces, so every reservation it holds ends ("A system reset cancels
  reservation of a device to the resetting channel only", GA26-1661-9 pp.
  3-21 to 3-24); another CPC's keep theirs. CLEAR CHANNEL, an I/O-system
  reset of one channel, resets the interfaces on that channel and ends
  their reservations. A selective reset, HALT I/O's or HALT DEVICE's, ends
  the program of its own interface and keeps every reservation: "A
  selective reset has no effect on device reservations or status"
  (GA26-1592-5 p. 75, GA26-1617-3 p. 68), and the 3990's "does not alter
  the reserved state" (GA32-0099-06 2.7.2). The 3880's p. 2-3 is silent;
  Ferrite does the same for it.
- **Status not due to an operation** goes to the primary address only,
  where MVS's UCB and CP's RDEVBLOK find the device (model choice).
- **Not modelled:** control-unit busy other than after a unit check (a
  director serving one program while another drive's START I/O comes,
  status it holds, its busy after channel end), and the busy of a drive at
  one address while a program started at another is still running in
  virtual time.
- **Not on further paths.** A device that is not a disk drive of this CPC (a
  tape, a drive reached with `ckd-remote` or `fba-remote`), and the 0671,
  the 3310, the 9332, the 9335 and the 9336, which have one path, answer at
  the primary address alone, with FE0114W and its reason. Paths in both
  channel sets stay in set 0. Path groups, Suspend Multipath Reconnection
  and a disk on more than one control unit are below.

**More than one control unit** (GC28-1027-7 pp. 1-9 to 1-14, 2-17, B-4,
D-3; GA26-1661-9 pp. 1-5, 1-7 to 1-10, 4-20, 4-21, 4-65 to 4-68, 5-16,
5-17, A-6; GA26-1664-3 pp. 1, 29, 31, 32; GA26-1617-3 pp. 3, 67, 68;
GA32-0099-06 1.4.6). A disk whose `IODEVICE` names two or more control
units, as GC28-1027-7 B-4's 3350s at 740 on control units 070 and 090,
answers at every channel of every one of them: what MVS's `ALTCTRL` with
`OPTCHAN`, VM's `ALTCU`, the string switch of the 3330, 3340, 3350 and
3370, the 3375's and 3380's second controller and the 3990's two storage
directors address. The primary address is on the lowest channel of all its
paths; every other channel's address is an alternate address, an interface
of the drive with the rules above, and FE0113I names the control unit of
each that comes through another one than the primary's ("also at 940
(control unit 090)"). The string switch "is similar to the two channel
switch" (GA26-1617-3 pp. 3, 68): an interface through the other control
unit sees the drive busy alone, with the device end owed, while an
interface of either holds it. Device Reserve, Device Release and
Unconditional Reserve are accepted without a channel-switch feature, and
Unconditional Reserve through one control unit has its effects (above) on
a program of the other.

- **Path groups.** An interface's path group ID is kept by the storage
  director it comes through, by channel: "The path group ID for a given
  channel is common for all the devices attached to the storage director
  through the same channel" (GA26-1661-9 p. 4-21). A drive's path group is
  the drive's and spans both control units: a reservation through one
  director holds for the group's paths through the other (GA26-1664-3 pp.
  31, 32; GA32-0099-06 1.4.6.5; our reading). A system reset of an
  interface clears its channel's ID at its director only.
- **Inhibit write.** The 3880's Diagnostic Control acts on the director
  it is issued through, and a write tests the director of its interface.
- **Usage counts.** Each interface's channel letter is its channel's place
  among the paths of the control unit it comes through, A first.
- **The configuration.** Each control unit's limits and the features
  that must agree are in [configuration](configuration.md#control-unitnnn).
- **Not modelled**: the string's one data transfer at a time, the short
  busy and the 3380's internal paths, which give busy to the other control
  unit for the string's other drives; an Unconditional Reserve aborting
  another device's operation on the other director; the 3375's
  intervention required for Device Reserve on an offline drive; a drive on
  a 3830 and a 3880 at once; the controller's physical ID in the sense
  (the director's is each control unit's own). The 2314 and the 2305 keep
  one control unit (FE0114W). Hercules gives a device one number and no
  control units, so there is no oracle; `ferrite import hercules` writes
  one control unit per device as before.

**Path groups** (GA26-1661-9 pp. 2-8, 4-19 to 4-22, 4-59 to 4-61, 4-65,
4-68, 12-1, 12-7, 12-8; GA32-0099-06 1.4.6, 2.7.1 to 2.7.3, 4.12.5 to
4.12.7; GA32-0274-05 1.3.5, 2.12.1 to 2.12.6). A drive whose Sense ID
announces dynamic path selection takes Set Path Group ID (X'AF', 12
bytes), Sense Path Group ID (X'34', 12 bytes) and Suspend Multipath
Reconnection (X'5B'): every 3380 on a 3880 and every 3380 and 3390 on a
3990, with or without a channel-switch feature. Every other drive rejects
them as invalid commands (format 0, message 0), as before. MVS/SP 1.3.4
sends Set and Sense Path Group ID to each 3380 at its IPL, MTS to its 3380
at 260.

- **The ID is the interface's.** The storage control (the control unit)
  keeps, per interface, the 11-byte path group ID of its first Set Path
  Group ID since the interface's last system reset, and its mode bit, for
  all its drives. Another ID or mode bit on that interface is rejected,
  message 4; so are an ID of zeros, function bits 1-2 `11` and bits 3-7
  not zero. Fewer than 12 bytes are rejected with message 3. An interface
  is, as above, the primary channel, each alternate channel and each
  connection of another CPC, which comes back after a reconnection as a
  new interface, without ID or group.
- **Groups are per drive.** Establish puts the interface into the
  drive's group of its ID: every interface that established with that
  ID. Disband ungroups the issuing interface's whole group on the drive,
  and resign the interface alone. A disband or resign from an interface
  in no group of the drive leaves the drive's groups alone.
- **Reservations go to the group.** Device Reserve and Unconditional
  Reserve from a member reserve the drive to its group, Device Release
  from a member ends the group's reservation. The drive is free to every
  member and busy to every other interface, with a device end owed. An
  interface that establishes on a drive reserved to its group joins the
  reservation; a disband leaves it with the issuing interface, a resign
  with the other members. A program's status still goes to the interface
  that started it (GA32-0099-06 1.4.6.7).
- **Beside another interface's hold.** Set and Sense Path Group ID run
  "without testing the status of the addressed device" (pp. 4-20, 4-60),
  also while another interface's program runs, the drive is reserved to
  another or another's ending is pending, and do not take the drive.
  Their unit check's sense is kept for the interface's next Sense; a
  command chained to them is rejected with message 2, and their
  program's end writes nothing of the other's.
- **Alone in the chain.** Set and Sense Path Group ID must be the only
  command of the program, or chained directly from a Suspend Multipath
  Reconnection that was the first command, else they are rejected, and so
  is a command chained after them: message 2, also in a Locate Record
  domain. Suspend Multipath Reconnection has no effect: each program
  completes on the path that started it. The channel takes it as an
  immediate command, so a count without SLI gives no incorrect length
  (GA22-7000-10 p. 13-41).
- **Sense Path Group ID** gives byte 0 bits 0-1 `00` without an ID,
  `10` with one and no group on this drive, `11` grouped; bits 2-3 `00`
  not reserved, `10` reserved to another, `11` reserved to this interface
  or its group, and on the 3990 `01` for an allegiance of another member
  of the group; bit 4 the mode bit; bytes 1-11 the ID, zeros without
  one.
- **Resets.** A system reset of an interface (the CPC's system reset,
  CLEAR CHANNEL of its channel, another CPC's reset or lost connection)
  sets its ID to zero and takes it out of every group; a group's
  reservation stays with its other members and ends with the last
  (GA32-0099-06 2.7.1). A selective reset changes nothing (2.7.2). A CPU
  reset leaves the groups alone. The 3990's reset notification is not
  modelled.
- On the 3990, Reset Allegiance gives the path group ID of the channel
  path or group the drive is reserved to, and Set Special Intercept
  Condition ends with channel end and device end on a grouped interface;
  both are taken after a first Suspend Multipath Reconnection.

Hercules takes the three commands, but its Sense Path Group ID shows no
path state and no mode, and it takes another mode; its sense byte 4
differs.

The connection carries Ferrite's own protocol, Ferrite to Ferrite only.
Hercules' shared device protocol is not documented, so neither a Hercules
client nor a Hercules server can take part. When a server does not answer
within a second, or within 5 seconds while the CPC that reaches the drive has
it reserved, does not take a request within a second, or its
connection is lost, the drive is not operational (cc 3) to the CPC that
reaches it; a connection that does not come about within a second is not
waited for. During the wait the CPU stands, and the channels of its channel
set with it. The command that got no answer ends with unit check, and
intervention required in the sense. The CPC connects again at the next START
I/O, TEST I/O or HALT I/O, tried at most once a second. Its old connection is
ended, which is a system reset of its interface at the server: a reservation
is released as soon as the server learns of it. No sense tells a program that
its reservation is gone: once the drive is operational again, the program's
commands run without it, and another CPC may have written meanwhile. FE0218W
and FE0217I tell the operator. There is no authentication: whoever reaches
the server's port reads and writes every drive it serves, which is why it
binds to the host's own address by default.

The usage counts. The storage director of the 3830 and the 3880 counts
each drive's usage, as GA26-1661-9 p. 5-15 and GA26-1592-5 folio 73
describe it:
- the bytes of the key and data areas that a read or a search reads or
  compares, at the field's length on the track, each segment of an
  overflow record and each record Read Multiple Count, Key and Data
  takes; not count areas, home addresses or writes;
- the access moves to another cylinder on the 3330 on the 3880, the
  3375 and the 3380 (Seek, Seek Cylinder, Recalibrate but the 3380's,
  Read IPL, Locate Record and a domain that goes on to the next
  cylinder), and the Seek, Seek Cylinder and Seek Head commands that end
  normally on the 3350, on the 3340 and the 3344 on the 3880, and on
  every drive on the 3830;
- the correctable data checks and the data checks the storage control
  retried with success, where the drive's format 6 has them: both on the
  3330 (bytes 12-13 and 14-15), the retried ones on the 3350, none on the
  3340, 3344, 3375 and 3380. They count the faults the operator sets
  (below); the overrun and seek error counts are zero.

The 3880 keeps a set of counts for each interface that reaches the drive
(its CPC's own path, its further paths, another CPC's connection), for the
3370 too, the 3830 one set per drive. The 3380 adds a chain's counts at its
end (p. 4-64). Read and Reset Buffered Log transfers the set of the
interface it comes on in format 6, then resets it: byte 2 X'10', byte 4 the
drive, the bytes read in bytes 8-11 and the seeks in bytes 16-17,
big-endian; byte 7 X'68' on the 3330, 3340, 3344 and 3350 on the 3880, with
the channel pair in byte 18 bits 0-1, X'6m' on the 3375 and the 3380 with m
8 plus the channel letter (A 8), and X'60' on the 3830; on the 3880 byte 6
the storage director's ID, and on the 3375 and the 3380 byte 21 too (above).
A count that would pass its width (four bytes, two for the seeks and the
error counts) stops at its maximum, and the set owes an offload: the next
START I/O on that interface (on the 3830 any) meets unit check alone in
initial status, the set in format 6 in the sense bytes (GA26-1592-5 folio
73; GA26-1661-9 p. 10-23). A Sense as its first command reads the set at
once, without the unit check; sense bytes not yet read are read first; Set
Path Group ID and Sense Path Group ID as the first command neither present
nor take it, alone or beside another interface's hold, as they run without
testing the drive's status (GA26-1661-9 pp. 4-20, 4-60; a model choice); on
a drive in a path group the offload is owed to the interface, not to its
group; TEST I/O and HALT I/O present nothing. The transfer of the sense
bytes, or Read and Reset Buffered Log, resets the set. The systems log it as
their error recording does, one record for each interface: the 3880 counts
each path apart, so a system on several paths writes as many. The counts and
an offload owed are kept over every system reset, the load's included, and
lost at the end of the run: `ferrite run` starts every drive at zero, as the
image does not hold them. The operator's `offload <device>` makes a set owe
an offload, as if a count had reached its width, and a system reset that
keeps one owed or a count near its width says so (FE0231W;
[commands](commands.md#operator-commands-of-ferrite-run)). The channel
letters are a model choice: the CPC's own path A, its further paths B and
on, then other CPCs' connections in the order they first used the drive, up
to the channels the storage control's channel-switch feature attaches (the
3375's table has four). The 2314 has no buffered log, and the 3990 keeps
zero counts (its own book) in a record that names it (GA32-0099-06 Table
97): byte 2 X'10', byte 4 the drive, byte 7 X'60', bytes 15-19 the plant and
serial number of its format 0, bytes 20-21 the subsystem identifier, byte 22
X'6F'. `FERRITE_DASD_USAGE` reports each drive's highest counts and its
offloads at the end of a run
([commands](commands.md#environment-variables)). Hercules counts nothing and
never offloads.

**Defective and alternate tracks, errors of the medium and command retry**
(GA26-1661-9 chapters 4 to 12, GA26-1592-5, GA26-1617-3, GA26-1619-4,
GA26-3599-6, GA32-0099-06 1.4.2, 2.5, 4.4.1, 4.9.3, 5.3.5, 5.3.6).

*The home address flags.* Write Home Address and Write Special Home
Address keep bits 6 and 7 of each track's flag byte, all four values as
written, in a sidecar file beside the image
([configuration](configuration.md#emiotoml), "The sidecar of a disk image"),
and Read Home Address and Read Special Home Address give them back. A
`ckd-remote` client's Read Home Address gives the server drive's flag.
The 2314's flag bit 1 (the moved home address) is accepted and not kept.

*Defective and alternate tracks.* A track is defective when its flag's
bit 6 is one (`10` or `11`), on the 3990 when it is `10`; an alternate
when it is `01`. A defective track's R0 count names its alternate, and
the alternate's R0 its defective track.
- The 3330 on the 3830, the 3330, 3350, 3375 and 3380 on the 3880, and the
  3990 seek to the alternate themselves. Read Home Address, Read Special
  Home Address, Search Home Address, Write Home Address, Write Special
  Home Address, Read R0 and Write R0 use the addressed track; every other
  search and data transfer command operates on the alternate, unseen by
  the program but for the time; the sense bytes name the addressed track.
  A multitrack command that leaves the alternate goes on at the defective
  track plus one (model choice). Record overflow to a defective track or
  from an alternate ends with unit check and operation incomplete, sense
  byte 6's head the track to go on at.
- The 3340 and 3344, on the 3830 model 2 and on the 3880, and the 2314
  leave the alternate to the program. A command other than Read Home
  Address, Search Home Address, Read R0, Write Home Address and Write
  R0 on a defective track ends with track condition check (sense byte 0
  bit 6), format 0 message D on the 3340; a multitrack command does not
  switch from a defective track (message D) or from an alternate
  (message E); overflow adds operation incomplete. The 2314 learns a
  track's flag when it passes the home address, and Set File Mask
  resets what it knows (GA26-3599-6 folio 31).
- An improper pointer is command reject with format 0 message B: a
  pointer to the track itself or to a track outside the image; a
  defective track's alternate outside the alternate cylinders (the 3330
  on the 3830: cylinders 404 to 410; the 3380 E, J and K on the 3880;
  the 3990); an alternate whose R0 points to itself (the 3375 and 3380
  on the 3880); on the 3990 an alternate not flagged `01` or not
  pointing back. The 3340 and 3344 on the 3880 give command reject with
  no message.
- A format write other than Write Home Address and Write R0 on a
  defective track itself is command reject on the 3880 (after Write R0
  or the commands of its home address, and on the 3340 and 3344) and,
  after Write R0, on the 3830; track condition check on the 2314. Where
  the storage control has gone to the alternate, after a search or read
  there, the write is on the alternate and writes it, on the 3880 as on
  the 3990.

*Errors of the medium.* An image holds none, so they come from the
operator: `fault <device> ...`
([commands](commands.md#operator-commands-of-ferrite-run)) sets a
correctable, temporary or permanent fault on a track's home address or a
record's count, key or data area, the record named by its place on the
track or by its ID, or on a 3370 block (below), for a number of times or
until cleared. A fault lies on the physical track, is kept over every
system reset and is lost at the end of the run; nothing of it is written.
The 3390, the 0671, the 3310, the 933x and another CPC's drive are refused
(FE0235W), and so is `correctable` on the 2314 and outside the data area
of the 3340, 3344 and 3350. A fault acts where the storage director reads
its area: a count passed in orientation, search or read; a key read or
searched; a data area read or searched (not one skipped, spaced over or
written); the home address read, searched or oriented on. A fault on a
defective track no longer acts where the program reaches its alternate.
- `temporary`: the storage control retries where its manual says so
  (the 3830 with the 3330, the 3880, the 3990), and the retry succeeds,
  unseen and counted; in PCI fetch mode (file mask bit 7) in a data area
  the command ends with data check and correctable, format 5 message 3,
  displacements and pattern zero. Where retry is not used (the file
  mask inhibits it; a record of Read Multiple Count, Key and Data after
  the first; an overflow segment after the first), and on the 3340 on
  the 3830 and the 2314, the read fails as a permanent one does, without
  permanent error, and the next read succeeds.
- `correctable` in a home address, count or key area: corrected unseen
  and counted; with retry inhibited, format 5 on the 3375 (messages 0 to
  2) and the 3380 A, D and E (messages 1 and 2).
- `correctable` in a data area: channel end, device end and unit check,
  data check and correctable, format 5 message 3. The area reaches
  storage with the pattern's bits inverted at the place in error, as
  read. Bytes 15-17 give the restart displacement (the command's bytes
  to the end of the area, skipped and truncated ones counted), 18-19 the
  error displacement (from the end of the area back to its first byte
  in error), 20-22 the pattern (20-21 on the 3375, 20-23 on the 3380).
  Where the storage control retries, the command ends oriented to its
  first CCW: the CSW holds the address 8 past the CCW that began the
  command (the first of its data chain) and that CCW's count, so the
  error recovery corrects storage by walking the chain from there
  (GA26-1661-9 pp. 6-2, 6-6); on the 3340 on the 3830 the CSW is the
  ordinary one. The 3380 D and E with feature 3005, the J and K, and the
  3990 correct the data themselves and count it.
- `permanent`: data check after the transfer of the area in error,
  format 4 with message 0 (home address), 1 (count), 2 (key) or 3
  (data), with permanent error where the storage control retried in
  vain (the 3830 with the 3330, the 3880); on the 2314 data check, with
  the count area check for a count area. A count area in error ends a
  search with the data check, not with no record found.
- Overflow records: a correctable data check in a segment before the
  last adds operation incomplete and ends oriented; an uncorrectable
  one in a segment after the first is not retried and adds operation
  incomplete; the 2314 sets overflow incomplete.
- Bytes 8 to 23 follow each storage control's layout (GA26-1592-5 Figs.
  30, 31; GA26-1619-4 folios 36, 41, 42; GA26-1661-9 chapters 8 to 12;
  GA32-0099-06 Tables 91 to 95); the offset and retry counts, the
  symptom codes and byte 23 bit 7 are zero.

The storage control's other retries, of a temporary check, of a corrected
identifier, and its seek to an alternate, happen inside the drive: no
retry status, no refetch, no second PCI (GA26-1661-9 p. 6-11's "may"). A
unit check of the 3830, the 3880 and the 2314 with a switch keeps their
other drives busy until the Sense.

Not modelled: the no-sync and offset messages and the head offset; error
logging mode; overruns, seek checks and equipment checks; the skip
displacements; the real correction code (the pattern is the operator's)
and its ECC-byte cases; channel truncation; media maintenance; the 2314's
moved home address; the 3390's data checks and its alternate cylinder in a
short image.

Hercules keeps no flag, does not reach an alternate, gives no track
condition check, rejects no format write on a defective track and has no
data checks. `ferrite import hercules` writes no sidecar, and an image
taken to Hercules loses its flags. A flag of a CE or SA track beyond the
image (above) is valid in the sidecar; `ferrite dasd copy` leaves it out,
as the copy has no tracks file.

Not modelled: the microdiagnostics the diagnostic commands load and run,
the error logging mode, Define Extent and Locate Record on the 3880, the
other parts of the 3880, the busy of the 3830's and 3880's storage
director after a unit check, the multitag switch, and the 3375's speed
matching buffer and dual controller. The 3990's own commands are modelled
(above).

### 3370 disk (`UNIT=3370`, backend `fba`)

The 3370 is a fixed-block (FBA) disk on the 3880
(`crates/devices/src/fba.rs`). Each IODEVICE is one access mechanism, which
addresses blocks of 512 bytes. The commands are the 3880's fixed block command
set (GA26-1661-9, chapter 3):
- No-op, Define Extent, Locate, Read, Write, Read IPL.
- Sense (24 bytes) and Sense ID (`FF 3880 01 3370 00` for the A1,
  `... 04` for the A2).
- Read and Reset Buffered Log (24 bytes): the usage counts in format 6 of
  the interface it comes on, byte 2 X'10', byte 7 X'68' plus the channel
  letter, X'68' to X'6B' for A to D, the blocks read in bytes 8-10, the
  blocks of a Locate's write and check in bytes 15-17 and the seeks, each
  Locate to another cylinder than the access position, in bytes 19-20;
  then they are reset. A count that would pass its width (three bytes, two
  for the seeks) stops there and owes an offload, as on the CKD drives
  (above).
- Read Device Characteristics (32 bytes).
- With a channel-switch feature of the 3880, as for the 3375:
  Device Reserve, Device Release and Unconditional Reserve.

With a channel-switch feature the 3370 has the interfaces of the CKD
drives (GA26-1661-9 pp. 1-4, 1-5, 2-7 to 2-9, 3-21 to 3-24): further
channel paths in one CPC (`CNTLUNIT PATH=`) and other CPCs, which reach it
with `fba-remote` (above). The rules are those of shared DASD above: busy
alone to the other interfaces while one interface's program runs, the
drive is reserved to it, or its unit check is not yet followed by its next
command but a No-op; a device end owed to each interface presented busy;
Device Reserve, Device Release and Unconditional Reserve per interface; a
system reset of an interface ends its reservation, its program and its
sense bytes only. The Define Extent and Locate of a program are that
program's: the next program starts without an extent, whichever interface
it comes from, and another interface's Unconditional Reserve ends them.
Each interface has its own usage counts, its letter in byte 7, and its own
offload; another interface's Unconditional Reserve does not read an
offload's record. The two-channel switch and a pair attach two channels,
the pair additional four; the eight-channel switch is not the 3370's (p.
1-4). Since the protocol's version 2 the welcome tells the other CPC the
device type and the image's blocks, from which its model comes. Since
version 3 a command may get no status, when another interface's
Unconditional Reserve lost the program's interruption. Since version 4 the
reply to a client's START I/O or TEST I/O carries the status busy or busy
and status modifier, and the status owed carries control-unit end beside
device end. A client or server of another version is refused at the
connection, the message naming both versions. The 0671, the 3310 and the
933x have one path: on several channels they answer at the primary address
alone (FE0114W), and `fba-remote` refuses them. Hercules serves a 3370 to
its own clients, but a client fails at its first data transfer, and a
reservation keeps the other client's START I/O in the instruction.

```toml
[device."300"]
backend = "fba"
path = "dasd/vm370.300"   # a plain image: the blocks from offset 0, no header
origin = 0                # optional: the file's block that is block 0
blocks = 100000           # optional: how many; by default to the end of the file

[device."301"]
backend = "fba"
path = "dasd/vm370.301"   # a compressed (CFBA) image
shadow = "dasd/vm370_*.301"   # optional: shadow files, as Hercules' sf=
readonly = true           # optional: with shadow, the base is not written;
                          # without, the device is read-only
```

The image is a Hercules FBA image, plain or compressed; its header tells
which:
- A plain image is the device's blocks in order from offset 0, with no
  header, so its size is a multiple of 512 bytes. `origin` and `blocks`
  take a part of the file, as Hercules' `origin` and `numblks` do.
- A CFBA image (`FBA_C370`) is laid out as a CCKD image, with groups of
  120 blocks for tracks, compressed by zlib or bzip2 or not. It is used
  whole, so `origin` and `blocks` are refused for it. A group the run
  writes goes to the file packed at once, and a group of zeros takes no
  space. Hercules' `dasdinit -z`, `fba2cfba` and `cfba2fba` make and read
  the same files.
- A CFBA image can have shadow files (`FBA_S370`) as a CCKD image has:
  `shadow` and `readonly` work as for the `ckd` backend. CFBA64
  (`FBA_C064`) is not read.

The device is as large as its image: Read Device Characteristics gives the
image's blocks, and a Define Extent or Read IPL covers no more. The model
is IODEVICE `MODEL=`:
- `A1` or `B1`: 558,000 blocks.
- `A2` or `B2`: 712,752 blocks.

Without `MODEL=`, an image of up to 558,000 blocks is an A1, and a larger
one an A2. Ferrite refuses an image larger than its model at power-on: use
`blocks` for a part of it, or wait for the larger FBA devices (the 9336).
Writes go to the file as they are made, so a failure of the emulator loses
none. The file is synchronized with the host's disk when the run ends, after
a CFBA image's free space and header are written, and a CFBA image once
before its first write; in between it is not, as a CKD image with `fsync =
"never"` ([DASD](#dasd)). The backend `fba` has no `fsync`: after a failure
of the host the image can lack any of the run's writes. Where the
synchronization at the end fails, FE0505E says so and the run ends with
failure; the file has what was written.

Where the manual and Hercules differ, Ferrite follows the manual:
- A Locate outside the Define Extent's extent sets file protected and not
  command reject.
- Define Extent rejects a byte 1 other than zero, a block size other than
  512, and the mask 10.
- A Read straight after Read IPL, without a Locate, is rejected.
- Sense bytes 3 to 5 give the cylinder and head of the block positioned to
  last, and byte 7 the format and message.

Not modelled:
- the CE area: Read Device Characteristics bytes 24-25 are zero, and a
  Define Extent of the CE area is rejected;
- Displace ID, the read-back check of write and check data, and the
  alternate block's own data; the 0671, the 3310 and the 933x have no
  errors of the medium, and their format defective block flags nothing;
- the diagnostic commands; the string switch, a 3370 on two control units, is above;
- the recoverable equipment check that another interface's Unconditional
  Reserve gives a drive active at that moment (pp. 3-23, 3-24): no command
  is active between the channel's calls, and the 3880 gives the other
  interface no unit check. The interruption lost between chained commands
  is modelled, as for the CKD drives above.

**Defective blocks and errors of the medium** (GA26-1661-9 pp. 3-7, 3-8,
6-1 to 6-9, 7-1 to 7-4, 7-17 to 7-19). Locate's Format Defective Block
flags a block of the 3370: its number in the file (`origin` plus the
device's block) goes into the image's sidecar (as the CKD drives' flags
above), the block's data stays where it is, and a fault set on it no
longer acts, as its references reach the alternate. The alternate area
holds 62 blocks a cylinder of the device (model choice); when it is used
up, the command ends with command reject, operation incomplete and format
0 message C. A block flagged again stays as it is. The 3370s on parts of
one plain file share one list, so that none loses another's blocks.

`fault <device> block <n> id|data ...` sets a fault on a block. A data
field's acts where Read, Read IPL (block 0) or Read Replicated (its
first unit) reads the block; an ID field's where any data transfer
reaches it. When the CCW's count ends before a faulty block of the
Locate's range, the director reads on to it.
- `temporary`: in an ID field, or in the data field of the command's
  first block, retried unseen ("the command is retried until the error
  is corrected", p. 6-8); in a later block's data field as `permanent`
  there. The 3370's format 6 has no error counts.
- `correctable` in a data field: the block reaches storage with the
  pattern's bits inverted; format 5 message 0, bytes 16-17 the blocks
  transferred including the one in error, 18-19 the error displacement
  from the end of its data field, 20-23 the pattern; the command ends
  oriented to its first CCW (p. 6-8), in a block before the last also with
  operation incomplete and, in bytes 8-15, the Locate parameters that go
  on at the next block (model choice).
- `permanent` in a data field: in the first block format 4 message 1
  and permanent error, the ordinary CSW; in a later block oriented, with
  operation incomplete and the Locate parameters that go on at the
  block in error, without permanent error (p. 6-8).
- An ID field: format 4 message 0 and permanent error ("uncorrectable
  block ID", p. 6-9); `correctable` is refused, as the ID has a check
  byte and no correction code (p. 7-18).

A read-only 3370 (`readonly` without `shadow`) has its Write Inhibit
switch in the Read-Only position. GA26-1657-1 ("Read/Write or Read Only
Switches") says: "When the switch is set to Read Only, any Write command
is rejected." A Locate to write data, write and check data, or format a
defective block ends with unit check. Its sense has command reject and
write inhibited (byte 1 bit 6), checked beside the mask (GA26-1661-9 pp.
3-7, 3-8, 7-3). Sense byte 14 bit 0, write inhibit, is on while the drive
is read-only (p. 7-10). The image is read, never written, as for the CKD
drives above. Hercules refuses `ro` for an FBA device.

Several 3370s can have one plain image, each with blocks of its own by
`origin` and `blocks`, as Hercules' minidisks of one file: the file is
opened once for all of them and locked against other processes, and
blocks in two devices' parts are refused at power-on. A read-only 3370's
part may lie beside parts that other 3370s write; the lock is exclusive
as soon as one of them writes. A CFBA image is one device's. Of any
disks of the CPC, CKD as well, a file that one of them writes is that
one's alone: the power-on reset refuses a second disk on it with the
first one's device number.

`ferrite dasd init`, `copy` and `check` make, copy and check 3370
volumes, plain and CFBA ([commands](commands.md#ferrite-dasd)).

### 0671 disk (`UNIT=0671`, backend `fba`)

The 0671 is the integrated fixed-block disk of the ES/9371, which VM/SP 5
and 6 and VM/ESA 370 support and IBM's P/370, P/390 and R/390 emulate.
Ferrite's 0671 is the 3370's device (`crates/devices/src/fba.rs`) with
values of its own, on a control unit `UNIT=3880` as the P/370 configures
it. No IBM manual describes its commands or sense, so they are the 3880's,
as for the 3370. Its values come from the IBM manuals that give its
capacity, from how VM/ESA 370 uses it, and from the data area of IBM's
P/370 device manager AWS3880.EXE (level 93.319), read from the program and
not seen on a channel:
- Models: the 0671 (`MODEL=0`) of 574,560 blocks, the 0671-04 (`MODEL=4`)
  of 624,456 and the 0671-08 (`MODEL=8`) of 513,072. Without `MODEL=` the
  smallest model that holds the image; an image larger than its model is
  refused.
- Sense ID: `FF 9371 00 0671` and the model, `00`, `04` or `08` (Hercules:
  `FF 6310 01 0671`).
- Read Device Characteristics: `30 08 21 12`, block size 512, 63
  blocks per cyclical group, 504 per access position, the image's
  blocks.
- Sense: the 3370's, but bytes 18-21 hold the block, where VM/ESA reads
  the failing block, and bytes 3-5 the access position and cyclical group.
- Read and Reset Buffered Log: the 3370's 24 bytes with the usage counts,
  then 8 zero bytes, the 32 VM/ESA reads.
- One path: no channel-switch feature on its 3880, and Device Reserve,
  Device Release and Unconditional Reserve are invalid commands.

The images, `origin`, `blocks`, `shadow` and `readonly` are as for the
3370, and so are several devices on one plain image. A CFBA image's header
has the device type X'71'. `ferrite dasd init` makes 0671 volumes by
Hercules' names `0671`, `0671-1`, `0671-04` and `0671-08`, and the import
maps Hercules' `0671` lines.

### 9332, 9335 and 9336 disks (`UNIT=9332`, `9335`, `9336`, backend `fba`)

The 9332, 9335 and 9336 are fixed-block disks that VM/SP and VM/ESA 370
support and the 9370 and the 9221 attach. Ferrite's are the 3370's device
(`crates/devices/src/fba.rs`) with values of their own, on a control unit
`UNIT=6310`, IBM's IOCP name of the 9221's DASD controller (SA24-4355-03's
samples). No IBM manual on hand describes their commands or sense, so they
are the 3880's, as for the 3370 and the 0671. Where each value comes from:
- Models, by SC24-5430-01 Table 18: the 9332-400 (`MODEL=400`, `402`, `40`
  or `42`) of 360,036 blocks, the 9332-600 (`600`, `602`, `60` or `62`) of
  554,800, the 9335 (none, `1` or `B1`) of 804,714, the 9336-10 (`10` or
  `010`) of 920,115 and the 9336-20 (`20` or `020`) of 1,672,881. Without
  `MODEL=` the smallest model that holds the image; an image larger than
  its model is refused.
- Read Device Characteristics: `30 08 21`, the unit type VM/ESA's CP maps
  to the device (X'07' 9332, X'06' 9335, X'11' 9336), block size 512, the
  blocks per cyclical group (73, 71, 63 for the 9336-10, 111 for the
  9336-20), the blocks per access position of Table 18 (292, 426, 315,
  777), the image's blocks. The blocks per cyclical group are Hercules'
  values: no IBM source on hand gives them; SA33-3143 (9335), GA21-9532
  (9332), SA21-9549 (9336) or the 9221's DASD and tape book would settle
  them.
- Sense ID: `FF 6310 01`, the type and the model byte VM/ESA's CP takes
  (9332-400 `00`, 9332-600 `01`, 9335 `01`, 9336-10 `00`, 9336-20 `10`).
  Bytes 1-3 are Hercules' values, which no IBM source on hand gives and VM
  does not check; the books above would settle them.
- Sense: the 3370's, with bytes 3-5 the access position and cyclical group
  by the model's geometry; bytes 18-21 zero, as VM/ESA's CP takes no block
  from them for these devices. A Locate outside the extent is file
  protected without command reject.
- Read and Reset Buffered Log: the 3370's 24 bytes with the usage counts,
  then 8 zero bytes, the 32 that VM/ESA's DMKDAU reads (Hercules gives 24
  zero bytes).
- No channel-switch feature on the 6310, and Device Reserve, Device
  Release and Unconditional Reserve are invalid commands (Hercules accepts
  Device Reserve). VM/ESA's CP reserves only a device whose RDC byte 1 is
  X'20'.

The images, `origin`, `blocks`, `shadow` and `readonly` are as for the
3370, and so are several devices on one plain image. A CFBA image's header
has the device type X'32', X'35' or X'36'. `ferrite dasd init` makes the
volumes by Hercules' names `9332` (the -400), `9332-400`, `9332-600`,
`9335`, `9335-1`, `9336` (the -10), `9336-10`, `9336-20` and `9336-25`
(the -20), and the import maps Hercules' `9332`, `9335` and `9336` lines
to a 6310.

### 3310 disk (`UNIT=3310`, backend `fba`)

The 3310 is the fixed-block disk of the 4331's and 4361's DASD adapter,
which VM/SP and VM/ESA 370 support. Ferrite's is the 3370's device
(`crates/devices/src/fba.rs`) on a control unit `UNIT=3880`, as VM codes
it, changed where GA26-1660-1, "IBM 3310 Direct Access Storage Reference
Manual", says otherwise:
- One model (none or `MODEL=1`) of 126,016 blocks, 358 access positions of
  352 blocks and 32 a track (pp. 1-1, 4-11). A larger image is refused, a
  smaller one has its own blocks. Hercules' `dasdinit` makes 125,664
  blocks, which attach as such.
- Read Device Characteristics as p. 4-11 gives it: `30 08 21 01`, block
  size 512, 32 blocks a cyclical group, 352 an access position, the
  image's blocks; bytes 24-25 zero, as no CE area is modelled.
- Sense ID `FF 4331 01 3310 01`: bytes 4-6 what VM/ESA's CP takes; bytes
  1-3, the "storage adapter number" p. 4-9 names without a value, are
  Hercules' values.
- Define Extent: bytes 1-3 must be zero (no block size, unlike the
  3880's), and mask bit 6 allows the next Define Extent in the chain,
  which replaces the extent (p. 4-3).
- Locate: byte 0 bits 0-3 zero, byte 1 counted only for read replicated
  data (p. 4-4). Outside the extent: file protected with message 5 and the
  Locate's first block in sense bytes 18-21 (pp. 6-6, 6-7), where VM/ESA's
  DMKDAU reads it.
- The mask and the Read-Only state are checked at the Write, not at the
  Locate (p. 4-8, p. 5-1); format defective block at its Locate.
- Read IPL only as the chain's first command (pp. 4-6, 4-7): an IPL record
  that chains a second Read IPL, as the 3370's of Ferrite's tests does,
  does not load from a 3310.
- Sense format 0 with the cylinder, head and sector of the block in bytes
  3-6 (p. 6-4); no drive status bytes.
- Read and Reset Buffered Log: 24 bytes in format 6, as p. 4-10 gives
  them, message 0, with the usage counts of Fig. 6-3. A counter's overflow
  owes an offload at the next START I/O, as on the 3880: message 1 for the
  blocks read, 4 for the blocks written with verify, 6 for the seeks (p.
  6-14); `offload` gives message 6.
- No Device Reserve, Device Release or Unconditional Reserve, as the
  command table on p. 4-1 has none, and no channel-switch feature.

The images, `origin`, `blocks`, `shadow` and `readonly` are as for the
3370, and so are several devices on one plain image. A CFBA image's header
has the device type X'10'. `ferrite dasd init` makes 3310 volumes by
Hercules' names `3310` and `3310-1`, and the import maps Hercules' `3310`
lines to a 3880.

## Tape

### 3420 tape unit (`UNIT=3420`, `3410`, `2401`, `2420`)

The 3420 model 8, nine tracks, on the 3803 model 2 (GA32-0021-1,
S229-6019-2; `crates/devices/src/tape.rs`), on AWS and HET images
(`tape`). The other names are modelled by it.

- Commands: Write (X'01'), Read (X'02'), Read Backward (X'0C'), No-op
  (X'03'), Sense (X'04', 24 bytes), Mode Set 2 for 1600 and 6250 BPI
  (X'C3', X'D3'; 800 BPI, X'CB', is rejected), the seven-track Mode Set 1
  codes as no-ops, Rewind (X'07'), Rewind Unload (X'0F'), Erase Gap
  (X'17'), Write Tape Mark (X'1F'), Data Security Erase (X'97', right after
  Erase Gap), Forward and Backspace Block (X'27', X'37'), Forward and
  Backspace File (X'2F', X'3F').
- Burst commands end with channel end and device end together; motion
  commands with channel end at once and device end after the motion.
- A tape unit without a tape, or after Rewind Unload, is not ready;
  `mount` and `unmount` change the tape, `ro` mounts it without a write
  ring. A mount gives device end if a command found the unit not ready
  (GA32-0021-1 pp. 37, 41) or a Rewind Unload made it so (p. 25). A
  system reset, as a load's, clears the device end of a mount before it,
  on the 3480 too, and leaves the one of a mount after it: a model choice,
  as GA32-0021-1 does not say what a reset does to it.
- After a Rewind Unload of a program FE0405I tells the operator the drive
  and the tape's file, on the 3480 too: the drive has no tape until the
  next `mount`.
- **Two channels**. With the 3803's `two-channel-switch` (GA32-0021-1 pp.
  15-16; [configuration](configuration.md)) a 3420 on a 3803 whose control
  unit has paths on two channels answers at each channel's address, as a
  disk does, and sense byte 17 bit 0 tells the feature (p. 48).
  - A program through one path holds the drive until it ends; a unit
    check holds it until the next command through that path other than
    No-op (contingent allegiance). A command through the other path
    meanwhile gets busy, and device end when the drive is free (pp. 28,
    40-41).
  - A system reset frees the drive; a reset of one channel frees it from
    that path's program, and clears the sense bytes of its unit check.
  - Sense Reserve and Sense Release are rejected, with or without the
    feature: Ferrite would need the tape control's own busy for them.
  - Not modelled: the tape control's busy and control unit end to the
    other channel while it runs a program for any of its drives; the drive
    stays busy to the other path until the program ends, not until the
    device end of a motion command after it.
- **Control unit end with a motion's unusual status**. The later device
  end of a motion command (Forward Space and Backspace Block and File,
  Write Tape Mark, Erase Gap, Rewind Unload) carries control unit end when
  unit check or unit exception comes with it, as channel end came first
  ("Upon completion of a control operation which had Channel End in the
  initial status and during which a Unit Check or Unit Exception was
  detected", GA32-0021-1 p. 37; A22-6866-4 p. 21; GC35-0042-4 p. 69 for
  the 3480). Read and Write, whose channel end and device end come
  together, do not: a Write past the end-of-tape marker ends with channel
  end, device end and unit exception. Hercules gives none.
- Not modelled: seven-track units, the diagnostic commands, the
  end-of-tape marker of a real reel, errors of the medium.

### 3480 tape subsystem (`UNIT=3480`)

The 3480 control unit model A22 with the 1 MB buffer and its tape units
model B22 (GC35-0042-4, November 1987, cited by printed page;
`crates/devices/src/ibm3480.rs`), on a control unit of `UNIT=3480`, on AWS
and HET images (`tape`), as the 3420's. `mount` and `unmount` change the
cartridge.

- **Commands** (Figure 1, pp. 2-3):
  - the data and motion commands: Write (X'01'), Read (X'02'), Read
    Backward (X'0C'), Forward and Backspace Block (X'37', X'27'), Forward
    and Backspace File (X'3F', X'2F'), Rewind (X'07'), Rewind Unload
    (X'0F'), Erase Gap (X'17'), Write Tape Mark (X'1F'), Data Security
    Erase (X'97', right after Erase Gap), Locate Block (X'4F');
  - the others: No-operation (X'03'), Sense (X'04', 32 bytes), Sense ID
    (X'E4'), Read Block ID (X'22'), Read Buffer (X'12'), Read Buffered Log
    (X'24'), Synchronize (X'43'), Mode Set (X'DB'), Set Tape-Write-Immediate
    (X'C3'), Load Display (X'9F'), Assign (X'B7'), Unassign (X'C7'), Control
    Access (X'E3'), Set and Sense Path Group ID (X'AF', X'34'), Suspend
    Multipath Reconnection (X'5B');
  - the other drives' Mode Set codes of p. 27 are No-operations. Any other
    code gets command reject.
- **Sense ID** gives seven bytes, `FF 3480 22 3480 22` (p. 44). The book
  gives the models as "11 or 22" without their encoding; Ferrite gives the
  model's digits, as bytes 1-2 give the type's.
- **The buffer.** Each block is written to the image when its Write ends,
  so the buffer is empty after every command:
  - no channel command retry and no deferred unit check;
  - Read Block ID's two block IDs are equal (p. 36);
  - Read Buffer transfers nothing (p. 38);
  - Synchronize completes at once;
  - sense byte 31 is zero.

  In the default buffered mode a Write ends with channel end and device
  end together. In tape-write-immediate (Mode Set bit 2, or Set
  Tape-Write-Immediate for the rest of its chain), channel end comes
  first and device end when the block is written (pp. 52, 59). A block
  longer than 204,826 bytes gets command reject (pp. 58, 73); one longer
  than 204,813 bytes on the tape cannot be read: overrun, ERPA 40 (p. 29).
- **Block IDs** (pp. 22, 35):
  - the logical block position counts data blocks and tape marks from the
    load point, from 0;
  - the physical reference value is X'01' for every block;
  - Read Block ID gives the next block's ID.
- **Locate Block** goes to the logical block position of its argument,
  whatever the physical reference value (pp. 22-24).
  - A position just after the recorded data is not found, and the tape
    stays there for a Write. A Read or Read Backward next gets unit check,
    data check, the locate-block-function-failed bit (sense byte 1 bit 0)
    and ERPA 31.
  - A position beyond that ends with unit check, the same bit, and ERPA 44.
- **Sense**, 32 bytes (Figures 3 and 4, pp. 72-85):
  - format 20: byte 1 the drive online, beginning of tape, write status
    and file protect; byte 2 the channel adapter of the path the Sense
    came through and control unit 0 (X'20' adapter A, X'40' B, X'60' C,
    X'80' D); byte 3 the ERPA code; bytes 4-6 the next block's position;
    byte 19 the B22; byte 30 the drive's address.
  - byte 24 gives the adapters installed in bits 0-3, one for each channel
    the drive has a path on, and a 3 MB/s data-streaming channel: X'86'
    with adapter A alone, X'C6', X'E6', X'F6' with two to four. p. 83's
    text puts the channel type in bits 4-7 (0110) and Figure 4 in bits 5-7
    (110); both give X'06'.
  - format 21, the buffered log with its counters zero, comes for Read
    Buffered Log and for the Sense after Rewind Unload (pp. 40, 67-68).
  - the ERPA codes Ferrite gives: 27 command reject, 2B after Rewind
    Unload, 2C an error of the image file (equipment check), 30 file
    protected, 31 tape void (data check), 39 backward at the beginning of
    tape, 40 overrun, 43 not ready (intervention required), 44 Locate
    Block unsuccessful, 45 assigned elsewhere.
- **Status** by the book's three patterns:
  - channel end, then device end: the motion commands, Set
    Tape-Write-Immediate, Suspend Multipath Reconnection;
  - channel end and device end together: the reads, Read Block ID, Read
    Buffer, Read Buffered Log, Sense, Sense ID, Synchronize, Assign,
    Unassign, Control Access, the path-group commands;
  - channel end after the argument, device end later: Load Display, Locate
    Block, Mode Set.

  Rewind Unload ends with device end, unit check and intervention
  required (p. 42). A tape mark read or spaced over gives unit exception;
  a backward command at the beginning of tape unit check, ERPA 39; a
  forward one past the recorded data unit check, tape void.
- **Not ready.** A drive without a cartridge is not ready: the motion
  commands, No-operation, Synchronize and Set Tape-Write-Immediate get
  intervention required (ERPA 43). Sense, Sense ID, Read Block ID, Read
  Buffer, Read Buffered Log, Mode Set, Load Display, Suspend Multipath
  Reconnection and the assignment and path-group commands are performed
  (Figure 1 note 3). When a cartridge is
  mounted on a drive that a command found not ready, or that Rewind Unload
  emptied, the drive presents attention, device end and unit exception
  (pp. 69-72).
- **Mode Set** (pp. 25-27) takes one byte for the rest of its chain. The
  tape format bits (0-1) and bits 4-6 must be zero, else command reject.
  Bit 3 inhibits the supervisor commands that follow (Assign, Unassign,
  Control Access, Load Display, Mode Set, Suspend Multipath
  Reconnection): they get command reject.
- **Load Display** (pp. 18-21) shows its messages to the operator,
  FE0404I, the two 8-byte messages as text. The overlay 011, which only
  tests the drive, shows nothing. Bit 7 (the automatic cartridge loader,
  not installed) gets command reject.
- **Channel paths**. The control unit's channel adapters A to D (p. 83)
  reach a drive through up to four channels: a 3480 whose control unit has
  paths on several channels answers at each channel's address, as a disk
  does, without a feature ([configuration](configuration.md)). A program
  through one path holds the drive as on the 3420 (busy, then device end,
  to the others); the not-ready-to-ready status goes to the drive's
  primary address.
- **Assignment and path groups** (pp. 4-12, 45-57), per channel path:
  - Assign adds paths to the drive's assignment: with an argument of
    zeros the issuing path's group, or the path alone if it is not
    grouped; with a path group ID the paths grouped by it. Over a path the
    drive is not assigned to, while it is assigned to another, Assign gets
    unit check, assigned elsewhere (sense byte 0 bit 7, ERPA 45), after
    its argument. Unassign takes the paths out; over a path not assigned,
    of paths not assigned, or with an argument shorter than the book's, it
    gets command reject. The password is cleared with the last path.
  - The 21 other commands that the assignment protects (p. 7) get unit
    check, assigned elsewhere, at initial selection over a path outside
    it, unless the program's Control Access requested a temporary
    unassignment (p. 9). The others, among them No-op, Sense and Sense ID,
    are performed; Sense gives the path's own sense bytes.
  - Set Path Group ID establishes a group per ID: the paths that set one
    ID are its members, and a path joining an assigned group joins its
    assignment (our reading of "Assign once per group"). Disband ungroups
    every member and leaves the assignment to the issuing path; Resign
    ungroups the issuing path, the assignment staying with the others, or
    with it if none of them is assigned. Sense Path Group ID tells the
    path's grouping and whether the drive is assigned to it, to another
    path, or to none.
  - A drive assigned to nobody performs every command (the book does not
    say). Set and Sense Path Group ID must be alone in their channel
    program, else command reject.
  - A system reset clears the assignment, the groups and the password (p.
    63); a reset of one channel takes its path out of the assignment and
    of its group.
- **Times**, in virtual time only: the book gives no speed. A block takes
  1 ms and its bytes at 3 MB/s, a rewind or Locate Block 1 ms for each
  block it passes.
- **Not modelled:**
  - the automatic cartridge loader;
  - forced error logging: Control Access 01 and 02 are accepted, without
    effect;
  - the dual control unit, data streaming's fallback, tape synchronous
    mode, overrun on the channel;
  - errors of the medium;
  - TEST I/O's unit check for a drive that is not ready (p. 61);
  - the logical end-of-tape, whose place the book does not give.

## Channel-to-channel adapters

### Channel-to-channel adapter (`UNIT=CTCA`, `3088`)

The System/370 channel-to-channel adapter (GA22-6983-0;
`crates/devices/src/ctca.rs`): each device is one side of an adapter, and
its `ctca` backend names the other side, a device of the same Ferrite
(`peer`) or a side in another Ferrite over TCP (`listen` on one side,
`connect` on the other). With the backend `ctce` the other side is a
Hercules `CTCE` (below). The 3088 is modelled by this adapter.

- Commands: Write (X'01'), Write End-of-File (X'81'), Read (X'02'), Read
  Backward (X'0C'), Control (X'07'), Sense Command Byte (X'14'), Sense
  Adapter State (X'04'), No-op (X'03') and the Modified No-ops (X'C3'
  sets, X'43' resets this side's inhibit-compatibility latch); the other
  bits of a command are decoded as the manual's Fig. 1 has them.
- The adapter is in extended mode while either side's latch is set, in
  compatibility mode otherwise (after power-on). In compatibility mode
  Write End-of-File is a Write and Sense Adapter State is Sense Command
  Byte.
- A Read, Write or Control with no partner is accepted and waits; the
  other side gets attention and answers with its partner (Write for Read,
  Read for Write, Sense Command Byte for Control). A command that does not
  fit gets busy and attention.
- Over TCP the side that listens decides the order of the two sides'
  commands, as the one adapter does: a command of the connecting side that
  would become outstanding (Read, Read Backward, Write, Control) asks the
  listening side before its SIO ends, and is accepted, or, if the
  listening side's command was there first and does not fit, ends with
  busy and attention at once, cc 1, the manual's answer at initial
  selection (GA22-6983-0 p. 7; p. 8, Control item 3; p. 13). The SIO waits
  for the answer at most 500 ms; without one the command is taken as
  accepted, told once a connection (FE0218W). Connection and loss are told
  (FE0217I, FE0218W). A Ferrite of version 1 at the other end is not
  asked.
- Where two commands still cross (in the greeting of a new connection, or
  with a Ferrite of version 1), and do not fit (anything but a Read and a
  Write), the side that connects yields: its command ends with busy and
  attention, a chained Control at its CCW and an unchained one not yet read
  in the place of its device end, and the other side's command stays, as the
  manual's first. That side forgets the command that yielded, which never
  became outstanding to it: Sense Command Byte does not report it, and its
  next command does not meet it.
- Data go from the Write to the Read; incorrect length is as the manual's
  table gives it (the writer gives one byte more than the reader takes).
- Control ends with channel end, and device end follows when the other
  side's Sense Command Byte reads it; with command chaining the Control
  waits for that device end and ends with both.
- HALT I/O and HALT DEVICE end this side's command, the other side's with
  unit check (intervention required, interface disconnect); unit check is
  deleted in compatibility mode. The halt "terminates any operation in
  effect on either side" (GA22-6983-0 p. 11): the halting side no longer
  sees the other side's command (Sense Command Byte gives zero, its next
  command does not meet it), and its own Control not yet read ends, with
  channel end and device end for the halting channel, so its next command
  is not busy. A system reset makes this side not ready to the other in
  extended mode until it issues a command. Over TCP a lost connection is a
  reset of the other side; a side reconnects every second.
- At the end of a run what the program wrote goes to the other side over TCP
  before `ferrite run` ends: it waits for that at most 2 s, for all devices
  together, and tells what is left (FE0509W).
- Not modelled: high-speed data mode, the IPL through the adapter, the
  console switches.

### CTCI pair (`UNIT=3088` or `CTCA`, backend `ctci`)

A 3088 pair that carries IP packets between the guest and the host, as
Hercules' `CTCI` does (`crates/devices/src/ctci.rs`), for TCP/IP stacks
such as nsf370. Its behaviour is that of a black-box recording of
Hercules' CTCI. The devices of the pair name the same network
(`[network.NAME]` in [configuration](configuration.md)), whose built-in
NAT is the host side.

- Both addresses behave alike and share one queue: a Read on either
  takes the packets from the host, a Write on either sends. With Reads
  waiting on both, a packet goes to the Read that began to wait first.
  nsf370 reads on the even address and writes on the odd one.
- Commands by code: Write for every code ending in binary 01, Read for
  every code ending in 10 and Read Backward (X'0C'); No-op (X'03')
  transfers nothing; the other control codes take their count and end
  normally; Sense (X'04', X'14', X'34') transfers nothing, also after a
  unit check; Sense ID (X'E4') gives `FF 3088 08 3088 01`; the other
  sense codes end with unit check.
- A Read with nothing queued waits, without a limit, attention or
  timeout. It takes all that is queued as one block: hwOffset (the
  block's length), then for each packet its length plus 6, X'0800', 0
  and the packet. A block holds at most 20478 bytes (X'5000' less 2),
  whatever the count; a packet that does not fit waits on the host's side
  for the next Read. A count shorter than the block takes its first
  bytes; the rest of the block is lost (incorrect length unless
  suppressed).
- HALT I/O and HALT DEVICE end a waiting Read with channel end and
  device end and its count as the residual; a packet after the halt goes
  to the next Read. A system reset ends a waiting Read; what is queued
  stays.
- A Write takes its count and walks the block from offset 2 to hwOffset,
  each segment's packet sent as it is reached (hwType and the reserved
  halfword not looked at, the trailing X'0000' not needed). A block that
  is not valid (a segment of 6 bytes or fewer, one past hwOffset or the
  count, a count under 2) ends with unit check, after the packets before
  it, and is told (FE0216W, at most once in 10 s per device).
- Differences from Hercules: a packet from the host is queued whole
  (Hercules cuts one over 2048 bytes to 2048), and a Read data-chained to
  another carries the block on into it (Hercules begins a new Read with
  the second CCW).

### CTCT pair (`UNIT=3088` or `CTCA`, backend `ctct`)

A pair of addresses that carries byte streams between the guest and TCP
partners, as Hercules' `CTCT` does (`crates/devices/src/ctct.rs`,
`crates/host/src/ctct.rs`), for MVSDDT on TK5 (610 and 611). CTCT has no
manual; its behaviour is that of a black-box recording of Hercules' CTCT. It
is not an adapter: no matching, no attention. Both addresses of the pair,
the even one and the odd one after it, are `ctct`, each with a TCP
connection of its own (`lport`, `rhost`, `rport`, `bufsize` in
[configuration](configuration.md)), and both behave alike: an address's
Writes go to its connection, its Reads take what comes on it. MVSDDT reads
on the even address and writes on the odd one.

- The connection: at the start an address connects from `lport` to
  `rhost:rport`. If that fails it listens on `lport` and takes only a
  connection from `rhost:rport`; another is closed (FE0218W). When the
  connection is lost it listens again (Hercules does not: its address
  stays without a connection). FE0217I tells each connection.
- While an address has no connection it connects again, about every
  second, since the partner may only listen too. It does not listen while
  it connects, a moment, or 2 s when the partner's host does not answer;
  on Windows 2 s also when the host refuses. A partner that connects just
  then is refused, and gets through when it tries again, or listens itself.
  Only the first connect that fails is told. After a connection that ended
  within 10 s the next connect waits longer, up to 90 s. Between two CPCs
  of one macOS host the link can take a minute to come back, as macOS
  holds the old connection's ports that long and both sides need them
  there.
- At the end of a run what the program wrote goes to the partner before
  `ferrite run` ends: it waits for that at most 2 s, for all devices
  together, and tells what is left (FE0509W).
- A Write (every code ending in binary 01) takes its count and walks a
  CTCI block (hwOffset, segments of hwLength, hwType, a reserved halfword
  and the payload); the payloads go to the address's connection back to
  back, nothing else. hwType and the reserved halfword are not looked at,
  the trailing X'0000' is not needed, a segment of 6 bytes passes and
  sends nothing, a payload longer than `bufsize` goes whole. A count
  under 2 or under hwOffset, a segment length under 6 and a segment past
  hwOffset end it with unit check (FE0216W).
- Before the address's first connection a Write ends with unit check and a
  Read waits. When the partner closes the connection, a waiting Read ends at
  once with an empty block (`0008 0006 0800 0000 0000`, 10 bytes: the end of
  the stream), and so does every Read until the next connection; the first
  Write after the close ends normally, its data lost, later ones with unit
  check. When the connection is reset or fails, a waiting Read ends with
  unit check, later Reads get the empty block, and Writes end with unit
  check. What the stream held is dropped then. The next connection ends that
  state, but not for the Read that waited when the old one ended.
- A Read (codes ending in binary 10, and X'0C') waits until the
  address's `bufsize` bytes are there, then takes them as one block of
  `bufsize` + 10 bytes: hwOffset `bufsize` + 8, one segment of `bufsize`
  + 6 with X'0800' and X'0000', the bytes, and X'0000'. A count of 1034
  for the default 1024 ends without incorrect length; a count shorter
  than the block takes its first bytes and the rest is lost. Data that
  came before the Read is kept for it.
- Kept from Hercules as model choices: HALT I/O and HALT DEVICE on a
  waiting Read give cc 2, and the Read ends with status zero when its data
  has come. A waiting Read ends by its data, the end of the connection, a
  system reset or CLEAR I/O only.
- Other commands: No-op (X'03') transfers nothing; Sense X'14' and X'34'
  transfer nothing; Sense ID (X'E4') gives `FF 3088 08 3088 01`; X'43'
  and the other sense codes, X'04' too, take their count, leave storage
  as it is and end with unit check; the other control codes take their
  count and end normally. A system reset ends a waiting Read; the
  streams stay.
- Differences from Hercules: a Read data-chained to another carries the
  block on into it (Hercules begins a new block with the second CCW); Read
  Backward gives the block in its order; a command on one address does not
  end a Read that waits on the other (Hercules ends it with status zero
  the first time in a run, later at the third command or refused halt);
  after a lost connection the address takes a new one, and connects again
  itself (Hercules does neither).

### Adapter side to a Hercules CTCE (`UNIT=CTCA` or `3088`, backend `ctce`)

One side of the channel-to-channel adapter above whose other side is a
Hercules `CTCE` (`crates/devices/src/ctce.rs`, `crates/host/src/ctce.rs`),
for VM/370 CE's XNET and ctc-mainframe-api against a Hercules. The device is
the adapter as GA22-6983 gives it; only the wire is Hercules', that of a
black-box recording of Hercules' CTCE. `lport`, `rhost`, `rport` and `bind`
are in [configuration](configuration.md), as Hercules'
`CTCE lport rhost rport`.

- The connections: the side listens on `lport` and connects to
  `rhost:rport`, again every second until it is there. Its frames go on
  the connection it made, the partner's come on the ones it accepted.
  Each connection begins with a hello of 16 bytes; a connection whose
  hello gives another port than `rport` is closed (FE0218W). A first
  hello makes the side renew its own connection, as Hercules does; the
  connection it replaces stays open until the partner closes it, or until
  16 newer ones have come.
  FE0217I tells the connections.
- A Write that waits ships its data with it, as the wire has it: at
  most 65,519 bytes, what a frame's 16-bit length holds (a 3088 has no
  such limit). It ends when the partner's Read has taken them, or when
  the partner's Read waits, with incorrect length by the manual's table
  and the Read's count.
- A Read sends one frame, as Hercules': that it waits, or, when the
  partner's Write has shipped its data before it, that it took them.
  Data that come while it waits end it with nothing more on the wire.
- A lost connection is told (FE0218W) and nothing else: a command that
  waits goes on waiting, and a new connection announces it again
  (Hercules leaves it waiting and does not announce it). The partner's
  halt, reset or start, one frame for all three on the wire, is the
  other side's HALT for the adapter (unit check, intervention required,
  interface disconnect).
- At the end of a run what the program wrote goes to the Hercules CTCE
  before `ferrite run` ends: it waits for that at most 2 s, for all
  devices together, and tells what is left (FE0509W).
- The numbers on the wire are little-endian, as Hercules writes them on
  its usual hosts; a Hercules on a big-endian host is not understood.
- Commands that cross on the wire and do not fit: this side keeps its
  command, as Hercules yields its own (a black-box recording), and forgets
  Hercules' command, which Hercules has ended.
- Between two Ferrites use `ctca`, not `ctce`. Over `ctce` a Write ships
  its data and ends one frame after the Read that takes them, so XNET's Y
  side loses its race: its No-op meets the other side's Write with cc 1,
  busy and attention, the manual's answer (GA22-6983-0 p. 10, p. 13, Fig.
  3). Two Ferrites over `ctce` whose like commands cross both wait, as
  neither yields.
  Each side also makes a connection to the other: a block that a program
  writes while both still connect can arrive twice, and rarely one is lost
  though its Write ended well. This was seen between two Ferrites, not with
  Hercules. If you use `ctce` there all the same, start the programs only
  when both sides are connected (FE0217I on each).
- Differences from Hercules' guest: the guest on Ferrite sees the manual's
  adapter; Hercules' CTCE gives attention only to a side that has executed
  a command, incorrect length only to a reader whose count exceeds the
  write, no channel end of its own to a Control, a two-byte basic sense
  for X'04', and loses a Write End-of-File no Read waits for; its data
  chaining on a Read, its Read Backward and blocks over 65,519 bytes are
  in error and not modelled.

## Transmission controls

### 2703 transmission control, start/stop lines for TWX (`UNIT=2703`)

A line of the 2703 with the Telegraph Terminal Control Type II, for TWX
stations, the Teletype Models 33 and 35 (GA27-2703-2, A27-3012-0;
`crates/devices/src/ibm2703.rs`). Each device is one line; its
`[device."nnn"]` in `cpc.toml` gives the terminal control of its line set
(`twx`; the 2741's `ibm1` and `bsc` below) and whether the data set is
switched (the default) or leased. The terminal is a telnet client
(`telnet-line`).

- Commands: Write (X'01'), Read (X'02'), Inhibit (X'0A'), Prepare
  (X'06'), Enable (X'27'), Disable (X'2F'), Break (X'0D'), Sense (X'04',
  one byte), No-op (X'03') and the 2702's set-address commands as No-ops
  (X'13', X'17', X'1B', X'1F'). Poll, Search, Dial (no Autocall), Wrap,
  Reserve and Release are rejected with command reject.
- Channel end and device end come together; the line never presents
  attention. A call that ends, by the terminal, shows on the command that
  runs or comes next: unit check, intervention required.
- The characters are in storage as the 2703 has them: the USASCII code
  with its bits in reverse order, the eighth bit in bit 7. Read and
  Inhibit end on WRU, X-ON, X-OFF and EOT (unit exception), which are
  stored; delete is not stored; a character beyond the count is lost
  data. Read times out after 28 seconds without a character, also in the
  real-time mode (a protocol timer); Inhibit does not. Prepare takes a
  character without storing it.
- Read and Inhibit move each character into storage as it arrives, through
  the channel, which data-chains when a count runs out and fetches the
  next CCW as the chain stands then; the command waits between characters.
  After the character that made the channel take a CCW with the PCI flag,
  whose interruption is pending at once, the read holds the next ones for
  one character time of the line (100 ms on TWX, 1/15 s on the 2741) and
  until the interruption has been presented, so that the program can add
  the next buffer, as TCAM's dynamic buffering does on TK5 (`PCI=(A,A)`).
- Enable on a switched line waits for a call: a telnet client connects
  to the port of the line's group and the first line whose Enable waits
  answers it; with no such line the client is refused (`BUSY`). Disable
  hangs up: the connection closes.
- The terminal: letters in uppercase, the eighth bit as `parity` says; the
  emulation echoes what is typed; Enter sends `eol` (X-OFF by default);
  telnet's BREAK, INTERRUPT PROCESS and the `break_key` hold the line at
  space for 200 ms by the channel's time, and every command meanwhile ends
  as a break ends it: a Write with unit check and intervention required
  (GA27-2703 p. 44, as TK5's TCAM takes it; p. 34 has data check, which
  TCAM takes for a line error and after its retries hangs up), a Read or
  Inhibit with unit check and intervention required, a Prepare as by a
  character; WRU from the line brings the `answerback`. X-ON, X-OFF and
  the other control characters but carriage return, line feed and bell do
  not print; the characters `skip` names do not reach the printer (TCAM's
  idles X'DF' on TK5).
- Times: a Write or Break takes the time of its characters at 110 bps only
  in the deterministic mode; in the real-time mode it ends when the
  terminal's side has taken what was sent before, 1 ms after it began at
  the earliest, so that an endless chain of Writes (TCAM's monitor for
  TSO) does not spin.
- Model choices: characters typed while no read runs, or held back when a
  read ends by a break or the line's end, are kept for the next, up to
  4096; Halt I/O ends a Read that has received nothing, a Prepare and a
  Write with channel end and device end, a Read that has received
  characters with unit check and lost data (what it moved stays in
  storage, the rest is lost), an Enable without its call with unit
  exception; a Write whose data chain loops back (TCAM's idles, a TIC back
  to the Write) waits a pass at a time until the program breaks the loop,
  then sends its data, the idles of the passes not sent. Not modelled:
  Autocall on a start/stop line, Wrap, the two-processor switch.

### 2703 transmission control, lines for the IBM 2741 (`UNIT=2703`, `terminal_control = "ibm1"`)

A line of the 2703 with IBM Terminal Control Type I, for the IBM 2741
Communications Terminal (GA27-2703-2, A27-3012-0, GA24-3415-3, A27-3002-0,
BTAM GC27-6980-4; `crates/devices/src/ibm2703.rs`,
`crates/host/src/ibm2741.rs`). The line as the TWX line above, with these
differences:

- The modes ([2703] p. 41): circled D received in the control mode begins
  the text-in mode, circled D sent the text-out mode, both in lower case;
  circled C ends the text. A Read ends on circled C (unit exception, but
  not with the 2741 Break feature), circled N, circled Y and circled B
  with the block check after it; circled C is stored. A Read times out
  after 3 seconds in the control mode, 28 seconds in the text.
- The case: upper and lower case, idle and delete are not stored; in the
  text-in mode bit 0 of each byte is the case. In the text-out mode a
  change of bit 0 sends upper or lower case first. A character of even
  parity sets data check without ending the command.
- The 2741 Break feature of the control unit (`2741-break`): Break is
  taken, circled C ends a Read, Inhibit or Prepare without unit
  exception, a break while sending ends a Write with intervention
  required. Without it Break is rejected. A break during a read ends it
  with intervention required and data check on every such line.
- The terminal: at the connection it sends circled D (power on). Keys send
  their code, with upper or lower case where the case changes; RETURN
  sends new line and circled C, ATTN circled C alone, and the keyboard
  locks until circled C comes from the line. ATTN while receiving holds
  the line at space for 200 ms (`receive_interrupt`); the 2703's Break
  locks the keyboard (`transmit_interrupt`, on by default, as TK5's TCAM
  sends one before each output). The client sees what the print element
  prints, in UTF-8 where it is not ASCII, and may type those characters or
  the `aliases`. On correspondence `<` and `>` type the cent and degree
  keys, which TCAM's CR41 takes as < and >; they print as ¢ and °.
- Model choices: up to one line typed while the keyboard is locked is kept
  and sent when it unlocks (2046 keys and RETURN at most), beyond it the
  bell rings; the block check
  after circled B is not compared (no 2741 sends one); the carrier is not
  returned at the margin. Not modelled: Type I Terminal Interrupt (no test
  bed is configured with it, as TK5 runs with `2741-break` as imported;
  MVS 3.8's IODEVICE describes neither TC I feature of the 2703; and
  nothing at hand settles its ending, unit exception or unit check with
  intervention required, GA27-2703 pp. 45-46), the 1050, 2740 and other
  terminals of Terminal Control Type I, Poll.

### 2703 transmission control, BSC lines (`UNIT=2703`, `terminal_control = "bsc"`)

A line of the 2703 with the Synchronous Terminal Control for EBCDIC, for
binary synchronous point-to-point lines, such as JES2's remote stations
(GA27-2703-2 pp. 47-64, GA27-3004-2; `crates/devices/src/ibm2703/bsc.rs`,
`crates/host/src/bsc.rs`). The other end is a TCP connection (`bsc-line`) that
carries the line's characters as the program wrote them, as Hercules carries a
BSC line (its README.COMMADPT, checked by a recording): no SYN, pad or block
check. Another Ferrite, a Hercules or a station program can be at the other
end.

- Commands: Set Mode (X'23', one byte: bit 1 the error index byte),
  Enable (X'27'), Disable (X'2F'), Dial (X'29', with the control unit's
  `autocall` on a switched line), Write (X'01'), Read (X'02'), Prepare
  (X'06'), Sense (X'04'), No-op (X'03') and the set-address commands as
  No-ops. Poll, Search, Address Prepare, Wrap, Break and Inhibit are
  rejected with command reject. Write, Read and Prepare need an enabled
  line (intervention required otherwise); Disable and a reset turn the
  line and the error index byte off.
- Write sends the data to ETX or ETB, which end it. DLE STX begins
  transparent text: every DLE from storage is sent twice, and the end,
  DLE ETX or DLE ETB, comes in a second Write; between the two only a
  Write is taken (the Transparent Wait Mode), and after 3 seconds
  without it the next command ends with timeout. What the other end
  sent before a Write and no Read took is void when the Write begins,
  with the rest of a block that was coming: the Read after a Write gets
  the answer to it. (The 2703 holds no characters outside a Read; here
  they are kept from one Read to the next, as an answer can come before
  its Read begins.)
- Read ends with channel end and device end at ETX, ETB, ENQ, NAK and
  ACK 0, ACK 1, WACK, RVI, and between blocks at DLE with ETX, ETB, ENQ
  or NAK, with unit exception at EOT and DLE EOT, the ending stored; ITB
  does not end it. SYN is dropped. In a block EOT and
  NAK are data. In transparent text DLE DLE is one DLE, DLE SYN is
  dropped, DLE ETX, DLE ETB, DLE ENQ end it, stored as the character
  alone; DLE with another character is data check. In error index byte
  mode a zero byte follows ETX, ETB and ITB. A count that runs out is
  lost data, and the rest of the transmission is dropped. A Read times
  out after 3 seconds without SOH, STX or an ending, or in a block
  without a character, also in the real-time mode. Prepare ends when a
  character comes, which stays for the Read; it has no timer.
- Calls: a switched line's Enable waits for a connection on its `port`
  (another is closed at once); Disable hangs up. A leased line's Enable
  ends at once: its other end connects to `port`, or the line calls
  `connect`, every second while it has none; without it what is sent is
  lost and a Read times out. The other end hanging up gives intervention
  required on the command that runs or comes next (once on a leased
  line). Dial's digits are an address as Hercules has them: four groups
  for the IP address and one for the port, separated by X'_D', ended by
  X'_C' or not (`192*168*0*1*3780`); a call that cannot be made, or none
  in 40 seconds, ends it with timeout.
- Times: a Write takes the time of its characters at 2400 bps only in the
  deterministic mode; in the real-time mode as on a TWX line.
- Model choices: characters that come while no Read runs are kept for the next;
  Halt I/O ends an Enable, a Prepare or a Dial that waits with unit exception, a
  Read with lost data, a Write with channel end and device end, nothing sent; a
  leased line's Disable keeps its connection; a Write whose data chain loops
  back waits as on a start/stop line. Not modelled: USASCII and Six-bit
  Transcode, multipoint lines and Station Selection (Poll, Search, Address
  Prepare), the Synchronous Clock, the block check on a real line.

### 2703 BSC line to NJE over TCP (backend `tcpnje`)

A leased BSC line (`switched = false`) whose other end is a station of
Ferrite's own that speaks NJE over TCP, as Hercules' `TCPNJE` does, for
NJE38 (NJE for MVS 3.8j) and its partners: another NJE38 on Ferrite or on
Hercules, or VM's RSCS with a TCPNJE link (`crates/host/src/tcpnje.rs`). The
line is the 2703 BSC line above, with its commands and timers; only its
other end is Hercules', from a black-box recording of Hercules' TCPNJE.

- The station holds the line's call from the start. It answers each of the
  program's turns (SOH ENQ, DLE ACK 0, ENQ, NAK, a transmission) once, as
  Hercules' TCPNJE does: with a record from the network if one is there or
  comes; after a transmission of a signed-on link with an empty
  transmission of its own (DLE STX X'90' X'8FCF' X'00' DLE ETB), at once,
  or for the program's first transmission after an idle turn (a null block
  or DLE ACK 0 that the empty transmission answered) after up to 250 ms,
  in which a record of the partner answers it the moment it comes (a reply
  to a command answers the command's turn; Hercules answers at once); else
  after 2.5 seconds with that empty transmission once signed on, with DLE
  NAK before (the 2703 ends a Read at DLE NAK between blocks). After a
  lost connection the next turn gets DLE NAK, each turn after it a signoff
  of the station's own (RCB X'F0', SRCB X'C2'), until the program's SOH
  ENQ or signoff or a reset. A new connection from the partner ends the
  repeated signoffs, but what the loss still owes the program comes before
  the partner's records: the DLE NAK if the program has not read it, then
  one signoff if it has read none since (as Hercules' TCPNJE does; RSCS
  starts the line over at the signoff). An answer the program did not
  read, as it wrote first or halted its Read, is void at its next Write
  (the BSC line above), so a program that starts over does not read what
  was meant for its last turn. A record of the partner is not lost by
  that: the station gives it again as the answer to that Write, before
  what came since, as long as the connection it came on is there and the
  program does not start over with SOH ENQ. A record of which the program
  read a part, its Read being too short, is not given again.
- A record of the partner that the program answers with NAK is lost: on a
  real line the partner would send it again, but NJE over TCP does not.
  FE0218W tells of such a record, with its length as the partner sent it,
  from DLE STX on and without its ending; of more within 10 seconds it tells
  the number, when the 10 seconds are over, the connection is lost or the
  run ends. A NAK after a Read that gave the program nothing, as one that
  timed out, refuses no record. The program reads one
  byte more, the ETB. So a record of 1012 bytes is too long for a Read of
  1012 bytes, as NJE38 has it, and the partner's buffer size has to be
  smaller.
- Before the signon is complete (until the signon record J has crossed:
  the program has sent it, or read the partner's) the program's SOH ENQ,
  DLE ACK 0 and transmissions cross at once. On a connection the partner
  opened, the program's SOH ENQ does not cross until the program has read
  a record of the partner: the partner's first record is the answer to it.
  That record is SOH ENQ from NJE38 behind Hercules' TCPNJE; RSCS sends
  SYN NAK and waits for the SOH ENQ, which the program's next one is. The
  program reads SYN NAK as DLE NAK (the 2703 stores no SYN, and a NAK
  alone is an error to NJE38). On either kind of connection no SOH ENQ
  crosses while a record of the partner waits to be read: the program
  reads that record instead, so that an answer that came late is not
  followed by a second SOH ENQ, at which RSCS deactivates its link. Once
  signed on its DLE ACK 0, ENQ and NAK do not cross, and each of its
  transmissions crosses at once, in a block of the wire of its own
  (Hercules' TCPNJE keeps them until the program's next null block or DLE
  ACK 0 and sends them in one block). A null block (BCB, FCS and RCB X'00'
  alone, RSCS's answer while it has nothing to send) does not cross,
  before the signon either, and the first transmission that crosses after
  one resets the partner's block count.
- Records that wait: up to 16 records of the partner wait for the program;
  then the station reads no more, and TCP holds the partner back, so that
  none is lost. While the station itself waits in a write to the partner, it
  reads on, so that two sides that both write do not wait for each other,
  up to 16 MiB; then the partner is held back all the same. If the partner
  does not read either, and one write has waited for 60 seconds, the
  connection is given up (FE0218W, "the partner does not read"). So it is
  when the partner takes nothing at all of a write for 5 minutes ("the
  partner has not read for 300 s"): until then the station could not take a
  new OPEN of the same partner. A partner that reads slowly keeps the link,
  and the time runs only while a CPU of the CPC is not stopped. The limits
  are Ferrite's own.
- A partner that closes the connection, or is gone: the program reads what
  the partner sent before, and its next turn has the loss (DLE NAK, then the
  signoff), as with Hercules' TCPNJE. What the program sends meanwhile goes
  nowhere. FE0218W comes when the station notices the end: while 16 records
  wait it reads no more, so that is only once the program has read on. Records
  that the program has not read are lost if the partner opens the link again
  before, as on Hercules, or the line is reset.
- The wire: one TCP connection; the side that connects sends OPEN (33
  bytes: kind, its node, its address, the other node, the other's
  address, a reason byte), the other answers ACK or NAK with the nodes
  swapped; then blocks of records (an 8-byte header with the block's
  length, each record behind a 4-byte header with its length, a header
  of length zero at the end), each record one transmission from DLE STX
  without its ending, DLE not doubled.
- Connections: the station listens on `lport` while a program drives the
  line: a turn of the program waits for its answer, or its last turn was
  less than 5 seconds ago; not from the program's signoff to its next SOH
  ENQ, as a program that signs off stops. Without a program on the line
  nothing listens, and a partner that opens the link is refused by the
  host and tries again; with an ACK and no answer to what it sends, RSCS
  would deactivate its link after a minute. A system reset, as an IPL
  gives, closes the connection (FE0218W, "the line was reset"): the
  program that held the link is gone, and the partner learns of it instead
  of waiting on a connection that nobody serves. So does a line without
  any command of a program for 60 seconds, none that waits either
  (FE0218W, "no program drives the line"), as in a system in a disabled
  wait, or once CP has forced off the guest that owned the line. A program
  that waits for its partner has a Read on the line. The 60 seconds run
  only while a CPU of the CPC is not stopped: the operator's `stop` keeps
  the link, and they begin anew at `start`. After either the station
  listens again once a program drives the line; a program that comes back
  finds a lost connection (above). Both hold also while a write of the
  station waits for a partner that does not read: a reset gives such a write
  up after 2 seconds. After a connection that the partner
  lost or closed the station listens at once, as the program may still
  wait for it. Hercules keeps the connection in both cases. FE0217I tells
  when the station begins to listen, but not while the link has a
  connection. The station connects to `rhost:rport`
  at the program's SOH ENQ while it has no connection (2 seconds at most;
  a partner not there gets the turn DLE NAK). After a connect that failed
  the next one waits 5 seconds, twice as long after each further failure
  up to 60 seconds; a SOH ENQ meanwhile connects nothing and gets DLE NAK
  after 2.5 seconds. A connection that came, from either side, or a reset
  of the line ends the wait. An OPEN for other nodes gets NAK reason 1.
  Two sides that connect to each other at once: the one whose node sorts
  first keeps its own connection and answers the other's OPEN with NAK
  reason 3. An OPEN while the link has a connection: if the partner was
  heard on that connection in the last 10 seconds (a record of it came, or
  the connection was made), NAK reason 2, and the link stays; a partner
  silent for longer has given the connection up, so it is closed (FE0218W;
  the program's Read has it as any loss) and the OPEN is taken as on a
  link without a connection. So whoever knows the two nodes' names can
  open a link that idles, as a link without a connection. The host's TCP
  probes an idle connection after 60 seconds, every 15 seconds, and gives
  it up after four probes without an answer (on every host, Windows too):
  a partner that is gone, or a network that is down for two minutes, is a
  loss, and the link is opened again. SOH ENQ on a signed-on link closes
  the connection and opens a new one (Hercules' program disables the line,
  which closes it there). FE0217I and FE0218W tell the connections; a
  partner that cannot be reached is told once until it is.
- At the end of a run what the program wrote goes out before `ferrite run`
  ends, as far as the station has decided to send it: it waits for that at
  most 2 s, for all devices together, and FE0509W tells what is left. Each
  transmission crosses at once, so none waits for a later turn of the
  program.