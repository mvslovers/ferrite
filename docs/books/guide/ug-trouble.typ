#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= When Something Goes Wrong <ug-trouble>

Most problems tell you what they are, in a message. This chapter shows how to read one, what
the common ones mean, and how to look inside a system that says nothing any more.

== Reading a Message <ug-trouble-message>

#idx("message", "format")
#idx("message")
Each message of Ferrite begins with an identifier:

#screen("FE0104W")

#cmd("FE") stands for Ferrite, and the four digits number the message. The letter at the end tells
you how serious it is:

#tab(caption: [The last letter of a message])[
  #table(columns: (0.7in, 1fr),
    table.header([Letter], [Meaning]),
    [#cmd("I")], [Information.],
    [#cmd("W")], [A warning. Something is not as you have configured it, but Ferrite goes on.],
    [#cmd("E")], [An error. A command or an operation has failed.],
    [#cmd("F")], [Ferrite ends.],
  )
]

#cmd("docs/messages.md") explains every one of them. Search it for the identifier.

#cmd("ICP") and a number come from Ferrite's check of your IOCP source. Messages with another
beginning are not from Ferrite. #cmd("IEA"), #cmd("IEF"), #cmd("$HASP") and many more are those of MVS, and
#cmd("DMK") are those of VM. They are explained in the books of these systems.

When several messages come at once, begin with the first error. The others are often its result.

== The Download Fails <ug-trouble-download>

#idx("download", "fails")
#idx("CA certificates")
#idx("invalid peer certificate")
#cmd("--fetch") ends with #cmd("FE0001E") if the publisher's server does not answer, or if the archive is
not the one that Ferrite knows. Nothing is left behind, and you can try again later.

If the message says #cmd("invalid peer certificate"), your host cannot check the certificate of the
server, and Ferrite takes nothing from a server that it cannot check. The certificates of your host may be out
of date, or the server does not send all that is needed for the check. A browser often helps itself in that
case. So fetch the release with it, here TK4-:

+ See what you need. #cmd("ferrite systems") names for each system the page of the release, the archive with
  its SHA-256, and the directory that it is unpacked to.

+ Download the archive from that page with your browser. The message of the failed download names the page
  too.

+ Compare the SHA-256 of the archive with the one that #cmd("ferrite systems") shows:

  #screen("$ sha256sum tk4-_v1.00_current.zip")

  On macOS the command is #cmd("shasum -a 256"), on Windows #cmd("Get-FileHash").

+ Unpack the archive. That of TK4- has no directory of its own, so make one for it:

  #screen("$ mkdir tk4-
$ cd tk4-
$ unzip ../tk4-_v1.00_current.zip
$ cd ..")

  The archives of the other systems bring their directory with them.

+ Give this directory in place of #cmd("--fetch"):

  #screen("$ ferrite cpc new TK4 --from tk4 tk4-")

  It is the directory that the volumes' own directory is in, for TK4- the one with #cmd("dasd"). If you name
  another one, the message says which file is missing there.

Ferrite checks every volume as it does after a download of its own. Once the CPC is made, you may delete the
archive and the directory.

== The CPC Does Not Start <ug-trouble-start>

#idx("CPC", "does not start")
Ferrite then ends at once, with #cmd("FE0001E") and the reason. Your volumes are as they were. These
reasons are the common ones:

*No such CPC.* The name is wrong, or you are not in the directory that you mean. The message says
where Ferrite has looked:

#shot("ug-trouble/no-such")

*The address is in use.* #idx("port", "in use")Another program has the port, most often another CPC:

#shot("ug-trouble/port-busy", ("$ ferrite", "FE0845I"), "…", "FE0001E")

End the other one, or give this CPC ports of its own (@ug-own-second).

*A file is in use by another process.* The CPC is running already, in another window or under a
Support Element. #cmd("ferritectl list") shows those with a Support Element. No two programs may
write to the same disk, so Ferrite locks the files.

*An error in a configuration file.* The message names the file and the key. If the IOCP source has
errors, messages with #cmd("ICP") tell you the lines.

*A disk of another CPC is not there.* That CPC must be running first (@ug-media-shared).

*The load finds no device.* The CPC was powered on, but the load profile names a device that cannot be
loaded from. #cmd("device 15F is not in the IOCDS") says that there is no such device at all; most often
the address is mistyped. #cmd("NotOperational") says that the device is in the IOCDS, but has no disk
image or tape behind it. Look at #cmd("address") in #cmd("profiles/load/default.toml"), and at the
entry of the device in #cmd("emio.toml").

#idx("not attached")
Look at the warnings of a start that succeeds too. #cmd("FE0104W") names each device that has nothing
behind it, and #cmd("FE0103W") each one of a type that Ferrite does not know, perhaps because of a typing
error. #cmd("FE0121W") names an entry of #cmd("emio.toml") whose device is in no IOCDS, most often
because its number is mistyped. If you need the device, you know now why the system does not find it.

== The System Does Not Come Up <ug-trouble-ipl>

#idx("system", "does not come up")
The CPC is on, but the system does not start or stops on its way. The state line tells you which
case it is.

*It waits for an answer.* The line shows #cmd("PROCEED"), and somewhere above there is a
question, such as #cmd("IEA101A") of MVS. Answer it behind a slash. A slash alone is an empty answer.

*It has stopped with a disabled wait.* #idx("disabled wait")#idx("wait state", "code")The system has
found that it cannot go on, and has stopped the CPU. #cmd("FE0210W") shows the PSW. Its last digits
are the _wait state code_, which says why:

#screen("FE0210W CPU 0: disabled wait, PSW 000A000000000CCC")

This one, CCC, is harmless: it is how MVS ends its shutdown. For MVS the manual _System Codes_
explains each code, for VM the manual _System Messages_. A code during the load often means a
volume that is missing or that is not the one that the system expects. Compare the volumes in
#cmd("emio.toml") with what the system needs, and look for #cmd("FE0104W") above.

*MVS stops with the code 007.* #idx("wait state", "007")#idx("console", "not available")It has found no console. If its console is a 3270 display, no client was
connected to it when the load began:

#screen("FE0210W CPU 0: disabled wait, PSW 0002000080000007")

Connect a client to that display, and type #cmd("load") again. If the CPC loads as soon as you run it, the client is
always too late. Start it with #cmd("--no-load") then; @ug-hercules-first-3270 has the steps.

*It just stands still*, with two CPUs. #idx("CPU", "two")MVS 3.8j can miss a signal between its CPUs
while it comes up. That is rare, and an error of its own, which it has on Hercules as well. Give it
a line at the console, for example #cmd("/D T"), and it goes on.

*It worked yesterday.* Then something has changed since, on the volumes or in the configuration. A
copy of the CPC directory helps to find it: start the old one and see (@ug-media-backup).

== A Display Does Not Connect <ug-trouble-connect>

#idx("display", "does not connect")
#idx("localhost")
*The client gets no connection.* #cmd("FE0201I") names the addresses and the port of the displays. If it
names 127.0.0.1 only, and not #cmd("::1") too, some clients do not find #cmd("localhost"). A CPC made
with Ferrite 1.0.0 has #cmd("bind = \"127.0.0.1\"") in the section #cmd("[tn3270]") of #cmd("cpc.toml").
Change it to this, and start the CPC again:

#screen("bind = \"localhost\"")

Or give the client the address #cmd("127.0.0.1:3270").

A client on another host reaches neither address. @ug-connect-security shows what to do.

*The client connects and is sent away:*

#screen("FERRITE: NO FREE DEVICE NAMED VM")

No display has this name, or all that have it are in use. Ask for #cmd("MENU") to see which displays there
are (@ug-connect-tn3270).

== A Program Ends with 0C1 <ug-trouble-0c1>

#idx("0C1 (abend code)")
#idx("operation exception")
The abend code 0C1 of MVS is an operation exception: the CPU does not know the instruction. Most often the program
has a mistake and runs into data. But if the same program works elsewhere, on Hercules for example, look for #cmd("FE0213I") among the messages
or in the log of the run. It says that the instruction exists and that this CPC lacks the facility for it.
@ug-facilities-example shows how to add it.

== The System Stands Still <ug-trouble-hang>

#idx("system", "stands still")
The system was up, and now it does not answer. Look at the state line first:

#tab(caption: [What the state line tells you])[
  #table(columns: (1.75in, 1fr),
    table.header([It shows], [What to do]),
    [#cmd("stopped")], [Somebody has stopped the CPU, or a compare has. Enter #cmd("start").],
    [#cmd("disabled wait")], [The system has ended itself. See @ug-trouble-ipl.],
    [#cmd("operating"), few steps], [It waits. That is normal for a system with nothing to do.],
    [#cmd("operating"), many steps], [It works, or it runs in a loop.],
    [#cmd("PROCEED")], [It waits for an answer from you.],
  )
]

If it waits though it should not, ask it for what. On MVS #cmd("/D R,L") lists the questions that
nobody has answered, and the tapes and disks that MVS wants mounted. A job that waits for a tape
is the most common reason.

If only one display does not answer, close the client and connect again. The keyboard of a display
can be locked, and VM waits for the key Clear when the screen is full (@ug-vm-vm370).

If nothing helps, take a dump before you end the run (@ug-trouble-dump). After that nobody can
find out what it was.

== The Shutdown of MVS/CE Does Not End <ug-trouble-shutdown>

#idx("shutdown", "does not end")
#idx("FE0312E")
JES2 stops only when no job and no started task is left. The shutdown of MVS/CE waits five minutes
for that. Then it gives up, and the system is half down, without TSO and VTAM:

#screen("FE0312E script SCRIPTS/SHUTDOWN.RC, line 57: \"HASP099\" not seen in 300 s; the script ends")

#cmd("/D A,L") shows what still runs besides JES2. End a job with #cmd("/C") and its name, and a server with
#cmd("/P") and its name. JES2 then says #cmd("$HASP099 ALL AVAILABLE FUNCTIONS COMPLETE").

If the five minutes are not over, that is all: the shutdown goes on by itself. After
#cmd("FE0312E") give the last commands yourself, each when the answer to the one before has come:

#tab(caption: [The end of the shutdown by hand])[
  #table(columns: (1.4in, 1fr),
    table.header([Command], [Go on when you see]),
    [#cmd("/$PJES2")], [#cmd("$HASP085 JES2 TERMINATION COMPLETE")],
    [#cmd("/Z EOD")], [#cmd("IEE334I HALT     EOD SUCCESSFUL")],
    [#cmd("/QUIESCE")], [#cmd("FE0210W") with #cmd("disabled wait, PSW 000A000000000CCC")],
    [#cmd("quit")], [the end of the run],
  )
]

Do not start the script a second time. It would wait for #cmd("$HASP099") again, which JES2 does not
repeat.

== After a Crash or a Kill <ug-trouble-crash>

#idx("crash")
#idx("kill")
Something killed Ferrite, or your host lost its power. The disk images were not closed.

If the terminal no longer shows what you type, the window left it so. Enter #cmd("reset").

*If only Ferrite ended*, no write is lost. Start the CPC again. The system starts as after a power
failure on a real machine, and Ferrite closes the images properly when this run ends.

*If the host itself failed*, writes can be lost that the host had not yet put on its disk
and leave an image damaged. Check every volume with its shadow file before you start the CPC
(@ug-media-volumes).

The check tells you which images were not closed. For a volume with a shadow file you see it only with
#cmd("--shadow"), since the base below it was never written:

#shot("ug-trouble/killed")

A warning is no damage, and it is gone once the CPC has run and ended again. If the check reports errors, do not go on with this volume. Restore the
backup, of all volumes of the system.

The system may complain at its load. MVS looks through its catalogs and its spool, and
jobs that were running are gone or run again. VM/370 asks how to start (@ug-vm-vm370).

== Looking Inside <ug-trouble-inside>

#idx("display", "storage and registers")
#idx("display psw")
You can look at the machine as the operator could at its panel. This section shows the commands on
MVS, in short. @ug-run-debug takes you through a whole session, and has the short forms. Stop it first, or what you see
changes while you read. #cmd("stop") stops all CPUs:

#shot("ug-trouble/display", ("==> stop", end))

The registers and the PSW are those of CPU 0. For the other one put #cmd("cpu 1") at the end, as in
#cmd("display psw cpu 1").

#cmd("real") storage is what the CPU addresses without translation, #cmd("virtual") is what a program
sees, and #cmd("absolute") is the storage of the machine. The three differ with two CPUs and in a
system with virtual storage. #cmd("alter") changes storage and registers in the same way. #cmd("start")
lets the system go on.

#idx("address compare")
#idx("compare")
*Stopping at an address.* #cmd("compare") stops the CPU when it comes to an address, or when it reads
or changes the storage there. This example stops MVS each time it handles an SVC. The address is in
the new PSW for SVCs, at real location 60:

#shot("ug-trouble/compare", ("==> stop", "==> compare off"), ("FE0317I every", "FE0301I"))

Each CPU stops when it comes to the address, and #cmd("FE0236I") names it. Here both came there. If only
one does, the other one runs on. #cmd("stop") stops them all.

The kinds are #cmd("instruction"), #cmd("store"), #cmd("fetch"), #cmd("any") for the three of them, and
#cmd("io") for what a channel does. With #cmd("trace") at the end the CPU does not stop. Ferrite then
writes down each match, and #cmd("display trace") shows them. #cmd("compare off") ends all compares.

#idx("rate step")
*One instruction at a time.* Enter #cmd("stop"), then #cmd("rate step"). From now on each #cmd("start")
executes one instruction on every CPU, and #cmd("FE0211I") shows where it is, the instruction, and
the registers that the instruction used or changed. To let the system go on,
enter #cmd("rate process") and then #cmd("start") once more.

== Taking a Dump <ug-trouble-dump>

#idx("dump")
A dump is a copy of the whole storage, with the registers of all CPUs. Give it a name for its files.
The system pauses while they are written, and goes on afterwards:

#shot("ug-trouble/dump", ("==> dump", "FE0308I"))

#shot("ug-trouble/dump", ("$ ls", end))

You get three files in the CPC directory: the storage, the storage keys, and a text file with the
registers. If a #cmd("compare") has written a trace, that is a fourth. With a Support Element #cmd("ferritectl dumps MVSCE") shows those that it has taken.

The dump is that of the machine, not one of MVS. So it also works when MVS does nothing any more.

#note[A dump contains everything that was in storage, passwords too. Think of that before you give it
to somebody.]

== Reporting a Problem <ug-trouble-report>

#idx("reporting a problem")
If something ran on a real machine or on Hercules and does not run on Ferrite, please report it, on the
page where you got Ferrite. What helps most:

- which system it is, and how you started it;
- the first lines that Ferrite printed. They name the version;
- the messages around the problem, and what the console showed;
- #cmd("cpc.toml"), #cmd("emio.toml") and #cmd("iocds/A0.iocp") of your CPC. If you came from Hercules,
  the report of the import as well;
- for a system that stands still: what #cmd("status") shows, and a dump;
- how to make it happen again, if you know.

Look through the files for passwords before you send them. This holds above all for #cmd("logs/run.log") in
the CPC directory, where #cmd("ferrite run") writes its messages, what the console shows and what you type: a password that
you typed at the console, or that the system showed there, is in it, and Ferrite cannot hide it.
The file #cmd("se.token") does not belong in a report.
