#import "../bookmaster/bookmaster.typ": *
#import "../screens.typ": *

= Installing Ferrite <ug-install>

#idx("installation")
Installing Ferrite means putting two programs, #cmd("ferrite") and
#cmd("ferritectl"), into a directory where your shell finds them. There is no
installer, no service and no driver, and you need no administrator's rights.

This chapter shows where to get the programs for your host, how to install,
check, upgrade and remove them, and where Ferrite keeps what it writes.

== What You Need <ug-install-need>

#idx("prerequisites")
=== The Host <ug-install-need-host>

Each release has an archive for each of these hosts:

#tab(caption: [The hosts and their archives])[
  #table(columns: (1fr, 2.9in),
    table.header([Host], [Name in the archive]),
    [Linux on x86-64, any distribution], [#cmd("x86_64-unknown-linux-musl")],
    [Linux on 64-bit ARM, such as a Raspberry Pi 4 or 5 with a 64-bit
      system], [#cmd("aarch64-unknown-linux-musl")],
    [macOS on Apple silicon], [#cmd("aarch64-apple-darwin")],
    [Windows 10 version 1809 or later and Windows 11, on x86-64],
      [#cmd("x86_64-pc-windows-msvc")],
  )
] <ug-install-tab-hosts>

The programs for Linux are static: they need nothing of the distribution.
They do not run on a 32-bit system. For another host, build Ferrite yourself
(@ug-install-source).

=== Disk Space <ug-install-need-disk>

#idx("disk space")
The two programs take about 20 MB. What counts is the systems. A release is
downloaded once and its volumes are kept once, for all CPCs that use it; a CPC
itself adds only what its system writes.

#tab(caption: [Space for the systems that Ferrite knows by name])[
  #table(columns: (1fr, auto, auto),
    table.header([System], [Download], [Volumes]),
    [MVS/CE 4.1.2], [229 MiB], [183 MiB],
    [TK4- update 08], [228 MiB], [203 MiB],
    [TK5 update 6], [447 MiB], [275 MiB],
    [VM/370 Community Edition V1R1.2], [228 MiB], [227 MiB],
  )
]

While Ferrite makes the first CPC of a release, it needs room for the download
and what it unpacks beside the volumes. It looks for that room first, with 1 GiB on top that stays
free for what your systems will write, and stops with a message if there is not
enough. What was downloaded may go afterwards
(@ug-install-files).

#idx("CA certificates")
Ferrite fetches a release over HTTPS, and for that it needs the CA certificates
of your host. Every usual system has them. A small one, such as an image for
containers, may not; install its package #cmd("ca-certificates") then. You can
also fetch a release yourself (@ug-trouble-download).

=== A 3270 Client <ug-install-need-3270>

#idx("TN3270 client")
MVS and VM talk to their users on 3270 displays. For those you need a TN3270
client on your host. This book uses #cmd("c3270") of the x3270 suite, which
runs in a terminal:

#deflist(width: 1.6in,
  [Debian, Ubuntu, Raspberry Pi OS], [#cmd("sudo apt install c3270")],
  [macOS, with Homebrew], [#cmd("brew install x3270")],
  [Windows], [#cmd("wc3270"), from the site of the x3270 suite],
)

Any other client that speaks TN3270 will do. The commands of the operator need
no 3270 client: they go through Ferrite's own window.

== Installing on Linux <ug-install-linux>

#idx("Linux")
+ Download the archive for your processor and the file with the same name and
  #cmd(".sha256") at its end from the release's page. Your browser may ask whether to keep the file, as it does
  not know it. Keep it: the next step shows whether it is the right one.

+ Check that the archive arrived whole:

  #shot("ug-install/checksum")

+ Unpack it:

  #shot("ug-install/unpack")

  The directory holds the two programs, Ferrite's license, and in
  #cmd("THIRD-PARTY-LICENSES.txt") the licenses of the libraries that are built
  into them.

+ Copy both programs into a directory on your #cmd("PATH"), such as
  #cmd("~/.local/bin"):

  #screen("$ mkdir -p ~/.local/bin
$ install -m 755 ferrite ferritectl ~/.local/bin/")

  If your shell does not find #cmd("ferrite") now, #cmd("~/.local/bin") is
  not on the #cmd("PATH"). Many distributions put it there at the next logon,
  once the directory exists. Else add it in your shell's profile.

The programs do not depend on each other's place. A host from which you only
operate CPCs of other hosts needs #cmd("ferritectl") alone.

== Installing on macOS <ug-install-macos>

#idx("macOS")
+ Download the archive for macOS and its #cmd(".sha256") file from the
  release's page. Your browser may ask whether to keep the file, as it does
  not know it. Keep it: the next step shows whether it is the right one.

+ Check the archive in a terminal, and unpack it:

  #screen("$ shasum -a 256 -c ferrite-1.3.0-aarch64-apple-darwin.tar.gz.sha256
$ tar xzf ferrite-1.3.0-aarch64-apple-darwin.tar.gz
$ cd ferrite-1.3.0-aarch64-apple-darwin")

+ #idx("quarantine")If the archive came through a browser, take the mark of the
  download off both programs. They are not signed with a certificate of
  Apple's, and macOS refuses to start such a program while it has the mark:

  #screen("$ xattr -d com.apple.quarantine ferrite ferritectl")

  Do this only after the checksum was right. If #cmd("xattr") says that there
  is no such attribute, there was no mark, and nothing is left to do.

+ Copy both programs into a directory on your #cmd("PATH"):

  #screen("$ mkdir -p ~/.local/bin
$ install -m 755 ferrite ferritectl ~/.local/bin/")

  macOS does not have #cmd("~/.local/bin") on the #cmd("PATH") by itself. Add
  this line to #cmd("~/.zprofile") and open a new terminal:

  #screen("export PATH=\"$HOME/.local/bin:$PATH\"")

== Installing on Windows <ug-install-windows>

#idx("Windows", "installing")
+ Download the zip for Windows and its #cmd(".sha256") file from the release's
  page. Your browser may ask whether to keep the file, as it does
  not know it. Keep it: the next step shows whether it is the right one.

+ Compare the checksum, in PowerShell, with the one in the #cmd(".sha256")
  file:

  #screen("PS> Get-FileHash ferrite-1.3.0-x86_64-pc-windows-msvc.zip")

+ Unpack the zip into a directory of your own, for example
  #cmd("%LOCALAPPDATA%\Programs"). Explorer can do it.

+ #idx("SmartScreen")If the zip came through a browser, Windows may stop a
  program at its first start and say "Windows protected your PC". The programs
  are not signed, and Windows does not know them. Click on "More info", and
  then on "Run anyway". Do this only after the checksum was right.

+ Put the directory that holds #cmd("ferrite.exe") and #cmd("ferritectl.exe")
  on your #cmd("PATH").

The programs need no runtime library. Ferrite works on Windows as it does on
Linux, but for a few differences; @ug-windows has them.

== Building from the Source <ug-install-source>

#idx("building")
You can build Ferrite on every host in @ug-install-tab-hosts, and probably on
others. You need:

- Rust 1.89 or newer;
- a C compiler, for one of the libraries: #cmd("cc") on Linux and macOS,
  Visual Studio's build tools on Windows.

In the directory of the source, build both programs:

#screen("$ cargo build --release -p ferrite -p ferritectl")

They are then in #cmd("target/release/"). Copy them to a directory on your
#cmd("PATH"), as above.

== Checking the Installation <ug-install-check>

#idx("version")
#idx("double-click")
Both programs belong in a terminal, on Windows in PowerShell. Do not start them with a double-click: they take their orders from the
command line, and without one they only show how to use them. Open a terminal, and ask both for their
version:

#shot("ug-install/version")

The line names the version, the commit it was built from, the host it was
built for and the compiler. Every run of Ferrite begins with the same line, so
that a log tells which program wrote it. Have it at hand when you report a
problem.

Then see which systems this version knows by name:

#shot("ug-install/systems")

For each one the list has the name that you use in the commands, the publisher
and the page of the release. Nothing is downloaded by this command.
@ug-first takes the first of them.

#idx("Hercules", "moving over from")
If you have a System/370 that runs on Hercules, you can go on with that one: @ug-hercules-import shows how to import it.

== Where Ferrite Keeps Its Files <ug-install-files>

#idx("files", "of Ferrite")
#idx("FERRITE_HOME")
Ferrite writes nothing into the directory where the programs are. Its data,
its settings and its notes about what runs are kept apart. The one exception is a CPC that you have put there yourself
(@ug-install-upgrade-new).

#tab(caption: [Ferrite's directories on Linux and macOS])[
  #table(columns: (2.3in, 1fr),
    table.header([Directory], [What is in it]),
    [#cmd("~/.local/share/ferrite")], [The data. This book calls it by the
      name of the variable that moves it, #cmd("$FERRITE_HOME").],
    [#h(1em)#cmd("cpcs/")], [The CPC directories, one for each CPC.],
    [#h(1em)#cmd("media/")], [The volumes of the releases, for reading only,
      shared by all CPCs.],
    [#h(1em)#cmd("downloads/")], [What was fetched. You may delete it once the
      CPC is made.],
    [#h(1em)#cmd("templates/"), #cmd("systems/")], [Templates and systems of
      your own, if you make any (@ug-own).],
    [#cmd("~/.config/ferrite")], [Your settings for #cmd("ferrite"), in
      #cmd("ferrite.toml"). The file need not be there.],
    [#cmd("~/.config/ferritectl")], [The CPCs on other hosts that
      #cmd("ferritectl") knows, and their tokens (@ug-se-remote).],
    [#cmd("~/.local/state/ferrite")], [Notes about the Support Elements that
      run now.],
  )
] <ug-install-tab-files>

On Windows the data are in #cmd("%LOCALAPPDATA%\Ferrite") and the settings in
#cmd("%APPDATA%\ferrite") and #cmd("%APPDATA%\ferritectl"). The notes about
the Support Elements, and their tokens, are in the directories #cmd("run") and
#cmd("tokens") of #cmd("%LOCALAPPDATA%\Ferrite") too.

To keep the data on another disk, set the environment variable
#cmd("FERRITE_HOME") to a directory there, always the same one. It moves the
data alone, not the settings and notes. To move only
the parts that grow large, name their places in #cmd("ferrite.toml")
(@ug-media-roots).

== Upgrading and Removing <ug-install-upgrade>

#idx("upgrading")
=== Upgrading <ug-install-upgrade-new>

+ Shut down your systems. A #cmd("ferrite run") ends then, or you end it with
  #cmd("quit"). A CPC that runs under a Support Element stays when its
  #cmd("ferrite se") ends, so power it off first, with
  #cmd("ferritectl deactivate") and its name, and then end the #cmd("ferrite se"). One that runs as a service
  (@ug-se-unattended) ends with #cmd("systemctl --user stop ferrite-mvsce").
+ Read the changelog of the new version, #cmd("CHANGELOG.md") in Ferrite's
  repository. It says whether something in your CPC
  directories has to change.
+ Replace both programs. Your CPCs, volumes and settings stay where they are.

  #note[If you want to delete the directory of the old version, look first whether a CPC is in it. An import with a name
  alone, given in that directory, has put its CPC there (@ug-hercules-import-where). A CPC is a directory with a
  #cmd("cpc.toml"). Move it out before you delete anything.]
+ Start each Support Element again, and only then activate its CPC.

#idx("Support Element", "of another version than its CPC")
#idx("incompatible (state of a CPC)")
#idx("FE0808E")
*If you forgot a Support Element.* One that you did not end goes on in the old version, though its program is
replaced. It starts the CPC with the new one. If the two do not understand each other, the CPC is
#cmd("incompatible"), with the message #cmd("FE0808E"), and no system comes up. An
activation without a load can still say that it succeeded, so look at #cmd("ferritectl status"). A Support Element of 1.0.0 or 1.1.0
and a CPC of 1.2.0 or later are such a pair. End the #cmd("ferrite se") and start it again: the new one takes the CPC over, and nothing is lost.

*If you did not power off a CPC.* The new Support Element takes it over as well, if it was started by the version before, and
the system in it goes on. But the CPC itself runs in the old version until its next activation, and cannot do what is new. For
#cmd("maxrates"), which came with 1.3.0, you are told that the CPC may be of an older version.

#cmd("ferritectl") on another computer may be older or newer than the Support Element. What both know works, and a
command that the Support Element does not know is refused. Replace it there too when you can.

=== Removing <ug-install-remove>

#idx("removing")
Delete the two programs, and the directories in @ug-install-tab-files that you
do not need any more.

#note[#cmd("~/.local/share/ferrite/cpcs") holds your CPCs with everything that
their systems have written. Before you delete it, save what you want to keep
(@ug-media-backup). The volumes under #cmd("media") are write-protected, so
that #cmd("rm") asks for each one; #cmd("rm -rf") does not.]
