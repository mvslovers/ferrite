#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= The Facilities of the CPU <ug-facilities>

#idx("facility")
System/370 was never one machine. IBM built it in many models, and beyond a common base a model could have
instructions and functions that another one lacked. The _Principles of Operation_ calls them _facilities_. Some of them came with the
model, others were ordered, and the systems programmer had to know what the machine in the computing center had.

A CPC of Ferrite has facilities too, and you decide which. This chapter shows how to see them, how to add one, what
happens when one is missing, and what each of them is for.

For the systems that Ferrite knows by name you need none of this: their CPCs have what they need. You come here

- when Ferrite reports an instruction of a facility that is not installed (#cmd("FE0213I")), or a program fails with
  0C1 that works elsewhere;
- when you build a CPC yourself, or change one;
- when you want a machine that is more like a certain model of its time.

== What a CPC Has <ug-facilities-list>

#idx("ferrite facilities")
#idx("facility", "standard, optional, absent")
Give #cmd("ferrite facilities") the directory of a CPC, and it lists every facility and says whether this CPC has it.
The command takes the directory, not the name. These are some of the lines:

#shot("ug-facilities/list", "$ ferrite", "branch-and-save", "vector ", ("mvs-assists  ", "requires: mvs"), "tcpip ")

The first column has the name that you use in #cmd("cpc.toml"). The second one is the same for every CPC:

#deflist(width: 1in,
  [#cmd("standard")], [Every CPC has it, without a word in #cmd("cpc.toml"). Three of these can be removed
    (@ug-facilities-remove).],
  [#cmd("optional")], [A CPC has it only if you ask for it.],
  [#cmd("absent")], [Ferrite does not have it, and you cannot add it. It is in the list so that you know.],
)

The third column is about this CPC. Without a directory the command leaves it out.

== When a Facility Is Missing: An Example <ug-facilities-example>

#idx("FE0213I")
#idx("operation exception")
#idx("0C1 (abend code)")
An instruction of a facility that the machine lacks is an operation exception, as any other invalid operation code is. Under MVS the program ends
with the abend code 0C1. You can try this in ten minutes, with the CPC MVSCE of @ug-first.

This CPC has the facilities of the example already. So take them out first: shut MVS down (@ug-first-shutdown), and in
#cmd("cpc.toml") leave only these two in the list:

#screen("facilities = [\"tcpip\", \"diag8\"]")

The example uses two instructions that are younger than System/370: LOAD HALFWORD IMMEDIATE and ADD HALFWORD
IMMEDIATE, which have a number in the instruction itself. The assembler of MVS 3.8j does not know them, so they are
written as constants. Put this deck into the CPC directory as #cmd("answer.jcl"):

#screen("//ANSWER   JOB (1),'NEW CODE',CLASS=A,MSGCLASS=A
//STEP1    EXEC ASMFCLG,PARM.ASM='OBJ,NODECK'
//ASM.SYSIN DD *
ANSWER   CSECT
         STM   14,12,12(13)
         BALR  12,0
         USING *,12
         LR    11,13               KEEP THE CALLER'S SAVE AREA
         DC    X'A7380028'         LHI  3,40
         DC    X'A73A0002'         AHI  3,2
         CVD   3,WORK
         UNPK  TEXT+18(2),WORK+6(2)
         OI    TEXT+19,X'F0'
TEXT     WTO   'ANSWER IS XX',ROUTCDE=11
         LR    13,11
         LM    14,12,12(13)
         SR    15,15
         BR    14
WORK     DS    D
         END
/*")

It calculates 40 plus 2 and writes the result to the console. Start the CPC, load MVS, and put the deck into the reader:

#shot("ug-facilities/abend", ("==> mount", "FE0401I"), ("IEFACTRT ASM", "S-0C1"), "…")

MVS tells you only that there was an 0C1. #cmd("FE0213I") tells you the rest: the instruction, its address, the facility that it belongs
to, and that you can install this one. You need not look up the operation code.

=== Adding the Facility <ug-facilities-add>

#idx("facility", "adding")
#idx("cpc.toml", "facilities")
Shut MVS down (@ug-first-shutdown), and add the name to the list in #cmd("cpc.toml"):

#screen("facilities = [\"tcpip\", \"diag8\", \"immediate-and-relative\"]")

Leave in what is there already: the shutdown of MVS/CE needs #cmd("diag8"), and its FTP server #cmd("tcpip"). Start the CPC again and give it the same deck:

#shot("ug-facilities/answer", ("==> mount", "FE0401I"), ("IEFACTRT ASM", "IEFACTRT GO"), "…")

This time the program runs to its end. Nothing had to be changed in MVS: these instructions are for programs, and the
system does not take part in them.

At the end put the list back as it was, for the other programs that use later instructions:

#screen("facilities = [\"tcpip\", \"diag8\", \"hercules-370-extension\", \"hercules-ipm-dxr\"]")

A few things to know:

- *Ferrite reads the list when the CPC gets its power.* A new load is not enough. End the run and start it again. Under
  a Support Element, deactivate the CPC and activate it.
- *The IOCDS has nothing to do with it.* You need not build it anew.
- *Add only what you need.* Most facilities make no difference to a system that does not know them, but two kinds do: an assist for CP that
  belongs to another CP (@ug-facilities-assists), and the storage keys for 4K blocks (@ug-facilities-4k).

=== Not Every FE0213I Is a Fault <ug-facilities-probe>

#idx("FE0213I", "without a fault")
Systems and programs often try an instruction to find out whether the machine has it. They expect the operation
exception, and go another way when it comes. VM/370 Community Edition does this at its load, and you see this message each time:

#screen("FE0213I 0B0E at 06ACF8, an operation exception: an instruction of hercules-bsm-bassm (BSM and BASSM of 370-XA in S/370 mode (Hercules)), the optional facility, not installed: `facilities` in cpc.toml installs it")

CP goes on without the instruction, and there is nothing to do. So look at what follows. If the program works, ignore the message. If it ends
with an abend, add the facility.

Ferrite reports each facility only once after a power-on, for the first instruction. If you do not see the message
any more, look for it in the log of the run (@ug-run-log).

== The Rules for the List <ug-facilities-rules>

#idx("facility", "requires another")
#idx("FE0108I")
*One facility can need another one.* Ferrite installs that one too, and says so. With #cmd("expanded-vm-assist") alone in the list
you get four:

#screen("FE0108I facility expanded-vm-assist requires vm-assist: installed with it
FE0108I facility expanded-vm-assist requires cp-assist: installed with it
FE0108I facility cp-assist requires vm-timer-assist: installed with it")

#cmd("ferrite facilities") shows this from both sides: #cmd("requires:") under a facility that needs others, and
#cmd("installed with:") under one that came with another.

*Some do not go together.* #cmd("cp-assist") and #cmd("cp-assist-vmsp") use the same operation codes, so the machine can have only one of
them.

#idx("FE0107I")
*Some are not complete.* #cmd("FE0107I") says at each start what is missing. For most programs this does not matter. For
#cmd("cp-assist") it says which system the facility is for.

#screen("FE0107I facility tcpip: IPv4 only; a host's name is found by its address only in the host's own file of hosts")

*A mistake stops the start*, with #cmd("FE0001E") and the reason, before anything has happened to your volumes:

#tab(caption: [Why a list of facilities is refused])[
  #table(columns: (2.6in, 1fr),
    table.header([The message says], [What to do]),
    [#cmd("is not known")], [The name is mistyped. The message lists all names.],
    [#cmd("is not modelled yet")], [The facility is #cmd("absent"). Take it out.],
    [#cmd("cannot be installed together with")], [Decide for one of the two.],
    [#cmd("requires … which the configuration removes")], [One entry removes what another one needs.],
    [#cmd("[tcpip] bind, but the facility tcpip is not installed")], [You have taken #cmd("tcpip") out of the list. Take the section
      #cmd("[tcpip]") out of #cmd("cpc.toml") too. The same holds for #cmd("[diag8]") with #cmd("shell = true").],
  )
]

== What the Systems Need <ug-facilities-systems>

#idx("facility", "of the known systems")
The CPCs that Ferrite makes for a system have the facilities that its release has on Hercules:

#tab(caption: [The facilities of the known systems])[
  #table(columns: (1.3in, 2.2in, 1fr),
    table.header([System], [Optional facilities], [What for]),
    [MVS/CE], [#cmd("tcpip"), #cmd("diag8"), #cmd("hercules-370-extension"), #cmd("hercules-ipm-dxr")], [The
      FTP and HTTP servers, the shutdown, and programs such as IMON/370, which use later instructions.],
    [TK5], [#cmd("tcpip"), #cmd("diag8"), #cmd("hercules-370-extension"), #cmd("hercules-ipm-dxr")], [The
      servers and the shutdown, and programs such as PDS 8.6 and IMON/370, which use later instructions.],
    [TK4-], [#cmd("diag8"), #cmd("mvs-assists"), #cmd("mvs-assists-3033x"), #cmd("hercules-ipm-dxr")], [The shutdown.
      The others are there because the machine of the release has them.],
    [VM/370 Community Edition], [#cmd("vm-assist"), #cmd("vm-timer-assist"), #cmd("cp-assist"), #cmd("expanded-vm-assist")],
      [They make CP and its guests faster. VM also runs without them.],
  )
]

If you put a system on a CPC of your own, #cmd("ferrite image check") compares the two. A facility that the
functions of the system need and that is missing is an error (#cmd("FE0831E")). One that the release merely has is a
warning (#cmd("FE0832W")).

#idx("Hercules", "facilities of a configuration")
*If you come from Hercules*, #cmd("ferrite import hercules") writes the list for you. This is what it makes of your statements:

#tab(caption: [Statements of Hercules and the facilities])[
  #table(columns: (2.7in, 1fr),
    table.header([Hercules], [Ferrite]),
    [Any S/370 configuration], [#cmd("mvs-assists"), #cmd("mvs-assists-3033x") and #cmd("hercules-ipm-dxr"), which
      Hercules always has for S/370],
    [#cmd("FACILITY ENABLE HERC_370_EXTENSION")], [#cmd("hercules-370-extension")],
    [#cmd("FACILITY ENABLE HERC_TCPIP_EXTENSION")], [#cmd("tcpip")],
    [#cmd("DIAG8CMD ENABLE")], [#cmd("diag8")],
    [#cmd("ECPSVM YES")], [#cmd("vm-assist") and #cmd("vm-timer-assist")],
  )
]

#idx("ECPSVM", "after the import")
With #cmd("ECPSVM YES") the assist for CP is left to you, because the configuration does not say which CP it is for, and the wrong
one can damage storage. The import tells you what to add to the list: #cmd("\"cp-assist\", \"expanded-vm-assist\"") for VM/370, or
#cmd("\"cp-assist-vmsp\"") for a CP of the VM/SP line. Without it CP does this work itself.

If the #cmd("FACILITY") commands are in the file of run commands of your Hercules, give this file to the import with #cmd("--rc").

== The Optional Facilities <ug-facilities-optional>

This section goes through them by what they are for. The instructions of each one, its limits and the manual that describes it
are in #cmd("docs/reference/facilities.md") in Ferrite's repository.

=== Services of the Emulator <ug-facilities-host>

#idx("tcpip", "facility")
#idx("diag8")
No real machine had these two. They come from Hercules, and programs of today use them:

#deflist(width: 1.2in,
  [#cmd("tcpip")], [An instruction with the operation code X'75', with which a program uses the TCP/IP network of your host. FTP and Web servers for MVS
    3.8j are made with it (@ug-connect-tcpip). Every program in the system can use it, not only the servers.],
  [#cmd("diag8")], [DIAGNOSE with the code X'008', with which a program in the supervisor state gives commands to Ferrite, as it
    gives them to CP under VM. The shutdown procedures of MVS/CE, TK4- and TK5 end the run in this way (@ug-run-scripts).],
)

#idx("diag8", "and the host's shell")
#note[#cmd("diag8") can go further, and let programs in the system run commands of
your host, with your rights. This is off, and a system cannot turn it on. Set
#cmd("shell = true") under #cmd("[diag8]") only for a system that you trust.]

=== Assists <ug-facilities-assists>

#idx("assist")
An assist does in one instruction of the machine what the operating system otherwise does with many of its own. The system must know the
assist and use it. VM/370 also runs without its assists, only slower: CP then does the work itself.

*For VM.* @ug-vm-assists shows how to ask CP whether it uses them:

#tab(caption: [The assists for VM])[
  #table(columns: (1.95in, 1fr),
    table.header([Facility], [What it does]),
    [#cmd("vm-assist")], [Does privileged instructions and SVCs of a guest without CP, and fills in the shadow tables for the
      guest's virtual storage.],
    [#cmd("vm-timer-assist")], [Keeps the interval timer of a guest up to date.],
    [#cmd("cp-assist")], [Does functions that CP itself uses often: getting and freeing storage, dispatching a guest,
      translating channel programs. It is for VM/370 only: with a later CP it can damage storage.],
    [#cmd("cp-assist-vmsp")], [The same for the later CPs of the VM/SP line, whose control blocks differ. It takes the place of
      #cmd("cp-assist").],
    [#cmd("expanded-vm-assist")], [Does more of the privileged instructions of a guest. Together with #cmd("cp-assist") it is what IBM called
      ECPS:VM/370.],
    [#cmd("shadow-table-bypass-assist")], [For a guest in real storage (V=R) that uses its own page tables directly. VM/370 Community
      Edition uses it after #cmd("SET STBYPASS VR").],
  )
]

*For MVS.* #idx("assist", "for MVS")These are made for releases of MVS after 3.8j. MVS 3.8j does not need them:

#tab(caption: [The assists for MVS])[
  #table(columns: (1.95in, 1fr),
    table.header([Facility], [What it does]),
    [#cmd("mvs-assists")], [Twelve instructions: get and free the two most used locks, fix a page, enter an SVC routine, and write the system trace.],
    [#cmd("mvs-assists-3033x")], [The extension of the 3033: adds a recovery routine to the list of MVS, and has forms of two of the twelve for programs
      with two address spaces. It needs #cmd("dual-address-space").],
  )
]

=== Later Instructions <ug-facilities-later>

#idx("hercules-370-extension")
#idx("instructions", "later than System/370")
Hercules can give a System/370 many instructions of its successors, and there are programs for MVS 3.8j that use them. Ferrite has these too. The machine stays a System/370 with them: its registers have 32 bits, its addresses 24.

You seldom choose one of them alone. Two names together install what Hercules has:

#screen("facilities = [\"hercules-370-extension\", \"hercules-ipm-dxr\"]")

#cmd("hercules-370-extension") includes all the facilities in the next table but #cmd("hercules-ipm-dxr"), which Hercules has without its switch. At
the start Ferrite writes a line for each one, some fifty in all. Take a single one if you want to know exactly what your program
needs, as in @ug-facilities-example.

#tab(caption: [Facilities with later instructions])[
  #table(columns: (2.2in, 1fr),
    table.header([Facility], [What its instructions do]),
    [#cmd("hercules-ipm-dxr")], [INSERT PROGRAM MASK, and the division of extended floating point. IMON/370 uses them.],
    [#cmd("hercules-bsm-bassm")], [Branches that can change the addressing mode. Here there is only one mode, so they just branch.],
    [#cmd("hercules-cfc-upt")], [COMPARE AND FORM CODEWORD and UPDATE TREE, for sort programs.],
    [#cmd("hercules-cuse")], [COMPARE UNTIL SUBSTRING EQUAL.],
    [#cmd("hercules-halfword-immediates")], [Load, insert, AND and OR with 16 bits in the instruction itself.],
    [#cmd("immediate-and-relative")], [Branches relative to the instruction, and arithmetic and tests with a number in the instruction. PDS 8.6 and IMON/370 use them.],
    [#cmd("n3-instructions")], [Additions with a carry, arithmetic with unsigned numbers, loads with the bytes reversed, and branches over long distances.],
    [#cmd("long-displacement")], [Loads, stores and arithmetic with a displacement of 20 bits.],
    [#cmd("extended-immediate")], [Operations with 32 bits in the instruction itself.],
    [#cmd("general-instructions-extension")], [Compare and branch in one instruction, and operations on storage with a number in the instruction.],
    [#cmd("execute-extensions")], [EXECUTE RELATIVE LONG.],
    [#cmd("distinct-operands")], [Arithmetic, logic and shifts whose result goes to a third register.],
    [#cmd("load-store-on-condition-1")], [A load or a store that depends on the condition code.],
    [#cmd("interlocked-access-1")], [Change a word in storage and get the old one, in a step that no other CPU can come between.],
    [#cmd("compare-and-swap-and-store")], [COMPARE AND SWAP that also stores a value at a second place.],
    [#cmd("compare-and-move-extended")], [Move and compare long strings (MVCLE, CLCLE).],
    [#cmd("string-instruction")], [Move, compare and search strings that end with a certain character, as in C.],
    [#cmd("checksum")], [The checksum of a string, as TCP/IP uses it.],
    [#cmd("compression")], [COMPRESSION CALL, which compresses and expands data with a dictionary.],
    [#cmd("extended-translation-1")], [Translate long strings, and convert between Unicode and UTF-8.],
    [#cmd("extended-translation-2"), #cmd("etf2-enhancement")], [Translate between characters of one and two bytes, and convert decimal numbers from and to ASCII and Unicode. The second one lets the translations leave out a test.],
    [#cmd("extended-translation-3")], [Convert between UTF-8, UTF-16 and UTF-32.],
    [#cmd("parsing-enhancement")], [TRANSLATE AND TEST with larger tables, in both directions.],
    [#cmd("square-root")], [The square root of a hexadecimal floating-point number.],
    [#cmd("basic-floating-point-extensions")], [Sixteen floating-point registers in place of four. The facilities for floating point below need it.],
    [#cmd("fps-sign-handling")], [Load a floating-point register with another sign.],
    [#cmd("hfp-multiply-add-subtract"), #cmd("hfp-unnormalized-extensions")], [Multiply and add in one instruction, with a result that is normalized or not.],
    [#cmd("hfp-extensions")], [What completes hexadecimal floating point: conversions, and more instructions for the extended format.],
    [#cmd("binary-floating-point")], [Floating point as the IEEE standard defines it.],
    [#cmd("ieee-exception-simulation"), #cmd("floating-point-extension")], [Additions to the binary floating point.],
    [#cmd("message-security-assist")], [Encipher, decipher and form a digest. By itself it has only SHA-1. The next ones add to it.],
    [#cmd("msa-dea")], [DES.],
    [#cmd("msa-extension-1"), #cmd("msa-extension-2")], [SHA-256, SHA-512, AES, and pseudorandom numbers.],
    [#cmd("msa-extension-3"), #cmd("msa-extension-4")], [Keys that are themselves enciphered, and more modes of operation for DES and AES.],
    [#cmd("msa-extension-5"), #cmd("msa-extension-7")], [More generators of random numbers.],
  )
]

=== Storage Keys for 4K Blocks <ug-facilities-4k>

#idx("storage-key-4k-byte-block")
#idx("storage key", "of 2K and 4K")
Each block of 2K has a storage key of its own, as the systems of the time expect. If you add
#cmd("storage-key-4k-byte-block"), the machine has one key for each 4K, as later models had.

#note[Install this only for a system that asks for it. A system can then switch off the older instructions for storage keys,
and one that knows nothing of this cannot work any more. MVS 3.8j as a guest of a CP that does so stops at its load with the wait
state 064 (@ug-vm-traps).]

== Removing a Standard Facility <ug-facilities-remove>

#idx("facility", "removing")
#idx("FE0112I")
A CPC has nearly everything that the last System/370 models had. Older systems do not mind, as they do not use what they do
not know. But a system or program can look at what the machine has and behave differently, and you may want the machine that it had in its time.
Three facilities can be removed. Write the name with a minus sign in front:

#screen("facilities = [\"tcpip\", \"diag8\", \"-dual-address-space\"]")

#cmd("FE0112I") confirms it at the start:

#screen("FE0112I facility dual-address-space removed: the machine is without it")

#deflist(width: 2.1in,
  [#cmd("-dual-address-space")], [Without the instructions for two address spaces, such as PROGRAM CALL and MOVE TO PRIMARY. They were an option of the
    3033 and the 3031, and older models never had them. MVS 3.8j does not need them: MVS/CE runs with this entry as before.],
  [#cmd("-extended-real-addressing")], [Without real storage above 16 MiB. #cmd("storage") can then be 16 at
    most.],
  [#cmd("-31-bit-idaws")], [Channel programs reach storage up to 16 MiB only: the addresses in their lists have 24 bits.],
)

#idx("model (cpc.toml)", "and facilities")
*The model has a say here.* The 3081, 3084, 3090 and 4381 had dual address space as standard, and Ferrite takes the same for the 3083. If #cmd("model") in #cmd("cpc.toml") is one of these, Ferrite does not
remove it:

#screen("FE0001E cpc.toml: facilities: facility \"dual-address-space\" cannot be removed from a 4381, which has it as standard")

The CPC of MVS/CE is a 3033, so there it works. The CPC of VM/370 Community Edition is a 4381. If you want to try it there, make the machine
a 3033 as well: #cmd("model = \"3033\"") at the top of the file, not in the entries of the control units. CP comes up on it as before.
#cmd("ferrite image check") then also warns (#cmd("FE0832W")) that the system was accepted on a 4381.

All the other standard facilities stay. A machine without virtual storage or without the CPU timer cannot be made.

== The Standard Facilities <ug-facilities-standard>

#idx("facility", "standard")
Every CPC has these, unless you remove one of the three that can be removed:

#tab(caption: [The standard facilities])[
  #table(columns: (2.5in, 1fr),
    table.header([Facility], [What it is]),
    [#cmd("base")], [The commercial instruction set with its general, decimal and control instructions.],
    [#cmd("floating-point")], [Hexadecimal floating point with 32 and 64 bits.],
    [#cmd("extended-precision-floating-point")], [The same with 128 bits.],
    [#cmd("translation")], [Virtual storage: dynamic address translation, with the EC mode of the PSW and program-event recording.],
    [#cmd("branch-and-save")], [BRANCH AND SAVE.],
    [#cmd("conditional-swapping")], [COMPARE AND SWAP, with which programs that share storage do without a lock.],
    [#cmd("move-inverse")], [MOVE INVERSE, which reverses the order of the bytes.],
    [#cmd("cpu-timer-and-clock-comparator")], [A timer for the time that a CPU works for a task, and an alarm by the clock.],
    [#cmd("multiprocessing")], [Several CPUs with one storage. #cmd("cpus") in #cmd("cpc.toml") says how many.],
    [#cmd("channel-set-switching")], [Gives the channels of one CPU to another one.],
    [#cmd("psw-key-handling")], [A program reads and changes the storage key in its PSW.],
    [#cmd("extended-facility")], [INVALIDATE PAGE TABLE ENTRY, TEST PROTECTION, the common segment, and the protection of the first 512 bytes. The manual counts the twelve instructions of #cmd("mvs-assists") in it as well.],
    [#cmd("dual-address-space")], [Two address spaces at once, for MVS after 3.8j. It can be removed.],
    [#cmd("segment-protection")], [A whole segment that is read-only.],
    [#cmd("storage-key-instruction-extension")], [Instructions for the storage key of a page of 4K.],
    [#cmd("test-block")], [TEST BLOCK, which finds out whether 4K of storage are usable.],
    [#cmd("extended-real-addressing")], [Real storage from 16 to 64 MiB. It can be removed.],
    [#cmd("channel-indirect-data-addressing")], [A CCW that points to a list of addresses, for pages that are not side by side.],
    [#cmd("31-bit-idaws")], [Longer addresses in this list, for storage above 16 MiB. It can be removed.],
    [#cmd("clear-io"), #cmd("halt-device"), #cmd("recovery-extension")], [CLEAR I/O, HALT DEVICE and CLEAR CHANNEL: end the work of a subchannel, a device or a channel.],
  )
]

== What Ferrite Does Not Have <ug-facilities-absent>

#idx("facility", "absent")
The _Principles of Operation_ names more facilities for a System/370, and Ferrite does not have these. No system in this book needs one of them:

#tab(caption: [The facilities that Ferrite lacks])[
  #table(columns: (2in, 1fr),
    table.header([Facility], [What it would be, and what happens without it]),
    [#cmd("command-retry")], [A control unit lets the channel repeat a command after an error. In Ferrite the disk repeats it itself.],
    [#cmd("direct-control")], [READ DIRECT and WRITE DIRECT, a byte to another machine over lines of its own. They are operation exceptions.],
    [#cmd("external-signals")], [Six lines from outside that interrupt the CPU. The interruptions never come.],
    [#cmd("fast-release")], [START I/O FAST RELEASE does not wait for the device. It works as START I/O.],
    [#cmd("start-io-fast-queuing")], [The same instruction waits in the channel if the control unit is busy. It does not wait.],
    [#cmd("io-extended-logout"), #cmd("limited-channel-logout")], [What a channel stores about its own errors. The channels of Ferrite do not have such errors.],
    [#cmd("service-signal")], [SERVICE CALL, a question to the service processor. It is an operation exception.],
    [#cmd("suspend-and-resume")], [RESUME I/O, for a channel program that has paused. Channel programs do not pause.],
    [#cmd("vector")], [The vector registers and their instructions, which are operation exceptions.],
  )
]
