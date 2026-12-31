#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= VM and Its Guests <ug-vm>

VM/370 gives each of its users a machine of their own. In this machine runs CMS, or a
whole operating system, a _guest_. This chapter shows VM/370 Community Edition from the
load to the shutdown, and what makes its guests fast.

== Running VM/370 Community Edition <ug-vm-vm370>

#idx("VM/370 Community Edition")
Make the CPC once:

#screen("ferrite cpc new VM370CE --from vm370ce --fetch")

Then start it with #cmd("ferrite run VM370CE"). It asks nothing. A few seconds later it is
up:

#shot("ug-vm/run-up", ("DMKCPI966I", end))

The console in the window belongs to the user OPERATOR. #idx("OPERATOR")To give a command
there, get its attention with a slash alone, then type the command behind a slash:

#screen("/
/query names")

*A user's terminal.* Connect a display to the group #cmd("VM"). The port is 3270, unless you made the CPC
with #cmd("--free-ports")\; #cmd("FE0201I") names it:

#screen("c3270 VM@localhost:3270")

Ferrite's own screen comes first. Press Enter, and you see the logo of VM/370:

#shot("ug-vm/logo")

Press Enter again. When the lower right corner shows #cmd("CP READ"), log on, for example with
#cmd("logon cmsuser"). A logon that you type over the logo is lost, without a message. The user
CMSUSER has the password CMSUSER\; you do not see it while you type:

#shot("ug-vm/logon")

The display then shows #cmd("VM READ"). Press Enter once more. CMS starts, and #cmd("Ready;") tells you that
it waits for commands.

#idx("MORE...")
#idx("HOLDING")
The lower right corner of the display tells you what VM expects. This is not what you may
know from MVS:

#tab(caption: [The status of a VM display])[
  #table(columns: (1.2in, 1fr),
    table.header([Status], [What you do]),
    [#cmd("RUNNING")], [Your machine is working, or waits for a command of CMS.],
    [#cmd("CP READ")], [CP waits for a command.],
    [#cmd("VM READ")], [Your program or CMS waits for a line.],
    [#cmd("MORE...")], [The screen is full. Press Clear for the next one.],
    [#cmd("HOLDING")], [You have pressed Enter on a full screen, and it stays until you
      press Clear.],
    [#cmd("NOT ACCEPTED")], [You were faster than VM. Wait, and enter the line again.],
  )
]

In #cmd("c3270"), Clear is Ctrl-C. End your session with #cmd("LOGOFF").

*The shutdown.* #idx("shutdown", "of VM/370")Ask the users to log off, then enter at the
console:

#screen("/
/shutdown")

#shot("ug-vm/shutdown", ("19:27:11", end))

VM stops its CPU with a disabled wait, and #cmd("FE0210W") reports it. That is as it should
be here. Enter #cmd("quit") to end the run.

#idx("warm start")
*After a run that was not shut down*, VM asks at the next load how it is to start:

#screen("Start ((Warm|Force|COLD|CKPT) (DRain) (DIsable) (NOAUTOlo)) or (SHUTDOWN):")

Answer #cmd("/ckpt"). VM then looks for the spool files on its disks and keeps what it finds.
#cmd("/cold") starts too, but throws away all spool files. An empty answer does not help: VM tells you that
it has no data for a warm start, and asks again.

== The Assists for VM <ug-vm-assists>

#idx("assist", "for VM")
#idx("ECPS:VM")
A guest believes that it has the machine for itself. Whenever it uses an instruction that would
affect the others, the real machine interrupts it, and CP does the work in its place. That costs
time, and a guest like MVS uses many of these instructions. For this reason IBM built _assists_
into its machines, which do a part of the work of CP themselves. Hercules knows them as
#cmd("ECPSVM").

Ferrite has them as facilities. The CPC of VM/370 Community Edition has all of them:

#screen("facilities = [\"vm-assist\", \"vm-timer-assist\", \"cp-assist\", \"expanded-vm-assist\"]")

#deflist(width: 1.6in,
  [#cmd("vm-assist")], [Does privileged instructions of a guest, and helps with its virtual
    storage.],
  [#cmd("vm-timer-assist")], [Keeps the interval timer of a guest.],
  [#cmd("cp-assist")], [Does functions of CP itself.],
  [#cmd("expanded-vm-assist")], [Does more of the instructions of a guest.],
)

CP finds the assists at its load. To see whether it uses them, ask at the console:

#shot("ug-vm/assists", ("19:25:50", end))

A system uses them only if its CP was generated for them. The assists for CP must fit it too:
#cmd("cp-assist") is for VM/370, and the CPs of the VM/SP line have #cmd("cp-assist-vmsp"). Do not take the wrong one: it
can damage storage, also that of a guest. The import from Hercules leaves both out, so that you add the
right one (@ug-facilities-systems). Before Ferrite 1.2.2 it installed #cmd("cp-assist") for every #cmd("ECPSVM YES"): look at the
#cmd("facilities") of a CPC that you imported then.
@ug-facilities-assists says what each one does.

== Building the CP Nucleus <ug-vm-nucleus>

#idx("nucleus", "of CP")
#idx("CP", "building")
CP is one program, the _nucleus_, which lies ready to load on a disk. If you change one of its modules, such as the
list of devices DMKRIO, you assemble this module and build the nucleus anew. VM/370 Community Edition has all that
is needed for it, and it takes a few minutes.

#note[A nucleus with a mistake in it does not load. Copy the CPC first (@ug-own-copy), and make the
change in the copy.]

Log on as MAINT (password CPCMS). The first command makes the disks with CP's source and tools available. The second one takes the
disk 094, where the changed modules belong, as the disk A, so that you can write to it:

#screen("vmsetup cp
access 094 a")

Now make your change. For DMKRIO that is #cmd("edit dmkrio assemble"). Then assemble the module:

#screen("vmfasm dmkrio dmkhrc")

It must end with #cmd("DMKRIO TEXT CREATED") and the return code 4, although #cmd("ERROR ASMBLING DMKRIO") stands
above it. The four statements that it counts are the 3375 and 3390 disks of the release, whose types the macro does not know. Any
other message is about your change. Other modules end with #cmd("Ready;") alone.

The nucleus goes the way of a deck of cards: #cmd("vmfload") punches it, the punch leads to your own reader, and you load
from there. So the reader must be empty. #cmd("query reader all") shows what is in it, and #cmd("purge reader all")
deletes all of it. The build leaves its load map in the reader, so do this before each build:

#screen("purge reader all
spool punch *
spool printer *
vmfload cpload dmkhrc
ipl 00c clear")

The last command loads a small program that writes the nucleus to the disk of the system. It is done when it says
#cmd("Nucleus loaded on VM50-1") and CP reports a disabled wait. Log off, shut VM down (@ug-vm-vm370), and start the CPC
again. It loads the new CP.

== VM/370 and the 3274 Control Unit <ug-vm-3274>

#idx("3274", "and VM/370")
#idx("PRG006")
Displays are behind a control unit, the 3274, and there were two kinds of it. The _B unit_ is the older one. The _D unit_ came
later and has more abilities: a program can ask the display for its size and its colors. Ferrite's 3274 is a D
unit unless you say otherwise.

The CP of VM/370 Community Edition does not work with a D unit. It can fail as soon as a display connects, with the message
#cmd("DMKDMP908I") and the code PRG006. Therefore the CPC that #cmd("ferrite cpc new --from vm370ce")
makes has B units, by this entry in #cmd("cpc.toml") for each 3274:

#screen("[control-unit.\"002\"]
model = \"21B\"")

Leave it so, and you need to do nothing. The B unit stays the default until a release of the Community Edition
works with a D unit. If you have imported VM/370 from Hercules, the import has
written these entries with the model 41D, a D unit: change it to 21B. If you made the CPC yourself, add an entry for each
control unit with displays, or change the one that is there. A second entry for the same control unit is an error.
The number is that of #cmd("CUNUMBR") in the IOCP source.

There is one exception: a control unit whose displays belong to a guest that needs a D unit, as for TSO in
@ug-vm-guest. Do not log on to VM itself at those displays.

*If you want a D unit.* #idx("HRC083DK")There are patches that make CP work with one: the update
HRC083DK for the modules HDKD8C and HDKD58, in the issues 188 and 192 of the repository
#link("https://github.com/s390guy/vm370")[s390guy/vm370] on GitHub. They are not in the release V1R1.2 of the Community
Edition. With them, displays of the models 2 to 5 worked on a D unit of Ferrite 1.1.0.

+ Fetch the four files from the issues: for each of the two modules, one of the type AUXHRC and one of the type HRC083DK.

+ Make one deck of them, for example #cmd("patches.deck") in the CPC directory. The first line sends it to MAINT, and
  a line with #cmd(":READ") stands before each file and gives it its name:

  #screen("USERID MAINT
:READ  HDKD8C   AUXHRC   A1
(the lines of this file)
:READ  HDKD8C   HRC083DK A1
(the lines of this file)
:READ  HDKD58   AUXHRC   A1
(the lines of this file)
:READ  HDKD58   HRC083DK A1
(the lines of this file)")

+ Log on as MAINT and empty its reader with #cmd("purge reader all"). A load map from an earlier build would be
  read in place of the deck. Do it now, since later it would delete the deck too.

+ Start the card reader at the console with #cmd("/") and then #cmd("/start 00c"), and put the deck into it with
  #cmd("mount 00C patches.deck").

+ Build the nucleus as in @ug-vm-nucleus. In place of the edit and the one assembly, read the deck and
  assemble both modules:

  #screen("readcard *
vmfasm hdkd8c dmkhrc
vmfasm hdkd58 dmkhrc")

+ Shut VM down and end the run. Only now take the lines #cmd("model = \"21B\"") out of #cmd("cpc.toml"), and start
  the CPC again.

== MVS as a Guest <ug-vm-guest>

#idx("guest", "MVS")
#idx("MVS/CE", "as a guest of VM")
This section puts MVS/CE under VM/370 Community Edition. It is some work, but you do it once. You
need the CPC MVSCE of @ug-first, for its volumes. It is not changed, and it need not run: the
guest writes to shadow files of its own.

Make a new CPC for it, so that the first one stays as it is:

#screen("ferrite cpc new VMMVS --from vm370ce --fetch")

*The disks.* CP knows only the devices that it was generated with, so the volumes of MVS/CE go to
device numbers that CP has for disks of their types. Add them at the end of
#cmd("iocds/A0.iocp"). The X of a continued line must be in column 72:

#screen("         CNTLUNIT CUNUMBR=071,PATH=01,SHARED=N,UNIT=3880,              X
               UNITADD=((40,4))
         CNTLUNIT CUNUMBR=072,PATH=01,SHARED=N,UNIT=3880,              X
               UNITADD=((80,1))
         CNTLUNIT CUNUMBR=073,PATH=01,SHARED=N,UNIT=3990,              X
               UNITADD=((90,1))
         CNTLUNIT CUNUMBR=074,PATH=02,SHARED=N,UNIT=3880,              X
               UNITADD=((40,4))
         IODEVICE ADDRESS=(140,4),UNIT=3350,CUNUMBR=071
         IODEVICE ADDRESS=180,UNIT=3380,CUNUMBR=072
         IODEVICE ADDRESS=190,UNIT=3390,CUNUMBR=073
         IODEVICE ADDRESS=(240,4),UNIT=3350,CUNUMBR=074")

Then add an entry for each volume to #cmd("emio.toml"). This is the first one:

#screen("[device.\"140\"]
backend = \"ckd\"
path = \"../../media/mvsce-4.1.2/DASD/mvsres.3350\"
readonly = true
shadow = \"images/VM1/dasd/mvsres_*.3350\"")

The others differ only in the number and in the name, which is there twice:

#tab(caption: [The volumes of MVS/CE under VM])[
  #table(columns: (1.1in, 1.2in, 1fr),
    table.header([In emio.toml], [For the guest], [File]),
    [#cmd("140")], [150], [#cmd("mvsres.3350")],
    [#cmd("141")], [151], [#cmd("mvs000.3350")],
    [#cmd("142")], [152], [#cmd("page00.3350")],
    [#cmd("143")], [153], [#cmd("spool1.3350")],
    [#cmd("180")], [180], [#cmd("pub000.3380")],
    [#cmd("190")], [190], [#cmd("pub001.3390")],
    [#cmd("240")], [250], [#cmd("smp000.3350")],
    [#cmd("241")], [251], [#cmd("work00.3350")],
    [#cmd("242")], [252], [#cmd("work01.3350")],
    [#cmd("243")], [253], [#cmd("syscpk.3350")],
  )
]

*The displays.* TSO of MVS/CE needs displays behind a 3274 of the newer kind. In
#cmd("cpc.toml") change the model of the control unit 010, and only of this one, to
#cmd("41D"). Its displays are 1C0 to 1CF.

#cmd("ferrite cpc check VMMVS") tells you whether all of this fits together.

*The user.* #idx("USER DIRECT")#idx("directory of VM")VM has a directory of its users. The guest is
one more user, with 16 MiB of storage and with the volumes at the numbers that MVS/CE expects. Put
its entry into the file #cmd("mvsce.deck") in the CPC directory. The first line sends the deck to
the user MAINT:

#screen("USERID MAINT
USER MVSCE MVSCE 16M 16M G
 OPTION ECMODE
 IPL 150
 CONSOLE 009 3215
 SPOOL 00C 3505 A
 SPOOL 00D 3525 A
 SPOOL 00E 1403 A
 SPOOL 00F 3211 A
 SPOOL 015 1403 A
 DEDICATE 150 140
 DEDICATE 151 141
 DEDICATE 152 142
 DEDICATE 153 143
 DEDICATE 180 180
 DEDICATE 190 190
 DEDICATE 250 240
 DEDICATE 251 241
 DEDICATE 252 242
 DEDICATE 253 243
 SPECIAL 400 3270
 SPECIAL 401 3270")

Start the CPC with #cmd("ferrite run VMMVS"). When VM is up, start its card reader at the console,
with #cmd("/") and then #cmd("/start 00c"). Then put the deck into it:

#screen("mount 00C mvsce.deck")

Now log on as MAINT, with the password CPCMS, and press Enter until you
see #cmd("Ready;"). These commands read the deck, keep a copy of the directory, add the entry and
put the new directory into use:

#screen("readcard mvsce direct
copyfile user direct a user directbk a
copyfile mvsce direct a user direct a (append
direct user")

The last one must answer #cmd("EOJ DIRECTORY UPDATED AND ON LINE"). Enter #cmd("logoff").

*The load.* Press Enter until you see #cmd("CP READ") again, and log on as MVSCE with the password MVSCE. VM loads
MVS at once, and your display is now the console of MVS:

#shot("ug-vm/guest")

Press Enter to answer IEA101A. The messages of MVS fill the screen several times\; press Clear each
time you see #cmd("MORE..."). MVS is up at #cmd("IKT005I"). That VTAM cannot allocate most
of its displays is right: the guest has only two, 400 and 401.

At this console you type commands of MVS without a slash, such as #cmd("d a,l"). A command for CP
begins with #cmd("#cp"), such as #cmd("#cp query time").

If you close the client of this display, VM disconnects MVSCE. Log on again as MVSCE and enter
#cmd("begin")\; MVS goes on.

*TSO.* Connect a second display, one of those behind the control unit 010:

#screen("c3270 1C8@localhost:3270")

Press Enter, and instead of a logon enter #cmd("dial mvsce"). VM connects you to the display 400 of
the guest. Press Enter once more, and you see the logon screen of MVS/CE.

*The shutdown.* #idx("shutdown", "of a guest")The procedure SHUTDOWN of MVS/CE does not work here. It
gives its last commands to Ferrite, and under VM they go to CP, which does not know them. Shut MVS
down by hand. End your jobs and servers first. Then enter one command after the other at its
console, each when the answer to the last one has come:

#tab(caption: [Shutting down MVS/CE as a guest])[
  #table(columns: (1.4in, 1fr),
    table.header([Command], [Go on when you see]),
    [#cmd("p tso")], [#cmd("$HASP395 TSO      ENDED")],
    [#cmd("z net,quick")], [#cmd("$HASP395 NET      ENDED")],
    [#cmd("$p")], [#cmd("$HASP000 SYSTEM DRAINING")],
    [#cmd("$pjes2")], [#cmd("$HASP085 JES2 TERMINATION COMPLETE")],
    [#cmd("z eod")], [#cmd("IEE334I HALT     EOD SUCCESSFUL")],
    [#cmd("quiesce")], [#cmd("CP ENTERED; DISABLED WAIT PSW '000A0000 00000CCC'")],
  )
]

Then #cmd("logoff") ends the guest. VM goes on, and you shut it down as in @ug-vm-vm370.

== Known Traps <ug-vm-traps>

Most of these are the behavior of the systems, not of Ferrite. If you meet one, you know
where to look.

*VM/370 Community Edition can stop with DMKDMP908I and PRG006 after a display connects.* It does
not happen each time. Its CP cannot work with a 3274 of the newer kind, a D unit. A CPC that you
imported or made yourself has one unless you changed it.
@ug-vm-3274 tells how to change it.

*An MVS 3.8j guest stops at its load with wait state 064, with the facility
#cmd("storage-key-4k-byte-block").* #idx("wait state", "064")A newer CP than that of VM/370 can then
change to another use of the storage keys, which MVS 3.8j does not know. Leave the facility out for a CPC
with such a guest. Ferrite does not install it by itself.

*A line that you type for CP goes to a guest.* This happens when CMS or another guest runs at the
terminal. At the console in the window begin the line with #cmd("#cp"), as in
#cmd("/#cp query names"). On a display press the key PA1, and CP reads.
