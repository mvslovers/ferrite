#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Disks, Tapes and Other Media <ug-media>

Everything that a system on Ferrite reads and writes is a file on your host. This
chapter shows which kinds of file there are, how you make, check and copy them,
how you give a CPC another disk, tape drive, reader, punch or printer, and how you
save what is in the files.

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

== Defining a Device <ug-media-define>

#idx("device", "defining")
The next five sections take one kind of device each: disks, tape drives, card readers,
card punches and printers. Each section shows what you write to get such a device, what
you can choose, and how you work with it while the system runs. This section has what is
the same for all of them.

A Hercules configuration describes a device in one line, with its number, its type and
its file. Ferrite asks two questions instead of one, in two files of the CPC directory:

- *What is connected to the machine?* #cmd("iocds/A0.iocp") says it in the statements
  that a real installation wrote: a #cmd("CNTLUNIT") for the control unit and an
  #cmd("IODEVICE") for the device. @ug-own-iocds explains them.
- *What is behind the device on your host?* #cmd("emio.toml") says it: which file is in
  the drive, or which TCP port brings the cards. The entry names a _backend_, the kind
  of host side, and has the keys that belong to it (@ug-own-emio).

The device number connects the two. Take this punch:

#screen("         CNTLUNIT CUNUMBR=008,PATH=00,SHARED=N,UNIT=3505,              X
               UNITADD=((0B,1))
         IODEVICE ADDRESS=00B,UNIT=3525,CUNUMBR=008")

#screen("[device.\"00B\"]
backend = \"punch-file\"
path = \"punchcards/pch00b.txt\"")

How the numbers in the statements fit together is in @ug-own-iocds-number, and which columns they
take in @ug-own-iocds-layout.

#idx("device number", "that the system knows")
*The system must know the device.* MVS 3.8j and VM/370 were generated with a list of
device numbers, each with a type. A device that you define with another number, or with a
type of another kind, is there, but the system does not use it. (@ug-own-iocds-compare says which
types go together.) So look first which numbers your system has to
spare. MVS lists the devices that it knows and has not got:

#shot("ug-media/free", ("D U,UR", "01F  3211"))

#cmd("UR") stands for readers, punches and printers. Use #cmd("DASD") for disks and
#cmd("TAPE") for tapes. The number at the end is how many devices MVS shows at most. The list
for tapes has the empty drives of your CPC in it too, so look into #cmd("iocds/A0.iocp") for the
numbers that are taken.

With VM/370 ask for one number, as in #cmd("/query 150"). The answer
#cmd("DASD 150 OFFLINE") tells you that CP knows a disk with this number. If CP does not
know the number, it takes it for a userid, and answers that this user is not logged on.

The examples in the next sections use numbers that MVS/CE knows and that are free in a
CPC made with #cmd("--from mvsce"). They were tried there, but the disk with fixed blocks
was tried with VM/370 Community Edition. For another system take its own numbers.

*The steps* are always these:

+ Shut the system down and end the run. Ferrite reads both files only at the power-on.
+ Add the statements at the end of #cmd("iocds/A0.iocp"), and build the IOCDS:
  #cmd("ferrite iocp build .") in the CPC directory.
+ Add the entry to #cmd("emio.toml"). Its order does not matter, but each device may
  have only one entry. Paths begin at the CPC directory. The directory of a disk, a tape or a
  deck must exist. The examples use #cmd("dasd"), #cmd("tapes") and #cmd("decks")\; make those
  that your CPC does not have yet.
+ Start the CPC again. The system finds the device when it is loaded.

#idx("file", "in use by a run")
While the run lasts, Ferrite keeps the files to itself. No other program should touch a
disk or a mounted tape then, and a second CPC cannot open one that the first may write to.
The files of printers and punches are different: you may read them at any time, on Windows
too.

*Other devices.* Displays and consoles are in @ug-connect-tn3270 and
@ug-connect-telnet, the adapters that connect two systems in @ug-connect-ctca and
@ug-connect-ctce, and the line for NJE in @ug-connect-nje. All other lines and adapters are
in the device reference, #cmd("docs/reference/devices.md").

== Disks <ug-media-disks>

#idx("disk", "defining")
#idx("disk", "types and control units")
A disk needs a control unit that can drive it. Give its type as #cmd("UNIT") in the
#cmd("CNTLUNIT"):

#tab(caption: [Disk types and their control units])[
  #table(columns: (0.75in, 1.35in, 1fr),
    table.header([Disk], [Control unit], [Remarks]),
    [2314], [#cmd("2314")], [],
    [3330], [#cmd("3830") or #cmd("3880")], [A 3330 model 11 needs #cmd("MODEL=11") in
      the #cmd("IODEVICE").],
    [3340], [#cmd("3830") or #cmd("3880")], [],
    [3350], [#cmd("3880")], [A real 3350 could be on a 3830 too. That of Ferrite works as on a
      3880.],
    [3375], [#cmd("3880")], [],
    [3380], [#cmd("3880") or #cmd("3990")], [A 3990 takes all models. A 3880 takes the
      first ones. With a feature in #cmd("cpc.toml") it takes the D and E as well, and with
      another one the D, E, J and K, but not the first ones. The device reference has their
      names.],
    [3390], [#cmd("3990")], [],
    [3310, 3370], [#cmd("3880")], [Disks with fixed blocks.],
  )
]

If the two do not fit together, the CPC does not start, and the message says which control
unit the disk needs. For a 2314 and a 3350 Ferrite does not check this, and for a 3380 it takes
every control unit but a 3990 as a 3880. So take care with these.

Ferrite takes the model of a 3380 or 3390 from the size of the image, so you need not name
it. The 3380 models D and J are the exception. They are as large as the first models, so
write #cmd("MODEL=D") or #cmd("MODEL=J") in the #cmd("IODEVICE"). Without it the disk is
a first model.

*Example.* MVS/CE has one 3390, at 190. This adds a second one at 191. First make the
volume, in the CPC directory:

#shot("ug-media/disk-init")

Then the statements for #cmd("iocds/A0.iocp"):

#screen("         CNTLUNIT CUNUMBR=016,PATH=01,SHARED=N,UNIT=3990,              X
               UNITADD=((91,1))
         IODEVICE ADDRESS=191,UNIT=3390,CUNUMBR=016")

And the entry for #cmd("emio.toml"):

#screen("[device.\"191\"]
backend = \"ckd\"
path = \"dasd/data01.3390\"")

After the next load MVS has the disk online. Ask for two devices from 190 on:

#shot("ug-media/disk-online", ("D U,,,190", "191  3390"))

A job can put a data set there with #cmd("UNIT=3390,VOL=SER=DATA01"). On MVS/CE it needs
#cmd("USER=") and #cmd("PASSWORD=") in its #cmd("JOB") statement for that. @ug-own-disk goes
through the same steps for a 3350 in more detail, and shows how MVS uses the volume for
data sets that name none.

#tab(caption: [Keys of a disk in emio.toml])[
  #table(columns: (0.95in, 1.05in, 1fr),
    table.header([Key], [Default], [Meaning]),
    [#cmd("path")], [required], [The image. It must be there.],
    [#cmd("shadow")], [none], [The name of the shadow files, with an asterisk where the
      number goes. Only for a compressed image (@ug-media-shadow).],
    [#cmd("readonly")], [#cmd("false")], [#cmd("true") protects the image. With
      #cmd("shadow") the system can write all the same, and the changes go to the shadow
      file. Without it the whole drive is read-only.],
    [#cmd("fsync")], [#cmd("\"never\"")], [For #cmd("ckd") only. When what was written must be
      on the host's disk: #cmd("\"never\"") leaves it to the host until the end of the
      run, a number is at most so many seconds later, and #cmd("\"always\"") is after each
      write, which is slow.],
  )
]

*During a run* there is nothing to do. A disk is not mounted or changed by a command. To
put another volume into a drive, end the run and change #cmd("path").

*Disks with fixed blocks.* #idx("FBA disk")A 3370 or 3310 has the backend #cmd("fba") in
place of #cmd("ckd"). Otherwise it is defined in the same way:

#screen("ferrite dasd init dasd/fba001.3370 3370 --volser FBA001")

#screen("         CNTLUNIT CUNUMBR=022,PATH=02,SHARED=N,UNIT=3880,              X
               UNITADD=((70,1))
         IODEVICE ADDRESS=270,UNIT=3370,CUNUMBR=022")

#screen("[device.\"270\"]
backend = \"fba\"
path = \"dasd/fba001.3370\"")

Two more keys, #cmd("origin") and #cmd("blocks"), give the drive only a part of an
uncompressed file: the first block of the part and the number of blocks.

Define such a disk only for a system that can use one. MVS 3.8j has no support for fixed
blocks. VM/370 Community Edition can give the drive to a user, but its CMS refuses to
format it.

== Tapes <ug-media-tapes>

#idx("tape")
#idx("AWS tape")
A tape is a file as well: #cmd(".aws") is the usual format, #cmd(".het") the same
with compression.

*Defining a drive.* #idx("tape", "defining a drive")A 3420 is on a control unit 3803, a 3480 on
a control unit 3480. MVS/CE has eight drives already, 100 to 103 and 310 to 313. This adds
two more, at 110 and 111:

#screen("         CNTLUNIT CUNUMBR=017,PATH=01,SHARED=N,UNIT=3803,              X
               UNITADD=((10,2))
         IODEVICE ADDRESS=(110,2),UNIT=3420,CUNUMBR=017")

A drive needs no entry in #cmd("emio.toml"). It is empty then, as a real drive is until
the operator brings a reel. Write an entry only if a tape is to be in the drive from the
power-on:

#screen("[device.\"110\"]
backend = \"tape\"
path = \"tapes/new01.aws\"")

If there is no file of this name, Ferrite makes an empty tape. MVS cannot use it before it has
a label\; _A new tape_ below shows how to write one.

#tab(caption: [Keys of a tape in emio.toml])[
  #table(columns: (0.95in, 1.2in, 1fr),
    table.header([Key], [Default], [Meaning]),
    [#cmd("path")], [required], [The tape image.],
    [#cmd("format")], [by the name], [#cmd("\"het\"") or #cmd("\"aws\"").
      Without the key a name that ends in #cmd(".het") is HET, and every other one AWS.],
    [#cmd("readonly")], [#cmd("false")], [#cmd("true") mounts the tape without its write
      ring. The file must be there then.],
    [#cmd("compress")], [#cmd("true")], [For HET: whether new blocks are compressed. The
      keys #cmd("method"), #cmd("level") and #cmd("chunksize") say how\; the
      configuration reference has them.],
  )
]

#idx("VARY (MVS command)")
#note[MVS has these two drives online after the load only if a tape is in them. It takes 110,
but 111 is empty and stays offline. #cmd("/V 111,ONLINE") changes that until the next load.]

*During a run* you mount a tape with #cmd("mount") and take it off with
#cmd("unmount") (@ug-run-media). This works with every drive, whether it has an entry or not.

#shot("ug-media/tape", ("==> mount", end))

*Reading a tape.* On MVS you need not mount a tape beforehand. Submit the job and
wait for the message #cmd("IEF233A M")\; it names the drive and the volume. Then
mount the tape on that drive, with #cmd("ro") if the job only reads:

#screen("mount 101 backup.aws ro")

The job goes on by itself. If a job does not name the drive, MVS chooses one, and it need not be the one it had
last time, so look at the number each time. When the job is done, MVS unloads the
tape, and its file is free again. Ferrite says so with #cmd("FE0405I"), which names the
drive and the file. To use the tape once more, mount it again. VM/370 unloads a tape too, when
you detach the drive from a user.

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

If the empty tape is in the drive already, for example by an entry in #cmd("emio.toml"), MVS
finds no label on it. It says #cmd("IEF503I INCORRECT VOLUME LABEL OR I/O ERROR") and takes the tape off. Then
#cmd("IEC701D") comes as above, and you mount the same file once more.

*Writing to it.* A job that writes asks for its tape in the same way. Mount the tape without
#cmd("ro") then. Here a job writes to a volume #cmd("NEW01") on the new drive 110, a tape
that was labeled like the one above:

#shot("ug-media/tape-job", ("*IEF233A", "TOTAPE - ENDED"))

#note[One file can be on one drive only. If you mount it on a second one, Ferrite
refuses, and says that the file is in use.]

== Card Readers <ug-media-cards>

#idx("card reader")
#idx("card reader", "defining")
A card reader is the way to bring jobs and data into a system from your host. The
deck is a file, and there are three ways for it to get into the hopper:

- *You mount it*, with #cmd("mount") at the command line, or #cmd("ferritectl mount") with
  a Support Element. This works with every reader, also with one that has no entry in
  #cmd("emio.toml").
- *It comes over a TCP port.* #idx("card reader", "TCP port")The backend is
  #cmd("socket-reader").
- *It lies there from the power-on*, for example to load a program from cards. The backend is
  #cmd("card-reader").

*Example.* This adds a reader at 00A with a deck in its hopper:

#screen("         CNTLUNIT CUNUMBR=007,PATH=00,SHARED=N,UNIT=3505,              X
               UNITADD=((0A,1))
         IODEVICE ADDRESS=00A,UNIT=3505,CUNUMBR=007")

#screen("[device.\"00A\"]
backend = \"card-reader\"
path = \"decks/first.jcl\"")

The deck #cmd("decks/first.jcl") must be there at the power-on, or the CPC does not start:

#screen("//FIRST    JOB (1),'A DECK',CLASS=A,MSGCLASS=A
//S1       EXEC PGM=IEFBR14")

JES2 of MVS/CE reads by itself only from its own two readers, 00C and 01A. For another one
start the reader procedure of MVS, each time that there is a deck in the hopper:

#shot("ug-media/reader", ("S RDR,00A", "RDR      ENDED"))

#idx("card deck", "text or binary")
#tab(caption: [Keys of a card reader in emio.toml])[
  #table(columns: (0.75in, 1.25in, 1.05in, 1fr),
    table.header([Key], [Backend], [Default], [Meaning]),
    [#cmd("path")], [#cmd("card-reader")], [required], [The deck.],
    [#cmd("port")], [#cmd("socket-reader")], [required], [The TCP port.],
    [#cmd("bind")], [#cmd("socket-reader")], [#cmd("\"localhost\"")], [The address of your host to
      listen on.],
    [#cmd("format")], [both], [#cmd("\"text\"")], [#cmd("\"text\"") is an ASCII file with a card
      in each line. #cmd("\"binary\"") is a file of EBCDIC cards, 80 bytes each, without
      line ends.],
    [#cmd("eof")], [both], [#cmd("true")], [Whether End of File is pressed. For #cmd("card-reader")
      it is pressed behind the deck, so that the system sees its end; with
      #cmd("false") the reader waits for more cards. For #cmd("socket-reader") the key says only
      how the empty reader begins: the end of a connection is always the end of the
      file.],
  )
]

In a text deck a line may have 80 characters, and what is behind them is cut off. Keep to
ASCII and to blanks: a tab becomes a question mark, and a letter such as ä becomes two or
more, which move the rest of the card to the right.

*During a run* mount one deck after the other. The word #cmd("binary") behind the name does what
#cmd("format") does in #cmd("emio.toml"), and #cmd("noeof") leaves End of File out, for more
cards to follow:

#screen("mount 00A decks/first.jcl
mount 00C punchcards/pch00d.bin binary")

*Decks over a port.* MVS/CE has two such readers. 00C takes text at port 3505, and 01A takes
80-byte EBCDIC cards at port 3506:

#screen("[device.\"01A\"]
backend = \"socket-reader\"
port = 3506
format = \"binary\"")

Any program that can send a file will do, such as #cmd("nc") on Linux and macOS:

#screen("nc -N localhost 3505 < hello.jcl")

Each connection is one deck, and its end is the end of the file.

With #cmd("-N") the #cmd("nc") of Debian and Ubuntu closes the connection after the last
card. Other versions do not know it, and on macOS it has another meaning. Leave it out there.
A sender that keeps the connection open and sends nothing for five minutes loses its deck, and so
does one whose deck is not complete after ten minutes. #cmd("FE0513W") tells you so. A deck may
have 1,000,000 cards.

The port takes a deck from whoever can reach it, and with it a job. It listens on
your own host only, and there it should stay (@ug-connect-security).

== Card Punches <ug-media-punches>

#idx("card punch")
#idx("card punch", "defining")
A punch is the way out for cards: source, data or object decks that a program writes card by
card. On Ferrite the cards go into a file on your host. You can use this file there, or put it into a
reader again, of the same system or of another one.

*Example.* This adds a punch at 00B that writes text:

#screen("         CNTLUNIT CUNUMBR=008,PATH=00,SHARED=N,UNIT=3505,              X
               UNITADD=((0B,1))
         IODEVICE ADDRESS=00B,UNIT=3525,CUNUMBR=008")

#screen("[device.\"00B\"]
backend = \"punch-file\"
path = \"punchcards/pch00b.txt\"")

#cmd("UNIT=3525") is one of the two punches that Ferrite has, #cmd("UNIT=2540P") the other. The real
3525 was connected through a card reader 3505, so that is its control unit. A 2540 is on a 2821.
Ferrite does not check this.

#tab(caption: [Keys of a card punch in emio.toml])[
  #table(columns: (0.95in, 0.95in, 1fr),
    table.header([Key], [Default], [Meaning]),
    [#cmd("path")], [required], [The file. Ferrite makes it if it is not there, and adds
      to it if it is.],
    [#cmd("format")], [#cmd("\"text\"")], [#cmd("\"text\"") or #cmd("\"binary\"").],
  )
]

#idx("card punch", "text or binary")
*Text or binary?* It depends on what is punched:

- #cmd("format = \"text\"") writes ASCII, one line for each card, without the blanks at the
  end of the card. You can open the file with any editor. Take it for source, JCL and data
  that you can read.
- #cmd("format = \"binary\"") writes each card as it is, 80 bytes of EBCDIC, with no line ends.
  Take it for object decks and everything else that is not only text. In a text file each code
  that has no ASCII character becomes a period, and the deck is spoiled.

Do not mix the two in one file. If you change #cmd("format"), change #cmd("path") too. This is the
entry for the same punch with binary cards:

#screen("[device.\"00B\"]
backend = \"punch-file\"
path = \"punchcards/pch00b.bin\"
format = \"binary\"")

*Cards over TCP.* #idx("card punch", "TCP port")#idx("socket-punch")Instead of a file, a punch can have the other end of a TCP
connection. This punch sends its cards to the card reader of a second CPC, whose port is 3506,
and what the first system punches is a job for the second one:

#screen("[device.\"00B\"]
backend = \"socket-punch\"
connect = \"localhost:3506\"
format = \"binary\"")

#tab(caption: [Keys of a card punch with socket-punch])[
  #table(columns: (0.95in, 0.95in, 1fr),
    table.header([Key], [Default], [Meaning]),
    [#cmd("connect")], [], [The address that takes the cards, #cmd("host:port").],
    [#cmd("port")], [], [Or a port of the punch, to which a program connects to get the cards. Give
      one of the two.],
    [#cmd("bind")], [#cmd("\"localhost\"")], [The address of your host for #cmd("port").],
    [#cmd("format")], [#cmd("\"text\"")], [As for a file. Take #cmd("\"binary\"") for a second CPC,
      with a reader that has the same.],
    [#cmd("pause")], [#cmd("10")], [A deck ends after so many seconds without a card, 1 to 3600.],
  )
]

Each deck has a connection of its own, and the end of the connection is the end of the deck. A
punch does not know where a job ends, so Ferrite waits: when no card has come for ten seconds,
it sends the deck, and #cmd("FE0406I") tells you how many cards it had. Two jobs that are punched
one right after the other are one deck. JES2 reads two jobs from it. The reader of VM/370 looks for
a user on the first card only and gives that user everything, so punch files for it one by one.

Any program that can listen will do in place of a second CPC. With #cmd("format = \"text\""),
#cmd("nc -l 3506 > deck.txt") on Linux takes one deck.

If nobody takes the cards, the punch is not ready, the system asks for the operator, and
#cmd("FE0505E") tells you why. No card is lost by that: start the other end, and the system goes on.
What could not be sent when you end the run is in a file in the directory of the CPC. Its name begins
with #cmd("00B-not-sent"), and #cmd("FE0505E") names it. With #cmd("port"), whoever can reach the port
gets the cards. Leave it on your own host (@ug-connect-security).

Do not forget the entry in #cmd("emio.toml"). Without it the punch works, but its cards are
thrown away. #cmd("FE0104W") tells you so when the CPC starts.

*During a run* a punch needs no command. This job punches two cards, which are a job
themselves:

#screen("//PUNCH    JOB (1),'USE THE PUNCH',CLASS=A,MSGCLASS=A
//S1       EXEC PGM=IEBGENER
//SYSPRINT DD SYSOUT=*
//SYSIN    DD DUMMY
//SYSUT2   DD UNIT=00B,DCB=(RECFM=F,LRECL=80,BLKSIZE=80)
//SYSUT1   DD DATA,DLM='@@'
//AGAIN    JOB (1),'FROM THE PUNCH',CLASS=A,MSGCLASS=A
//S1       EXEC PGM=IEFBR14
@@")

The cards are in the file as soon as they are punched:

#shot("ug-media/punch-file")

#idx("card punch", "output into a reader")
*Back into a reader.* The file is a deck like any other. The format has to be the same on both
sides: mount a text file as it is, and a binary one with the word #cmd("binary"):

#shot("ug-media/punch-again", ("pch00b.txt", "AGAIN    ENDED"))

The file grows from job to job, and the reader would read all of it. To start with an empty
one, end the run and delete the file, or rename it if you want to keep it.

#idx("$HASP190")
#idx("SYSOUT=B")
*Punching through JES2.* Most jobs do not name a punch but write to #cmd("SYSOUT=B"), and JES2
punches the cards when the job is done. In MVS/CE its punch is 00D, and
#cmd("punchcards/pch00d.bin") is a binary file. (The CPC has a second punch, 01D, which writes text to
#cmd("pch01d.txt"). JES2 does not use it, only a job that says #cmd("UNIT=01D").) JES2 of MVS/CE
does not punch at once. It asks for the card form first, with #cmd("$HASP190"). This job punches
two cards again:

#screen("//SYSOUTB  JOB (1),'USE THE PUNCH',CLASS=A,MSGCLASS=A
//S1       EXEC PGM=IEBGENER
//SYSPRINT DD SYSOUT=*
//SYSIN    DD DUMMY
//SYSUT2   DD SYSOUT=B
//SYSUT1   DD DATA,DLM='@@'
//CARDS    JOB (1),'FROM THE PUNCH',CLASS=A,MSGCLASS=A
//S1       EXEC PGM=IEFBR14
@@")

#shot("ug-media/punch-jes2", ("SYSOUTB  ON PUNCH1", "SYSOUTB  IS PURGED"))

Answer with #cmd("/$S PUNCH1"), as here. Until you do, the output waits, and so does the shutdown of the
system.

JES2 punches a separator card and a blank one before the output of each job, and a blank card
after it. So the file here has five cards for a job that punched two. It does no harm if you mount the
file again: JES2 skips it, and tells you so with #cmd("$HASP125"):

#shot("ug-media/punch-binary", ("pch00d.bin", "CARDS    ON READER1"))

If another program is to use the cards, enter #cmd("/$T PUNCH1,S=N") before the job. The file
then has only the cards of the job and a blank card after them.

*Punching from VM/370.* #idx("card punch", "of VM/370")On VM/370 Community Edition the punch is 00D too, and it writes text, to
#cmd("punchcards/punch.txt"). CP does not use it until the operator starts it:

#screen("/
/start 00d")

A user of CMS sends a file there with these two commands. The real punch takes class P:

#screen("spool punch to system class p
punch profile exec a")

In #cmd("punch.txt") there are some separator cards first, then a card that begins with #cmd("USERID"), then
one that begins with #cmd(":READ") and names the file for CMS, and then the file itself. The reader of CP wants a #cmd("USERID") or #cmd("ID") card first, which says whose deck
it is. So make a copy of the file, take the separator cards away with an editor of your host, and mount
the copy on 00C. The reader has to be started once as well, with #cmd("/start 00c"). The deck
then goes to the reader of the user on the card.

== Printers <ug-media-printers>

#idx("printer")
#idx("printer", "defining")
What a printer prints is added to a text file. A new page begins with a form feed character, so
a printer or a viewer that knows it shows the pages as they were.

There are three line printers to choose from. A 1403 is on a control unit 2821, a 3211 needs a
control unit 3811, and a 3203 is its own control unit, so that both have #cmd("UNIT=3203").

*Example.* This adds a 1403 at 01E:

#screen("         CNTLUNIT CUNUMBR=009,PATH=00,SHARED=N,UNIT=2821,              X
               UNITADD=((1E,1))
         IODEVICE ADDRESS=01E,UNIT=1403,CUNUMBR=009")

#screen("[device.\"01E\"]
backend = \"print-file\"
path = \"printers/prt01e.txt\"")

#cmd("path") is the only key. Ferrite makes the file if it is not there. If it is, Ferrite adds to it; it does
not begin a new one at each start, as Hercules does. A printer always writes text, and it
has no TCP port. Without an entry in #cmd("emio.toml") what it prints is lost too, and
#cmd("FE0104W") tells you so.

#idx("1403 printer", "character set feature")
#idx("UCS feature")
A job that writes to a 1403 itself, not through JES2, needs one more setting. MVS then uses the
universal character set feature of the printer. On the real machine this was a piece of hardware
that you ordered, so it is set in #cmd("cpc.toml"), with the machine:

#screen("[device.\"01E\"]
ucs = true")

#idx("IEC103I")Without it MVS cannot open the printer. The job gets #cmd("IEC103I") and ends with the code 12.

*During a run* a printer needs no command. This job prints two pages. #cmd("UCS=AN") names
the character set, that of the print train AN:

#screen("//PRINT    JOB (1),'USE THE PRINTER',CLASS=A,MSGCLASS=A
//S1       EXEC PGM=IEBGENER
//SYSPRINT DD SYSOUT=*
//SYSIN    DD DUMMY
//SYSUT2   DD UNIT=01E,UCS=AN,DCB=(RECFM=FA,LRECL=80,BLKSIZE=80)
//SYSUT1   DD *
1THE FIRST PAGE
 ITS SECOND LINE
1THE SECOND PAGE
/*")

#idx("IEC120A")
The first job after a load has to wait for you. MVS wants the operator to put the print train into the
printer. Answer with the name of the train:

#shot("ug-media/print", ("*00 IEC120A", "PRINT - ENDED"))

The pages are in the file then:

#shot("ug-media/print-file")

#cmd("cat -v") shows the form feeds as #cmd("^L"). To follow a printer while the system runs, use
#cmd("tail -f") on its file, or #cmd("Get-Content -Wait") in PowerShell on Windows.

Jobs with #cmd("SYSOUT=A") need nothing of all this. JES2 prints them on its own printers, 00E and
00F, to #cmd("printers/prt00e.txt") and #cmd("prt00f.txt").

#idx("Notepad")
#idx("file", "that looks empty")
On Windows, Notepad shows a print file as it was when you opened it. It does not load what is
printed later while Ferrite runs, so the window of a file that was empty when you opened it stays
empty. Close Notepad and open the file again. #cmd("dir") can show a size of 0 for a file that
has text in it, until a program opens the file or Ferrite ends.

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
devices = [\"154\"]

[control-unit.\"014\"]
features = [\"two-channel-switch-pair\"]")

  #idx("channel switch")
  The feature is what a 3880 needed on the real machine to be connected to two
  channels, and Ferrite serves only disks that could have been shared. The number
  #cmd("014") is that of the control unit in the IOCP source.

  #cmd("devices") names the disks to serve, here #cmd("USER00") alone. Do not leave it
  out: without it all disks are served that could have been shared. These are all disks of a
  control unit with the feature, and all disks on a 3990, which needs no feature to be
  connected to several channels. With MVS/CE #cmd("PUB001") at 190 is such a disk.
  #cmd("FE0111I") names the disks that are served when the CPC starts. Look at this
  message, since whoever reaches the port can write to them. #cmd("FE0122W") names a disk
  of your list that is not served, and why.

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
