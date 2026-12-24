# Oracle protocol, version 1

> **Status:** draft, implemented by the Hercules oracle shim and by
> `crates/oracle`. Changes require a new protocol version.

The oracle protocol lets Ferrite's test harness drive a reference
implementation — the **Hercules oracle shim**, a loadable module in a Hercules
fork — instruction by instruction and compare machine state.

## 1. Transport

- TCP, **localhost only**. The shim listens on a configurable port (default
  `15370`); one client at a time.
- Strict request/response: the client sends one request and waits for its
  reply before sending the next.
- **All integers are big-endian.** Addresses are absolute addresses.

## 2. Framing

Every message, in both directions:

| Offset | Size | Field |
|---:|---:|---|
| 0 | 4 | `length`: number of bytes that follow this field (4 + payload) |
| 4 | 2 | `type` |
| 6 | 2 | reserved, zero |
| 8 | n | payload |

A reply carries the request type with bit `0x8000` set, or the type `0xFFFF`
(ERROR). The maximum message length is 16 MiB.

### ERROR (`0xFFFF`)

| Offset | Size | Field |
|---:|---:|---|
| 0 | 2 | error code |
| 2 | 2 | message length *m* |
| 4 | m | message, UTF-8 |

| Code | Meaning |
|---:|---|
| 1 | unsupported protocol version |
| 2 | malformed request |
| 3 | address or length out of range |
| 4 | wrong state (e.g. CPU not stopped, architecture not supported) |
| 5 | internal error in the oracle |

## 3. Requests

| Type | Name | Request payload | Reply payload |
|---|---|---|---|
| `0x0001` | HELLO | `u16 version` (= 1), `u16` reserved | `u16 version`, `u16` reserved, `u32 architectures`, `u64 main_size`, `u16 n`, *n* bytes implementation name |
| `0x0002` | BYE | — | — (the server closes the connection) |
| `0x0010` | RESET | `u8 arch`, `u8 flags`, `u16` reserved, `u64 main_size` | — |
| `0x0011` | LOAD | `u64 address`, data bytes | — |
| `0x0012` | SET_KEYS | `u64 address` (2K-aligned), one key byte per 2K block | — |
| `0x0013` | READ_KEYS | `u64 address` (2K-aligned), `u32 count` | *count* key bytes |
| `0x0014` | READ_STORAGE | `u64 address`, `u32 length` (≤ 1 MiB) | *length* bytes |
| `0x0015` | CHANGED_PAGES | `u8 flags`, 3 bytes reserved | `u32 n`, *n* × `u64` page address |
| `0x0020` | SET_STATE | state block | — |
| `0x0021` | GET_STATE | — | state block |
| `0x0030` | STEP | `u64 count`, `u32 timeout_ms`, optional `u32 flags` | `u64 executed`, `u8 stop_reason`, 3 bytes reserved, state block |

### Field values

- `arch`: `0` = S/370, `1` = ESA/390, `2` = z/Architecture.
- `architectures` (HELLO reply): bit 0 = S/370, bit 1 = ESA/390,
  bit 2 = z/Architecture are supported.
- RESET `flags`: bit 0 = clear storage and keys (system clear reset); without
  it a system reset normal is performed.
- RESET `main_size`: `0` = keep the current size; any other value must equal
  the oracle's configured storage size (resizing is not supported in
  version 1).
- Key bytes (SET_KEYS, READ_KEYS) use the architected format of the storage
  key as stored by ISK/ISKE: bits 0–3 access-control bits, bit 4 fetch
  protection, bit 5 reference, bit 6 change, bit 7 zero. One byte covers a
  2K block; for 4K-block architectures both halves of a 4K block carry the
  same key.
- CHANGED_PAGES `flags`: bit 0 = reset the change bits of all reported pages
  after reading them. Pages are 4K pages; a page is reported if the change
  bit of any of its blocks is set.
- `stop_reason`: `0` = count reached, `1` = wait state (PSW wait bit on),
  `2` = CPU stopped for another reason (e.g. check-stop or operator stop),
  `3` = timeout.

## 4. State block

512 bytes, describing the single CPU (CPU address 0) of the oracle.

| Offset | Size | Field |
|---:|---:|---|
| 0 | 1 | `arch` (as above) |
| 1 | 1 | reserved |
| 2 | 2 | CPU address |
| 4 | 4 | reserved |
| 8 | 16 | PSW in architected format. S/370 (BC or EC mode) and ESA/390: 8 bytes, followed by 8 zero bytes. z/Architecture: 16 bytes. |
| 24 | 128 | GPR 0–15, 8 bytes each. For 32-bit architectures the high-order word is zero. |
| 152 | 128 | CR 0–15, 8 bytes each, same convention. |
| 280 | 64 | AR 0–15, 4 bytes each (zero where not architected). |
| 344 | 128 | FPR 0–15, 8 bytes each. Without the additional-floating-point facility only FPR 0, 2, 4 and 6 are meaningful; the others are zero. |
| 472 | 4 | FPC (zero where not architected) |
| 476 | 4 | reserved |
| 480 | 8 | prefix register |
| 488 | 8 | CPU timer, in architected format |
| 496 | 8 | clock comparator, in architected format |
| 504 | 8 | reserved |

Fields that do not exist in an architecture are sent as zero and ignored on
SET_STATE.

## 5. Semantics

- **The CPU is stopped between requests.** Every request except STEP leaves it
  stopped; STEP starts it and returns once it has stopped again.
- **A step is one instruction execution**, including an instruction that ends
  in a program interruption. Exceptions recognised while *fetching* an
  instruction (odd instruction address, addressing or protection on the
  fetch) are not steps: the oracle takes such interruptions before the
  step that would execute the instruction, so after STEP the next
  instruction has been fetched successfully, or the CPU waits. Asynchronous interruptions (external, I/O,
  machine check) taken between instructions are not counted; a condition
  that is pending and enabled at the end of a step is taken before STEP
  returns. Timers running in real time make such interruptions
  non-deterministic on the oracle side, so lockstep programs enable only
  conditions that arise from an instruction: SIGP external call and
  emergency signal, a clock comparator set in the past, a CPU timer set
  negative.
- After STEP the CPU is stopped *before* the next instruction, so the state
  block shows the PSW of the next instruction to be executed.
- The PSW is reported **as it would be stored by an interruption** at that
  point. In S/370 BC mode this includes the instruction-length code of the
  last executed instruction in bits 32–33.
- STEP ends early when the CPU enters a wait state or stops for another
  reason, or when `timeout_ms` elapses. With flag bit 0 (value 1) set,
  an enabled wait state does not end the step: the CPU waits for an
  interruption, as for I/O that the oracle completes on its device
  threads; a disabled wait still ends it. A STEP of count 0 does not
  wait, with the flag or without: it comes back at once with `executed`
  0 and stop reason "count reached", the CPU as it was, so a client
  cannot wait for an interruption by a step of no instructions. The
  oracle as it is (Hercules with the shim, measured on 2026-11-25) waits
  where an interruption can come: with a clock comparator an hour ahead
  the step ends with "time out". Where none can come, as in a wait with
  all subclass masks off, it ends the step at once with stop reason
  "wait state" and the CPU in the enabled wait, and a further STEP
  executes nothing; a client takes that reply as a result. About once in
  200,000 steps into a wait for I/O that a device thread is about to end
  it gives the same reply though the interruption is on its way, and the
  next STEP takes it: that breaks this rule. The client
  (`ferrite-oracle`) tells the two apart by one more STEP after such a
  reply; if that STEP leaves the wait, it returns a fault of the oracle,
  printed as `ORACLE FAULT`, and not a result to compare. Should the
  interruption be later than that STEP too, the first reply goes on as a
  result, and the comparison then shows a difference with an I/O
  interruption on the emulator's side alone: such a difference is to be
  run again before it is looked into. The mistake can only go that way,
  towards a failure; nothing passes by it. The CPU timer given by
  SET_STATE comes back in GET_STATE but is not what the program sees
  (STORE CPU TIMER stored a small negative value whatever was set): a
  program sets its CPU timer by SET CPU TIMER. A CPU stopped by SIGNAL
  PROCESSOR (stop, stop and store status, a reset order) is reported
  with stop reason "stopped"; the next STEP starts it, as the start key
  would.
- RESET leaves the architecture mode set to `arch` and the CPU stopped.
- LOAD and SET_KEYS do not change any other storage key bits; RESET with the
  clear flag sets all keys to zero.
- Clock-dependent results (STCK, STPT, CPU timer, clock comparator) are not
  comparable between implementations and must be masked by the harness.

## 6. Recordings

A client (`ferrite-oracle`, `Client::open`) can record a live oracle's
replies to a test's requests, and a later run of the test can replay them
without an oracle: the requests of a test follow from its seed and
from the emulator, and the oracle's replies from the requests. The test's
variable for the oracle's address (`FERRITE_ORACLE_X370_ADDR`, ...) then
reads `record:DIR@HOST:PORT` or `replay:DIR`; the recording of a test is
the file `DIR/<test>.oracle`. A recording takes its name only when the
test ends its session after its checks, so that it is always one of a run
that passed; a run that fails leaves `<test>.oracle.part`.

A recording is a gzip stream (RFC 1952) of:

1. the line `FERRITE ORACLE RECORDING 1`;
2. the header, lines `key: value` ended by an empty line: `suite`, the
   test; the facts, which must be the same on replay (the harness's
   `seed` and `cases`, and what `FERRITE_ORACLE_FACTS` gives, such as the
   hashes of the oracle's configuration and binary); the notes, which
   only inform (what `FERRITE_ORACLE_NOTES` gives, such as the commit and
   the command that records again); and `hello`, the reply to HELLO in
   hexadecimal. Both variables hold `key=value` pairs separated by `;`;
3. for each request after HELLO, in order: a check byte (`u8`), the type
   (`u16`) and length (`u32`) of its reply, for a reply of the type
   RESET or BYE (not ERROR) the whole chain (`u64`), and the reply. The chain is FNV-1a with 64
   bits (offset basis X'CBF29CE484222325', prime X'100000001B3') over
   the whole frames of all requests of the session after HELLO, up to
   and including this one, the length fields included; the check byte is
   its low byte.

A reply to READ_STORAGE is kept XOR the storage as the recording itself
gives it at that point: zero after a RESET with the clear flag, then the
data of each LOAD and of each READ_STORAGE reply before it. The state in
a reply to STEP is kept XOR the last state of the session: that of the
last SET_STATE request, GET_STATE reply or STEP reply. Both bases follow
from the recording alone and from requests that match it, never from the
emulator's state. An entry of the type X'0000', which no reply has, with
check byte and length zero, marks that the harness asked a case again
because the oracle's first answer differed; a replayed run asks
again exactly where the recorded one did.

On replay each request must give the check byte of the next entry, and
at each RESET and BYE the whole chain; the header must name the test and
the facts of the run. A request that does not, or a recording that ends
early or goes on after BYE, is a misfit: an error whose text begins with
`RECORDING DOES NOT FIT` and names the recording, the request, the case,
and the command that records again. A misfit is no difference of the
emulator and no fault of the oracle: the run sent other requests than
the recorded run, because the emulator or the test changed what it asks,
and the recording is to be made again against the live oracle.

A request that differs from the recorded one passes its check byte once
in 256 times and is then answered with the recorded reply; the chain
finds it at the next RESET or BYE at the latest, and from then on each
request passes its own check byte only with the same chance. A difference the harness
reports on replay before that check can therefore be the recording's:
the harness adds `ferrite_oracle::REPLAYED` to it, which says to run the
test against the live oracle, or to record it again, before taking it
for a difference of the emulator. The fuzz tests end their session
before they report, so that a replayed run that fails has passed the
chain's check at BYE and its differences are those of the emulator.

The oracle is named by the commit of `mvslovers/hyperion` it was built
from: `tools/oracle/hercules.sh` pins one commit and builds it the same
way on every host. The implementation name in the reply to HELLO is
Hercules' version text between `SDL Hercules` and `oracle shim`; it holds
the commit's abbreviated hash after `-g`, while the number before it
counts the commits of the clone the build came from and so differs between
hosts, and a build from a tree with changes ends in `-modified` and names
no commit. Two recordings of one test are not the same bytes even from one
build: the CPU timer runs in real time on the oracle, so the state's bytes
488 to 495 in each reply to STEP differ (two recordings of
`lockstep_against_hercules` from one build: bytes 492 to 494 of 9 078 STEP
replies, and 12 replies to READ_STORAGE that hold page 0). Nothing
compares recordings with each other: the tests compare Ferrite with the
oracle, live or replayed alike, without the CPU timer of the state
(`compare` in `crates/arch-s370/tests/lockstep.rs` and in
`crates/arch-s370/tests/fuzz.rs`) and without the interval timer at X'50'
and the CPU timer that store status stores at X'D8' in page 0
(`compare_page` in `lockstep.rs`).

The reference host of the live oracle is x86-64. The same commit built on
AArch64 answers some roundings of extended BFP beyond S/370 otherwise (on
macOS `x370_bfp` in 3 of 10 000 cases, `x370_fpx` in 2;
`tools/oracle/README.md`).
