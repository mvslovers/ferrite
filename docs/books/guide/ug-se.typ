#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= The Support Element and ferritectl <ug-se>

#idx("Support Element")
#idx("ferritectl")
A mainframe has a Support Element (SE), a small computer inside its frame that
powers it on, loads it and watches over it. A CPC of Ferrite can have one too.
It is the program #cmd("ferrite se"). You give it your orders with
#cmd("ferritectl"), from any terminal, one command at a time.

== Why a Support Element <ug-se-why>

With #cmd("ferrite run") the CPC, its console and your terminal are one. With a
Support Element they are three:

- *The CPC runs in a process of its own.* It goes on when you close your
  terminal, and even when the Support Element ends.
- *Any number of people and programs can operate it*, one after the other or at
  the same time.
- *You can operate it from another computer.*
- *It keeps records*: the last lines of the console, a log of everything that
  was asked of it, and the messages about the hardware.

Use #cmd("ferrite run") to try something out and to work at the console. Use a
Support Element for a system that is to stay up. It is the same CPC directory,
so you can change between the two whenever the CPC is off.

#note[With #cmd("ferrite run") and the option #cmd("--api") you have both: the
window, and a Support Element for as long as the run lasts. #cmd("ferritectl")
can then watch the CPC and give commands, but powering on and loading stay with
the window.]

== Starting the Support Element <ug-se-start>

#idx("ferrite se")
Each CPC has its own Support Element. Start it with the name of the CPC, in a
terminal of its own:

#shot("ug-se/se-start")

It listens at port 9950 of your host, for programs on this host only. In a terminal the
last line shows the token itself, not the name of its file. The CPC has
no power yet. A Support Element that you end with Ctrl-C leaves its CPC running,
and finds it again when you start it the next time. A script that it runs at that
moment ends with it, so do not end it during a load script or a shutdown. The list
of its jobs begins anew.

#idx("token", "of the Support Element")
The Support Element makes a _token_, a kind of password, at its first start, and
keeps it in the file #cmd("se.token") of the CPC directory. As long as you work
on the same host and under the same user, #cmd("ferritectl") reads it there, and
you need not think of it. Whoever has the token can operate the CPC, so keep the
file to yourself.

If you have more than one CPC, give each Support Element a port of its own, in
its #cmd("cpc.toml"):

#screen("[se]
listen = \"127.0.0.1:9951\"")

The 3270 displays and the card readers have ports as well, which two CPCs cannot
share either. @ug-own-second shows how Ferrite chooses all of them for you.

== Activating, Watching and Deactivating a CPC <ug-se-activate>

#idx("ferritectl list")
Open another terminal. #cmd("ferritectl list") shows the CPCs whose Support
Element runs:

#shot("ug-se/list-off")

#idx("ferritectl activate")
*Activate* does all that is needed to bring a system in: it powers the CPC on,
does the power-on reset, and loads.

#shot("ug-se/activate")

#cmd("ferritectl") waits until the job has ended and tells you how. MVS now asks
its first question at the console. Answer it from here:

#shot("ug-se/reply")

With a load script (@ug-run-scripts) you need not do this.

#idx("ferritectl status")
*Status* shows the CPC, its image and the CPUs:

#shot("ug-se/status")

#cmd("UTIL%") is how busy a CPU was in the last second.

#idx("ferritectl deactivate")
*Deactivate* powers the CPC off. Shut the system down first, as you would in
the window. While a system is up, the Support Element refuses:

#screen("$ ferritectl deactivate MVSCE
ferritectl: refused: 409 system-operating: a system is up: a CPU operates and
is not in a disabled wait; power off with force to end it")

#cmd("--force") does it all the same, and the system is cut off.

#note[Under a Support Element the shutdown of MVS/CE, TK4- and TK5 brings the
system down but leaves the power on. The #cmd("quit") at the end of their
scripts ends the script only. Deactivate the CPC afterwards. If the script has not
quite ended by then, #cmd("ferritectl jobs") shows it as cancelled. This is no
fault.]

#idx("CPC", "name of")
You may type the name of the CPC in small letters, and leave it out in commands
that only show something, as long as #cmd("ferritectl") knows one CPC alone.

== Following a Console and Giving Commands <ug-se-console>

#idx("ferritectl console")
#cmd("ferritectl console") shows the last lines of the system's console:

#shot("ug-se/console", ("$ ferritectl", "IEA000I 412"), ("IEA000I 41C", end))

With #cmd("--follow") it goes on and writes each new line as it comes, until you
press Ctrl-C. Leave it running in a window beside the one in which you type.

#idx("ferritectl do")
#cmd("ferritectl do") takes the commands of #cmd("ferrite run")
(@ug-run), and the lines for the system with their slash. With #cmd("--show")
it waits a moment for the answer and prints it:

#shot("ug-se/do-show")

Your shell sees the command first. Put it into double quotes if it has characters
that the shell takes for itself, as the quotes of this one:

#screen("$ ferritectl do MVSCE \"/S SHUTDOWN,TYPE='SHUTFAST'\"")

The 3270 displays are where they were, at the port 3270.

#shot("ug-se/consoles-devices", ("$ ferritectl consoles", "010 "), ("103 ", "152 "), ("401 ", "402 "), "602")

#idx("ferritectl consoles")
#idx("ferritectl devices")
#cmd("ferritectl consoles") lists the consoles that print lines, and
#cmd("ferritectl devices") every device of the CPC, whether it is ready, and
which tape, deck or image is in it.

== Jobs, Messages and the Log <ug-se-jobs>

#idx("ferritectl jobs")
What takes time runs as a job of the Support Element: an activation, a load, a
script, a power-off. One job at a time may work on a CPC. While it runs, others
are refused, and the message names it. Only a deactivation is not: it ends the
running job, which is then shown as cancelled.

#shot("ug-se/jobs-log-messages")

#idx("ferritectl log")
#idx("ferritectl messages")
#idx("hardware messages")
#deflist(width: 1.75in,
  [#cmd("ferritectl jobs")], [The jobs of this Support Element since its start. To end job 3, if it is a
    script, enter #cmd("ferritectl cancel MVSCE 3").],
  [#cmd("ferritectl log")], [What the Support Element was asked, from which address,
    and what came of it, and the messages of the CPC. The log is a file,
    #cmd("logs/se.log") in the CPC directory, and outlives the Support Element.
    There, and with #cmd("--plain"), it has the user as well.],
  [#cmd("ferritectl messages")], [The hardware messages: warnings and errors
    of the CPC that somebody should look at. They stay until you delete them.],
)

#cmd("ferritectl list") shows how many hardware messages a CPC has. On a good
day it is 0.

#idx("lockout of disruptive tasks")
To protect a CPC from a careless command, lock it:

#screen("$ ferritectl lockout MVSCE on
MVSCE: disruptive tasks locked out")

#cmd("ferritectl") then sends nothing that would end the system, such as a load
or a deactivation. It does not look at lines for the system itself: a
#cmd("/Z EOD") still goes through, and so does the stop of a single CPU.
#cmd("lockout MVSCE off") takes the lock away. It is a guard
against mistakes, not against people: everybody who has the token can take it
off.

== Changing Media While the System Runs <ug-se-media>

#idx("ferritectl media")
You mount and unmount tapes and decks as in the window:

#screen("$ ferritectl do MVSCE mount 00C hello.jcl")

The file must be in the CPC directory. From another computer you put it there
first:

#screen("$ ferritectl media MVSCE put cpc/hello.jcl hello.jcl --create
$ ferritectl do MVSCE mount 00C hello.jcl")

The first name says where the file goes: #cmd("cpc/") is the CPC directory,
#cmd("shared/") the media library that all CPCs of this host share
(@ug-media-library). #cmd("--create") makes sure that no other file of this name
is written over.

#cmd("ferritectl media MVSCE list") shows the files and which device holds each
of them. #cmd("media MVSCE get") fetches one, but not while a device has it. So
you get a printer's file once the CPC is off:

#screen("$ ferritectl media MVSCE get cpc/printers/prt00e.txt --out prt00e.txt")

== Operating from Another Host <ug-se-remote>

#idx("Support Element", "from another host")
#idx("ssh")
The Support Element listens on its own host only, and it should stay so: what
goes over the network is not encrypted, the token included. Let #cmd("ssh") carry
the connection.

+ On your computer, open a tunnel to the host of the CPC, and leave it open:

  #screen("$ ssh -N -L 9950:localhost:9950 -L 3270:localhost:3270 you@thehost")

  The first port is for the Support Element, the second one for the 3270
  displays.

+ On the host of the CPC, show the token:

  #screen("$ cat ~/.local/share/ferrite/cpcs/MVSCE/se.token")

+ On your computer, log in, and paste the token when you are asked. Nothing
  appears while you paste it:

  #screen("$ ferritectl login localhost:9950")

#idx("ferritectl login")
#cmd("ferritectl") keeps the address and the token, and knows the CPC by its
name from now on. All commands work as on the host itself, as long as the tunnel
is open. #cmd("ferritectl logout MVSCE") forgets both.

Other users of your computer can reach the tunnel too. While it is down, one of
their programs could take its port, and would get the token with your next command.
On a computer that you share, log out before you close the tunnel.

A second host needs its own tunnel, from another port of your computer, as with
#cmd("-L 9951:localhost:9950"). If its CPC has the same name as the first one, give
it another name on your computer:
#cmd("ferritectl login localhost:9951 --as TEST").

If you think that somebody else has the token, start the Support Element once with
#cmd("--new-token") and log in again.

@ug-connect-security tells what to do if a tunnel is not possible.

== Using ferritectl in a Script <ug-se-script>

#idx("ferritectl", "in shell scripts")
#idx("exit code of ferritectl")
#cmd("ferritectl") tells your shell script by its exit code what has become of a
command:

#tab(caption: [Exit codes of ferritectl])[
  #table(columns: (0.6in, 1fr),
    table.header([Code], [Meaning]),
    [0], [Done. For a job: it has ended well.],
    [1], [Refused, by the Support Element or, under a lockout, by
      #cmd("ferritectl")\; or the job failed, or there was an error among its
      messages.],
    [2], [The command is wrong. Nothing was sent.],
    [3], [The Support Element was not reached. Nothing was done.],
    [4], [Sent, but no answer came. Look at the state before you try again.],
    [5], [The answer was not one of a Support Element.],
  )
]

With #cmd("--plain") the result is one record in a line, the fields separated by
tabs. With #cmd("--json") it is JSON.

This script brings MVS/CE up:

#screen("#!/bin/sh
# Bring MVS up: activate, and answer its first question.
ferritectl activate MVSCE || exit 1
ferritectl do MVSCE /")

This one shuts it down. It tries the deactivation until the Support Element no
longer refuses it, that is, until MVS is down:

#screen("#!/bin/sh
# Shut MVS down, wait until it is down, and power the CPC off.
ferritectl do MVSCE \"/S SHUTDOWN,TYPE='SHUTFAST'\" || exit 1
for i in $(seq 60); do
  sleep 5
  ferritectl deactivate MVSCE 2>/dev/null && exit 0
done
echo \"MVSCE is still up after 5 minutes\" >&2
exit 1")

== Starting and Stopping without an Operator <ug-se-unattended>

#idx("systemd")
#idx("service, Ferrite as a")
On Linux, #cmd("systemd") can run the Support Element as a service of your user.
Write the file #cmd("~/.config/systemd/user/ferrite-mvsce.service"):

#screen("[Unit]
Description=The Support Element of MVSCE

[Service]
ExecStart=%h/.local/bin/ferrite se MVSCE
KillMode=process

[Install]
WantedBy=default.target")

The line #cmd("KillMode=process") matters. Without it #cmd("systemd") ends the
CPC together with the Support Element, and MVS is cut off. With it the CPC goes on
when you stop or restart the service, and the Support Element takes it over
again. After an upgrade of Ferrite restart the service before you activate the CPC
(@ug-install-upgrade-new):

#screen("$ systemctl --user daemon-reload
$ systemctl --user enable --now ferrite-mvsce")

#cmd("systemd") starts the services of a user at the first login, and ends all that is
left of the user after the last logout, the CPC too. Tell it once to keep them from
the boot of the host on:

#screen("$ loginctl enable-linger")

The service starts the Support Element, not the system. Use the scripts of
@ug-se-script for that.

#note[A service cannot shut your system down for you. Shut it down and
deactivate the CPC before you shut down the host.]

== Writing Your Own Client <ug-se-client>

#idx("SE API")
#cmd("ferritectl") does nothing that your own program could not do. The Support
Element is an HTTP server. Its interface, the _SE API_, is described in OpenAPI
form in #cmd("docs/se-api/openapi.yaml") of Ferrite's repository, from which
tools can generate a client in many languages. A first request with
#cmd("curl"):

#screen("$ cd ~/.local/share/ferrite/cpcs/MVSCE
$ curl -H \"Authorization: Bearer $(cat se.token)\" http://127.0.0.1:9950/api/v1/cpcs")

Every request but the one for the version needs the token. Events, such as the
lines of the console, come over a WebSocket.

The interface stays compatible through every version 1.x of Ferrite. It can gain
fields and events, so let your program pass over those that it does not know.
