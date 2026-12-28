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

#cmd("model") is a remark. Nothing follows from it, except that the check of a
system compares it with the model that the system was accepted on.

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
On a real machine the installation described its channels, control units and
devices in statements, and a program, IOCP, made a data set of them that the
machine read at its power-on reset: the IOCDS. Ferrite does the same with the
same statements. A disk of MVS/CE looks like this:

#screen("         CNTLUNIT CUNUMBR=011,PATH=01,SHARED=N,UNIT=3880,              X
               UNITADD=((50,4))
         IODEVICE ADDRESS=(150,4),UNIT=3350,CUNUMBR=011")

Read it from the back. There are four 3350 disks, from 150 on. They are on control
unit 011. That is a 3880 on channel path 01, and it answers to four unit addresses
from X'50' on.

The layout is that of a punched card. A statement begins after column 1, a
character in column 72 continues it, and the next line goes on in column 16. A
line with an asterisk in column 1 is a comment.

#tab(caption: [The statements of an IOCP source])[
  #table(columns: (1.2in, 1fr),
    table.header([Statement], [What it defines]),
    [#cmd("ID")], [a title],
    [#cmd("CHPID")], [channel paths, each with its channel number and its type:
      #cmd("BY") for a byte multiplexer, #cmd("BL") for a block multiplexer],
    [#cmd("CNTLUNIT")], [a control unit: its number, its paths, its type and the
      unit addresses that it answers to],
    [#cmd("IODEVICE")], [one or more devices: the first number, how many, the type
      and the control unit],
  )
]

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
device as well. MVS 3.8j and VM/370 have their devices generated in. A
device that you define at another address, or with another type, is there on the
machine, and the system does not see it.]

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

#note[Take care with the opposite. An entry for a device that is not in the
IOCDS is passed over, and no message tells you, since it may belong to another
IOCDS of the CPC. If a new device does not appear, compare its number in both
files first.]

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

== Optional Facilities <ug-own-facilities>

#idx("facility")
#idx("ferrite facilities")
System/370 machines were not all alike. Beyond the base, a model could have
facilities that others lacked, and an installation could order some of them. Ferrite
has such a list, and #cmd("facilities") in #cmd("cpc.toml") chooses from it:

#screen("facilities = [\"tcpip\", \"diag8\"]")

#cmd("ferrite facilities") lists them all, and #cmd("docs/reference/facilities.md")
in Ferrite's repository describes each one. #cmd("standard") in the list means that every CPC has it,
#cmd("optional") that you can add it, and #cmd("absent") that Ferrite does not
have it, so that you cannot add it either. With the directory of a CPC behind it, the command also shows what is
installed there.

The templates have what their systems need. Add something only if a
program asks for it. These are the ones that you may meet:

#deflist(width: 1.9in,
  [#cmd("tcpip")], [Hercules' instruction for TCP/IP. FTP and Web servers for
    MVS 3.8j use it (@ug-connect-tcpip).],
  [#cmd("diag8")], [Lets a program in the system give commands to Ferrite. The
    shutdown procedures of MVS/CE, TK4- and TK5 use it.],
  [#cmd("hercules-370-extension")], [Later instructions that Hercules offers to
    S/370 programs. Some programs on TK5 need them.],
  [#cmd("mvs-assists")], [The assists that later releases of MVS want. The template
    of TK4- has them.],
  [#cmd("vm-assist"), #cmd("cp-assist")], [The assists for VM/370, which make its
    guests faster. The template of VM/370 Community Edition has them.],
)

A facility that requires another one installs that one with it, and a message says
so. A name that is not in the list stops the start, and the message has all
names.

#idx("diag8", "and the host's shell")
#note[#cmd("diag8") can go further, and let programs in the system run commands of
your host, with your rights. This is off, and a system cannot turn it on. Set
#cmd("shell = true") under #cmd("[diag8]") only for a system that you trust.]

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

== A Second CPC beside the First <ug-own-second>

#idx("CPC", "a second one")
#idx("port", "conflict")
Two CPCs run beside each other, each with a #cmd("ferrite run") or a Support
Element of its own. They only must not share a port or a file that both of them
write to.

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
