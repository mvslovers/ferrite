#import "../bookmaster/bookmaster.typ": *

= Glossary <ug-glossary>

These are the terms of this book, in the sense in which it uses them.

#deflist(width: 1.6in,
  [Assist], [A part of the machine that does work of the operating system itself, so that it is done
    faster. There are assists for MVS and for VM.],
  [Backend], [What stands behind a device on your host: a file, a TCP port, or a connection to
    a partner or to a disk of another CPC.],
  [Base], [A disk image that is only read, because a shadow file takes the changes.],
  [Channel], [The part of a machine that moves data between storage and the devices, without the CPU.],
  [Console], [The device at which the operator talks to the operating system.],
  [Control unit], [What stands between a channel and the devices, and controls them. A 3274 is the
    control unit of 3270 displays.],
  [CPC], [Central processor complex. One emulated machine, with its CPUs, storage, channels and
    devices.],
  [CPC directory], [The directory on your host that describes a CPC, and holds what its system
    writes.],
  [CTCA], [Channel-to-channel adapter. A device that connects two machines.],
  [Deck], [A file of card images, such as a job, that a card reader reads.],
  [Device number], [The three hexadecimal digits by which a system knows a device. The first is the
    channel.],
  [Disabled wait], [The state of a CPU that waits and accepts no interruption. A system enters it when
    it has ended, or when it cannot go on.],
  [Disk image], [A file on your host that holds the contents of a disk.],
  [EMIO map], [The file #cmd("emio.toml"). It connects each device with its backend.],
  [Facility], [A feature of the CPU that a machine can have or not, such as an assist (@ug-facilities).],
  [Guest], [An operating system that runs in a virtual machine of VM.],
  [Image], [An operating system on a CPC, with its volumes.],
  [IOCDS], [I/O configuration data set. The channels, control units and devices of a CPC, as the
    power-on reset reads them.],
  [IOCP], [I/O Configuration Program. Its language describes an IOCDS.],
  [IPL], [Initial program load. The start of an operating system, from a disk, a tape or a card reader.
    In this book also _load_.],
  [Load profile], [What a load does: from which device, whether storage is cleared first, and with
    which script.],
  [LU name], [The name that a 3270 client gives when it connects. For Ferrite it is the number of a
    display, the name of a display or of a group, or #cmd("MENU").],
  [Power-on reset], [The start of the machine. It reads the IOCDS and attaches the devices.],
  [PSW], [Program status word. It says where the CPU is in its program, and in which state.],
  [Reset profile], [What a power-on reset does: which IOCDS it reads, and whether a load follows.],
  [SE API], [The interface of a Support Element, over HTTP, for #cmd("ferritectl") and for other
    programs.],
  [Shadow file], [A file that takes what is written to a disk, so that the image below stays as it
    was.],
  [Support Element], [The process through which you operate a CPC that has no window.],
  [Tape image], [A file on your host that holds the contents of a tape.],
  [Token], [A secret text that lets a program use a Support Element.],
  [Volume], [A disk or a tape, as the operating system sees it, with its name of up to six
    characters.],
  [VTOC], [Volume table of contents. The list of the data sets on a disk.],
  [Wait state code], [The digits at the end of the PSW in a disabled wait. They tell why the system
    stopped.],
)
