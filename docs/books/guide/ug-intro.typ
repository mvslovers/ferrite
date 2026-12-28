#import "../bookmaster/bookmaster.typ": *

= Introducing Ferrite <ug-intro>

#idx("Ferrite", "purpose")
Ferrite is an emulator of IBM's System/370 mainframes. It runs in a terminal
on Linux, macOS or Windows, and on it run the operating systems of that time:
MVS, VM/370, OS/360 MVT, DOS/VS and others, unchanged, from their IPL to their
own shutdown.

It is made for retrocomputing, hobby use, teaching and learning. This chapter
explains what Ferrite models, what its parts are called, and what you do as
its operator. If you would rather see a system run first, go to @ug-install
and @ug-first, and come back later.

== What Ferrite Is <ug-intro-what>

#idx("CPC")
A mainframe was more than a processor. In the machine room stood a _central
processor complex_ (CPC): one or more CPUs, main storage and the channels,
and attached to the channels, through control units, the disks, tapes,
printers, card readers and displays. Which device was attached where was
written down in an I/O configuration, and the operator brought the whole
complex up in fixed steps.

Ferrite models this complex, not only the CPU:

- the CPUs, with the instructions of the _System/370 Principles of Operation_
  and, where you ask for them, optional facilities such as the assists for MVS
  and VM;
- main storage with its storage keys, up to 64 MiB;
- the channels, the control units, and the devices behind them, from the 2314
  disk to the 3480 tape subsystem;
- the I/O configuration, written in the language of IBM's own I/O
  Configuration Program (IOCP);
- the operator's controls, and a Support Element through which another program
  can use them.

What the devices store is in files of your host. A disk is an image file, a
printer writes a text file, a card reader takes a text file as its deck. A
3270 display is a session of a TN3270 client.

== The Parts of a CPC <ug-intro-parts>

#idx("CPC", "parts of")
The description of a CPC and what its system writes are in one directory of
your host, the _CPC directory_. The description is made of text files that you
can read and change. A few terms
come up on every page of this book:

#deflist(width: 1.35in,
  [CPC], [One emulated machine. It has a name, such as #cmd("MVSCE"), and you
    use this name in the commands. A host can run several CPCs side by side.],
  [IOCDS], [#idx("IOCDS")The I/O configuration data set. It says which channels,
    control units and devices the CPC has, and the CPC reads it at its
    power-on reset. You write its source in the language of IOCP, and Ferrite
    builds the IOCDS from it.],
  [EMIO map], [#idx("EMIO map")The file #cmd("emio.toml"). The IOCDS says that
    there is a 3350 disk at the device number 150; the EMIO map says which
    file on your host holds its data. A real
    machine needs no such list: the disk stands beside it.],
  [Image], [#idx("image")The operating system that is put on the CPC, with its
    volumes. The word has a second meaning, a file that holds the contents of
    a disk or a tape; this book says _disk image_ or _tape image_ for that.],
  [Reset profile], [#idx("profile")What a power-on reset does: which IOCDS it
    reads, and whether a load follows. Without a profile of your own it reads the
    IOCDS in the slot A0, and the load follows.],
  [Load profile], [What a load does: the device number to load from, and
    whether storage is cleared first.],
  [Shadow file], [#idx("shadow file")A file that takes what is written to a
    disk, so that the disk image under it stays as it was.],
)

@ug-intro-tab-parts shows where each part is. @ug-own explains how to change
them. For the systems that Ferrite knows by name you need not write any of
these files: one command makes the whole directory.

#tab(caption: [The parts of a CPC and their files])[
  #table(columns: (2.1in, 1fr),
    table.header([File in the CPC directory], [What it describes]),
    [#cmd("cpc.toml")], [The machine: its name, model, storage, number of CPUs
      and optional facilities, and the hardware features of control units.],
    [#cmd("iocds/A0.iocp")], [The source of the IOCDS in the slot A0: channels,
      control units and devices.],
    [#cmd("emio.toml")], [The host's side of each device: a disk image, a
      printer's file, a TCP port.],
    [#cmd("profiles/reset/"), #cmd("profiles/load/")], [The profiles, a file
      each. The one named #cmd("default") is used when you name none. There is
      no #cmd("reset/") while the built-in reset profile is enough.],
    [#cmd("images/")], [The system on the CPC: its README and, in
      #cmd("dasd/"), its shadow files.],
  )
] <ug-intro-tab-parts>

A System/370 CPC runs one operating system at a time. To run several on the
same CPC, load VM, and run the others as its guests (@ug-vm). To run several
independently of each other, make a CPC for each (@ug-own-second).

== The Programs <ug-intro-programs>

#idx("ferrite")
#idx("ferritectl")
Ferrite is two programs:

#deflist(width: 1.35in,
  [#cmd("ferrite")], [The emulator, and the tools around it. It makes CPCs,
    runs them, builds IOCDSs, creates and checks disk images, and imports
    configurations of Hercules.],
  [#cmd("ferritectl")], [The operator's command for a Support Element. It
    sends an order to a CPC that runs somewhere else, in another terminal or on
    another host, and shows the answer. It needs no part of
    #cmd("ferrite") on the host where you type it.],
)

There are two ways to run a CPC, and every CPC can be run in both:

#deflist(width: 1.35in,
  [#cmd("ferrite run")], [The CPC and its operator share one terminal. The
    window shows the system's console, and you type into it. When the run
    ends, the CPC is off. This is the simplest way, and the one to begin
    with (@ug-run).],
  [#cmd("ferrite se")], [#idx("Support Element")The _Support Element_ (SE),
    named after the small computer through which later mainframes are
    operated. The CPC is a process of its own, and you operate it with #cmd("ferritectl") from
    wherever you are. It goes on while nobody looks (@ug-se).],
)

== How You Operate It <ug-intro-operate>

#idx("power-on reset")
#idx("load")
#idx("IPL")
The way from a machine without power to a running system has the same steps
as on the real one:

+ *Power-on reset.* The CPC gets its power, reads its IOCDS and
  attaches its devices. The reset profile says which IOCDS.
+ *Load.* The CPU reads the first records of a disk and starts them: the
  _initial program load_, or IPL. The load profile says which disk. The
  operating system takes over from here.
+ *The system comes up.* It may ask the operator a question on its console and
  wait for the answer. When it is up, users log on at their displays.
+ *Shutdown.* You ask the system to shut itself down, as its own books
  describe it. Only then you end the CPC.

#cmd("ferrite run") does the first two steps in one, unless a reset profile
says that the CPC waits for your load. With the systems that Ferrite knows by
name it does both.

#note[Ending a CPC while its system is up is like pulling the plug of the real
machine. What the system still had in storage is lost. The command
#cmd("quit") therefore asks first while a system is up (@ug-run-end).]

== What Runs on It <ug-intro-systems>

#idx("operating systems")
Ferrite does not come with an operating system. It knows four releases that
the community publishes, and it can fetch them for you from their publishers.
Any other system comes from your own Hercules configuration, or you put it on
a CPC that you build yourself (@ug-own).

#tab(caption: [The systems that run on Ferrite])[
  #table(columns: (2.2in, 1fr),
    table.header([How you get it], [Systems]),
    [By name, with one command (@ug-first)], [MVS 3.8j in three
      distributions, MVS/CE, TK4- and TK5, and VM/370 Community Edition],
    [From a Hercules configuration (@ug-hercules)], [OS/360 MVT 21.8F, OS/VS1
      6.7, OS/VS2 SVS 1.7L, DOS/VS Release 34, and MTS D6.0],
    [As a guest of VM (@ug-vm)], [MVS 3.8j, OS/VS1, and DOS/VS],
  )
]

These systems were run from their IPL to their own shutdown. Others may run as
well. #cmd("docs/known-limits.md") in Ferrite's repository names
what does not work with a particular system.

The operating systems belong to others. Respect the terms under which each one
is published.

== What Ferrite Is Not <ug-intro-not>

#idx("limits")
- *It is not for production.* Ferrite comes without support and without a
  promise that it is right. Do not entrust data to it that you have nowhere
  else.
- *It is a System/370, and nothing newer.* It runs programs and
  systems for System/370. 370-XA and ESA/370 are planned, and no version has them yet.
- *It has no graphical console.* You operate it in a terminal. The
  API of the Support Element is there for whoever wants to write a graphical
  one (@ug-se-client).
- *It is not Hercules*, and does not contain any of its code. The two share
  their formats of disk and tape images, so that a system can move from one
  to the other (@ug-hercules). They must not use the same disk image at the
  same time.
