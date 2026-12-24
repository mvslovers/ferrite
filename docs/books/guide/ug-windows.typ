#import "../bookmaster/bookmaster.typ": *

= Ferrite on Windows <ug-windows>

#idx("Windows")
Ferrite does on Windows what it does on Linux. Everything in this book holds there too, except for
what this appendix names. @ug-install-windows shows how to install it.

== The Shell <ug-windows-shell>

The examples in this book are for the shell of Linux and macOS. The commands of Ferrite are the
same in PowerShell. Only what belongs to the shell itself differs, such as #cmd("cp") with its
options, #cmd("~") for your home directory, and the setting of an environment variable:

#screen("PS> $env:FERRITE_HOME = \"D:\\Ferrite\"")

This holds for this window only. In the next one Ferrite would look at the usual place again and find no
CPCs. Set the variable for good with #cmd("setx") or in the settings of Windows.

These things in the book are different or missing:

- *Sending a deck through a port.* Windows has no #cmd("nc"), and PowerShell does not know #cmd("<") for
  a file. Give the deck to the reader with #cmd("mount") (@ug-run-media).
- *The display client* of the x3270 suite is #cmd("wc3270"). Some of its keys differ from those of
  #cmd("c3270"): Clear is Alt-C, as Ctrl-C copies text, and Erase EOF is Alt-E. Ctrl-R and Ctrl-\]
  do the same in both.
- *WSL2.* #idx("WSL2")Run the display client where Ferrite runs. A client in WSL2 does not reach a Ferrite
  that runs on Windows itself: #cmd("localhost") is usually another host there.
- *The Support Element as a service.* What @ug-se-unattended shows is for #cmd("systemd").
- *Commands of the host from the system.* With #cmd("shell = true") in #cmd("[diag8]") Ferrite starts the
  program #cmd("sh"). Windows has none, unless one is on the #cmd("PATH"), such as that of Git.

Git Bash can change a word that begins with a slash into a path of Windows. If you send a line to a
system with #cmd("ferritectl do"), use PowerShell for it.

== Where the Files Are <ug-windows-files>

#idx("FERRITE_HOME", "on Windows")
#tab(caption: [The directories of Ferrite on Windows])[
  #table(columns: (1fr, 1.9in, 1.9in),
    table.header([What], [Linux and macOS], [Windows]),
    [CPCs, volumes, downloads (#cmd("$FERRITE_HOME"))], [#cmd("~/.local/share/ferrite")],
      [#cmd("%LOCALAPPDATA%\\Ferrite")],
    [#cmd("ferrite.toml")], [#cmd("~/.config/ferrite")], [#cmd("%APPDATA%\\ferrite")],
    [#cmd("cpcs.toml") of #cmd("ferritectl")], [#cmd("~/.config/ferritectl")],
      [#cmd("%APPDATA%\\ferritectl")],
    [The token of a Support Element], [#cmd("se.token") in the CPC directory],
      [#cmd("%LOCALAPPDATA%\\Ferrite\\tokens")],
  )
]

In #cmd("cpc.toml") and #cmd("emio.toml") you may write a path with #cmd("/") or with #cmd("\\").
With #cmd("/") the CPC directory can move to another host.

#cmd("FERRITE_HOME") does not move the tokens. Their files end in #cmd(".se.token").

== The Firewall <ug-windows-firewall>

#idx("firewall", "of Windows")
With Ferrite's own settings everything listens on this machine only, and the firewall of Windows does not ask.

When a CPC or a Support Element listens on the network (@ug-connect-security), the firewall asks whether to
allow it. If you work on the same machine only, *Cancel* is the right answer. The answer leaves
inbound rules for the path of the program. They stay when you delete the program, and for a program in a new
directory Windows asks again.

== Ending a Run <ug-windows-end>

#idx("quit", "on Windows")
End a run with #cmd("quit"). Windows ends a program at once when you close its window, log off or
shut the host down. Ferrite then has no time to close the disk images. Nothing that the system wrote is
lost, but the images stay marked as open, as after a kill (@ug-trouble-crash).

Ctrl-Break does the same as Ctrl-C.

If you send the output of #cmd("ferrite se") through a pipe, as with #cmd("| Tee-Object"), the pipe ends
only when the CPC is powered off too. The Support Element itself ends at once.

== Files in Use <ug-windows-locks>

#idx("backup", "on Windows")
While a CPC runs, no other program can read the disk images that it writes, the shadow files among them,
nor a tape that is mounted to be written. A copy or a backup of them ends with an error of Windows. Do it
after #cmd("quit"). Other programs of this host can read the files of the printers and punches at any time.

It works in the other direction too: a program that holds a file open can keep the Support Element from
replacing it, when you send it a file or change a setting. This can happen with a virus scanner, or on a network share. Close the other program
and try again.
