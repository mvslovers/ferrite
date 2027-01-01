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
#cmd("help") lists all commands of Ferrite. The letters in parentheses are
short forms, which you may type instead:

#shot("ug-run/help")

#cmd("help") and a command, as in #cmd("help mount"), explains this command
alone, with its operands and some examples to copy.

#idx("status")
#cmd("status") shows each CPU, with its state and its PSW, and how many
instructions have been executed since the power-on reset:

#shot("ug-run/status", ("==> status", end))

An idle MVS shows the PSW #cmd("070E0000 00000000"), the enabled wait.

#idx("maxrates")
#idx("speed", "the highest")
The state line has the speed of this moment. #cmd("maxrates") shows the highest
one since the power-on reset, and the most I/O operations a second, each with the
time at which it was reached:

#shot("ug-run/maxrates")

Each is measured over one second, so you can compare two runs, or two computers.
Loading again does not clear the values.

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
    #cmd("load"). A system whose only console is a 3270 display needs this time: a client has to be connected
    to the display before the load. Ferrite can also wait for the client by itself (@ug-hercules-first-3270).],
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

There are more commands, for people who look into a system: they show and
change storage and registers, and stop at an address or after each instruction.
@ug-run-debug shows how to work with them. #cmd("docs/reference/commands.md") in
Ferrite's repository describes every command in full.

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
- *Your host shuts down*, or a service manager or a container stops the run
  with SIGTERM. The run ends in the same way. Shut your systems down first.
- *The process is killed*, or your host loses its power. The images then stay as
  they were at that moment. Ferrite puts them in order at the next run, and
  #cmd("ferrite dasd check") tells you what each one needs (@ug-media-volumes).

#idx("exit code of ferrite run")
A script can tell by the exit code of #cmd("ferrite run") that a system was cut
off: it is 4 when your terminal, your host or a SIGTERM ended the run while a
system was still up, and 0 after a #cmd("quit"). The message FE0240W says the
same.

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

== The Log of a Run <ug-run-log>

#idx("log", "of ferrite run")
#idx("run.log")
The window keeps its last 10,000 lines, and they are gone when the run ends. So Ferrite also
writes everything to a file, #cmd("logs/run.log") in the CPC directory: its own messages, what the
console prints, and what you type. You need not switch it on. Each line has the time in front of
it, and #cmd("==>") marks what you typed. This is the beginning of a run, and a piece from the
middle of it:

#shot("ug-run/debug-log", ("*** 2026", "FE0004I"), "…", ("==> c i", end))

The file grows while the CPC runs. Open a second terminal beside the first one, go to the CPC
directory, and follow the file there:

#screen("$ tail -F logs/run.log")

In PowerShell the same is #cmd("Get-Content logs\\run.log -Wait -Encoding UTF8"). You can also open the file in an
editor at any time. An editor such as Notepad shows it as it was at that moment; open it again to
see more. In this way an earlier display of storage stays in view while you go on in the window.

The next run writes on in the same file. When it has 8 MiB, it becomes #cmd("run.log.1"), and a new
one begins.

#note[Passwords can be in this file: those that the system shows at its console, and those that you
type there. Ferrite cannot tell them from other text. Look through the file before you give it to
somebody. If you do not want the log, put #cmd("run_log = false") into the section
#cmd("[diagnostics]") of #cmd("cpc.toml").]

== Debugging a System <ug-run-debug>

#idx("debugging")
With Ferrite you can stop the CPU at an instruction of your choice, look at registers and storage,
go on instruction by instruction, change something, and let the system run again. This section does
all of it once, in VM/370 Community Edition. The example is a small one that you can repeat in a few
minutes: the operator enters #cmd("QUERY TIME"), and we catch the control program, CP, just before
it writes the answer. To follow it, make a CPC as in @ug-vm-vm370 and run it. The addresses in your
system may be others.

What you do here, you do to the whole machine. When the CPU is stopped, every user of VM and
every job of MVS stands still. The clocks go on. So use a system that nobody else needs at the
moment.

=== Short Forms <ug-run-debug-short>

#idx("short forms of commands")
#idx("commands", "short forms")
You type the same few commands again and again when you debug, so these have short forms:

#tab(caption: [Short forms for debugging])[
  #table(columns: (1.35in, 2.1in, 1fr),
    table.header([You type], [It stands for], [What it does]),
    [#cmd("dr 3f750.20")], [#cmd("display storage real")], [Shows storage: X'20' bytes from
      the address 3F750 on.],
    [#cmd("dv"), #cmd("da")], [#cmd("display storage virtual"), #cmd("absolute")], [The same, for the
      other kinds of address.],
    [#cmd("dp"), #cmd("dg"), #cmd("dc"), #cmd("df")], [#cmd("display psw"), #cmd("gpr"), #cmd("cr"),
      #cmd("fpr")], [Shows the PSW, or the general, control or floating-point registers.],
    [#cmd("dk 3f000")], [#cmd("display key")], [Shows storage keys.],
    [#cmd("ar"), #cmd("av"), #cmd("aa")], [#cmd("alter storage real"), #cmd("virtual"),
      #cmd("absolute")], [Changes storage.],
    [#cmd("ak 3f000 F8")], [#cmd("alter key")], [Changes the storage key of a 2K block, here to key F
      with fetch protection.],
    [#cmd("a gpr 0 00000011")], [#cmd("alter gpr")], [Changes registers, here register 0.],
    [#cmd("c i 3f750 real")], [#cmd("compare instruction")], [Stops the CPU at an address.],
    [#cmd("s")], [#cmd("start")], [Lets the CPU go on.],
    [#cmd("h dr")], [#cmd("help")], [Explains a command.],
  )
]

Addresses and lengths are hexadecimal. The length follows the address after a point, as in CP's own
commands; without one you get X'40' bytes. #cmd("stop"), #cmd("rate"), #cmd("dump") and the commands that
end or load a system have no short form.

If you have forgotten what a command takes, ask #cmd("help"), as in #cmd("help dr").

=== Which Kind of Address <ug-run-debug-addresses>

#idx("address", "real, virtual, absolute")
Storage has three kinds of address, and the command says which one you mean:

#deflist(width: 0.9in,
  [Virtual (#cmd("dv"))], [What a program sees that runs with address translation. Nearly everything in
    MVS does, and so does every program in a virtual machine of VM. Ferrite translates the address as the
    CPU would do it at this moment. After a stop these are the addresses of the program that was stopped.],
  [Real (#cmd("dr"))], [What the CPU uses without translation. CP runs in this way, so for CP it is the right
    one. The addresses in channel programs and in page tables are real too.],
  [Absolute (#cmd("da"))], [The place in the storage of the machine. It differs from the real address only in
    the first 4 KiB and in one other block of this size: each CPU has its own prefix, so that two CPUs do not
    share their PSWs at location 0. Take it when you look at the storage of one CPU from another.],
)

#idx("PSW", "reading")
The PSW tells you which one you need. Look at its second digit: with 4 to 7 translation is on, with 0 to 3
it is off. #cmd("000C1000 0003F750") is CP without translation, so you take #cmd("dr").
#cmd("07ED0000 00020034") is a program with translation, so you take #cmd("dv"). This holds for the PSW in EC
mode, which MVS and VM use themselves. The last six digits are the address of the next instruction.

=== Stopping at an Instruction <ug-run-debug-stop>

#idx("address compare", "example of")
#idx("LOCATE command of CP")
First you need an address. CP has a routine that writes a line to a terminal, with the name
DMKQCNWT. In VM/370 Community Edition the command #cmd("LOCATE") tells you where it is. Get the
attention of CP with a slash alone, then ask:

#screen("/
/locate dmkqcnwt")

#shot("ug-run/debug-stop", "DMKQCNWT =")

#cmd("RESIDENT") is good news: this part of CP is always at the same place. A module that is
#cmd("PAGEABLE") can be somewhere else the next time. For other systems take the address from a load map or a
listing.

Now set the compare. Get the attention of CP before that, so that its answer to the attention does not stop the CPU:

#screen("/
c i 3f750 real
/query time")

#shot("ug-run/debug-stop", ("==> c i", end))

#cmd("real") says which kind of address this is. CP is at real addresses, so only CP stops the CPU here.
Without the word the compare takes the address as each program uses it, and it would also stop when a program in some
virtual machine comes to its own address 3F750.

#cmd("FE0236I") says that the CPU has come to the address and has stopped _before_ the instruction there. Now you
can look at everything in peace. For DMKQCNWT register 1 has the address of the text, and register 0 its length.

The first time the length is 0. That is an empty line, and not what we are looking for. #cmd("s") lets CP go
on, and at once it stops again: this time the length is X'24', and the address is F0E908. A compare stays until
you end it, so you will often enter #cmd("s") a few times until the right call comes.

=== Looking, and Going On Step by Step <ug-run-debug-step>

#idx("rate step", "example of")
CP runs without translation, so #cmd("dr") shows the text. After #cmd("rate step") each
#cmd("s") executes one instruction:

#shot("ug-run/debug-step")

There it is, the answer that nobody has seen yet. A display of storage begins at a multiple of 16, and has the
text at the right.

Each step tells you what the CPU has done. Below #cmd("FE0211I") you find the address of the instruction, its bytes, and
the instruction as you would write it in Assembler, with decimal numbers. Then come the registers that it used, and an
arrow where it changed one:

- #cmd("STM") has stored the registers 0 to 11 at 16 bytes behind the address in register 13. That address is
  FFF9F8, as the CPU uses only the last six digits, so they are at FFFA08. #cmd("dr") shows them there.
- #cmd("L") has changed register 12 from 3F750 to 3F5F8.

The PSW in the first line is already that of the next instruction. To repeat a step, press the key Up and then Enter.

While you step, the CPU can never run away: it executes one instruction for each #cmd("s") and nothing
more, wherever the program goes. If an interruption comes between two instructions, the CPU takes it, as it
always does, and the step shows it with a line such as #cmd("external interruption 1004"). You are
then in the interruption handler of the system.

#idx("compare", "after a step")
You need not step through everything. If you know where it becomes interesting, set another compare there, enter
#cmd("rate process") and #cmd("s"), and the CPU runs up to that address.

=== Changing Something <ug-run-debug-alter>

#idx("alter", "example of")
The text is still in storage, and CP has not written it yet. So we can change it. #cmd("ar") takes an address and
the new bytes, in hexadecimal and in EBCDIC; C3D3D6C3 D2407A is #cmd("CLOCK :"):

#shot("ug-run/debug-alter")

#cmd("rate process") ends the steps, and #cmd("s") lets CP run. The compare is still there, so the CPU stops at
the second line of the answer, which has a length of X'36'. This time we change the register: with a length of X'11' CP should write
only the first 17 characters.

Both changes are in what the operator gets. The first line begins with #cmd("CLOCK"), and the second one ends after
the time. You see also how long we have looked at it: the time in front of the line is that of the writing.

#cmd("compare off") ends the compare. #cmd("c") alone lists those that are set. Always end them when you are
done, or the system stops again when nobody expects it.

=== Writing Down Instead of Stopping <ug-run-debug-trace>

#idx("compare", "with trace")
#idx("display trace")
Sometimes a stop is no help: the routine is called a thousand times, or the fault goes away when the
system waits. Put #cmd("trace") at the end of the compare. The CPU then runs on, and Ferrite writes down
the PSW and the general registers each time:

#shot("ug-run/debug-trace")

The registers stand in their order, from 0 to 15. In the last two entries you recognize the two lines of the answer, by their lengths X'24' and
X'36' in register 0.

#cmd("display trace") and a number shows the last entries, up to that number. #cmd("dump") writes the whole trace to a file, here
#cmd("qcn.trace"), beside the storage, the storage keys and the registers of all CPUs
(@ug-trouble-dump). So you can end the run, or let the system go on, and look for the fault later.

#idx("compare", "kinds of")
A compare can wait for something else than an instruction. The most useful one is #cmd("c s"), which stands for
#cmd("compare store"): the CPU stops when it has changed the storage at an address. With it you find out who
destroys a field. The control blocks of CP are at real addresses too, so put #cmd("real") behind the address of one.
#cmd("help compare") shows all kinds.

=== A Program in a Virtual Machine <ug-run-debug-guest>

#idx("guest", "debugging")
#idx("debugging", "a program under VM")
Ferrite is the machine. It knows nothing of the users of VM and does not see which one of them the CPU is working for.
This has consequences when you debug a program under CMS, or a guest system.

The user CMSUSER has a small program, HELLO, whose main routine begins at the address 20034. We set a compare
there, and the user starts the program:

#shot("ug-run/debug-guest", ("==> c i", "PSW 07ED"), ("==> dv", "020050 (absolute"))

The PSW has translation on, so #cmd("dv") shows the program. You recognize it by the name #cmd("MAIN") at the right. In parentheses is
the real address, 9AF030, where CP has put this page. At the real address 20030, which #cmd("dr") shows, there is
something else, a part of CP.

- *A compare without #cmd("real") stops for everybody.* Each virtual machine has an address 20034 of its own. The CPU stops whichever of them
  executes an instruction there, and also for CP itself. Look at the PSW and the storage first to see whether it is your
  program. If not, enter #cmd("s").

- *You can give the real address.* When the program is in storage, #cmd("c i 9af034 real") stops for this
  one page only. It is right until CP moves the page to another place.

- *Steps lead into CP.* While you look, the clocks go on, and a time that CP has set runs out. The next step
  then takes the external interruption for it, and you are in CP:

  #shot("ug-run/debug-guest", "==> rate step", ("==> s", "GPR 12"))

  Enter #cmd("rate process") and #cmd("s"). CP comes back to the program by itself, and in our case
  the CPU stopped at 20034 once more, as the instruction there had not been executed yet. If you have already gone past
  the address of the compare, the program runs on to its end. So set the next compare further on in the program first.

#idx("ADSTOP command of CP")
For a program in one virtual machine, CP's own commands are often the better tool. They stop only this machine,
and nobody else notices. The user loads the program, sets the stop, and starts it:

#screen("load hello
cp adstop 20034
start")

The display then shows #cmd("ADSTOP AT 020034") and #cmd("CP READ"). Here #cmd("display g0-3") shows registers,
and #cmd("begin") goes on. ADSTOP puts an instruction of its own into the program, so the program must be loaded before.
The compare of Ferrite changes nothing in storage, and you can set it at any time. Take it for CP itself, for what
happens between CP and a guest, and wherever CP's commands do not reach.

=== With MVS, and with Two CPUs <ug-run-debug-mvs>

#idx("CPU", "two")
All of this works with MVS too. Take #cmd("dv") there, as MVS runs with translation. What has been said of the virtual machines
holds for its address spaces: the same address is a different place in each of them, except in the areas that all of them share.

MVS/CE has two CPUs. A compare stops the CPU that comes to the address, and the other one runs on. If both are to stand
still, put #cmd("stop all") at the end, as in #cmd("c i c998 stop all"). To look at the second CPU, add #cmd("cpu 1") to
the command, as in #cmd("dg cpu 1"). #cmd("alter") for storage needs all CPUs stopped. @ug-trouble-inside has an example with MVS.
