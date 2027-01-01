#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Building Your Own CPC <ug-own>

#idx("CPC", "building your own")
A CPC that came with a system is complete, and you can run it for years
without opening one of its files. This chapter is for the day when you want
another disk, a second machine, or a machine of your own design. It takes the
files of a CPC one after the other, and then changes a machine step by step.

The examples assume the CPC #cmd("MVSCE") of @ug-first. The full list of keys is
in the configuration reference, #cmd("docs/reference/configuration.md").

== The CPC Directory <ug-own-directory>

#idx("CPC directory", "contents")
A CPC is a directory with text files. You edit them with any editor, while the
CPC is off:

#tab(caption: [The files of a CPC])[
  #table(columns: (1.9in, 1fr),
    table.header([File], [What it describes]),
    [#cmd("cpc.toml")], [the machine: storage, CPUs, facilities, and the ports of
      its own servers],
    [#cmd("iocds/A0.iocp")], [the I/O configuration: channels, control units and
      devices],
    [#cmd("emio.toml")], [the host side of the devices: which file is in which
      drive, which port belongs to which reader],
    [#cmd("profiles/load/")], [the load profiles: from which device to load],
    [#cmd("profiles/reset/")], [the reset profiles, if you want any],
    [#cmd("images/")], [the system that was put on the CPC, with the changes made
      to its volumes],
  )
]

Decks, printouts and scripts have their own directories beside these. Ferrite
itself writes #cmd("run/"), #cmd("logs/") and #cmd("dumps/")\; there is nothing
to edit in them.

A path in one of these files begins at the CPC directory, unless it is a full
path. Write it with #cmd("/") on every host, on Windows too.

The three files at the top answer three different questions, and most changes
touch two of them. A new disk, for instance, is a device in
#cmd("iocds/A0.iocp") and an image file in #cmd("emio.toml"). The machine in
#cmd("cpc.toml") stays as it is.

== Starting from a Template <ug-own-template>

#idx("hardware template")
#idx("ferrite templates")
Nobody has to write these files from nothing. Ferrite brings hardware
templates: machines without a system.

#shot("ug-own/templates")

Each has the devices that the system in its name has in its release. Make a CPC
of one:

#shot("ug-own/new-template", max: 285)

#idx("--free-ports")
#cmd("--free-ports") lets Ferrite choose ports that no other CPC of yours uses.
Without it, the new CPC has the ports of the template, and cannot run at the
same time as another one made from it (@ug-own-second).

This CPC has no disks and no load profile yet. You can power it on and look at
it with #cmd("ferrite run TEST --no-load")\; without that option #cmd("ferrite run")
tells you that there is nothing to load.

#idx("image")
#idx("ferrite image")
Now put a system on it. An _image_ is a system on a CPC. Ask first whether the
two fit together:

#shot("ug-own/image-check")

The check compares what the system was generated for with what the machine has.
It says what is wrong and in which file, down to the statement that is missing.
An error refuses the system. A warning does not; you get one, for example, if
the CPC has two CPUs and the system was accepted with one.

Then put it there:

#shot("ug-own/image-new", ("$ ferrite", "64 of"), ("384 of", "FE0826I"), "FE0827I", "FE0834I")

This places the volumes, adds their entries to #cmd("emio.toml"), and writes the
load profile. The file as it was is kept as #cmd("emio.toml.1"). From here on
#cmd("ferrite run TEST") loads the system. The result is the same CPC that
#cmd("ferrite cpc new TEST --from tk5") makes in one step.

#idx("ferrite image remove")
To take the system off again:

#shot("ug-own/image-remove", ("$ ferrite", "page00"), ("work04", end))

If the system has run, this deletes everything that it wrote to its volumes, so
Ferrite lists the files and asks. If it has never run there is nothing to lose,
and nothing is asked. The released volumes stay in the library, and your own disks
where they are. (An image made with #cmd("--standalone") takes its released volumes
with it; Ferrite asks then too.) The load profile and the scripts of the system stay too, so that
a later #cmd("ferrite run TEST") tries to load, and fails, unless you put a system
on the CPC again.

== A Machine for a System That You Install <ug-own-hardware>

#idx("ferrite cpc new", "with the hardware as options")
#idx("installing a system")
#idx("starter tape")
Perhaps you do not want a system that is ready to run. You have its tapes, and
want to install it yourself, as it was done when the machine was new. Then you
need a machine with the devices that you choose, with empty disks, and with the
first tape in its drive. Name the devices to #cmd("ferrite cpc new"):

#shot("ug-own/new-hardware")

There is one option for each kind of device, and you can give each as often as you
need it. Its value begins with the device number. #cmd("0C0,8") is eight displays,
from 0C0 on. Behind a #cmd("=") is the type. Only a disk must have one, as for the
others there is a customary one: a 3278-2 for a display, a 3420 for a tape, and a
1403 for a printer. Behind a colon is what is in the device: the volume serial of a
new disk, or the file of a tape.

#cmd("--model"), #cmd("--storage") and #cmd("--cpus") describe the processor. Without
them it has 16 MiB and one CPU. The table of all options is in the command
reference, #cmd("docs/reference/commands.md").

Ferrite works out the channels and the control units, and writes the files that
the next sections explain. The tape from your command line can only be read, so
the original is safe. Start the CPC with #cmd("ferrite run SYSGEN"), and type
#cmd("load"). The program on the tape now speaks on the console, and from here on
the installation guide of your system leads you. When it asks for another tape,
put that one into a drive:

#screen("mount 181 second.aws ro")

When the system is on a disk, write the device number of that disk into
#cmd("profiles/load/default.toml"), and the next #cmd("load") takes it
(@ug-own-profiles).

If the system has a 3270 display as its console, leave #cmd("--console") out,
connect a client to the first display before you type #cmd("load"), or let the load wait
for the client with #cmd("--load-at-power-on"). The first display is that of the first
#cmd("--display") on the command line, also if another one has a lower number.

What the options do not know you add in the files afterwards: a facility in
#cmd("cpc.toml") (@ug-own-facilities), a second path to a disk in the IOCP source
(@ug-own-paths).

== The Machine: cpc.toml <ug-own-machine>

#idx("cpc.toml")
The first lines of #cmd("cpc.toml") are the ones that you are most likely to
change:

#deflist(width: 1.1in,
  [#cmd("name")], [The name of the CPC, as the messages show it.],
  [#cmd("storage")], [Main storage in MiB, from 1 to 64. MVS 3.8j uses 16 and no
    more.],
  [#cmd("cpus")], [The number of CPUs (@ug-own-mp).],
  [#cmd("cpu_id")], [What a program reads as the identity of the CPU: 16
    hexadecimal digits, with the serial number in digits 3 to 8 and the model
    in 9 to 12.],
  [#cmd("facilities")], [What the machine has beyond the standard
    (@ug-own-facilities).],
)

#cmd("model") is mostly a remark. The check of a system compares it with the model that the system was accepted
on, and with some models one facility cannot be removed (@ug-facilities-remove). Nothing else follows from it.

After them come tables, each with its name in brackets. #cmd("[tn3270]") has the
port for the displays, and #cmd("[se]") the address of the Support Element. A
#cmd("[control-unit.\"040\"]") or a #cmd("[device.\"602\"]") says something about
one piece of hardware that the IOCP source has no word for, such as the model of
a 3274.

A key that Ferrite does not know, or a value that cannot be, stops the start
with #cmd("FE0001E") and the reason. You cannot damage anything this way.

== The I/O Configuration: IOCP Source and IOCDS <ug-own-iocds>

#idx("IOCP")
#idx("IOCDS")
An operating system does not talk to a disk. It starts an operation at a _device number_, such as
150, and the machine has to know what is there: which channel leads to it, which control unit
answers, and what kind of device is behind that. The _I/O configuration_ is this knowledge. If you
come from Hercules, you have written it as one line for each device, and the emulator worked out the
rest. On a real machine the installation described channels, control units and devices in statements,
and a program, IOCP, made a data set of them that the machine read at its power-on reset: the IOCDS.
Ferrite does the same with the same statements.

You need not have seen one before. There are four kinds of statements, and a disk of MVS/CE needs two
of them:

#screen("         CNTLUNIT CUNUMBR=011,PATH=01,SHARED=N,UNIT=3880,              X
               UNITADD=((50,4))
         IODEVICE ADDRESS=(150,4),UNIT=3350,CUNUMBR=011")

Read it from the back. There are four 3350 disks, from 150 on. They are on control
unit 011. That is a 3880 on channel path 01, and it answers to four unit addresses
from X'50' on.

=== How a Device Gets Its Number <ug-own-iocds-number>

#idx("device number", "how it is made up")
#idx("unit address")
#idx("channel path")
A device number has three hexadecimal digits, and they are the way to the device. The first is the
number of the _channel_. The other two are the _unit address_, by which the control unit knows the
device. Device 152 is the unit 52 on channel 1:

#screen("CHPID 01, channel 1  ----  control unit 011, a 3880  --+--  unit 50 = device 150
                           on path 01                  +--  unit 51 = device 151
                           answers to 50 to 53         +--  unit 52 = device 152
                                                       +--  unit 53 = device 153")

So the statements must agree with each other. For a device 152 you need a channel path
whose channel number is 1, a control unit on this path, and the unit address 52 among those of the control
unit. If the path, the control unit or the unit address is missing, the build refuses the source
(@ug-own-iocds-build). If the path is there but belongs to another channel, the build only warns you
(#cmd("ICP054I")), and the device gets the number that its way gives it: a device 152 on channel 2 answers at 252,
and a system that looks for it at 152 does not find it.

The numbers of the channel path (01) and of the control unit (011) are not part of the device number. By them the
statements refer to each other. Give a channel path the number of its channel, as the samples in this book do. For
the channels 0 to 7 this works, except that a byte multiplexer cannot be on the paths 04 to 07. The number of a control
unit is your choice.

=== The Four Statements <ug-own-iocds-statements>

#tab(caption: [The statements of an IOCP source])[
  #table(columns: (1.2in, 1fr),
    table.header([Statement], [What it defines]),
    [#cmd("ID")], [a title, for the reports],
    [#cmd("CHPID")], [channel paths: the cables that leave the processor],
    [#cmd("CNTLUNIT")], [one control unit, and the paths it is on],
    [#cmd("IODEVICE")], [one device, or several of the same type in a row],
  )
]

#idx("CHPID statement")
*CHPID* has two operands:

#deflist(width: 1.4in,
  [#cmd("PATH=")], [One group for each path: the number of the path, the number of the channel, and
    the channel set, which is 0. #cmd("PATH=((01,1,0),(02,2,0))") defines the paths 01 and 02 as the channels 1
    and 2. As on the real machine, the path numbers are 00 to 07, 10 to 17, 20 to 27, 40 to 47, 50 to 57 and 60 to 67.],
  [#cmd("TYPE=")], [#cmd("BY") for a byte multiplexer, the channel for slow devices such as
    readers, printers and consoles; #cmd("BL") for a block multiplexer, the channel for disks and tapes. A byte multiplexer
    can be on the paths 00 to 03, 10 to 13, 40 to 43 and 50 to 53.],
)

Channel 0 is the byte multiplexer by custom. The channel numbers must have no gap. If your system has disks on
channel 6, define the channels 1 to 5 too, even if nothing is on them.

#idx("CNTLUNIT statement")
*CNTLUNIT* describes one control unit:

#deflist(width: 1.4in,
  [#cmd("CUNUMBR=")], [Its number, three hexadecimal digits of your choice. No other control unit
    may have the same.],
  [#cmd("PATH=")], [The channel path that it is on, or several of them in parentheses (@ug-own-paths).],
  [#cmd("UNIT=")], [Its type, such as 3880 for a disk control unit, 3274 for displays, 3803 for tapes, 3505 for
    card readers and punches, and 2821 for the 1403 printer.],
  [#cmd("UNITADD=")], [The unit addresses it answers to: the first one, and how many.
    #cmd("UNITADD=((50,4))") is 50 to 53. It may have more addresses than devices, and several groups:
    #cmd("UNITADD=((50,4),(60,8))").],
  [#cmd("SHARED=")], [Always code #cmd("N"), so that the devices of the control unit can work side by side. On the
    real machine only one of them could work at a time with #cmd("Y").],
)

#idx("IODEVICE statement")
*IODEVICE* describes the devices:

#deflist(width: 1.4in,
  [#cmd("ADDRESS=")], [The device number, or the first one and how many: #cmd("ADDRESS=150"),
    #cmd("ADDRESS=(150,4)"). The count is decimal, the number is hexadecimal: #cmd("(400,32)") is 400 to 41F.],
  [#cmd("UNIT=")], [The type of the device, as it was called: 3350, 3420, 3278.],
  [#cmd("MODEL=")], [The model, where a type has several. For a display it is the size of the
    screen that the system expects; a client with a larger or smaller one keeps its own size. Leave it out for most disks; the
    image file decides then (@ug-media-disks has the few that need it).],
  [#cmd("CUNUMBR=")], [The control unit that the device is on, by its number.],
)

The types that Ferrite has, each with the control unit it needs, are in the device reference,
#cmd("docs/reference/devices.md"). For disks @ug-media-disks has a table.

=== Writing the Statements <ug-own-iocds-layout>

#idx("IOCP", "columns")
The layout is that of a punched card, and it matters:

- A statement begins after column 1. The samples begin in column 10.
- If it does not fit in columns 1 to 71, end the line after a comma and put an #cmd("X") in
  column 72. The next line goes on exactly in column 16.
- A line with an asterisk in column 1 is a comment.

#note[Anything in column 72 continues a line, also in a comment. A comment that is too long swallows the
statement behind it, and the message then speaks of a control unit that is not defined. Keep
comments short, and use an editor that shows you the column.]

=== A Whole Machine as an Example <ug-own-iocds-example>

This is a complete source: a small machine for VM/370 Community Edition, with a console, a card reader, a punch,
a printer, eight displays, two tape drives and eleven disks.

#shot("ug-own/small-iocp")

Each block has the same form, a control unit and what is on it. Look at three of them:

- *The reader, the punch and the printer* are three devices of three types on one control unit, a 2821. So there
  are three #cmd("IODEVICE") statements with the same #cmd("CUNUMBR"). The control unit answers
  to 0C, 0D and 0E. On the real machine the 3505 had a control unit of its own, with the 3525 on it. Ferrite does not
  check this, and one control unit is shorter.
- *The displays* are eight of one type, and one #cmd("IODEVICE") is enough for them. The unit addresses C0 to C7 on
  channel 0 make them 0C0 to 0C7.
- *The disks* are in two groups, 6A0 to 6A8 and 6B0 to 6B1, but on one control unit. Its
  18 unit addresses go from A0 to B1. That those between are not used does no harm.

Put this into #cmd("iocds/A0.iocp") of a CPC that was made with #cmd("--from vm370ce"), and VM/370 runs
on it. The other tapes and disks of the release are then no longer part of the machine, and CP takes them for
devices that are switched off.

=== The Same Devices in Hercules and in VM <ug-own-iocds-compare>

#idx("Hercules", "configuration and IOCP")
#idx("DMKRIO")
You may know these devices from another side. Here are a reader, displays, tapes and disks of the
example as lines of a Hercules configuration:

#screen("000C    3505    io/card.txt ascii eof trunc
00C0.8  3270
0480.2  3420    *
06A0    3350    disks/gccbrx.cckd
06A1    3350    disks/vm50-1.cckd")

And here is how VM/370 knows them. Its control program has a module DMKRIO with its own list of
the real devices, made of three macros. These lines are from VM/370 Community Edition:

#screen("         RDEVICE  ADDRESS=00C,DEVTYPE=2540R
         RDEVICE  ADDRESS=(0C0,16),DEVTYPE=3278,MODEL=DYNAMIC
         RDEVICE  ADDRESS=(480,16),DEVTYPE=3420,MODEL=8
         RDEVICE  ADDRESS=(6A0,32),DEVTYPE=3350
         RCTLUNIT ADDRESS=008,CUTYPE=2821
         RCTLUNIT ADDRESS=0C0,CUTYPE=3272,FEATURE=32-DEVICE
         RCTLUNIT ADDRESS=480,CUTYPE=3420,FEATURE=16-DEVICE
         RCTLUNIT ADDRESS=6A0,CUTYPE=3830,FEATURE=32-DEVICE
         RCHANNEL ADDRESS=0,CHTYPE=MULTIPLEXOR
         RCHANNEL ADDRESS=4,CHTYPE=BLKMPXR
         RCHANNEL ADDRESS=6,CHTYPE=BLKMPXR")

#tab(caption: [Where each part is said])[
  #table(columns: (1.2in, 1.45in, 1.75in, 1fr),
    table.header([Part], [Hercules], [Ferrite], [VM/370]),
    [Device number], [first word of the line], [#cmd("IODEVICE ADDRESS=")], [#cmd("RDEVICE ADDRESS=")],
    [Device type], [second word], [#cmd("IODEVICE UNIT=")], [#cmd("RDEVICE DEVTYPE=")],
    [Control unit], [worked out, or #cmd("cu=")], [#cmd("CNTLUNIT")], [#cmd("RCTLUNIT")],
    [Channel], [worked out], [#cmd("CHPID")], [#cmd("RCHANNEL")],
    [File or port], [the rest of the line], [#cmd("emio.toml") (@ug-own-emio)], [no concern of the system],
  )
]

The Hercules lines and the IOCP source do the same job: they describe the machine. DMKRIO does
another one: it is what the _system_ believes about the machine. MVS has the same belief from its
own generation, where the statements are called #cmd("IODEVICE") too. No program compares the two for you
when the system runs, so this is what has to match:

- *The device number.* A disk that the system expects at 6A1 must be at 6A1.
- *The type.* A 3350 for the system must be a 3350 on the machine. Near relatives are
  accepted where they take the same commands: CP calls the card reader at 00C a 2540R, and works with the 3505.

The rest is free. Your control units need not have the numbers or the types that the system has for
them; CP calls the control unit of its disks a 3830, and here it is a 3880. And the system may know more devices than
there are: DMKRIO has 32 disks from 6A0 on, and the machine has eleven.

#note[You do not have to translate a Hercules configuration by hand. #cmd("ferrite import hercules") writes the
IOCP source from it (@ug-hercules). Even if you want to write your own, look at what the import makes
of a configuration that you know.]

=== Building and Checking the IOCDS <ug-own-iocds-build>

#idx("ferrite iocp")
After a change, build the IOCDS:

#shot("ug-own/iocp-build")

If you made a mistake, the message names the line and says what is wrong. The
IOCDS stays as it was:

#shot("ug-own/iocp-error")

The command builds #cmd("A0")\; for another source, name it, as in
#cmd("ferrite iocp build . A1").

#note[*Do not leave the build out.* #cmd("ferrite run") finds that the source has
changed and builds the IOCDS itself (#cmd("FE0116I")). A Support Element does not.
It powers the CPC on with the IOCDS as it was built, and your new device is just
not there. #cmd("ferritectl activate") warns you of it with #cmd("FE0813W"). To put
it right, build the IOCDS and give the CPC a new power-on reset. This ends what is
running on it, so shut the system down first:

#screen("ferritectl iocds MVSCE build A0
ferritectl por MVSCE")]

#idx("IOCDS", "report")
The report shows the finished configuration from the channel paths down to each
device. It is the quickest way to see which addresses are taken:

#shot("ug-own/iocp-report", "CHPID SUMMARY", ("CHPID CHANNEL", "02    2"), "I/O DEVICE REPORT", ("DEVICE UNIT", "010    10"), ("150    50", "153    53"), ("180    80", "190    90"))

#note[#idx("device number", "and the system's generation")The system must know the
device as well (@ug-own-iocds-compare). MVS 3.8j and VM/370 have their devices generated in. A
device that you define at another address, or with a type that is not at least a near relative of the
expected one, is there on the machine, and the system cannot use it.]

== The Host Side of the Devices: emio.toml <ug-own-emio>

#idx("emio.toml")
#idx("backend")
The IOCDS says that there is a disk drive at 150. It does not say what is in it.
That is the task of #cmd("emio.toml"), which has one entry for each device:

#screen("[device.\"00C\"]
backend = \"socket-reader\"
port = 3505

[device.\"00E\"]
backend = \"print-file\"
path = \"printers/prt00e.txt\"")

The _backend_ is the kind of host side. The other keys belong to it. These are the
ones that nearly every CPC has, and where this book describes them with their keys and an
example:

#tab(caption: [Common backends])[
  #table(columns: (1.2in, 1fr, 2.1in),
    table.header([Backend], [What the device works with], [Described in]),
    [#cmd("ckd")], [a disk image, for the disks of MVS and VM], [@ug-media-disks],
    [#cmd("fba")], [a disk image, for the disks with fixed blocks, such as a 3370],
      [@ug-media-disks],
    [#cmd("tape")], [a tape image, mounted at the start], [@ug-media-tapes],
    [#cmd("card-reader")], [a deck that lies in the reader at the start], [@ug-media-cards],
    [#cmd("socket-punch")], [a program or a card reader that takes the cards of a punch over TCP],
      [@ug-media-punches],
    [#cmd("socket-reader")], [a TCP port that takes decks], [@ug-media-cards],
    [#cmd("punch-file")], [a file for a card punch, as text or as EBCDIC cards],
      [@ug-media-punches],
    [#cmd("print-file")], [a text file for a printer], [@ug-media-printers],
    [#cmd("tn3270")], [a display for a 3270 client], [@ug-connect-tn3270],
    [#cmd("integrated")], [a typewriter console in the window of
      #cmd("ferrite run"), without other keys], [@ug-run-lines],
  )
]

@ug-connect has those that connect a CPC with another one or with the network.

#idx("device", "without a host side")
Not every device needs an entry. A tape drive without one has no tape mounted,
and a reader has no cards. A disk drive without one is not attached, as if it
were switched off, and Ferrite says so when the CPC starts (#cmd("FE0104W")).
A card punch or a printer without one works, but what it punches or prints is
lost. The same message tells you that.

#idx("device", "number mistyped")
The opposite can happen too: an entry for a device that is not in the IOCDS,
most often because its number is mistyped. Ferrite passes over it and says so
when the CPC starts:

#screen("FE0121W emio.toml: device 01E: in no IOCDS of the CPC: passed over; compare with
the IOCP source")

There is no message if another IOCDS of the CPC has the device, since one
#cmd("emio.toml") serves them all. If a new device does not appear, and nothing
tells you why, see whether you added it to the IOCDS that the CPC uses.

Entries that connect a CPC with another one, and those of telephone lines, are
stricter: if their device is not in the IOCDS that the CPC uses, the CPC does
not start, and #cmd("FE0001E") names the device.

#idx("shadow file")
The disks of a system that Ferrite placed have two more keys:

#screen("[device.\"150\"]
image = \"MVS1\"
backend = \"ckd\"
path = \"../../media/mvsce-4.1.2/DASD/mvsres.3350\"
readonly = true
shadow = \"images/MVS1/dasd/mvsres_*.3350\"")

#cmd("readonly") protects the released volume, and #cmd("shadow") names the file
that takes the changes. #cmd("image") marks the entry as part of the system; it is
what #cmd("ferrite image remove") goes by. Leave #cmd("image") out for a disk of
your own, and it stays when the system goes.

== Reset and Load Profiles <ug-own-profiles>

#idx("load profile")
#idx("profile", "load")
A load profile answers the question which device to load from. The one that
belongs to MVS/CE is one line, #cmd("profiles/load/default.toml"):

#screen("address = \"150\"")

#cmd("default") is the profile that a start uses if you name none. For another way
to load, write another file. A profile #cmd("standalone.toml") with
#cmd("address = \"100\"") loads from the tape drive at 100:

#screen("ferrite run MVSCE --load standalone")

A CPC that is up takes the name at its command line, #cmd("load standalone").
Two more keys are useful in a load profile. #cmd("script") names a script that
answers the first questions of the system (@ug-run-scripts), and
#cmd("clear = true") clears main storage before the load.

#idx("reset profile")
#idx("profile", "reset")
A reset profile stands one step earlier. It says which IOCDS the power-on uses,
and whether a load follows. You need none until you have two I/O
configurations. A second source is, for example, #cmd("iocds/A1.iocp"), and
#cmd("profiles/reset/lab.toml") chooses it and stops before the load:

#screen("iocds = \"A1\"
load = false")

Build it with #cmd("ferrite iocp build . A1"), and start with it by
#cmd("ferrite run MVSCE --reset lab").

== Adding a Disk, Step by Step <ug-own-disk>

#idx("disk", "adding")
#idx("ferrite dasd init")
Your own data are better off on a disk of their own than on the volumes of the
release. This section gives MVS/CE another disk, a 3350 at 154 with the volume
serial #cmd("USER00").

Why 154? MVS sees only devices that it was generated for. Ask it which disk
addresses are still free:

#screen("==> /D U,DASD,OFFLINE")

The answer has 154 to 157 as 3350s, directly behind the four disks of the release
from 150 on. The new disk gets a control unit of its own there. So you can share it
with another CPC later, and the disks of the release stay out of that
(@ug-media-shared).

+ Shut MVS down, and end the run (@ug-first-shutdown). The files below are
  read at power-on.

+ Make the volume. In the CPC directory:

  #screen("mkdir dasd
ferrite dasd init dasd/user00.3350 3350 --volser USER00")

  The new volume has a label and an empty table of contents, so that MVS can use
  it at once. The file is small, and grows as MVS writes to the volume. On the
  one track that the table of contents takes there is room for some 45 data
  sets; with #cmd("--vtoc 15") you get fifteen tracks.

+ Define the device in #cmd("iocds/A0.iocp"). Add these lines at the end of the
  file: a control unit with a number that no other has, for the unit addresses 54
  to 57 on channel 1, and the disk:

  #screen("         CNTLUNIT CUNUMBR=014,PATH=01,SHARED=N,UNIT=3880,              X
               UNITADD=((54,4))
         IODEVICE ADDRESS=154,UNIT=3350,CUNUMBR=014")

  Build the IOCDS, still in the CPC directory:

  #screen("ferrite iocp build .")

+ Put the volume into the drive. Add this to the end of #cmd("emio.toml"):

  #screen("[device.\"154\"]
backend = \"ckd\"
path = \"dasd/user00.3350\"")

+ Start the CPC, load MVS, and look for the volume:

  #shot("ug-own/add-disk", ("FE0502I", end))

#idx("MOUNT (MVS command)")
The disk is online, and ready for data sets that name it, as with
#cmd("VOL=SER=USER00") in JCL. On MVS/CE a job from the card reader needs
#cmd("USER=") and #cmd("PASSWORD=") on its #cmd("JOB") statement to make a data set;
without them the security system refuses it. MVS treats it as a private volume: it puts nothing
there on its own. To let it take data sets that name no volume, give this at the
console:

#screen("==> /M 154,VOL=(SL,USER00),USE=STORAGE")

This holds until the next load of MVS. To make it last, add a line for the volume
to the member #cmd("VATLST00") of #cmd("SYS1.PARMLIB"), after the pattern of the
lines that are there.

#idx("disk", "checking")
Nothing protects this volume but you. It has no shadow file, so MVS writes into
#cmd("dasd/user00.3350") itself, and a backup of your CPC has to include it. Check
it from time to time, while the CPC is off, with #cmd("ferrite dasd check").

== Two Paths to a Disk <ug-own-paths>

#idx("two-channel switch")
#idx("channel path", "alternate")
#idx("alternate path")
In a large installation the disks were too important to hang on one cable. A control unit could get a
_two-channel switch_ and was then connected to two channels. If one channel was busy or
broken, the system reached the same disks over the other. Ferrite has this too. Each disk
then has two addresses: 1A0 over channel 1 is the same drive as 2A0 over channel 2.

The example adds two 3380 disks to a CPC of VM/370 Community Edition. Make one for it:

#screen("ferrite cpc new VMPATH --from vm370ce --fetch")

The machine is one half of the work, the system is
the other: it has to be told that there is a second way.

*The machine.* In #cmd("iocds/A0.iocp") the control unit gets two paths:

#screen("         CNTLUNIT CUNUMBR=0E0,PATH=(01,02),SHARED=N,UNIT=3880,         X
               UNITADD=((A0,16))
         IODEVICE ADDRESS=(1A0,2),UNIT=3380,CUNUMBR=0E0")

IOCP has no word for the switch itself, so it goes into #cmd("cpc.toml"). Without it the 3880 has one connection,
and Ferrite refuses to start with two:

#screen("[control-unit.\"0E0\"]
model = \"3\"
features = [\"two-channel-switch-pair\"]")

The model 3 is the 3880 for 3380 disks. The disks themselves are made and entered in #cmd("emio.toml") as in
@ug-own-disk, once each, as 1A0 and 1A1:

#screen("mkdir dasd
ferrite dasd init dasd/disk00.3380 3380 --volser PATHA
ferrite dasd init dasd/disk01.3380 3380 --volser PATHB")

At the start #cmd("FE0113I") names the second address of each:

#shot("ug-own/two-paths", "$ ferrite", ("FE0113I", "FE0113I device 1A1"), max: 100)

*The system.* CP of VM/370 has an operand for the second channel, #cmd("ALTCH") of the macro
#cmd("RCTLUNIT"). DMKRIO of the Community Edition already has 3380 disks at 1A0. Change their control unit:

#screen("         RCTLUNIT ADDRESS=1A0,CUTYPE=3830,FEATURE=16-DEVICE,ALTCH=(2)")

and make a comment of the #cmd("RCTLUNIT") statement with #cmd("ADDRESS=2A0"), since this address now belongs to
the first one. Then build the nucleus with the changed module, as @ug-vm-nucleus describes. After the next load
CP finds each disk at both addresses:

#shot("ug-own/two-paths", ("query dasd free", "DASD 1A0"))

The list has four entries, but there are only two disks: 1A0 and 2A0 are the same one, and CP knows it. As soon as 1A0 is
attached to a user, both entries are gone from the list, and CP refuses the disk to anybody else under
either address:

#shot("ug-own/two-paths", ("attach 1a0", "DASD 1A0 ATTACH"), ("attach 2a0", "attach 2a0"), "ALREADY", ("query dasd free", "DASD 1A1"))

Always work with the first address. CP itself chooses the path.

*Does it take the other path?* To see that, pull the first cable: write #cmd("PATH=02") and
#cmd("ADDRESS=(2A0,2)") in the IOCP source, #cmd("2A0") and #cmd("2A1") in #cmd("emio.toml"), and start again. The disks
are now on channel 2 only. CP finds nothing at 1A0 and calls this address offline, but the disk can still be
attached by this number, and its user works with it as before:

#shot("ug-own/one-path", ("query dasd free", "DASD 2A0"), ("attach 1a0", "DASD 1A0 ATTACH"), ("query 1a0", "DASD 1A0 OFFLINE"))

=== A Disk on Two Control Units <ug-own-paths-units>

#idx("string switch")
#idx("control unit", "two for one disk")
The control unit can fail too. Disks could therefore also be connected to two control units. Each one
has a path of its own then, and the devices name both:

#screen("         CNTLUNIT CUNUMBR=0E0,PATH=01,SHARED=N,UNIT=3880,              X
               UNITADD=((A0,16))
         CNTLUNIT CUNUMBR=0F0,PATH=02,SHARED=N,UNIT=3880,              X
               UNITADD=((A0,16))
         IODEVICE ADDRESS=(1A0,2),UNIT=3380,CUNUMBR=(0E0,0F0)")

Both must have the same unit addresses, and they must be on different paths. No channel switch is
needed, so #cmd("cpc.toml") stays as it is. #cmd("FE0113I") names the second control unit:

#screen("FE0113I device 1A0: also at 2A0 (control unit 0F0), further channel paths to the drive")

In DMKRIO this is the operand #cmd("ALTCU") of the device. The Community Edition has a control unit
at 2A0 already. So if you start from the DMKRIO of the release, without the change for #cmd("ALTCH") above, this one
statement is all that changes:

#screen("         RDEVICE  ADDRESS=(1A0,16),DEVTYPE=3380,ALTCU=2A0")

MVS has its own operands for this in the #cmd("IODEVICE") statements of its generation: #cmd("OPTCHAN") for the second channel, and
the feature #cmd("ALTCTRL") for the second control unit.

=== What You Gain, and What Not <ug-own-paths-gain>

- *You can generate and try it.* A system with alternate paths finds the machine that it was
  generated for.
- *It is not faster.* On the real machine the second path helped when the first one was busy with another
  disk. In Ferrite a channel is never busy for another device. CP begins with the first path, finds it
  free, and stays there. When two users formatted the two disks of the example at the same time, all of it
  went over channel 1.
- *It does not protect your data.* Both paths lead to the same image file. Protection is a backup
  (@ug-media-backup).
- *The 3880 with a cache is missing.* Ferrite has no 3880 model 13, and refuses to start with
  #cmd("model = \"13\""). A string of 3380 disks that was behind one goes behind a model 3.

The number of paths that each control unit can have, and the features for more than two, are in
#cmd("docs/reference/configuration.md").

== Facilities <ug-own-facilities>

#idx("cpc.toml", "facilities")
System/370 machines were not all alike. Beyond the base, a model could have _facilities_ that others lacked, such
as the assists for VM. #cmd("facilities") in #cmd("cpc.toml") says which ones this machine has beyond the standard:

This is the line of MVS/CE's template:

#screen("facilities = [\"tcpip\", \"diag8\", \"hercules-370-extension\", \"hercules-ipm-dxr\"]")

The templates have what their systems need, so leave this line as it is until a program or a system asks for
more. @ug-facilities shows how you notice that, how to add or remove a facility, and what each one is for.

== Two CPUs <ug-own-mp>

#idx("CPU", "more than one")
#idx("multiprocessing")
Set #cmd("cpus = 2") in #cmd("cpc.toml"), and the machine has a second CPU. The two
work in parallel, so your host should have more than two processors.

Whether the system makes use of it is another question. It has to be generated for
two CPUs. MVS/CE is, and its template has two. TK4-, TK5 and
VM/370 Community Edition were accepted on Ferrite with one, and the check of the
image warns you if you give them more.

For your daily work one CPU is enough, and for MVS/CE it has an advantage: MVS
3.8j on two CPUs can come to a stop now and then while it starts, by a fault of its
own, until you type something at the console. With #cmd("cpus = 1") MVS/CE loads
and works as before.

== A Second Machine beside the First <ug-own-second>

#idx("CPC", "a second one")
#idx("partition")
#idx("LPAR")
A CPC is a whole machine: the processor with its storage, its channels and its devices. A second CPC
is a second machine that stands in the same room. It is not a logical partition (LPAR), where one machine is divided
so that several systems run on it. A CPC of Ferrite cannot be divided: it runs one operating system.

So each CPC has everything for itself:

- its own directory, with its own #cmd("cpc.toml"), IOCP source and #cmd("emio.toml")\;
- its own CPUs and its own storage. Two CPCs with 16 MiB take 32 MiB of your host;
- its own process on your host, a #cmd("ferrite run") in a window of its own or a Support Element of its
  own. If one ends or fails, the other goes on. It notices only if you have connected the two
  (@ug-own-second-connect);
- its own console and its own ports.

What would you want it for? You can try a change on one MVS while the other goes on working, run MVS and VM/370 at
the same time, or connect two systems as two computing centers were connected. (If you want several systems on _one_
machine, that is what VM/370 is for: @ug-vm-guest.)

=== Making It <ug-own-second-make>

#idx("port", "conflict")
The two must not share a port, or a file that both of them write to. Ferrite looks after both when it makes the CPC:

#screen("ferrite cpc new TWO --from mvsce --free-ports")

You need no download this time. The released volumes are in the library, and the new
CPC uses them too; only its changes are its own. With #cmd("FE0839I") Ferrite
lists each port that it moved. For the CPC TWO beside MVSCE these are among them:

#tab(caption: [The ports of a second MVS/CE])[
  #table(columns: (1fr, 1fr, 1fr),
    table.header([Port], [MVSCE], [TWO]),
    [3270 displays], [3270], [3272],
    [Support Element], [9950], [9952],
    [reader 00C], [3505], [3507],
    [reader 01A], [3506], [3508],
  )
]

If two CPCs do have the same port, the second one does not start, and the message
names the port. Two things Ferrite cannot move for you:

- a port that a program in the system opens, such as that of the FTP server of
  MVS/CE, 2121. Start the server in one of the two systems only, or change its
  port there;
- the port that a partner on another host connects to. #cmd("FE0838W") names it,
  so that you can tell the partner.

Then open two windows, and start one in each:

#screen("ferrite run MVSCE
ferrite run TWO")

=== Connecting the Two <ug-own-second-connect>

#idx("CPC", "connecting two")
So far the two know nothing of each other. As with real machines, there are two ways to connect them:

*A disk that both can reach.* One CPC owns the disk and serves it to the other over TCP/IP. In the example MVSCE has
the disk #cmd("USER00") of @ug-own-disk at 154. Three things are needed. MVSCE gets a server and, as on the real machine, a
control unit with a channel switch, in #cmd("cpc.toml"). #cmd("devices") names the disk, so that no other is served:

#screen("[device-server]
port = 3990
devices = [\"154\"]

[control-unit.\"014\"]
features = [\"two-channel-switch-pair\"]")

TWO gets the same #cmd("CNTLUNIT") and #cmd("IODEVICE") statements for 154 as MVSCE. And in its #cmd("emio.toml") the disk
is not a file, but the server:

#screen("[device.\"154\"]
backend = \"ckd-remote\"
server = \"127.0.0.1:3990\"")

*Read @ug-media-shared before you do this.* Only one of the two systems may write to such a disk, or
you lose the volume.

*A cable between the channels.* A channel-to-channel adapter is a device that each of the two machines sees as one of its own. What one
writes, the other reads. Both get the device in their IOCP source, here 500:

#screen("         CNTLUNIT CUNUMBR=050,PATH=05,SHARED=N,UNIT=CTCA,              X
               UNITADD=((00,1))
         IODEVICE ADDRESS=500,UNIT=CTCA,CUNUMBR=050")

In #cmd("emio.toml") MVSCE waits for the other:

#screen("[device.\"500\"]
backend = \"ctca\"
listen = 5000")

and TWO connects to it:

#screen("[device.\"500\"]
backend = \"ctca\"
connect = \"127.0.0.1:5000\"")

@ug-connect-ctca has more, also for two CPCs on two hosts. The adapter is only the cable: a program in each system has to use
it.

Start MVSCE first, since it has the disk: without it TWO does not start. And end MVSCE last. If it ends while TWO is
running, the disk is not operational for TWO until MVSCE is there again (#cmd("FE0218W"), #cmd("FE0217I")). When TWO starts, #cmd("FE0217I") tells that it has found both:

#shot("ug-own/second", "$ ferrite", ("FE0217I", "FE0217I device 154"))

After the load, MVS on TWO has the disk online at 154, as MVS on MVSCE has:

#shot("ug-own/second", "D U,DASD", "154  3350")

== Copying and Moving a CPC <ug-own-copy>

#idx("CPC", "copying")
#idx("CPC", "moving")
#idx("CPC", "backing up")
A CPC is a directory, so you copy it with the tools of your host. End the run,
or deactivate the CPC, first; a copy of a disk that is being written to is worth nothing.

#idx("backup")
*A backup.* Copy the CPC directory. It holds everything that is yours: the
configuration, the changes to the volumes, your own disks. (If you have put parts of
your CPCs on other disks, as @ug-media-roots describes, copy them as well.) The released volumes in
the library are not in it. They do not change, and Ferrite can fetch them again.
@ug-media-backup has the commands.

*A copy beside the original*, to try something out. Copy the directory within
#cmd("~/.local/share/ferrite/cpcs"):

#screen("cp -a MVSCE TRY")

There must be no #cmd("TRY") yet, or #cmd("cp") puts the copy inside it. Then edit two files of the copy. In #cmd("cpc.toml") give it its own
#cmd("name")\; without that its messages go on saying MVSCE. If both are to run at
the same time, change the ports in #cmd("cpc.toml") and #cmd("emio.toml") as well.

#idx("--standalone")
*A CPC for another place or another host.* A CPC normally refers to the library
beside it, so its directory alone does not run elsewhere. Make one that has
everything inside:

#screen("ferrite cpc new SOLO --from mvsce --standalone --dir ~/solo")

It has its own copy of the volumes, for MVS/CE 183 MiB in all. Move this directory
wherever you like, also to a host with another operating system, and start it there
by its path: #cmd("ferrite run ./solo").

#idx("ferrite cpc check")
After a move, let Ferrite compare the released volumes with their checksums:

#shot("ug-own/cpc-check", ("$ ferrite", "device 151"), ("device 253", end))

#idx("token", "of a copied CPC")
#note[If the CPC was ever run with a Support Element, its directory has the token
of that Support Element in it, and so has the copy. Start the copy once with
#cmd("ferrite se TRY --new-token"), and it gets one of its own.]
