# Facilities

System/370 machines were not all alike. Beyond a base, a model could
have facilities that others lacked. This page describes the facilities
that Ferrite knows. `ferrite facilities` lists them in short, and with a
CPC directory it shows what is installed there.

- **Standard**: every CPC has it.
- **Optional**: `facilities` in `cpc.toml` installs it
  ([configuration](configuration.md)), as in `facilities = ["tcpip",
  "diag8"]`. What it requires is installed with it.
- **Absent**: Ferrite does not have it, and it cannot be installed.

The templates of Ferrite install what the releases of their systems ask
for. Add a facility only if a system or a program asks for it. An
instruction of a facility that is not installed is an operation
exception.

"Manual" names the manual by its number and its pages; the titles are in
[Sources](../sources.md). "Used by" is no complete list.

## Standard facilities

Every CPC has these. Three of them can be removed.

### `base`

**Commercial instruction set and basic facilities**, standard.

What every System/370 has: the commercial instruction set, with its
general, decimal and control instructions, and the basic facilities.

- Used by: every system.
- Manual: GA22-7000-10, Appendix D, p. D-1.

### `branch-and-save`

**Branch and save**, standard.

A branch that saves the return address, as BRANCH AND LINK does, but
without the condition code and the program mask in it.

- Instructions: BAS, BASR.
- Used by: MVS 3.8j.
- Manual: GA22-7000-10, Appendix D.

### `channel-indirect-data-addressing`

**Channel indirect data addressing**, standard.

A CCW can point to a list of addresses, one for each 2K block, so that
one transfer reaches pages that are not next to each other in real
storage.

- Used by: MVS 3.8j, VM/370.
- Manual: GA22-7000-10, pp. 1-1, 13-6, 13-38, 13-45, 13-46, D-2.

### `channel-set-switching`

**Channel-set switching**, standard.

In a machine with several CPUs, connects the channels of one CPU to
another, so that its devices stay reachable when the CPU fails.

- Instructions: CONCS, DISCS.
- Used by: MVS 3.8j.
- Manual: GA22-7000-10, Appendix D.

### `clear-io`

**Clear I/O**, standard.

CLEAR I/O ends what a subchannel is doing and frees it. It does so when
bit 0 of control register 0 is one, and works as TEST I/O when it is
zero.

- Used by: MVS 3.8j, MTS.
- Manual: GA22-7000-10, pp. 13-17 to 13-19, 13-59, D-2.

### `conditional-swapping`

**Conditional swapping**, standard.

COMPARE AND SWAP and COMPARE DOUBLE AND SWAP change a word or a
doubleword only if it still has the value that the program expects.
Programs that share storage use them in place of a lock.

- Instructions: CS, CDS.
- Used by: MVS 3.8j, OS/VS2 SVS, OS/VS1, MTS.
- Manual: GA22-7000-10, Appendix D.

### `cpu-timer-and-clock-comparator`

**CPU timer and clock comparator**, standard.

A timer that measures the time a CPU works for a task, and an alarm by
the time-of-day clock. Both interrupt the CPU.

- Instructions: SCKC, SPT, STCKC, STPT.
- Used by: MVS 3.8j, OS/VS2 SVS, OS/VS1, DOS/VS, VM/370, MTS.
- Manual: GA22-7000-10, Appendix D.

### `dual-address-space`

**Dual address space**, standard; `-dual-address-space` removes it, but
not from every model.

A program can work in two address spaces at once: move data between
them, and call a program in another one.

It was an option of the 3033, as part of the 3033 extension, and of the
3031. `facilities = ["-dual-address-space"]` makes a machine that was
ordered without it: its instructions are then operation exceptions, bit 16
of an EC-mode PSW must be zero, and IPK and SPKA are privileged.

- The 3081, 3084, 3090 and 4381 had it as standard, and the 3083 is taken
  to have had it, as it belongs to the 3081's family. With one of these as
  `model` in `cpc.toml` the power-on reset refuses to remove it.
- Models before the 3031 and the 3033, the 3032, the 4331 and the early
  4341s never had it. In Ferrite they have it too, unless you remove it.
- The later 4341 Model Group 12 had it as standard. Only the number of the
  model is compared, so it can be removed from a `4341-12` as well.
- No manual of the 3083 or the 4361 that settles it was found. It can be
  removed from a 4361, and from every model that is not named here.

- Instructions: EPAR, ESAR, IAC, IVSK, LASP, MVCP, MVCS, MVCK, PC, PT,
  SAC, SSAR.
- Needed by: `mvs-assists-3033x`, which cannot be installed without it.
- Manual: GA22-7000-10, Appendix D, pp. D-2, D-3; for the models
  GA22-7000-7, pp. D-5, D-6, GC28-1025-12, p. 2-5, GC20-2021-2, pp. 6,
  128, GA22-7088-4, p. 5-2, SA22-7121-6, p. 7-4.

### `extended-facility`

**Extended facility**, standard.

INVALIDATE PAGE TABLE ENTRY and TEST PROTECTION, the common segment, and
the protection of the first 512 bytes of storage against stores by
mistake. The manual counts the twelve instructions for MVS in it as
well. Here they are a facility of their own, `mvs-assists`.

- Instructions: IPTE, TPROT.
- Used by: MTS.
- Manual: GA22-7000-10, Appendix D, p. D-3.

### `extended-real-addressing`

**Extended real addressing**, standard; `-extended-real-addressing`
removes it.

Real storage above 16 MiB, up to 64 MiB, for pages. Without it,
`storage` in `cpc.toml` is 16 MiB at most.

- Manual: GA22-7000-10, pp. 1-1, 1-2, 3-3, 3-26, 3-31, 6-27, D-3;
  SA22-7121-6, pp. 7-3, 7-10, 7-18.

### `extended-precision-floating-point`

**Extended-precision floating point**, standard.

Hexadecimal floating point with numbers of 128 bits, and the
instructions that round to a shorter format.

- Instructions: AXR, LRDR, LRER, MXR, MXD, MXDR, SXR.
- Used by: MVS 3.8j, OS/VS2 SVS, OS/VS1, OS/360 MVT, VM/370, MTS.
- Manual: GA22-7000-10, Appendix D.

### `floating-point`

**Floating point**, standard.

Hexadecimal floating point with numbers of 32 and 64 bits, and the four
floating-point registers.

- Instructions: AD, ADR, AE, AER, AW, AWR, AU, AUR, CD, CDR, CE, CER,
  DD, DDR, DE, DER, HDR, HER, LD, LDR, LE, LER, LTDR, LTER, LCDR, LCER,
  LNDR, LNER, LPDR, LPER, MD, MDR, ME, MER, STD, STE, SD, SDR, SE, SER,
  SW, SWR, SU, SUR.
- Used by: MVS 3.8j, OS/VS2 SVS, OS/VS1, OS/360 MVT, DOS/VS, VM/370.
- Manual: GA22-7000-10, Appendix D.

### `halt-device`

**Halt device**, standard.

HALT DEVICE ends the operation of one device, where HALT I/O can stop
more than that on a channel.

- Used by: MVS 3.8j, MTS.
- Manual: GA22-7000-10, pp. 13-11, 13-19 to 13-25, 13-57, 13-58, D-4.

### `move-inverse`

**Move inverse**, standard.

MOVE INVERSE moves a string and reverses the order of its bytes.

- Instructions: MVCIN.
- Manual: GA22-7000-10, Appendix D.

### `multiprocessing`

**Multiprocessing**, standard.

Several CPUs that share the storage: signals from one CPU to another,
the prefix that gives each CPU a first page of its own, and the CPU's
address. `cpus` in `cpc.toml` says how many there are.

- Instructions: SPX, SIGP, STAP, STPX.
- Used by: MVS 3.8j, VM/370.
- Manual: GA22-7000-10, Appendix D, p. D-4.

### `psw-key-handling`

**PSW-key handling**, standard.

A program can read and change the storage key in its PSW without a load
of the whole PSW.

- Instructions: IPK, SPKA.
- Used by: MVS 3.8j, VM/370, MTS.
- Manual: GA22-7000-10, Appendix D.

### `recovery-extension`

**Recovery extensions**, standard.

CLEAR CHANNEL resets one channel with its devices.

- Instructions: CLRCH.
- Used by: MTS.
- Manual: GA22-7000-10, pp. 13-12, 13-16, 13-82, D-4.

### `segment-protection`

**Segment protection**, standard.

A bit in the segment table makes a whole segment read-only.

- Manual: GA22-7000-10, pp. 1-1, 3-9, 3-25, 3-30, 6-23, 6-34, 10-53,
  D-4.

### `storage-key-instruction-extension`

**Storage-key-instruction extensions**, standard.

Instructions that set, read and reset the storage key of a whole 4K
page, in place of two keys of 2K each.

- Instructions: ISKE, RRBE, SSKE.
- Manual: GA22-7000-10, Appendix D.

### `test-block`

**Test block**, standard.

TEST BLOCK clears a 4K block of storage and tells whether it is usable.

- Instructions: TB.
- Used by: MTS.
- Manual: GA22-7000-10, Appendix D.

### `translation`

**Translation**, standard.

Dynamic address translation, the ground of virtual storage, with the
instructions that go with it.

- Instructions: LRA, PTLB, RRB, STNSM, STOSM.
- Used by: MVS 3.8j, OS/VS2 SVS, OS/VS1, DOS/VS, VM/370, MTS.
- Manual: GA22-7000-10, Appendix D, p. D-5.

### `31-bit-idaws`

**31-bit IDAWs**, standard; `-31-bit-idaws` removes it.

The addresses in the list of a channel program
(`channel-indirect-data-addressing`) have 31 bits, so that data goes
directly to and from storage above 16 MiB. The CCWs and the lists
themselves stay below. Without it, the addresses have 24 bits.

- Requires: `channel-indirect-data-addressing`.
- Manual: GA22-7000-10, pp. 3-3, 13-45, 13-46, 13-71, D-5; SA22-7121-6,
  pp. 7-4, 7-20.

## System/370 facilities that a CPC lacks

The manual names these for a System/370 as well. The first is optional,
the others are not modelled.

### `storage-key-4k-byte-block`

**Storage-key 4K-byte block**, optional.

One storage key for each 4K block. Without it, each 2K block has a key
of its own, as the systems of the time expect. With it, bit 7 of control
register 0 decides whether the older instructions for keys, ISK, SSK and
RRB, work at all.

- Note: a system that does not know the bit cannot use the older
  instructions any more. MVS 3.8j as a guest of a VM that changes to 4K
  keys then stops at its load with wait state 064, and MTS needs the
  keys of 2K. Install it only for a system that asks for it.
- Manual: GA22-7000-10, pp. 3-7, 4-10, 4-38, 5-28, 6-25, 6-26, 6-30 to
  6-32, 10-8 to 10-11, 10-36 to 10-38, 10-45, 10-51, D-5.

### `command-retry`

**Command retry**, absent.

A control unit can ask the channel to do a command again after an error.

- Without it: the disks repeat inside the drive, where the system does
  not see it.
- Systems that know it: MVS 3.8j.
- Manual: GA22-7000-10, pp. 1-4, 13-53, 13-54, D-2.

### `direct-control`

**Direct control**, absent.

READ DIRECT and WRITE DIRECT exchange a byte with another machine over
lines of their own.

- Instructions: RDD, WRD.
- Without it: both are operation exceptions.
- Systems that know it: MTS.
- Manual: GA22-7000-10, Appendix D.

### `external-signals`

**External signals**, absent.

Six lines into the CPU with which something outside the machine can
interrupt it.

- Without it: these interruptions never come.
- Manual: GA22-7000-10, pp. 4-10, 4-23, 6-4, 6-12, D-3.

### `fast-release`

**Fast release**, absent.

START I/O FAST RELEASE lets the CPU go on before the channel has reached
the device.

- Without it: the instruction works as START I/O, and a system that uses
  it runs all the same.
- Systems that know it: MVS 3.8j, MTS.
- Manual: GA22-7000-10, pp. 13-6, 13-27, D-3.

### `io-extended-logout`

**I/O extended logout**, absent.

After an error a channel stores a long description of its state.

- Without it: STORE CHANNEL ID says that there is none.
- Systems that know it: MVS 3.8j, VM/370, MTS.
- Manual: GA22-7000-10, pp. 13-80, 13-81, D-4.

### `limited-channel-logout`

**Limited channel logout**, absent.

After an error a channel stores a short description of it, in four bytes
at location 176.

- Without it: no channel of Ferrite reports such an error.
- Systems that know it: MVS 3.8j, VM/370, MTS.
- Manual: GA22-7000-10, pp. 13-80 to 13-82, D-4.

### `service-signal`

**Service signal**, absent.

SERVICE CALL asks the service processor of a large machine, and an
interruption brings the answer.

- Without it: the instruction is an operation exception.
- Systems that know it: MTS.
- Manual: GA22-7000-10, pp. 4-10, 6-4, 6-10, 6-13, D-4.

### `start-io-fast-queuing`

**Start-I/O-fast queuing**, absent.

A START I/O FAST RELEASE to a control unit that is busy waits in the
channel.

- Without it: the instruction does not wait, as `fast-release` is absent
  too.
- Manual: GA22-7000-10, pp. 1-2, 13-28, 13-61, D-4.

### `suspend-and-resume`

**Suspend and resume**, absent.

A channel program can stop at a CCW and go on later, with RESUME I/O.

- Instructions: RIO.
- Without it: channel programs are not suspended.
- Manual: GA22-7000-10, Appendix D; p. 6-21.

### `vector`

**Vector**, absent.

The vector registers and their instructions.

- Without it: their instructions are operation exceptions.
- Manual: GA22-7000-10, p. D-5; SA22-7125.

## Assists

An assist does in the machine what an operating system otherwise does
with many instructions of its own. The system must know the assist to
use it, and runs without it too, only slower.

### `mvs-assists`

**Assists for MVS**, optional.

Twelve instructions that do in one step what MVS does often: get and
free its two most used locks, fix a page, enter an SVC routine, and
write the system trace. With them comes the assist that lets a guest of
VM issue them without an interruption into CP.

- Used by: made for MVS/SP.
- Manual: GA22-7079-1, pp. iii, 3; GA22-7072-0, pp. 5, 12; GA22-7074-0,
  p. 1.

### `mvs-assists-3033x`

**Assists for MVS, 3033 extension**, optional.

The extension of the 3033: ADD FRR, which adds a recovery routine to
MVS's list, and the forms of FIX PAGE and SVC ASSIST for programs that
use two address spaces.

- Requires: `mvs-assists`, `dual-address-space`.
- Limits: the page-fault assist, which belongs to it, is not done. MVS
  then resolves every page fault itself.
- Used by: made for MVS/SP.
- Manual: GA22-7079-1, pp. iii, 1, 2, 8, 9.

### `vm-assist`

**Virtual-machine assist**, optional.

Does privileged instructions and SVCs of a guest without an interruption
into CP, and fills in CP's shadow tables for the virtual storage of a
guest.

- Used by: VM/370.
- Manual: GA22-7074-0, pp. 1, 4-28.

### `vm-timer-assist`

**Virtual-interval-timer assist**, optional.

Keeps the interval timer of a guest up to date.

- Requires: `vm-assist`.
- Used by: VM/370, with `cp-assist`.
- Manual: GA22-7074-0, p. 1; SY20-0886-1, pp. 1-37, 1-420, 1-421.

### `shadow-table-bypass-assist`

**Shadow-table-bypass assist**, optional.

For a guest in real storage (V=R) that uses its own page tables
directly, without shadow tables: does the instructions for them without
CP.

- Requires: `vm-assist`.
- Used by: VM/370 Community Edition, after `SET STBYPASS VR`.
- Manual: GA22-7074-0, pp. 1, 4-6, 31-41.

### `cp-assist`

**CP assist**, optional.

Instructions that do often used functions of CP itself: get and free
storage, dispatch a guest, translate and lock a page, translate channel
programs. Together with `expanded-vm-assist` it is what IBM called
ECPS:VM/370.

- Requires: `vm-timer-assist`.
- Limits: it is for the CP of VM/370 only. It does not fit the CPs of the
  VM/SP line (VM/SP, VM/ESA 370), whose control blocks differ: there it
  can damage storage, that of a guest too. They take `cp-assist-vmsp` in
  its place. Nothing in the machine tells the CPs apart, so Ferrite cannot
  refuse the wrong one; FE0107I says at each start which one it is for. It
  takes page frames below 16 MiB only. VM/370 uses no others.
- Used by: VM/370 Release 6, as in VM/370 Community Edition.
- Manual: GA22-7074-0, p. 1; SY20-0886-1, pp. 1-36 to 1-38, 1-415 to
  1-419.

### `expanded-vm-assist`

**Expanded virtual-machine assist**, optional.

Does more of the privileged instructions of a guest than `vm-assist`, in
whole or in part.

- Requires: `vm-assist`, `cp-assist`.
- Limits: as `cp-assist`, for the CP of VM/370 only. There is none for the
  CPs of the VM/SP line.
- Used by: VM/370 Release 6, as in VM/370 Community Edition.
- Manual: GA22-7074-0, p. 1; SY20-0886-1, pp. 1-419, 1-420.

### `cp-assist-vmsp`

**CP assist for the VM/SP line**, optional.

The instructions of `cp-assist` as the CPs of the VM/SP line need them,
whose control blocks differ from those of VM/370.

- Requires: `vm-timer-assist`.
- Not together with: `cp-assist`.
- Limits: three of the instructions (FREE, FRET and ZAPSEGS) do nothing,
  so that CP does the work itself. So does CP in the cases where the CPs
  of the line differ, and for a page frame above 16 MiB in most
  instructions. A CP generated for more than one CPU does not get the
  assist.
- Used by: made for the VM/SP line.
- Manual: GA22-7074-0, p. 1; as `cp-assist`, no manual describes the
  instructions one by one.

## Hercules' additions

These come from Hercules, not from IBM: instructions of its own, or
IBM's instructions in an arrangement of its own, which have `hercules-`
in front of their names.

### `tcpip`

**TCP/IP instruction X'75' (Hercules)**, optional.

Hercules' instruction X'75', with which a program in the system uses the
TCP/IP network of the host. Any program can issue it, not only the
system: install it only where you trust the programs.

- Instructions: TCPIP.
- Limits: IPv4 only. A search for a host's address by its name waits for
  the host. A search for the name by the address looks only in the
  host's own file of hosts.
- Used by: FTP and Web servers for MVS 3.8j, such as those of MVS/CE and
  TK5.
- Manual: none from IBM. The interface is that of Hercules' `tcpip.c`
  and `x75.c`.

### `diag8`

**DIAGNOSE X'008', operator's commands from a program**, optional.

DIAGNOSE X'008', with which a program in the system gives Ferrite the
commands of its operator, as under VM it gives them to CP. Without it,
DIAGNOSE is a specification exception.

- Used by: the shutdown procedures of MVS/CE, TK4- and TK5.
- Manual: SC19-6203-3, pp. 279-284, for the form of the instruction; the
  Hercules User Reference V4.00, 5.27 and Appendix D.

### `hercules-370-extension`

**S/370 instruction extension (Hercules' HERC_370_EXTENSION)**,
optional.

One name for the later instructions that Hercules offers to S/370
programs with one switch. It installs every facility that it includes.

- Includes: `immediate-and-relative`, `n3-instructions`,
  `long-displacement`, `hercules-bsm-bassm`, `hercules-cfc-upt`,
  `hercules-cuse`, `hercules-halfword-immediates`, `extended-immediate`,
  `general-instructions-extension`, `execute-extensions`,
  `distinct-operands`, `load-store-on-condition-1`,
  `interlocked-access-1`, `compare-and-swap-and-store`,
  `compare-and-move-extended`, `string-instruction`, `checksum`,
  `extended-translation-1`, `extended-translation-2`,
  `etf2-enhancement`, `extended-translation-3`, `parsing-enhancement`,
  `square-root`, `basic-floating-point-extensions`, `fps-sign-handling`,
  `hfp-multiply-add-subtract`, `hfp-unnormalized-extensions`,
  `hfp-extensions`, `binary-floating-point`,
  `ieee-exception-simulation`, `floating-point-extension`,
  `message-security-assist`, `msa-dea`, `msa-extension-1`,
  `msa-extension-2`, `msa-extension-3`, `msa-extension-4`,
  `msa-extension-5`, `msa-extension-7`, `compression`.
- Limits: IUCV and MVCRL are missing. Of some of the facilities only a
  part is there: see each.
- Used by: some programs on TK5 and MVS/CE: see each.
- Manual: none from IBM for the whole. Each facility below names its
  own.

### `hercules-ipm-dxr`

**IPM and DXR of 370-XA in S/370 mode (Hercules)**, optional.

INSERT PROGRAM MASK, which reads the condition code and the program
mask, and the division of extended floating point. Hercules has both
without its switch, so `hercules-370-extension` does not include them.

- Instructions: IPM, DXR.
- Used by: IMON/370 on TK5 and MVS/CE.
- Manual: SA22-7085-1, pp. 7-27 and 9-9.

### `hercules-bsm-bassm`

**BSM and BASSM of 370-XA in S/370 mode (Hercules)**, optional.

Branches that can change the addressing mode. An S/370 has one mode
only, of 24 bits, so here they branch and leave it.

- Instructions: BSM, BASSM.
- Used by: RPF, FSH, PDS 8.6 and programs compiled with JCC, all on TK5,
  contain them, but do not come to them under MVS 3.8j.
- Manual: SA22-7085-1, pp. 7-11 and 7-12; p. 4-14.

### `hercules-cfc-upt`

**CFC and UPT of 370-XA in S/370 mode (Hercules)**, optional.

COMPARE AND FORM CODEWORD and UPDATE TREE, two instructions for sort
programs.

- Instructions: UPT, CFC.
- Manual: SA22-7201-08, pp. 7-36 to 7-39 and 7-141 to 7-143;
  SA22-7085-1, pp. 7-15 and 7-49.

### `hercules-cuse`

**CUSE in S/370 mode (Hercules)**, optional.

COMPARE UNTIL SUBSTRING EQUAL looks for a place where two strings are
alike for a given length.

- Instructions: CUSE.
- Manual: SA22-7201-08, pp. 7-51 to 7-54.

### `hercules-halfword-immediates`

**The halfword immediates in S/370 mode (Hercules)**, optional.

Insert, AND, OR and load with 16 bits in the instruction itself, for the
left or the right half of a register.

- Instructions: IILH, IILL, NILH, NILL, OILH, OILL, LLILH, LLILL.
- Manual: SA22-7832-12, pp. 7-34, 7-262, 7-280 and 7-313.

## Optional instructions beyond S/370

These instructions came with later machines. The machine remains an
S/370 with them: its registers have 32 bits and its addresses 24. Each
one does what its manual says, and how much a long operation does in one
step is as on Hercules. The operating systems of the time do not use
them. Install one for a program that needs it, or all of them with
`hercules-370-extension`.

### `immediate-and-relative`

**Immediate-and-relative-instruction facility**, optional.

Branches relative to the instruction, and arithmetic, comparison and
tests with a value in the instruction itself.

- Instructions: TMH, TML, BRC, BRAS, BRCT, LHI, AHI, MHI, CHI, BRXH,
  BRXLE, MS, MSR.
- Not together with: `direct-control`.
- Used by: PDS 8.6 on TK5, and IMON/370 on TK5 and MVS/CE.
- Manual: SA22-7209-02, preface; SA22-7832-12, chapters 5 and 7.

### `n3-instructions`

**Further general instructions (N3)**, optional.

Additions and subtractions with a carry, multiplication and division of
unsigned numbers, loads and stores with the bytes reversed, and branches
with a long relative address.

- Instructions: ALCR, ALC, SLBR, SLB, MLR, ML, DLR, DL, LRVR, LRV, LRVH,
  STRV, STRVH, RLL, EPSW, LARL, BRCL, BRASL, TAM, SAM24, SAM31.
- Limits: the instructions for the addressing mode find and leave the
  one of 24 bits.
- Manual: SA22-7832-12, Figure 7-1 and pp. 4-99, 7-377, 7-399;
  SA22-7201-08, chapter 7.

### `compare-and-move-extended`

**Compare-and-move-extended facility**, optional.

Move and compare long strings, in steps that a program repeats until the
end.

- Instructions: MVCLE, CLCLE.
- Manual: SA22-7209-02, preface; SA22-7832-12, pp. 7-159 to 7-162 and
  7-293 to 7-296.

### `string-instruction`

**String-instruction facility**, optional.

Compare, move and search strings that end with a given character, as
those of C do.

- Instructions: MVST, CLST, SRST.
- Manual: SA22-7209-02, preface; SA22-7832-12, pp. 7-165, 7-301 and
  7-372.

### `checksum`

**Checksum facility**, optional.

Forms the checksum of a string, as TCP/IP uses it.

- Instructions: CKSM.
- Manual: SA22-7209-02, preface; SA22-7832-12, pp. 7-49 and 7-50.

### `extended-translation-1`

**Extended-translation facility 1**, optional.

Translate a long string until a given character comes, and convert
between Unicode and UTF-8.

- Instructions: TRE, CUUTF, CUTFU.
- Manual: SA22-7209-02, preface; SA22-7832-12, pp. 7-415 to 7-417;
  SA22-7201-06, pp. 7-40 to 7-44.

### `extended-translation-2`

**Extended-translation facility 2**, optional.

Translate between characters of one and of two bytes, move and compare
strings of two-byte characters, convert decimal numbers from and to
ASCII and Unicode, and test a decimal number.

- Instructions: TRTT, TRTO, TROT, TROO, MVCLU, CLCLU, PKU, UNPKU, PKA,
  UNPKA, TP.
- Manual: SA22-7201-08, pp. 7-47, 7-90, 7-101 to 7-103, 7-134 to 7-138,
  7-139 to 7-141 and 8-14.

### `etf2-enhancement`

**ETF2-enhancement facility**, optional.

The translations of `extended-translation-2` can leave out the test for
an ending character.

- Requires: `extended-translation-2`.
- Manual: SA22-7832-12, p. 1-11 and pp. 7-418 to 7-422.

### `extended-translation-3`

**Extended-translation facility 3**, optional.

Convert between UTF-8, UTF-16 and UTF-32, search a string of two-byte
characters, and TRANSLATE AND TEST from right to left.

- Instructions: CU14, CU24, CU41, CU42, SRSTU, TRTR.
- Manual: SA22-7832-12, p. 1-13, pp. 7-230 to 7-251, 7-374 and 7-375 and
  7-415.

### `parsing-enhancement`

**Parsing-enhancement facility**, optional.

TRANSLATE AND TEST with larger tables and characters of two bytes, in
both directions.

- Instructions: TRTE, TRTRE.
- Manual: SA22-7832-12, p. 1-25, pp. 7-410 to 7-414.

### `square-root`

**Square-root facility**, optional.

The square root of a hexadecimal floating-point number.

- Instructions: SQDR, SQER.
- Manual: SA22-7201-08, pp. 18-21 and 18-22 and p. 6-24.

### `basic-floating-point-extensions`

**Basic floating-point extensions**, optional.

Sixteen floating-point registers in place of four, once a program sets
bit 13 of control register 0. The later instructions for floating point
build on it.

- Limits: store status and the machine-check logout save the four
  registers of an S/370 only. SIGNAL PROCESSOR's order to store the
  extended status saves all sixteen.
- Manual: SA22-7201-08, pp. 9-2 and 9-3, pp. 6-15, 6-16 and 6-21, pp.
  4-38 to 4-41, pp. 4-47 to 4-49.

### `fps-sign-handling`

**Floating-point-support sign-handling facility**, optional.

Load a floating-point register with the sign changed, set or taken from
another number.

- Instructions: LPDFR, LNDFR, CPSDR, LCDFR.
- Requires: `basic-floating-point-extensions`.
- Manual: SA22-7832-12, pp. 9-30, 9-31 and 9-34.

### `hfp-multiply-add-subtract`

**HFP multiply-add/subtract facility**, optional.

Multiply two hexadecimal floating-point numbers and add or subtract a
third, in one instruction.

- Instructions: MAER, MSER, MADR, MSDR, MAE, MSE, MAD, MSD.
- Requires: `basic-floating-point-extensions`.
- Manual: SA22-7201-08, p. 18-20; SA22-7832-12, pp. 18-19 and 18-20.

### `hfp-unnormalized-extensions`

**HFP-unnormalized-extensions facility**, optional.

The same multiplication, with or without an addition, whose long result
is not normalized.

- Instructions: MAYLR, MYLR, MAYR, MYR, MAYHR, MYHR, MAYL, MYL, MAY, MY,
  MAYH, MYH.
- Requires: `basic-floating-point-extensions`.
- Manual: SA22-7832-12, pp. 18-20 to 18-23.

### `hfp-extensions`

**HFP-extensions facility**, optional.

What completes hexadecimal floating point: more instructions for the
extended format, conversions between the formats and from and to
integers, and the square root of a number in storage.

- Instructions: LPXR, LNXR, LTXR, LCXR, LEXR, FIXR, CXR, LDER, LXDR,
  LXER, SQXR, MEER, FIER, FIDR, CEFR, CDFR, CXFR, CFER, CFDR, CFXR, LDE,
  LXD, LXE, SQE, SQD, MEE.
- Requires: `basic-floating-point-extensions`.
- Manual: SA22-7201-08, chapter 18; SA22-7832-12, pp. 18-10 to 18-24.

### `long-displacement`

**Long-displacement facility**, optional.

Loads, stores and arithmetic with a displacement of 20 bits and a sign,
in place of 12 bits.

- Instructions: LY, STY, AY, SY, ALY, SLY, CY, CLY, NY, OY, XY, MSY,
  LHY, AHY, SHY, CHY, CVBY, CVDY, LB.
- Limits: the instructions above, as on Hercules; the facility's others
  are operation exceptions.
- Manual: SA22-7832-12, pp. 5-11 and 7-9 and Figure 7-1.

### `extended-immediate`

**Extended-immediate facility**, optional.

Operations with a value of 32 bits in the instruction, and loads of a
byte or a halfword with or without the sign.

- Instructions: AFI, ALFI, SLFI, CFI, CLFI, IILF, NILF, OILF, XILF,
  LLILF, LT, LBR, LHR, LLCR, LLHR, LLC, LLH.
- Limits: the instructions above, as on Hercules. Those for registers of
  64 bits and FIND LEFTMOST ONE are operation exceptions.
- Manual: SA22-7832-12, p. 1-12 and chapter 7.

### `general-instructions-extension`

**General-instructions-extension facility**, optional.

Compare and branch, or compare and trap, in one instruction; storage
operands relative to the instruction; operations on storage with a value
in the instruction.

- Instructions: CRB, CLRB, CRJ, CLRJ, CIB, CLIB, CIJ, CLIJ, CRT, CLRT,
  CIT, CLFIT, LRL, LHRL, LLHRL, STRL, STHRL, CRL, CHRL, CLRL, CLHRL,
  PFDRL, PFD, MFY, MHY, MSFI, MVHHI, MVHI, MVGHI, CHHSI, CHSI, CGHSI,
  CLHHSI, CLFHSI, CLGHSI, ASI, AGSI, ALSI, ALGSI.
- Limits: the instructions above, as on Hercules. The facility's others,
  among them those for registers of 64 bits, are operation exceptions.
- Manual: SA22-7832-12, chapter 7.

### `execute-extensions`

**Execute-extensions facility**, optional.

EXECUTE RELATIVE LONG, an EXECUTE whose target is given relative to the
instruction.

- Instructions: EXRL.
- Manual: SA22-7832-12, p. 1-12 and pp. 7-255 and 7-256.

### `distinct-operands`

**Distinct-operands facility**, optional.

Additions, subtractions, logical operations and shifts whose result goes
to a third register, so that both operands stay.

- Instructions: ARK, SRK, ALRK, SLRK, NRK, ORK, XRK, AHIK, ALHSIK, SRAK,
  SLAK, SRLK, SLLK.
- Limits: the instructions above, for registers of 32 bits, as on
  Hercules. The nine for registers of 64 bits are operation exceptions.
- Manual: SA22-7832-12, p. 1-9 and chapter 7.

### `load-store-on-condition-1`

**Load/store-on-condition facility 1**, optional.

A load and a store that are done only if the condition code is one of
those chosen.

- Instructions: LOCR, LOC, STOC.
- Limits: the instructions above, for registers of 32 bits, as on
  Hercules. The three for registers of 64 bits are operation exceptions.
- Manual: SA22-7832-12, p. 1-18, pp. 7-283 and 7-284, pp. 7-392 and
  7-393.

### `interlocked-access-1`

**Interlocked-access facility 1**, optional.

Change a word in storage and load its old value, in one step that no
other CPU can come between.

- Instructions: LAA, LAAL, LAN, LAX, LAO, LPD.
- Limits: the instructions above, for registers of 32 bits, as on
  Hercules. The six for registers of 64 bits are operation exceptions.
- Manual: SA22-7832-12, p. 1-17, pp. 7-267 to 7-269, pp. 7-284 and
  7-285, pp. 5-123 and 5-124.

### `compare-and-swap-and-store`

**Compare-and-swap-and-store facility**, optional.

COMPARE AND SWAP that also stores a value at a second place if the swap
was made.

- Instructions: CSST.
- Limits: function code 0, with operands of 32 bits, only. Function code
  1 is a specification exception.
- Manual: SA22-7832-12, p. 1-8, pp. 7-145 to 7-148.

### `binary-floating-point`

**Binary-floating-point facility**, optional.

Floating point as the IEEE standard defines it, with short, long and
extended numbers.

- Instructions: EFPC, SFPC, LFPC, STFPC, SRNM, LPEBR, LNEBR, LTEBR,
  LCEBR, LPDBR, LNDBR, LTDBR, LCDBR, LPXBR, LNXBR, LTXBR, LCXBR, LDEBR,
  LDEB, LXDBR, LXDB, LXEBR, LXEB, KEBR, KEB, CEBR, CEB, KDBR, KDB, CDBR,
  CDB, KXBR, CXBR, TCEB, TCDB, TCXB, LEDBR, LDXBR, LEXBR, AEBR, AEB,
  SEBR, SEB, DEBR, DEB, ADBR, ADB, SDBR, SDB, DDBR, DDB, AXBR, SXBR,
  DXBR, MEEBR, MEEB, MDBR, MDB, MDEBR, MDEB, MXDBR, MXDB, MXBR, SQEBR,
  SQEB, SQDBR, SQDB, SQXBR, MAEBR, MAEB, MSEBR, MSEB, MADBR, MADB,
  MSDBR, MSDB, FIEBR, FIDBR, FIXBR, DIEBR, DIDBR, CEFBR, CDFBR, CXFBR,
  CFEBR, CFDBR, CFXBR.
- Requires: `basic-floating-point-extensions`.
- Manual: SA22-7201-08, chapter 19.

### `ieee-exception-simulation`

**IEEE-exception-simulation facility**, optional.

Loads the control register of the binary floating point and raises the
exceptions that its new contents ask for.

- Instructions: SFASR, LFAS.
- Requires: `binary-floating-point`.
- Manual: SA22-7832-12, pp. 9-32 and 9-48.

### `floating-point-extension`

**Floating-point extension facility**, optional.

Additions to the binary floating point: one more rounding mode,
conversions from and to unsigned integers, and a choice of the rounding
in single instructions.

- Instructions: SRNMB, CELFBR, CDLFBR, CXLFBR, CLFEBR, CLFDBR, CLFXBR.
- Requires: `binary-floating-point`.
- Limits: the conversions from and to integers of 64 bits are operation
  exceptions, as on Hercules, and there is no decimal floating point.
- Manual: SA22-7832-12, pp. 1-14 and 1-15, 9-9 to 9-17, 9-23, 9-47, 9-52
  and 9-53, 19-8 and 19-9, 19-19 to 19-26, 19-28, 19-32 and 19-35.

### `message-security-assist`

**Message-security assist**, optional.

The instructions to encipher and decipher, to form a message digest and
to form an authentication code. By itself the facility has SHA-1. Each
of the facilities below adds functions to the same instructions, or
further instructions.

- Instructions: KMAC, KM, KMC, KIMD, KLMD.
- Manual: SA22-7201-08, pp. 7-26 to 7-35 and 7-55 to 7-66.

### `msa-dea`

**MSA data-encryption-algorithm (DEA) facility**, optional.

DES with keys of one, two and three parts.

- Requires: `message-security-assist`.
- Manual: SA22-7201-08, pp. 7-29 to 7-35 and 7-63 to 7-66.

### `msa-extension-1`

**Message-security-assist extension 1**, optional.

SHA-256, AES with keys of 128 bits, and a generator of pseudorandom
numbers.

- Requires: `message-security-assist`.
- Manual: SA22-7832-12, chapter 1 and chapter 7.

### `msa-extension-2`

**Message-security-assist extension 2**, optional.

SHA-512, and AES with keys of 192 and 256 bits.

- Requires: `message-security-assist`.
- Manual: SA22-7832-12, chapter 1 and chapter 7.

### `msa-extension-3`

**Message-security-assist extension 3**, optional.

DES and AES with keys that are themselves enciphered, and the
instruction that enciphers a key.

- Instructions: PCKMO.
- Requires: `message-security-assist`.
- Manual: SA22-7832-12, chapter 1, pp. 7-431 to 7-436, chapter 7 and pp.
  10-75 to 10-79.

### `msa-extension-4`

**Message-security-assist extension 4**, optional.

More modes of operation for DES and AES: cipher feedback, output
feedback, counter, XTS and CMAC, and the hash function of GCM.

- Instructions: KMF, KMO, PCC, KMCTR.
- Requires: `msa-extension-3`.
- Manual: SA22-7832-12, chapter 1 and chapter 7.

### `msa-extension-5`

**Message-security-assist extension 5**, optional.

A generator of pseudorandom numbers by SHA-512.

- Instructions: PRNO.
- Requires: `msa-extension-2`.
- Manual: SA22-7832-12, chapter 1 and pp. 7-352 to 7-365.

### `msa-extension-7`

**Message-security-assist extension 7**, optional.

The function for true random numbers.

- Requires: `msa-extension-5`.
- Limits: a host has no such source for a program. The numbers come from
  a generator that starts from the random numbers of the host.
- Manual: SA22-7832-12, chapter 1 and pp. 7-362, 7-363.

### `compression`

**Compression facility**, optional.

COMPRESSION CALL compresses and expands data with a dictionary.

- Instructions: CMPSC.
- Manual: SA22-7208-01, 1.2 and 1.2.1.
