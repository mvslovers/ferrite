#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Your First System <ug-first>

#idx("MVS/CE")
In this chapter you bring up MVS 3.8j, log on to it, run a job and shut it
down again. The system is MVS/CE, one of the four releases that Ferrite knows
by name, because it needs the least attention from its operator. If you prefer
another one, read @ug-first-others first; most of what follows holds for it as
well. If you have a system of your own on Hercules, @ug-hercules-import shows how to bring it over.

You need Ferrite and a 3270 client (@ug-install), a connection to the
Internet, and two terminals. No knowledge of MVS is needed: each command is
given here.

== Making the CPC <ug-first-new>

#idx("CPC", "making")
#idx("ferrite cpc new")
One command fetches the system and builds a machine around it:

#shot("ug-first/new", ("$ ferrite", "64 of"), ("192 of", "FE0826I"), "FE0827I", "FE0829I")

#cmd("MVSCE") is the name that you give to your CPC, and #cmd("mvsce") the name
that Ferrite has for the system. #cmd("--fetch") allows the download. Ferrite
ships nothing of a system itself; it takes the release from the page of its
publisher, under the publisher's terms, 229 MiB.

What the messages tell you, from the top:

- the hardware that Ferrite is going to make fits the system;
- the release was downloaded, and is what the publisher made: its checksum is
  the one that Ferrite has on record;
- each of the 16 volumes was checked in the same way, and placed in the
  library;
- the CPC is there, and its IOCDS is built.

If the download breaks off, there is no CPC yet. Give the command again; it
starts the download from the beginning.

#idx("CPC directory")
You now have two things: the CPC directory, and the volumes as they were
released. Look at them:

#shot("ug-first/tree")

The volumes are write-protected, as #cmd("ls -l") shows, and Ferrite never changes them. What MVS
writes goes into shadow files in the CPC directory. This is why you can go back
to the released system at any time (@ug-first-over), and why a second CPC of
the same system takes almost no space.

The directory #cmd("images/MVS1") has a file #cmd("README.md"). It describes
this very system on Ferrite: its users, consoles, readers and printers, and
what differs from the release as it runs on Hercules.

== Loading MVS <ug-first-load>

#idx("ferrite run", "first use")
#idx("IEA101A")
+ Give the terminal at least 80 columns and 24 lines, better 100 and 30.
  Start the CPC by typing the command there, not with a double-click on the program:

  #shot("ug-first/run-start", ("FE0004I", "includes n3-instructions"), ("FE0107I facility tcpip", " of hosts"), ("FE0110I", end))

  This powers the CPC on and loads MVS. The window has three parts. Most of it
  shows messages: Ferrite's own, which begin with #cmd("FE"), and those of the
  system. Under them is the status line, with the state of the CPUs, and at the
  bottom the line in which you type.

  Some fifty lines at the start, #cmd("FE0108I") and #cmd("FE0107I"), name the instructions of later machines that
  this CPC has (@ug-facilities-later). Here most of them are left out. You need not do anything about them.

+ MVS has stopped and asks a question. The message #cmd("IEA101A") wants the
  system parameters. Answer it with an empty reply. Type a slash and press Enter:

  #screen("==> /")

  #idx("/ (slash)")A line that begins with a slash goes to the console of the
  system, without the slash. A line without one is a command to Ferrite.

+ Watch MVS come up. It writes a line such as #cmd("IEA000I 400,IOE") for each
  display from 400 to 41E. This is no fault. MVS says that nobody has connected
  a client to that display yet.

+ Wait until this message comes, some seconds later:

  #screen("IKT007I TCAS ACCEPTING LOGONS")

  #shot("ug-first/run-up", "…", ("IEA000I 408", "IEA000I 40B"), "IKT005I", ("IEA000I 41C", end))

MVS is up. If the message has scrolled away, press Page Up.

#note[This CPC has two CPUs, and with two of them MVS 3.8j can come to a stop
now and then while it starts. It is a fault of MVS itself. If nothing moves for
a minute, type a slash alone, and it goes on.]

== Logging On to TSO <ug-first-tso>

#idx("TSO", "logging on")
#idx("c3270")
TSO is the part of MVS that a user works with at a display. Leave
#cmd("ferrite run") where it is, and go to the second terminal.

+ Connect a 3270 client to one of the displays:

  #shot("ug-first/connect")

  This is Ferrite's own screen. It names the CPC and the display that you got,
  the first one that is free. (A name before the address, with an #cmd("@")
  between them, asks for a certain display. @ug-connect-tn3270 tells which
  names there are.) MVS has written nothing to this display yet.

  If the client does not connect, @ug-trouble-connect helps.

+ Press Enter, and type nothing before it. MVS now knows that somebody is
  there, and shows its own screen.

  #note[On Ferrite's screen only Enter works. If you type text there, the
  keyboard locks, as a real display does it. Reset it, with Ctrl-R in
  #cmd("c3270"), and press Enter.]

+ Type the userid #cmd("IBMUSER") and press Enter:

  #shot("ug-first/logon")

+ MVS asks for the password. Type #cmd("SYS1") and press Enter. What you type
  is not shown.

  #shot("ug-first/ready")

#cmd("READY") is TSO's prompt. Try #cmd("TIME"), or #cmd("ISPF"), which starts
a full-screen menu; the function key F3 leaves it again. The welcome screen also
names #cmd("MVP"), the package manager of MVS/CE. It needs more than this CPC
allows it so far; the README of the system says what.

If you see three asterisks (#cmd("***")) at the end of a screen, TSO waits for
you to read it. Press Enter to go on.

To log off, type #cmd("LOGOFF") at #cmd("READY"). The screen for the next logon
appears. #idx("c3270", "leaving")To leave #cmd("c3270"), press Ctrl-\] and type
#cmd("quit") at its prompt.

== Giving a Command at the Console <ug-first-console>

#idx("console", "of the system")
#idx("operator commands")
In the first terminal you are the operator. MVS takes commands there at any
time. Ask it what is running:

#shot("ug-first/d-a", ("FE0502I", end))

You typed #cmd("/D A,L")\; the slash sent #cmd("D A,L") to MVS, _display active,
list_. Ferrite tells you each time, with #cmd("FE0502I"), that it pressed the
console's request key for you. The answer names the started tasks, here JES2,
VTAM (as #cmd("NET")) and TSO, and the users that are logged on.

Two more commands are worth trying:

#deflist(width: 1.2in,
  [#cmd("/D T")], [MVS shows the time and date it works with.],
  [#cmd("status")], [Without a slash, so this one is for Ferrite. It shows the
    state of each CPU.],
)

@ug-run explains the window in full.

== Submitting a Job and Finding Its Output <ug-first-job>

#idx("job", "submitting")
#idx("card reader")
The other way to give MVS work is a deck of cards in a card reader. Make the
deck with an editor of your host, as a text file named #cmd("hello.jcl") in the
CPC directory, #cmd("~/.local/share/ferrite/cpcs/MVSCE"):

#screen("//HELLO    JOB (1),'FIRST JOB',CLASS=A,MSGCLASS=A
//STEP1    EXEC PGM=IEBGENER
//SYSPRINT DD  SYSOUT=*
//SYSIN    DD  DUMMY
//SYSUT2   DD  SYSOUT=*
//SYSUT1   DD  *
HELLO FROM SYSTEM/370
/*")

The two slashes begin in the first column. The job copies the one card after
#cmd("SYSUT1") to the printer.

Put the deck into the reader at 00C, with a command to Ferrite:

#shot("ug-first/submit", ("==> mount", end))

JES2 reads the deck at once, and MVS runs the job. The line with
#cmd("IEFACTRT") has the step's completion code behind the two times,
#cmd("00000"). #cmd("$HASP150") says that the output was printed, on
#cmd("PRINTER1").

#idx("printer")
#idx("output of a job")
This printer writes to the file #cmd("printers/prt00e.txt") in the CPC
directory. Look at its end in your second terminal:

#shot("ug-first/output", "$ tail", ("IEF375I", "HELLO FROM"), "…")

A printout has more in it than your card: a separator page before and after
the job, JES2's log, the JCL, and MVS's messages about the allocation. The file
grows with each job. To start a new one, delete it while the CPC is off.

MVS prints the log of its console too, to #cmd("printers/mvslog.txt").
@ug-media-cards has other ways to bring decks in, among them a TCP port that
takes them from a program.

== Shutting Down <ug-first-shutdown>

#idx("shutdown", "of MVS/CE")
MVS keeps much in storage that belongs on its disks. So it has to be shut down
before the machine goes off.

+ Log off from TSO. A user who is still logged on loses the session.

+ In the first terminal tell MVS/CE to shut itself down:

  #screen("==> /S SHUTDOWN,TYPE='SHUTFAST'")

  Its automation stops the parts of the system one after the other, and you
  see each step in the window. It takes about a minute. At the end MVS stops
  its CPUs, and Ferrite closes the disks and ends:

  #shot("ug-first/shutdown", "$ ferrite", ("/Z EOD", "/QUIESCE"), ("FE0211I CPU 0", "CPU 1: disabled"), ("RC: quit", end))

#cmd("/S SHUTDOWN"), without the #cmd("TYPE"), does the same but first warns
the users for five minutes. That is for a system with other users on it.

The shutdown also ends the servers of MVS/CE that you may have started: FTPD,
HTTPD, NJE38 and UFSD. End everything else yourself first. While a job or
another started task runs, the shutdown cannot go on
(@ug-trouble-shutdown).

#note[MVS/CE, TK4- and TK5 end the run themselves: the last step of their
shutdown is a command to Ferrite. With VM/370 CE, and with systems of your own,
you type #cmd("quit") when the system is down (@ug-run-end).]

The next #cmd("ferrite run MVSCE") brings the system up again, with everything
you changed.

== Starting Over <ug-first-over>

#idx("shadow file", "removing")
#idx("starting over")
You can try things on this system that you would not dare on another one. What
MVS has written since you made the CPC is in the shadow files, and only there.
Remove them, and the next load starts from the volumes as released:

#shot("ug-first/reset-volumes", ("$ ls", "$ ferrite"))

#note[Do this only while the CPC is off, and only if there is nothing on the
volumes that you want to keep. There is no way back. @ug-media-backup shows
how to save them first.]

Remove all of the shadow files, not some of them. The volumes of an MVS belong
together: the catalog on one of them describes the data sets on the others.

== The Other Systems <ug-first-others>

#idx("TK4-")
#idx("TK5")
#idx("VM/370 Community Edition")
The other three systems are made the same way:

#tab(caption: [The systems that Ferrite knows by name])[
  #table(columns: (1.75in, 1fr),
    table.header([System], [Command]),
    [MVS/CE 4.1.2], [#cmd("ferrite cpc new MVSCE --from mvsce --fetch")],
    [TK5 update 6], [#cmd("ferrite cpc new TK5 --from tk5 --fetch")],
    [TK4- update 08], [#cmd("ferrite cpc new TK4 --from tk4 --fetch")],
    [VM/370 Community Edition], [#cmd("ferrite cpc new VM370CE --from vm370ce --fetch")],
  )
]

Run each with #cmd("ferrite run") and the name of its CPC. Then they differ in
what you see and type:

#tab(caption: [From the load to the shutdown])[
  #table(columns: (1.05in, 1fr, 1fr, 1fr),
    table.header([], [TK5], [TK4-], [VM/370 CE]),
    [First question], [#cmd("IEA101A")\; reply #cmd("/")],
      [#cmd("IEA101A")\; reply #cmd("/")], [None],
    [It is up at], [#cmd("MVS038J"), which ends with
      #cmd("initialization complete")], [#cmd("MVS038J")],
      [#cmd("DMKCPI966I")],
    [Shutdown], [#cmd("SHUTDOWN") at TSO's #cmd("READY")\; the run ends by
      itself], [#cmd("SHUTDOWN") at TSO's #cmd("READY")\; the run ends by
      itself],
      [#cmd("/shutdown") at the console, then #cmd("quit")],
  )
]

The displays are at #cmd("localhost:3270") for all of them.

- TK5 and TK4- take about a minute and a half to come up. They answer the first
  Enter at a display with #cmd("INPUT NOT RECOGNIZED"). Type your userid all the
  same.
- After a logon they show two screens that end with #cmd("***"), and then a menu:
  TK5 that of ISPF, TK4- one of its own, headed #cmd("TSO Applications"). In both
  #cmd("X") leaves it for #cmd("READY").
- The userids and their passwords are in the README of each system,
  #cmd("README.md") under #cmd("images/") in its CPC directory. Not every
  userid may shut the system down.

#idx("port", "of a second CPC")
All four use the TCP ports 3270 and 3505 on your host, and some of them more. To
run two CPCs at the same time, make the second one with #cmd("--free-ports"):

#screen("$ ferrite cpc new TEST --from mvsce --free-ports")

Ferrite then takes ports that are free and tells you which. There is no
#cmd("--fetch") in this command, since the volumes of MVS/CE are there already.

#idx("ferrite cpc list")
To see which CPCs you have:

#screen("$ ferrite cpc list
MVSCE  3033  /home/op/.local/share/ferrite/cpcs/MVSCE
TEST   3033  /home/op/.local/share/ferrite/cpcs/TEST")

The list has the name to use in a command, the model and the directory. CPCs that you
keep elsewhere are in it when you ask from the directory above them.

You have now done most of an operator's daily work. The next chapters go through it
in full.
