#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Connections <ug-connect>

This chapter is about everything that goes through the network: displays,
terminals, TCP/IP for the programs of a system, and lines to other systems. The
last section belongs to all of them. Read @ug-connect-security before you let another
host reach your CPC.

== The Ports of a CPC <ug-connect-ports>

#idx("port", "of a CPC")
A real machine had cables. A CPC has TCP ports. MVS/CE uses these:

#tab(caption: [Ports of a CPC with MVS/CE])[
  #table(columns: (0.7in, 1fr, 1.7in),
    table.header([Port], [For], [Set in]),
    [3270], [3270 displays, and typewriter terminals], [#cmd("cpc.toml"), #cmd("[tn3270]")],
    [9950], [the Support Element], [#cmd("cpc.toml"), #cmd("[se]")],
    [3505], [card decks in text, reader 00C], [#cmd("emio.toml"), #cmd("00C")],
    [3506], [card decks in EBCDIC, reader 01A], [#cmd("emio.toml"), #cmd("01A")],
    [1175], [the line to an NJE partner], [#cmd("emio.toml"), #cmd("602")],
    [2121], [the FTP server of MVS/CE, once it runs], [MVS/CE itself],
  )
]

Another system has other ports. The messages #cmd("FE0201I") and #cmd("FE0202I") name
those for displays and card decks when the CPC starts.

If you run several CPCs, each needs ports of its own. #cmd("--free-ports") looks after
that when you make the CPC (@ug-own-second).

== 3270 Displays <ug-connect-tn3270>

#idx("display", "names")
#idx("LU name")
#idx("TN3270")
Any client that speaks TN3270 will do, such as #cmd("c3270"), #cmd("x3270") or
#cmd("wc3270"). All connect to one port. Which display of the system they get depends
on the name that they ask for. Most clients take this name, the _LU name_, in front
of the address:

#screen("c3270 TSO@localhost:3270")

There are four ways to ask:

#deflist(width: 1.3in,
  [No name], [The first free display that has no name of its own.],
  [A group], [The first free display of this group. As #cmd("ferrite cpc new") makes them, MVS/CE
    has the group #cmd("TSO"), TK5 has #cmd("VTAM") and #cmd("TCAM"), and VM/370 Community Edition
    has #cmd("VM").],
  [A device number], [This one display, for example #cmd("400@localhost:3270").],
  [A name of its own], [The display with this name. The console of MVS/CE and TK5 is
    #cmd("CONSOLE"). A display with such a name is reserved: only a client that asks for
    it by name gets it.],
)

If no display of the name is free, the client gets a line of text that says so, and the
connection ends.

You find names and groups in #cmd("emio.toml"), and you can choose your own there:

#screen("[device.\"010\"]
backend = \"tn3270\"
lu = \"CONSOLE\"

[device.\"400\"]
backend = \"tn3270\"
group = \"TSO\"")

A CPC that you have imported from Hercules has the groups that its Hercules configuration names,
and no others. With that of VM/370 Community Edition these are #cmd("MOD2") and #cmd("MOD4"), and
there is no #cmd("VM").

A display without an entry in #cmd("emio.toml") takes clients as well. It then has only
its number. The configuration of TK4- is an example: its TCAM displays are the group
#cmd("TCAM"), but those of VTAM, 0C0 to 0C6, are in no group. You get them with their
number, or without a name.

#idx("menu of the displays")
*The menu.* To see all displays and which of them are in use, ask for the name
#cmd("MENU"):

#shot("ug-connect/menu")

Type a name, a group or a number, and press Enter. To come back from the display to the
menu, send the key that telnet calls _Interrupt Process_. With #cmd("c3270") press #cmd("Ctrl-]")
and enter #cmd("Interrupt()").

#idx("display", "model")
*The size of the screen.* A display in the IOCP source is a certain model, and the system
writes for its size. The displays for TCAM on TK5 are of model 4, with 43 lines. Give your
client the same model:

#screen("c3270 -model 3279-4 TCAM@localhost:3270")

#idx("TCAM")
The window of your terminal must have at least 43 lines. With fewer, #cmd("c3270") connects as a
model 2 without telling you, and TSO ends your session soon after the logon. The logon at TCAM is
not that of VTAM either: press Enter at the welcome screen, and #cmd("IKJ54012A ENTER LOGON -")
appears. Type the logon over it, erase the rest of the line with the key Erase EOF, which is
Ctrl-A and then Ctrl-F in #cmd("c3270"), and press Enter. Enter #cmd("LOGOFF") before you close
the client, or the next one at this display finds your session as you left it.

== Typewriter Terminals over Telnet <ug-connect-telnet>

#idx("telnet")
#idx("typewriter terminal")
#idx("1052")
Before there were displays, a terminal was a typewriter. VM/370 Community Edition has
one at 00A, a 1052. You reach it with #cmd("telnet"), on the port of the displays. The
operator has to give #cmd("/enable all") once after the load. Then connect:

#shot("ug-connect/telnet", ("$ telnet", "Community Edition V1"), ("Ready;", "CMS191"), ("MNT19E", "LOGOFF AT"))

Work with it as with a terminal of the time: you type a line and press Enter, and the
system types its answer below. When it asks for a password, it first types over the place
where the password will stand, to hide it on paper. On your screen it can be read.

Such a terminal is a device with the backend #cmd("telnet") in #cmd("emio.toml"). It can
have a name and a group, as a display can.

#idx("2703")
#idx("2741")
Ferrite also has the lines of a 2703 transmission control, for a Teletype or an IBM 2741,
each group of lines with a port of its own. Your system must be generated for them. The
backend is #cmd("telnet-line")\; #cmd("docs/reference/configuration.md") describes its keys.

== TCP/IP for MVS <ug-connect-tcpip>

#idx("TCP/IP")
MVS 3.8j is older than TCP/IP. There are two ways in which its programs can use the network
of your host nevertheless.

#idx("FTP")
#idx("tcpip", "facility")
*An instruction that Hercules introduced.* Programs such as the FTP and HTTP servers of
MVS/CE and TK5 use it. The facility #cmd("tcpip") (@ug-facilities-host) switches it on, and the templates of
these systems have it. There is nothing to set up. Start the FTP server of MVS/CE at the
command line:

#screen("/S FTPD")

When it says that it is ready, connect from your host, with your userid of TSO:

#shot("ug-connect/ftpd")

#cmd("/P FTPD") ends the server, and the shutdown of MVS/CE does too.

This is also a good way to bring data sets into MVS and out of it. A server opens its port
on your host itself. #cmd("bind") in the section #cmd("[tcpip]") of #cmd("cpc.toml") says
at which address:

#screen("[tcpip]
bind = \"127.0.0.1\"")

#note[Leave this line in. Without it, the servers of the system can be reached from every
host in your network. A CPC that you have imported from Hercules does not have the line: add
it. And any program in the system can open connections to the
outside, as if it ran on your host with your userid.]

#idx("CTCI")
*A TCP/IP stack in the system.* If you have such a stack, it expects a pair of devices that
carry IP packets. With Hercules that is #cmd("CTCI"), and Ferrite has the same. It needs no
privileges on your host, and nothing to install. Put two devices into the IOCP source, for
example 500 and 501 on a control unit with #cmd("UNIT=CTCA"), and connect them in
#cmd("emio.toml"):

#screen("[device.\"500\"]
backend = \"ctci\"
network = \"lan\"

[device.\"501\"]
backend = \"ctci\"
network = \"lan\"

[network.lan]
guest = \"192.168.200.1\"
host = \"192.168.200.2\"
forward = [\"tcp:2221:21\"]")

The addresses are only for the way between the system and Ferrite. In the stack, #cmd("guest")
is the address of the system, and #cmd("host") is its gateway and name server. The stack
reaches your host at this address, and other hosts through it, with TCP and UDP. Nobody reaches the system
from outside, except by a port that you name in #cmd("forward"). In the example port 2221 of
your host leads to port 21 of the system. (2121 would take the port from the FTP server of
MVS/CE.)

#note[At the address #cmd("host") a program in the system reaches the services that your host
offers only to itself, at 127.0.0.1.]

== Channel-to-Channel between Two CPCs <ug-connect-ctca>

#idx("channel-to-channel adapter")
#idx("CTCA")
A channel-to-channel adapter joined two machines directly. Each saw the other one as a
device. To connect two CPCs with one, give both of them a device for it in the IOCP source,
on a channel path that they have:

#screen("         CNTLUNIT CUNUMBR=050,PATH=05,SHARED=N,UNIT=CTCA,              X
               UNITADD=((00,1))
         IODEVICE ADDRESS=500,UNIT=CTCA,CUNUMBR=050")

In #cmd("emio.toml") one of the two waits for the other:

#screen("[device.\"500\"]
backend = \"ctca\"
listen = 5000")

and the other one connects:

#screen("[device.\"500\"]
backend = \"ctca\"
connect = \"127.0.0.1:5000\"")

Start them in any order. #cmd("FE0217I") tells on both sides that the connection is there,
and #cmd("FE0218W") that it is lost:

#shot("ug-connect/ctca", ("FE0217I device 500: ctca connected", "FE0217I"))

That was the side with #cmd("connect"). The other one, after its partner has ended and started again:

#shot("ug-connect/ctca", ("FE0218W", "FE0217I"))

The side that connects tries again every second until the other one is there. If the CPCs are on two hosts,
the one that waits needs #cmd("bind") with an address that the other one can reach.

The systems must know the device too, and a program in each of them must use it. The
adapter alone moves nothing.

#idx("CTCT")
There is a second kind, #cmd("ctct"), which carries plain streams of bytes over TCP. The
configuration of TK5 has it at 610 and 611, for the debugger MVSDDT.

== Channel-to-Channel to Hercules <ug-connect-ctce>

#idx("CTCE")
#idx("Hercules", "connecting to")
The machine at the other end can also run on Hercules. There the adapter is called
#cmd("CTCE"), and Ferrite has a backend of this name for its own end:

#screen("[device.\"500\"]
backend = \"ctce\"
lport = 30880
rhost = \"127.0.0.1\"
rport = 30882")

#cmd("lport") is the port at which this end waits, #cmd("rhost") and #cmd("rport") are the
address of the other end. In the configuration of Hercules the same connection stands the
other way round:

#screen("0500 CTCE 30882 127.0.0.1 30880")

If Hercules runs on another host, add #cmd("bind") here too, with an address of your host that it
can reach.

Between two CPCs of Ferrite take #cmd("ctca"), not #cmd("ctce").

== NJE over TCP <ug-connect-nje>

#idx("NJE")
#idx("NJE38")
#idx("TCPNJE")
With NJE, systems send each other files, jobs and messages. NJE38 brings it to MVS 3.8j, and
MVS/CE has it. For NJE38 the partner is at the end of a leased line. Ferrite carries the line
over TCP, as Hercules does with its #cmd("TCPNJE"), so the partner can run on Ferrite or on
Hercules. It can also be a VM whose RSCS has a link of this kind.

On MVS/CE the line is the device 602. In #cmd("emio.toml") you find the values of the
release, which are only an example:

#screen("[device.\"602\"]
backend = \"tcpnje\"
lnode = \"SYSA\"
rnode = \"SYSB\"
lport = 1175
rhost = \"10.10.10.10\"
rport = 1175")

#deflist(width: 1in,
  [#cmd("lnode")], [The name of your end of the line.],
  [#cmd("rnode")], [The name of your partner's end.],
  [#cmd("lport")], [The port at which your partner reaches you.],
  [#cmd("rhost")], [Your partner's host.],
  [#cmd("rport")], [The port at which you reach your partner.],
)

Agree on the values with your partner. What is #cmd("lnode") for you is #cmd("rnode") for
them, and the ports change places as well. If the partner is on another host, add
#cmd("bind") with an address of your host that they can reach.

The nodes have names in NJE38 too, in the member #cmd("NJE38C00") of
#cmd("SYS2.PARMLIB"). In the release it has these two statements for them, your node and the
link to your partner:

#screen("LOCAL MVSA     DEFUSER IBMUSER
LINK  MVSB     LINE 602   AUTO YES   BUFF 1012")

They need not be the names of the line. But they must be the partner's names the other way
round: if your partner runs MVS/CE as well, one of you has to exchange #cmd("MVSA") and
#cmd("MVSB"). If both have the same, the line connects and is dropped again
(#cmd("NJE902E")). If your partner is a VM with RSCS, use the names of the nodes for the line
as well.

Start NJE38 on both sides:

#screen("/S NJE38")

#cmd("NJE142I") says that the line is connected, and #cmd("NJE905I") that the partner has
signed on. For a first try, ask the partner for the time:

#screen("/F NJE38,CMD MVSB D T")

The answer begins with #cmd("From MVSB:").

Ferrite waits at #cmd("lport") only while NJE38 is running. #cmd("FE0217I") tells when it
begins to wait, and when the partner is there.

== Security: What Others Can Reach <ug-connect-security>

#idx("security")
#idx("bind")
What Ferrite offers is open on your own host only, at #cmd("localhost"), unless you change
it. That means every user of this host: if others work on it, they reach the displays, the card
readers and the device server as you do. Only the Support Element asks for a token. And there is
one exception.

*The exception: servers in the system.* With the facility #cmd("tcpip"), a program in the system
opens a port as if it ran on your host, and most ask for all addresses of the host. So the FTP
server of MVS is open to your whole network, unless #cmd("cpc.toml") has these lines:

#screen("[tcpip]
bind = \"127.0.0.1\"")

The templates of MVS/CE and TK5 have them. A CPC that you have imported from Hercules, or
written yourself, does not.

Think before you open anything else. These systems come from a time when nobody could dial in
from anywhere, their userids and passwords are in public documents, and what goes over
the connections is not encrypted.

#tab(caption: [What somebody can do who reaches a port])[
  #table(columns: (1.6in, 1fr),
    table.header([Port], [What it gives them]),
    [3270 displays], [Every free display and typewriter terminal. #cmd("CONSOLE") is one of them,
      and with it goes the operator's authority over the system. #cmd("MENU") shows which there
      are, and which are in use.],
    [lines of a 2703 (#cmd("telnet-line"), #cmd("bsc-line"))], [A terminal or a line of the
      system. TK4- and TK5 have several from the start.],
    [card decks], [Jobs in your system. Where it wants a userid and a password on the
      #cmd("JOB") statement, those of the releases are in public documents too.],
    [Support Element], [Nothing without the token. With it, everything: the CPC, its
      configuration and its console.],
    [device server], [Reading and writing of each disk that it serves. These are the
      disks that #cmd("devices") names. Without it they are all disks of a control unit
      with a channel switch, and all disks on a 3990, volumes of the system among them
      (@ug-media-shared).],
    [NJE line], [The place of your partner, for anybody who knows the two names of the line,
      and those of the release are public: files, jobs, commands and messages from a node that
      your system trusts.],
    [channel-to-channel adapter], [The place of the other machine. #cmd("ctca") takes anybody, and
      #cmd("ctce") anybody who gives the right port number. #cmd("ctct") takes only the partner's
      host and port.],
    [servers in the system, also by #cmd("forward")], [What the system lets their users do.],
  )
]

#idx("ssh")
*The good way out is* #cmd("ssh"). Leave all ports as they are, and let the users open a tunnel to your host, as in
@ug-se-remote. The network then sees only #cmd("ssh"), which encrypts the connection and asks who
is there. But whoever may open a tunnel reaches every port at 127.0.0.1 with it, unless you limit
that in the configuration of #cmd("ssh"). So give this only to users whom you trust with all of it.

#idx("host_names")
*If a tunnel is not possible*, open only the one port that you need, only at the address of a
network that you trust, and never to the Internet. For the 3270 displays change
#cmd("cpc.toml") like this, with the address of your host:

#screen("[tn3270]
port = 3270
bind = \"192.168.1.10\"")

The displays are then at this address only. On the host itself it is
#cmd("c3270 192.168.1.10:3270") from now on, no longer #cmd("localhost").

For the Support Element change #cmd("listen"). If clients reach your host by a name, add it, since
the Support Element refuses a name that it does not know:

#screen("[se]
listen = \"192.168.1.10:9950\"
host_names = [\"thehost\"]")

The Support Element warns you at its start (#cmd("FE0802W")): everybody in this network can now
read along, the token included.

#idx("diag8")
*The other direction* is worth a thought too: what a program in the system can do to your host.
With the facility #cmd("tcpip"), or through a CTCI network, it can use the network as you can, and
reach what your host offers only to itself. With #cmd("diag8") it can give
Ferrite commands, and if #cmd("shell = true") is set in the section #cmd("[diag8]"), it can run any
command on your host with your userid. Set that only for a system whose users you all trust.
