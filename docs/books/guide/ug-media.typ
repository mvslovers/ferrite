#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Disks, Tapes and Other Media <ug-media>

Everything that a system on Ferrite reads and writes is a file on your host. This
chapter shows which kinds of file there are, how you make, check and copy them,
and how you save what is in them.

== Disk Images and Their Formats <ug-media-formats>

#idx("disk image")
#idx("CKD")
#idx("CCKD")
A disk image is a file that holds one disk volume. Ferrite reads and writes the
formats that Hercules uses, so you can take images from there as they are:

#tab(caption: [Formats of disk images])[
  #table(columns: (0.9in, 1fr),
    table.header([Format], [What it is]),
    [#cmd("ckd")], [A count-key-data disk, uncompressed. The file is as large as the
      volume, even if the volume is empty.],
    [#cmd("cckd")], [The same, compressed. The file grows with its contents, up to
      4 GiB. This is what Ferrite makes if you ask for nothing else.],
    [#cmd("cckd64")], [Compressed, without the limit of 4 GiB.],
    [#cmd("fba")], [A disk with fixed blocks, such as a 3370, uncompressed.],
    [#cmd("cfba")], [The same, compressed. The default for these disks.],
  )
]

The extension of the file does not matter. Ferrite looks into the file.

You need not think about the format much. A compressed image of an empty 3350 has
less than 4 KB, where the uncompressed one has more than 300 MB. The compressed
formats are also the only ones that can have shadow files.

== Shadow Files: Your System as Released <ug-media-shadow>

#idx("shadow file")
#idx("base image")
A system that Ferrite placed for you never writes to the volumes of its release.
Each volume consists of two files:

- the _base_, in the media library. It is write-protected and stays as it was
  released;
- the _shadow file_, in #cmd("images/MVS1/dasd/") of the CPC. It holds each track
  that the system has written since.

When the system reads a track, Ferrite takes it from the shadow file if it is
there, else from the base. The system knows nothing of it.

This has three advantages. Several CPCs share one base. A backup is small, since
only the changes need saving. And you can go back to the released system by removing
the shadow files, as @ug-first-over shows.

#note[A shadow file is worth nothing without its base, and it fits only the base
it was made with. Never change a base, and never let another program write to
it.]

To see whether a base is still as it was placed, enter
#cmd("ferrite cpc check MVSCE"). It reads each base in full and compares it with
the checksum recorded for it.

== Making, Copying and Checking a Volume <ug-media-volumes>

#idx("ferrite dasd")
Three commands work on images: #cmd("ferrite dasd init"),
#cmd("ferrite dasd copy") and #cmd("ferrite dasd check"). They take the names of
files, not of CPCs, so change to the directory first or write the path.

*A new volume.* #idx("ferrite dasd init")Give the name of the file, the type of the
disk and the volume serial:

#shot("ug-media/init")

The volume has a label and an empty table of contents, so MVS can use it at once
(@ug-own-disk). Without #cmd("--volser") it is called FERRIT. The table of contents
is one track long; for a volume with many data sets make it longer, for example
with #cmd("--vtoc 15"). #cmd("--raw") leaves out both, for a system that formats its
disks itself. The command never overwrites a file.

*Checking.* #idx("ferrite dasd check")This is the first thing to do if a system
reports errors on a disk:

#shot("ug-media/check")

If the volume has a shadow file, check the base together with it. The name behind
#cmd("--shadow") is the one that #cmd("emio.toml") has for the disk, with its
asterisk. Put it in quotation marks, so that your shell leaves the asterisk alone:

#shot("ug-media/check-shadow")

#idx("ferrite dasd check", "--repair")
A host that lost power, or a run that was killed, leaves an image that was never
closed. The check then warns you, but you need not do anything: the next run of the
CPC puts the image in order, and closes it when it ends. Until then the check goes on
warning. #cmd("--repair") does the same without a run, but only for an
image without shadow files, such as a disk that you have added yourself. The volumes
that #cmd("ferrite cpc new") puts on a CPC all have one.

A check of a disk that a running CPC is using is refused. End the run, or deactivate
the CPC, first.

*Copying to another format.* #idx("ferrite dasd copy")This makes an uncompressed
image from a compressed one:

#shot("ug-media/copy")

*A volume and its changes in one file.* #idx("shadow file", "merging")Copy the base
with its shadow file, and the new image has both:

#shot("ug-media/merge")

Do this if you want to give a volume with your changes to somebody else, or use it
outside of the CPC. Base and shadow file stay as they were.

#idx("fsync")
#note[*When is it safe on the host's disk?* What a system has written survives an
end of Ferrite, even if you kill it. If the host itself fails, any write of the run
can be lost, since the host keeps them in its memory for a while, and a compressed
image can be damaged by that. Check each volume before you go on with it
(@ug-trouble-crash). If that matters to you, add #cmd("fsync = 5") to the disk in
#cmd("emio.toml"), for the backend #cmd("ckd") only: a disk with fixed blocks has no
such setting. Ferrite then has the host write
to its disk at most five seconds after a write, and only the tracks written since
then are in danger.]

== Tapes <ug-media-tapes>

#idx("tape")
#idx("AWS tape")
A tape is a file as well: #cmd(".aws") is the usual format, #cmd(".het") the same
with compression. You mount it with #cmd("mount") and take it off with
#cmd("unmount") (@ug-run-media).

#shot("ug-media/tape", ("==> mount", end))

*Reading a tape.* On MVS you need not mount a tape beforehand. Submit the job and
wait for the message #cmd("IEF233A M")\; it names the drive and the volume. Then
mount the tape on that drive, with #cmd("ro") if the job only reads:

#screen("mount 101 backup.aws ro")

The job goes on by itself. MVS chooses the drive, and it need not be the one it had
last time, so look at the number each time. When the job is done, MVS unloads the
tape, and its file is free again.

*A new tape.* #idx("tape", "labeling")MVS wants a label on a tape before it writes
to it. The program IEHINITT writes one:

#screen("//LABEL    JOB (1),'LABEL A TAPE',CLASS=A,MSGCLASS=A,
//             USER=IBMUSER,PASSWORD=SYS1
//S1       EXEC PGM=IEHINITT
//SYSPRINT DD SYSOUT=*
//OUT      DD UNIT=(TAPE,1,DEFER)
//SYSIN    DD *
OUT  INITT SER=TAPE01
/*
//")

#idx("IEC701D")
Submit it with no tape mounted, and wait for this message:

#screen("*00 IEC701D M 100,VOLUME TO BE LABELED TAPE01")

Mount a file that does not exist yet, and Ferrite makes an empty tape. Then answer
the message with its number and an M:

#screen("mount 100 tape01.aws
/R 00,M")

From now on a job that asks for the volume #cmd("TAPE01") gets this file.

#note[One file can be on one drive only. If you mount it on a second one, Ferrite
refuses, and says that the file is in use.]

== Cards, Printers and Punches <ug-media-cards>

#idx("card reader")
*Card readers.* There are three ways to bring a deck into a reader:

- #cmd("mount") at the command line, or #cmd("ferritectl mount") with a Support
  Element. This works with every reader.
- *A TCP port.* #idx("card reader", "TCP port")A reader with the backend
  #cmd("socket-reader") takes each connection to its port as a deck. MVS/CE has two
  of them: port 3505 takes text, and port 3506 takes 80-byte EBCDIC cards. Any program
  that can send a file will do, such as #cmd("nc") on Linux and macOS:

  #screen("nc -N localhost 3505 < hello.jcl")

  Each connection is one deck, and its end is the end of the file.

  With #cmd("-N") the #cmd("nc") of Debian and Ubuntu closes the connection after the last
  card. Other versions do not know it, and on macOS it has another meaning. Leave it out there.
- *A deck that is there from the start.* A reader with the backend
  #cmd("card-reader") has its file in the hopper at the power-on, for example to load
  a program from cards.

The port takes a deck from whoever can reach it, and with it a job. It listens on
your own host only, and there it should stay (@ug-connect-security).

#idx("printer")
*Printers.* What a printer prints is added to a text file. A new page begins with a
form feed character, so a printer or a viewer that knows it shows the pages as they
were. To follow a printer while the system runs, use #cmd("tail -f") on its file.

#idx("card punch")
*Punches.* A punch writes text, or 80-byte EBCDIC cards if it is meant for programs
and object decks. On MVS/CE #cmd("punchcards/pch00d.bin") is of the second kind and
#cmd("pch01d.txt") of the first. JES2 of MVS/CE does not punch at once. It asks for the
card form first, with #cmd("$HASP190")\; answer with #cmd("/$S PUNCH1"). Until you do,
the output waits, and so does the shutdown of the system.

A binary file can go back into a reader as it is:

#screen("mount 00C punchcards/pch00d.bin binary")

== The Shared Media Library <ug-media-library>

#idx("media library")
#idx("library", "of media")
The volumes of the systems that Ferrite fetched lie in
#cmd("~/.local/share/ferrite/media"), in a directory for each system and release:

#screen("media/
   mvsce-4.1.2/
   tk5-update-6/
   vm370ce-V1R1.2/")

All CPCs share them. A second CPC with the same system needs only the space for its
own changes, and nothing is fetched again. An update of a system comes into a
directory of its own, so your existing CPCs stay with the release that they were
made from.

You can fetch a system before you need it, for example while you have a good
connection:

#screen("ferrite systems fetch tk5")

What was fetched is kept in #cmd("~/.local/share/ferrite/downloads"). Once a CPC has
been made from it, the volumes are in the library, and you may delete the download.

#note[Before you delete a system from the library, make sure that no CPC uses it. The
shadow files of a CPC are worth nothing without it.]

#idx("shared/")
With a Support Element the library is one of three places you can mount from.
#cmd("ferritectl") calls it #cmd("shared") (@ug-se-media).

== Putting Parts on Other Disks <ug-media-roots>

#idx("storage roots")
#idx("ferrite.toml")
Everything is in your home directory at first. If it is too small, or if you have a
faster disk, tell Ferrite where to put the parts that grow. Write them into
#cmd("~/.config/ferrite/ferrite.toml"), each with its full path:

#screen("[storage]
bases = \"/srv/ferrite/bases\"
volumes = \"/data/ferrite/volumes\"
output = \"/data/ferrite/output\"")

#tab(caption: [Places for the parts of a CPC])[
  #table(columns: (1in, 1fr),
    table.header([Key], [What goes there]),
    [#cmd("bases")], [the media library],
    [#cmd("volumes")], [the shadow files, in a directory for each CPC and image],
    [#cmd("output")], [the files of printers and punches, in a directory for each CPC],
    [#cmd("dumps")], [the dumps that a Support Element takes],
    [#cmd("downloads")], [what Ferrite fetches],
  )
]

Leave out what is to stay where it is. Ferrite looks at these places when it makes a
CPC or puts a system on one. A CPC that is there already stays as it is, even if you
change the file later.

#note[The CPC directory then no longer holds everything. Save the other places too.
Do not copy such a CPC with #cmd("cp"): the copy's #cmd("emio.toml") would name the
shadow files of the original.]

== Sharing Disks between CPCs <ug-media-shared>

#idx("shared disk")
#idx("device server")
Two real machines could be connected to the same disk. Two CPCs can be too, on one
host or on two. One CPC has the disk and serves it; the other one reaches it over
TCP/IP. The example takes the disk #cmd("USER00") at 154 from @ug-own-disk. CPC MVSCE
has it, and a second CPC with the name TWO is to read it.

#idx("RESERVE")
#note[*Only one of the two systems may write.* Ferrite does what the hardware did: it
lets one system reserve the disk for a while. But the system has to ask for that, and
MVS does so only for a disk that it was generated with as shared. MVS/CE as released
has no such disk. If both write, each gives the same tracks to its own data sets, and
the volume is destroyed. So make and change data sets on MVSCE only. And do not mount the disk with
#cmd("USE=STORAGE") on TWO, nor name it in TWO's #cmd("VATLST00")\: MVS would then put data sets there on
its own.]

+ Let MVSCE serve the disk. Add this to its #cmd("cpc.toml"):

  #screen("[device-server]
port = 3990

[control-unit.\"014\"]
features = [\"two-channel-switch-pair\"]")

  #idx("channel switch")
  The feature is what a 3880 needed on the real machine to be connected to two
  channels, and Ferrite serves only disks that could have been shared. The number
  #cmd("014") is that of the control unit in the IOCP source.

  All disks of the control unit are served, which is why #cmd("USER00") has one of its
  own. A 3990 needs no feature to be connected to several channels, so its disks are
  always served. With MVS/CE that is #cmd("PUB001") at 190. #cmd("FE0111I") names all
  disks that are served when the CPC starts. Look at this message, since whoever
  reaches the port can write to them.

+ Give TWO the same drive in its IOCP source, as in @ug-own-disk, and build it.

+ In the #cmd("emio.toml") of TWO, name the server in place of a file:

  #screen("[device.\"154\"]
backend = \"ckd-remote\"
server = \"127.0.0.1:3990\"")

  If the drive has another number at the server, add #cmd("device") with it. A disk
  with fixed blocks has the backend #cmd("fba-remote").

+ Start MVSCE first, then TWO. #cmd("FE0217I") tells you that TWO has found the disk.
  Without the server TWO does not start.

If MVSCE ends while TWO is running, the disk is not operational for TWO
(#cmd("FE0218W")). It comes back by itself when MVSCE is up again and TWO next uses
it.

The connection has no password. The port listens on your own host only, unless you change #cmd("bind") in
#cmd("[device-server]")\; @ug-connect-security has more. Only another CPC of the same
version of Ferrite can use it, not Hercules.

== Backing Up and Restoring <ug-media-backup>

#idx("backup")
*From the outside.* The simplest backup is a copy of the CPC directory, made while the
CPC is off. Give each backup a name of its own, for example with the date:

#screen("cd ~/.local/share/ferrite/cpcs
cp -a MVSCE ~/MVSCE.2026-12-22")

If there is a directory of this name already, #cmd("cp") says nothing and puts the copy
inside it, and what you would later put back is the old state. If the CPC shares disks
with others, all of them must be off.

A backup is small, since the released volumes are not in it; only a CPC that was made
with #cmd("--standalone") has them inside. To go back, move the CPC out of the way, and
put the whole directory in its place. There must be no #cmd("MVSCE.old") yet, or #cmd("mv") puts the CPC
inside it:

#screen("mv MVSCE MVSCE.old
cp -a ~/MVSCE.2026-12-22 MVSCE")

Start the restored CPC and look at your data before you delete #cmd("MVSCE.old").

Always save and restore all volumes of a system together. The catalog on one of them
describes the data sets on the others, and a mixture of two days fits together
nowhere.

Keep a copy of the library as well if you want to be independent of the places the
systems are fetched from. And remember the parts that you have put on other disks
(@ug-media-roots).

*From the inside.* #idx("backup", "to tape")A system has its own programs for saving
data sets and volumes to tape. They have two advantages: you can save a single data
set, and you can take the tape to another system. The tape is a file, which you can
keep wherever you like.

#idx("backup", "before a change")
*Before you try something*, a copy beside the original is often better than a backup.
@ug-own-copy shows how. You can then break the copy, and the original has never
stopped working.
