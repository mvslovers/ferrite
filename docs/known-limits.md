# Known limits

What Ferrite does not do, and what does not work with a particular
system.

## Ferrite

- **System/370 only**: 370-XA and ESA/370 come with later versions. A CPC
  has one partition.
- **The SE has no encryption.** Its token crosses the network in clear,
  and whoever has it operates the CPC. Keep the SE on its own host, or
  reach it through an SSH tunnel.
- **There is no graphical console.** The SE is operated by `ferritectl`
  or by a program that uses its API.
- **The 3705 is not modelled**: TK4- and TK5 run without their NCP
  lines.
- **CCKD and CFBA images end at 4 GiB** of file; use CCKD64 for more.
- **An FBA disk has no `fsync`**, the setting of a CKD disk that says when
  its file is synchronized with the host's disk. It is synchronized when
  the run ends: after a failure of the host before that (a power cut, a
  crash of its system), any of the run's writes can be missing.
- **Ferrite's shared disks are Ferrite's own**: Hercules can neither
  serve them nor use them, and must not run on the same images at the
  same time.
- **A system is not told that it lost its reservation** of a disk of another
  CPC ([#262](https://github.com/mvslovers/ferrite/issues/262)). It is lost
  when the other CPC does not answer an I/O instruction within 5 seconds, and
  after about two minutes in which a host sleeps or the network is down, even
  if no I/O was under way. The CPC connects again by itself, and the system
  goes on without the reservation, while the other CPC may write. FE0218W
  tells the operator: then look at what both systems had under way on the
  disk.
- **Two decks sent at once to a `socket-reader`** can become one file, so that
  the cards of the second reach the wrong user, or the second waits until the
  operator starts the reader (seen with VM/370). Send the next deck only when
  the system has read the last: a second is enough for a small one
  ([#257](https://github.com/mvslovers/ferrite/issues/257)).
- **On Windows**, closing the console window ends the run at once, as
  pulling the plug does: use `quit`. Other programs cannot read an image
  while a run has it open.
- **On Windows, a print file can look empty while Ferrite runs.** The text
  is in the file, but Notepad does not load what is printed after it opened
  the file: close it and open the file again. `dir` can show a size of 0
  until a program opens the file or Ferrite ends.

Some facilities of the CPU are absent or not complete:
[Facilities](reference/facilities.md) says which.

## Systems

- **MVS 3.8j on two CPUs can stop at its IPL**, both CPUs waiting, now
  and then. It is MVS's own fault and happens on Hercules too. A line
  typed at the console or a card deck sets it going.
- **OS/VS2 SVS 1.7L's HASP-II loops at its start with a card reader**
  configured: it starts the reader with a virtual address, which a
  System/370 channel refuses. Leave the reader out and submit jobs from
  TSO.
- **VM/370 Community Edition needs its 3274 as a B unit** (`model =
  "21B"`); `ferrite cpc new --from vm370ce` sets it, an import does not.
  Its CP does not work with a D unit, and this stays the default until a
  release of the Community Edition does. Patches to CP for a D unit are in
  the issues 188 and 192 of
  [s390guy/vm370](https://github.com/s390guy/vm370); with them, displays of
  the models 2 to 5 worked on a D unit of Ferrite 1.1.0. The User's Guide
  shows the way, in "VM/370 and the 3274 Control Unit".
