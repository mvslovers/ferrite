#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Moving Over from Hercules <ug-hercules>

#idx("Hercules", "moving over from")
If you have a System/370 that runs on Hercules, you can run it on Ferrite
without building it again. One command reads your Hercules configuration and
writes a CPC directory from it. Your disk, tape and card images stay where they
are, and Ferrite uses them there.

This chapter follows one system all the way, a TK5 as its publisher packs it.
What it says holds for any configuration of a System/370. For TK5 itself the
shorter way is @ug-first-others.

== What Changes and What Stays <ug-hercules-changes>

#idx("Hercules", "differences from")
What stays:

- *The images.* Ferrite reads and writes the image formats of Hercules for
  disks and tapes, compressed ones and shadow files among them.
- *The device numbers*, and with them everything that your system knows about
  its machine.
- *The way you connect.* Displays are reached at the port of your
  configuration, and the names of display groups stay.
- *The slash.* A line that begins with #cmd("/") goes to the system's console,
  as with the console type #cmd("3215-C") of Hercules.

What is different:

- *Not one file, but a directory.* A Hercules configuration says in one line
  which device there is and which file it uses. Ferrite keeps the two apart:
  the machine in the IOCP source and #cmd("cpc.toml"), the files and ports in
  #cmd("emio.toml") (@ug-intro-parts).
- *A real I/O configuration.* Each device is behind a control unit of a type
  that can drive it, on a channel. The import makes the control units that your
  configuration leaves out.
- *Commands with names of their own* (@ug-hercules-commands). There is no
  semi-graphical panel and no web console.
- *Scripts in a syntax of its own* (@ug-hercules-hand).
- *Local ports only.* Where your configuration names no address, Ferrite
  listens on the host itself, #cmd("localhost"), and Hercules on all of its
  addresses. @ug-connect-security tells how to open a port, and has the one exception:
  the servers inside the system.

== Importing Your Configuration <ug-hercules-import>

#idx("ferrite import hercules")
#idx("import")
#idx("importing a Hercules configuration")
#idx("Hercules", "importing a configuration")
The command is #cmd("ferrite import hercules"), with the configuration file, the directory for the new CPC, and
the device to load from. #cmd("ferrite import --help") shows all it takes. The steps here are for Linux and macOS;
@ug-hercules-import-windows has the same for Windows.

+ Shut the system down on Hercules, and end Hercules.

+ Copy the directory of the system, and import the copy. Ferrite will write to
  the images that the configuration names. With a copy your Hercules system
  stays as it is while you try.

  #screen("$ cp -a ~/mvs-tk5 ~/tk5-copy")

  #note[*Look for full paths in the copied configuration first*, those that
  begin with a slash. They still lead to your original images, and Ferrite would
  write to these. Change them to the copies before you import.]

+ Import the configuration file:

  #shot("ug-hercules/import", ("$ ferrite", "its panel"), ("FE0606W", "3880"), ("FE0606W conf/tk5.cnf:84", "FE0103W"), ("FE0601I", "next:"))

  The second name is the directory to write, which must be new or empty. It
  becomes the name of the CPC, here #cmd("MYTK5"). @ug-hercules-import-where
  tells which directory to choose.

  #cmd("--load 390") names the device to load from. It is the address that you
  give to Hercules' #cmd("ipl") command; a Hercules configuration does not have
  it.

#idx("run-command file")
If you start Hercules with a run-command file, give it to the import too, as
#cmd("--rc") and its name. The import takes the #cmd("ipl") command and the
#cmd("facility") commands from it. You need no #cmd("--load") then, and the CPC
loads at once when you run it, as Hercules did. All other commands in the file
are reported, not carried out.

=== Where the CPC Goes <ug-hercules-import-where>

#idx("CPC directory", "of an import")
The second name after #cmd("hercules") is a path, as in any command of your shell. It decides where the CPC is, and
how you name it later:

- *Below #cmd("cpcs/") of Ferrite's data directory*, as in the example above. #cmd("ferrite") then finds the CPC by its
  name, as it finds those of #cmd("ferrite cpc new"): #cmd("ferrite run MYTK5"). That works in any directory that has
  none of the same name in it, since #cmd("ferrite") looks there first. This is the
  best place if you have no reason for another one. @ug-install-files tells where the data directory is.
- *In a place of your own*, such as #cmd("/data/cpcs/MYTK5"). Give #cmd("ferrite") the path then, not the name.
- *A name alone*, such as #cmd("MYTK5"), makes a directory below the one that you stand in. #cmd("ferrite run MYTK5")
  finds it only while you stand there. From anywhere else you need the path. If you leave the second name out, the CPC
  goes there too, with the name of the configuration file, here #cmd("tk5").

The last message of the import shows the full path, and a #cmd("ferrite run") command that works in any directory that has
none of the same name in it.

#note[Do not leave a CPC in the directory where you unpacked the programs. Whoever deletes that directory at the next
version deletes the CPC too.]

You can move a CPC while it is off. Nothing in it has to be changed, as it names your images by their full paths. This
makes a CPC that was imported as #cmd("MYTK5") known by its name:

#screen("$ mkdir -p ~/.local/share/ferrite/cpcs
$ mv MYTK5 ~/.local/share/ferrite/cpcs/")

=== The Other Options <ug-hercules-import-options>

You seldom need these:

#deflist(width: 1.6in,
  [#cmd("--load-at-power-on")], [The CPC loads as soon as you run it, without your #cmd("load"). Do not use
    it if the console of the system is a 3270 display (@ug-hercules-first-3270).],
  [#cmd("--base") #var("directory")], [The directory that Hercules runs in, if
    it is neither the one of the configuration nor the one above it. Relative
    paths in a configuration count from there.],
  [#cmd("--name") #var("name")], [The name of the CPC, if it is not to be the
    name of its directory. Messages and #cmd("ferritectl") use it. #cmd("ferrite run") still wants the name of the
    directory.],
  [#cmd("--free-ports")], [Moves the ports if another CPC on this host has the
    same ones. Ferrite chooses the new ones and tells you which.],
  [#cmd("--port-offset") #var("n")], [Adds #var("n") to every port, so that you know the new ones beforehand: with
    #cmd("100") the displays are at 3370 in place of 3270. Give this or #cmd("--free-ports"), not both.],
)

A configuration with variables, symbols and #cmd("INCLUDE") files is read as
Hercules reads it. If your start script sets environment variables for it, set
them for the import as well.

=== On Windows <ug-hercules-import-windows>

#idx("Windows", "importing a Hercules configuration")
The command is the same in PowerShell. Only the paths look different. Here the systems are on the drive E:, and the
new CPC goes there too:

#screen("PS> Copy-Item -Recurse E:\\mvs-tk5 E:\\tk5-copy
PS> ferrite import hercules E:\\tk5-copy\\conf\\tk5.cnf E:\\cpcs\\MYTK5 --load 390
PS> ferrite run E:\\cpcs\\MYTK5")

The import makes #cmd("E:\\cpcs") if it is not there. You may write the paths with #cmd("/") as well.
In the copied configuration look for full paths here too. They begin with a drive letter.

To have the CPC known by its name alone, put it below #cmd("cpcs") of Ferrite's data directory:

#screen("PS> cd E:\\tk5-copy
PS> ferrite import hercules conf\\tk5.cnf $env:LOCALAPPDATA\\Ferrite\\cpcs\\MYTK5 --load 390
PS> ferrite run MYTK5")

If you have set #cmd("FERRITE_HOME"), it is #cmd("$env:FERRITE_HOME\\cpcs\\MYTK5") instead.

== Reading the Report <ug-hercules-report>

#idx("Hercules", "report of the import")
The import tells you about each statement that it did not take over as it
stands, with the file and the line. The list is long, so begin at its end. The
last message, #cmd("FE0601I"), says that the import succeeded, how many
warnings there are of each kind, and what to do next. If there is a file to
correct or a port to free before the first run, it says that too.

The letter at the end of a message identifier tells what a message is: I is
for information, W for a warning. What is for information comes first, and you
need not read it now. The warnings follow, right above the last message:

#tab(caption: [The warnings of an import])[
  #table(columns: (0.85in, 1fr, 1.75in),
    table.header([Message], [What it means], [What to do]),
    [#cmd("FE0602W")], [A statement or an option has no counterpart.],
      [See whether your system needs what it did.],
    [#cmd("FE0604W")], [Ferrite does not model this device. It is in the IOCDS,
      but nothing is there. Devices that only Hercules has are left out.],
      [Nothing, if the system comes up without it.],
    [#cmd("FE0605W")], [A disk of another host, written in a way that the import
      cannot follow. It is in the IOCDS without a file.],
      [See @ug-media-shared.],
    [#cmd("FE0606W")], [Taken over, but not exactly: another control unit, a
      file in place of a socket.], [Usually nothing.],
    [#cmd("FE0607W")], [A port is in use on your host, or two devices of the
      configuration have the same.],
      [End the other program, or import with #cmd("--free-ports"). Correct a
      port that is there twice.],
    [#cmd("FE0608W")], [A file is missing, or is not what the statement says.
      The device has no medium.], [Correct the path, and import again.],
    [#cmd("FE0838W")], [A port that #cmd("--free-ports") or #cmd("--port-offset") moved concerns somebody
      else too, such as the partner of a connection.],
      [Change it there as well.],
  )
]

With warnings the return code is 4; that is normal. With TK5 you get them for
its 3705 communications controllers, which Ferrite does not have, for an option
of its 2741 lines, for a control unit type, and because Ferrite adds to a print
file where Hercules starts it anew. None of them keeps TK5 from running.

The last message also counts the devices: how many the IOCDS has, and how many
of them have an entry in #cmd("emio.toml"). The second number is smaller even if
nothing is missing, because a display without a group needs no entry.

If the import fails, the last message is #cmd("FE0001E"). It says that no CPC was
written, and why. The return code is then 1. One reason is a file with no device in it that Ferrite can take over. The
message then names the devices that were left out. If it names none, look whether you gave the configuration file itself,
and not, for example, the file with the run commands.

#idx("Hercules", "TCP/IP of an import")
*If your configuration had the TCP/IP instruction*, as those of TK5 and MVS/CE do, the CPC has
the facility #cmd("tcpip"). The servers of the system, such as FTP, then listen at all addresses
of your host, as they did with Hercules. To keep them on your own host, add this to the
CPC's #cmd("cpc.toml"):

#screen("[tcpip]
bind = \"127.0.0.1\"")

If a warning asks for a change, you have two ways. Change the Hercules
configuration and import it again, into a new directory; or change the files
of the CPC directory by hand (@ug-own). The import runs once. Ferrite does not
look at the Hercules configuration again.

== The First Run <ug-hercules-first>

#idx("Hercules", "first run of an import")
+ Run the CPC:

  #shot("ug-hercules/first-run", "…", ("card reader 00C", "lines 688"), ("FE0204I", "default with"))

  Unlike a CPC that Ferrite made from a system it knows, an imported one waits
  after the power-on reset, as Hercules waits for its #cmd("ipl").

+ If the console of your system is a 3270 display, connect a client to it now (@ug-hercules-first-3270). TK5 has a
  console of the type 3215, which is this window, and needs none.

+ Type #cmd("load"):

  #shot("ug-hercules/first-run", ("==> load", end))

+ Answer the questions of the system at its console, such as
  #cmd("IEA101A"). If a script of Hercules did this so far, you do it by hand
  the first time.

+ Connect the 3270 clients of your users to the port that Hercules used, 3270 unless your
  configuration has another #cmd("CNSLPORT").

If a start is refused with the message that a file is in use, another program
has it open. The message names the first such file, here one of a printer:

#shot("ug-hercules/busy")

Ferrite locks the images and the output files while a CPC has them, so that no second run of Ferrite
can write to them.

#note[Hercules takes no such lock, and does not notice Ferrite's. Never run
Hercules and Ferrite on the same images at the same time. Both would write,
and the volumes would be damaged.]

Printed and punched output goes to #cmd("printers/") and #cmd("punchcards/")
in the CPC directory, not to the files that Hercules wrote. The path of each
file is in #cmd("emio.toml").

=== A System Whose Console Is a 3270 Display <ug-hercules-first-3270>

#idx("console", "3270 display")
#idx("display", "as the console")
#idx("load", "with a 3270 console")
A 3270 display is ready only while a client is connected to it. If it is the only console that your system knows, the
client has to be there *before* the load. The import tells you of such a system, with #cmd("FE0609I") and the words
#cmd("no integrated console"). Without a client MVS finds no console and stops with the wait state code 007:

#screen("FE0210W CPU 0: disabled wait, PSW 0002000080000007")

So do it in this order:

+ Run the CPC without a load. An imported CPC waits by itself. If you imported it with #cmd("--load-at-power-on"), or
  with a run-command file that has an #cmd("ipl") command, add #cmd("--no-load"):

  #screen("$ ferrite run MYMVS --no-load")

  To have it so for every run, set #cmd("load = false") in #cmd("profiles/reset/default.toml") of the CPC directory.

+ Connect a client to the console:

  #screen("$ c3270 CONSOLE@localhost:3270")

  #cmd("CONSOLE") stands here for the name of a display. The message #cmd("FE0201I") lists the names. If your
  configuration gave the console a group of its own, as that of MVS/CE does with #cmd("console"), only a client that
  asks for this name gets it. If it has none, use the device number, such as #cmd("010@localhost:3270").

+ Wait for Ferrite's own screen, which names the display and says that it is ready. Then type #cmd("load") in the window of
  #cmd("ferrite run"). The first question of the system comes on the display.

If you see the code 007 all the same, connect the client and type #cmd("load") again. You need not end the run.

#idx("load", "waiting for a display")
#idx("load_waits_for")
Once this works, Ferrite can wait for the client by itself. Put the device number of the console into
#cmd("profiles/reset/default.toml") of the CPC directory:

#screen("load = true
load_waits_for = \"010\"")

From then on #cmd("ferrite run MYMVS") powers on, tells you with #cmd("FE0241I") where to connect, and loads as soon as the
client is there. It waits as long as it takes. #cmd("load") loads without a client.

== Hercules Commands and Their Equivalents <ug-hercules-commands>

#idx("Hercules", "commands")
You type these in the window of #cmd("ferrite run"). @ug-run explains them, and
#cmd("help") lists them.

#tab(caption: [Commands of Hercules and of Ferrite])[
  #table(columns: (1.6in, 1.95in, 1fr),
    table.header([Hercules], [Ferrite], [Remarks]),
    [#cmd("ipl 390")], [#cmd("load")], [The address is in the load profile.
      #cmd("load") and a name takes another profile.],
    [#cmd("ipl 390 clear"), #cmd("iplc 390")], [#cmd("load clear")], [Clears
      storage first.],
    [#cmd("stopall"), #cmd("startall")], [#cmd("stop"), #cmd("start")], [With
      the number of a CPU, that CPU alone.],
    [#cmd("ext")], [#cmd("interrupt")], [The interrupt key.],
    [#cmd("restart")], [#cmd("restart")], [PSW restart.],
    [#cmd("sysreset"), #cmd("sysclear")], [#cmd("reset normal"),
      #cmd("reset clear")], [],
    [#cmd("devinit 480") #var("file")], [#cmd("mount 480") #var("file")], [Tapes
      and card decks. A relative path counts from the CPC directory. A tape file
      that is not there is made, empty, unless you say #cmd("ro"): look twice at
      the name.],
    [#cmd("devinit 480 *")], [#cmd("unmount 480")], [],
    [#cmd("psw"), #cmd("gpr"), #cmd("cr")], [#cmd("display psw"),
      #cmd("display gpr"), #cmd("display cr")], [In short #cmd("dp"),
      #cmd("dg"), #cmd("dc"). #cmd("status") has the PSW too.],
    [#cmd("maxrates")], [#cmd("maxrates")], [The highest rates since the
      power-on reset, each over one second.],
    [#cmd("r") #var("address")], [#cmd("dr") #var("address")],
      [#cmd("display storage real"). The length after a point is the same,
      as in #cmd("dr 1000.20").],
    [#cmd("abs") #var("address"), #cmd("v") #var("address")],
      [#cmd("da") #var("address"), #cmd("dv") #var("address")],
      [#cmd("display storage absolute") and #cmd("virtual").],
    [#cmd("r") #var("address")#cmd("=")#var("data")],
      [#cmd("ar") #var("address data")], [#cmd("alter storage real"), with all
      CPUs stopped. #cmd("aa") and #cmd("av") for the other two.],
    [#cmd("b") #var("address")], [#cmd("c i") #var("address")],
      [#cmd("compare instruction"). Stops the CPU at an instruction.],
    [#cmd("b-") #var("address")], [#cmd("compare off")], [Ends it. With several,
      add the number of the compare.],
    [#cmd("s+"), then #cmd("start")], [#cmd("rate step"), then #cmd("s")], [One
      instruction for each #cmd("s"), which stands for #cmd("start").
      @ug-run-debug shows a session.],
    [#cmd("savecore") #var("file")], [#cmd("dump") #var("file")], [Writes all of
      storage, and two more files with the storage keys and the CPUs.],
    [#cmd("script") #var("file")], [#cmd("script") #var("file")], [In Ferrite's
      syntax.],
    [#cmd("hao")], [#cmd("wait") and #cmd("reply") in a script], [See
      @ug-hercules-hand.],
    [#cmd("attach"), #cmd("detach")], [None], [Change the configuration, and
      run again.],
    [#cmd("quit")], [#cmd("quit")], [Asks once while a system is up.],
  )
]

The programs that come with Hercules have their counterparts in
#cmd("ferrite dasd") (@ug-media-volumes):

#tab(caption: [Programs of Hercules and of Ferrite])[
  #table(columns: (1.75in, 1fr),
    table.header([Hercules], [Ferrite]),
    [#cmd("dasdinit") #var("file") #cmd("3350 WORK01")],
      [#cmd("ferrite dasd init") #var("file") #cmd("3350 --volser WORK01"). The
      image is compressed, and has the alternate cylinders and a VTOC. Hercules
      writes neither, unless you ask for them.],
    [#cmd("cckdcdsk")], [#cmd("ferrite dasd check"), with #cmd("--repair") to put
      an image in order that was not closed. It does not repair an image with
      errors in it.],
    [#cmd("dasdcopy"), #cmd("cckdcomp")], [#cmd("ferrite dasd copy"), which
      writes a new image without the space that has become free],
  )
]

== What Needs Your Hand <ug-hercules-hand>

=== Scripts <ug-hercules-hand-scripts>

#idx("Hercules", "scripts")
#idx("script", "from Hercules")
Ferrite does not run scripts of Hercules. Systems use them in two places: to
answer the first questions of a load, and to end the emulator after a shutdown.

*Answers at the load.* Where Hercules has #cmd("hao") rules, Ferrite has a
_load script_, which starts with each load. For TK5, write the file
#cmd("scripts/ipl") in the CPC directory:

#screen("wait IEA101A 60
/")

It waits for the message, 60 seconds at most, and then sends the empty reply.
Name it at the end of #cmd("profiles/load/default.toml"):

#screen("script = \"scripts/ipl\"")

*The shutdown.* A system can give commands to its emulator through the
instruction DIAGNOSE, code X'008'. When a user of TK5 types #cmd("SHUTDOWN"),
a job asks for the script #cmd("scripts/shutdown") in this way. The imported CPC
has no such file, and Ferrite says so. MVS stays up. Write the file:

#screen("# Leave the users 30 seconds to log off.
pause 30
/f bsppilot,shutnow
wait HASP099 600
/$PJES2
wait HASP085 600
/Z EOD
wait IEE334I 600
/QUIESCE
wait \"disabled wait\" 120
quit")

These are the commands that the scripts of the release give, in one file. A
#cmd("wait") takes the place of each #cmd("hao") rule: it goes on when a line
with this text has come. From now on #cmd("SHUTDOWN") works as it did.

@ug-run-scripts has all steps that a script can have.

=== VM/370 Community Edition <ug-hercules-hand-vm>

#idx("VM/370 Community Edition", "imported")
Your displays are behind a control unit 3274 of the model 41D, which MVS and
VM/SP need. With such a unit the control program of VM/370 Community Edition
can fail when #cmd("c3270") connects to a display. It then ends with the message
#cmd("DMKDMP908I") and the code PRG006, not every time, but soon. Change the
model in #cmd("cpc.toml"), for each of the 3274s:

#screen("[control-unit.\"002\"]
model = \"21B\"")

The import has written these entries; you replace #cmd("41D"). The CPC that
#cmd("ferrite cpc new --from vm370ce") makes has the right model already.

=== The Clock <ug-hercules-hand-clock>

#idx("TOD clock")
The time-of-day clock of a CPC has the time of your host. The import reports
#cmd("SYSEPOCH"), #cmd("YROFFSET") and #cmd("TZOFFSET"), which it does not take
over. If your system must run in another year, give it the date when it
asks for it at its load.

=== The Identity of the CPU <ug-hercules-hand-cpuid>

#idx("CPU identification")
Without #cmd("CPUVERID") in your configuration, the CPU of Hercules has the
version code X'FD', by which programs can tell Hercules from a real machine.
Ferrite is not Hercules, and the import writes 00. If a program of yours asks
for FD and cannot do without it, change #cmd("cpu_id") in #cmd("cpc.toml"): the
version code is its first two digits.

=== Moved Files <ug-hercules-hand-paths>

#cmd("emio.toml") names your images by their full paths. If you move the images
later, change the paths there.

=== Shared Disks <ug-hercules-hand-shared>

Ferrite CPCs can share their disks over the network, but only with each other.
A Hercules can neither use a disk of a CPC nor offer one to it. If two of your
systems share disks, import both (@ug-media-shared).

== Going Back <ug-hercules-back>

#idx("Hercules", "going back to")
The images are the same files as before, in the same format. Shut the system
down, end the CPC, and start Hercules with its own configuration. It finds the
volumes as Ferrite left them, with everything that your system has written in
the meantime. The TK5 of this chapter was loaded on Hercules again, with the
disks that it had written on Ferrite.

Three things to know:

- End Ferrite properly before you start Hercules (@ug-run-end). If Ferrite was
  killed, check the images first, with #cmd("ferrite dasd check").
- #idx("sidecar file")Ferrite notes in a file beside an image, with
  #cmd(".ferrite.toml") at the end of its name, what a Hercules image has no
  room for, such as a track that the system flagged as defective. Hercules does
  not read this file. Most images never get one.
- The CPC directory stays as it is. When you come back to Ferrite, run the CPC;
  you need no second import.
