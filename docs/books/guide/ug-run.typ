#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Operating a CPC with ferrite run <ug-run>

#idx("ferrite run")
#cmd("ferrite run") powers a CPC on and gives you its console in one window of
your terminal. The CPC runs as long as this window does. If your CPC is to run
in the background, or if you want to operate it from another computer, use a
Support Element instead (@ug-se). Most of what this chapter says about loading,
tapes and scripts holds there too.

== The Window <ug-run-window>

#idx("window of ferrite run")
The window has three parts. Most of it shows, line by line, what the system
prints at its console, and the messages of Ferrite. Ferrite's own messages begin
with #cmd("FE") and four digits. Below them is the state line, and the last line
is the input line, with the prompt #cmd("==>").

#screen(" Ferrite  MVSCE  |  CPU0 operating, CPU1 operating  |  0.0 million/s
==>")

#idx("state line")
The state line names the CPC and the state of its CPUs. The third part changes:

- #cmd("0.0 million/s") is the speed, in instructions of all CPUs. An idle
  system is in the wait state most of the time, so a small number is good news.
- #cmd("009 PROCEED: /<text>") tells you that the system has asked for a line
  at its console, the device 009, and waits for it.

These states of a CPU are the ones that you will see most:

#deflist(width: 1.35in,
  [operating], [The CPU executes instructions, or waits for the next
    interruption with nothing to do.],
  [stopped], [You stopped it, or a program did.],
  [disabled wait], [The system has ended, on purpose or not, and cannot go on by
    itself. After a shutdown this is as it should be. @ug-trouble-hang tells
    what to do otherwise.],
  [not loaded], [Said of the whole CPC: nothing has been loaded since the power-on
    reset. Its CPUs are stopped.],
)

#idx("keys", "of the window")
The input line keeps what you typed before. These keys work in the window:

#tab(caption: [Keys in the window of ferrite run])[
  #table(columns: (1.7in, 1fr),
    table.header([Key], [What it does]),
    [Page Up, Page Down], [Moves through the lines above, half a window at a
      time. The next line that you enter takes you back to the end.],
    [Up, Down], [Brings back the lines that you entered before.],
    [Left, Right, Home, End], [Moves in the input line. Ctrl-A and Ctrl-E are
      the same as Home and End.],
    [Esc], [Clears the input line.],
    [Ctrl-U, Ctrl-K], [Deletes what is before the cursor, or from the cursor to
      the end.],
    [Ctrl-C], [Ends the run, but only if no system is up (@ug-run-end).],
  )
]

== Lines for the System and Commands for Ferrite <ug-run-lines>

#idx("slash")
#idx("console", "entering a line")
The first character decides who gets your line:

#deflist(width: 1.35in,
  [#cmd("/D T")], [A line with a slash goes to the system, without the slash.
    MVS gets #cmd("D T").],
  [#cmd("/")], [The slash alone is an empty line for the system.],
  [#cmd("status")], [A line without a slash is a command for Ferrite.],
)

The console is a typewriter that either prints or takes a line. When the system
has not asked for one, Ferrite presses the request key for you, as an operator
would, and tells you so with #cmd("FE0502I"). Your line goes to the system when
it reads. If you enter more lines before that, they wait in order.

If the system never takes the line, it is not listening at this console. It may
have another one, a 3270 display for example. MVS/CE has both, and its display
is reserved under the name #cmd("CONSOLE") (@ug-run-displays).

#idx("cancel")
The command #cmd("cancel") is the cancel key of this typewriter. It ends the
line that the system waits for without sending it.

#idx("help")
#cmd("help") lists all commands of Ferrite:

#shot("ug-run/help", "…", ("display psw|gpr", "quit typed"))

#idx("status")
#cmd("status") shows each CPU, with its state and its PSW, and how many
instructions have been executed since the power-on reset:

#shot("ug-run/status", ("==> status", end))

An idle MVS shows the PSW #cmd("070E0000 00000000"), the enabled wait.

Commands may be typed in small letters. What follows a slash is sent as you
type it; MVS and CP take small letters for their commands.

== Loading a System <ug-run-load>

#idx("load")
#idx("IPL")
A CPC of a system that Ferrite knows loads when you run it. You load again by
hand after a shutdown, if the run has not ended with it, or when a system has
stopped for good:

#screen("load")

The device to load from is in the load profile
#cmd("profiles/load/default.toml"). These words change what the load does. You
may use several. The name of a profile comes first, the others in any order:

#deflist(width: 1.75in,
  [#cmd("load") #var("profile")], [Takes another load profile: the file
    #cmd("profiles/load/")#var("profile")#cmd(".toml").],
  [#cmd("load clear")], [Clears storage first, as the load-clear key does.],
  [#cmd("load normal")], [Does not clear it, whatever the profile says.],
  [#cmd("load stop")], [Stops the CPU when the first program of the system is in
    storage, before its first instruction. #cmd("start") goes on.],
  [#cmd("load noscript")], [Leaves out the script that the profile names
    (@ug-run-scripts).],
)

#shot("ug-run/load", "FE0004I", ("FE0203I", end))

#note[A load does not ask whether a system is up. It ends the one that runs as
it stands. Shut it down first.]

You can also choose when you start the run:

#deflist(width: 2.6in,
  [#cmd("ferrite run MVSCE --no-load")], [Powers on and waits for your
    #cmd("load").],
  [#cmd("ferrite run MVSCE --load") #var("profile")], [Loads with this
    profile.],
  [#cmd("ferrite run MVSCE --reset") #var("profile")], [Powers on with another
    reset profile, and so perhaps with another IOCDS.],
  [#cmd("ferrite run MVSCE --no-script")], [Leaves out the script of the first
    load.],
)

#idx("reset")
#cmd("reset normal") and #cmd("reset clear") are the system-reset keys. They
leave the CPC without a system, and you rarely need them: every load resets the
CPC anyway.

== Displays and Consoles <ug-run-displays>

#idx("display", "connecting")
The message #cmd("FE0201I") at the start of a run names the port of the 3270
displays and all their names. Connect as many clients as you like, each to the
same address:

#screen("$ c3270 localhost:3270")

Each gets the first display that is free. You ask for a certain one with its
name before the address, for the console of MVS/CE like this:

#screen("$ c3270 CONSOLE@localhost:3270")

Such a name of its own reserves a display. A client that does not ask for it
never gets it. @ug-connect-tn3270 has more about names, groups, and the menu
that shows which displays are free.

A client that you close leaves its display. The system notices as it would with
a real terminal that is switched off, and the next client can have it.

== Card Decks, Tapes and Printed Output <ug-run-media>

#idx("mount")
You give a deck or a tape to the CPC with #cmd("mount") and the device number:

#screen("mount 00C hello.jcl
mount 100 backup.aws
unmount 100
mount 100 backup.aws ro")

MVS/CE has its tape drives at 100 to 103 and 310 to 313. TK4-, TK5 and VM/370 CE
have one at 480.

A name without a leading slash is looked up in the CPC directory. The system asks
for a tape at the console: watch for a message such as MVS's #cmd("IEF233A"). It
waits until you have mounted the tape.

*Cards.* #idx("card reader")The deck is a text file with a card in each line, at
most 80 characters long. Ferrite translates it. The word #cmd("binary") behind
the name says that it is a file of 80-byte EBCDIC cards instead. The reader
reports the end of the file after the last card. If more decks belong to the
same job, add #cmd("noeof") to all but the last.

#shot("ug-run/mount", ("==> mount", end))

*Tapes.* #idx("tape", "mounting")A tape image is a file with the extension
#cmd(".aws"), or #cmd(".het") for a compressed one. If there is no file of this
name, #cmd("mount") makes an empty tape; it does not make a directory.
#cmd("ro") mounts the tape without its write ring, so that the system cannot
write to it. The file must be there then. A drive takes one tape:
#cmd("unmount") the first before you mount the next. @ug-media-tapes tells
more.

*Printers and punches.* #idx("printer", "files of")You do nothing for them. What
the system prints is added to a file in #cmd("printers/"), what it punches to
one in #cmd("punchcards/"). Which device has which file is in
#cmd("emio.toml"). The files grow until you delete them; do that while the CPC
is off.

== Stopping, Restarting and Interrupting a CPU <ug-run-cpu>

#idx("stop")
#idx("start")
These are the keys on the operator's panel of the real machine:

#tab(caption: [Commands for the CPUs])[
  #table(columns: (1.4in, 1fr),
    table.header([Command], [What it does]),
    [#cmd("stop")], [Stops all CPUs. The system stands still, with everything as
      it is.],
    [#cmd("start")], [Lets them go on.],
    [#cmd("interrupt")], [Presses the interrupt key.],
    [#cmd("restart")], [Presses the restart key.],
  )
]

Put the number of a CPU behind the command if you mean one CPU alone, as in
#cmd("stop 1"). Without a number #cmd("interrupt") and #cmd("restart") act on
CPU 0.

#shot("ug-run/stop-start", ("==> stop", end))

A short stop does no harm. After a long one the system finds that its clock has
gone on without it, and connections to other systems may have been given up.

#note[Do not try #cmd("interrupt") and #cmd("restart") on a system that you
need. What they do is up to the system. To MVS the interrupt key says that this
console has failed: it moves to another console, and if there is none, it no
longer takes your commands. VM/370 logs its operator off after
#cmd("interrupt"), and after #cmd("restart") it ends and loads itself again.]

There are more commands, for people who look into a system: #cmd("display")
shows storage and registers, #cmd("alter") changes them, #cmd("compare") and
#cmd("rate step") stop at an address or after each instruction, and
#cmd("dump") writes all of storage to a file. #cmd("help") names them, and
#cmd("docs/reference/commands.md") describes them.

== Ending a Run <ug-run-end>

#idx("quit")
#idx("ending a run")
The end of a run is like the power switch of the machine. Ferrite writes what
is still in its hands to the disk images and closes them, but it cannot tell
the system about it. So always do it in this order:

+ Shut the system down, as its own books describe it. When it is done, the state
  line shows #cmd("disabled wait") or #cmd("stopped").
+ Type #cmd("quit"). With MVS/CE, TK4- and TK5 the last step of their shutdown
  does this for you.

If a system is still up when you type #cmd("quit"), Ferrite asks:

#shot("ug-run/quit-asks", ("==> quit", end))

Type #cmd("quit") again if you mean it. Any other command keeps the run.
#cmd("quit force") does not ask. The disk images are in order in both cases, but
the system will find at its next load that it was cut off.

#idx("Ctrl-C")
Other ways in which a run ends:

- *Ctrl-C* does not end a system that is up. It ends the run otherwise.
- *Your terminal goes away*, because you close its window or your SSH connection
  breaks. The run ends as with #cmd("quit force"), system or not. If you work
  over SSH, start the run in #cmd("tmux") or #cmd("screen"), or use a Support
  Element.
- *Your host shuts down.* The run ends in the same way. Shut your systems down
  before the host.
- *The process is killed*, or your host loses its power. The images then stay as
  they were at that moment. Ferrite puts them in order at the next run, and
  #cmd("ferrite dasd check") tells you what each one needs (@ug-media-volumes).

Closing a large image can take some seconds. Wait until your shell's prompt is
back. If you press Ctrl-C meanwhile, Ferrite first names the images that are
still open; if you press it again, it ends at once and leaves them open.

On Windows, closing the console window ends the run at once and leaves the
images open. End a run with #cmd("quit") there.

== Scripts and Load Scripts <ug-run-scripts>

#idx("script")
A script is a text file with the lines that you would type, one step in each
line. It runs in the background, and you can go on typing. This one asks MVS for
the time and for the active jobs:

#screen("# Show what is going on
/D T
wait IEE136I 20
pause 1
/D A,L
wait IEE102I 20
status")

Put it into the CPC directory as #cmd("show.txt"), and start it:

#shot("ug-run/script", ("==> script", end))

#tab(caption: [The steps of a script])[
  #table(columns: (1.9in, 1fr),
    table.header([Step], [What it does]),
    [#cmd("/")#var("text"), or a command], [As if you had typed it. If a command
      fails, the script goes on.],
    [#cmd("pause") #var("seconds")], [Waits for this time.],
    [#cmd("wait") #var("text seconds")], [Waits until a line with this text has
      come, from the system or from Ferrite, since the last command. When the
      seconds are over first, the script ends with a message. Without seconds it
      waits as long as it takes.],
    [#cmd("reply") #var("text answer")], [Answers a question of the system that
      has this text in it, if it comes while the script waits or pauses. The
      number that MVS gives to its question is put in for you.],
    [#cmd("#") and an empty line], [Nothing.],
  )
]

Put the text into double quotes if it has blanks in it, as in
#cmd("wait \"disabled wait\" 120").

#idx("load script")
*A load script* starts with a load, and answers the questions that the system
asks. Its name is in the load profile:

#screen("address = \"150\"
script = \"scripts/ipl\"")

For MVS/CE the file #cmd("scripts/ipl") would be:

#screen("wait IEA101A 60
/")

From then on #cmd("ferrite run MVSCE") alone brings MVS up to TSO. A load script
has the same steps as any other, but it cannot load and cannot start a further
script. When you want to answer the questions yourself for once, say
#cmd("load noscript"), or start the run with #cmd("--no-script").

#idx("DIAGNOSE X'008'")
*A script that the system starts.* A program that runs in the supervisor state
can give commands to Ferrite through the instruction DIAGNOSE, code X'008', if
the CPC has the facility #cmd("diag8"). The shutdown of MVS/CE works in this
way: its last step starts a script in the CPC directory, and this script ends
with #cmd("quit"). Commands that control the machine, such as #cmd("quit") and
#cmd("load"), are not taken from a program directly, only from a script that you
have put there.

== Running without a Window <ug-run-plain>

#idx("ferrite run", "--plain")
With #cmd("--plain") Ferrite does without the window. It reads commands from
standard input, prints what the system writes to standard output, and its own
messages to standard error:

#shot("ug-run/plain", ("$ ferrite", "FE0845I"), ("FE0203I", "SMF NOW"), "…")

This is for your own shell scripts, for a log in a file, and for terminals that
cannot show the window. When the input comes from a pipe or a file,
#cmd("quit") does not ask. At the end of the input the run goes on until all
CPUs have stopped, so that a system that shuts itself down can finish.
