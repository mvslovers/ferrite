# Ferrite

**Ferrite** is an emulator of IBM's System/370 mainframes, written in
Rust, for retrocomputing, hobby use and teaching. It runs MVS, VM and
their contemporaries in your terminal, and you operate it as the real
machines were operated.

![A terminal: one command makes a CPC and fetches MVS 3.8j, a second runs it. MVS starts, its question IEA101A is answered, and its console fills the upper half. Below it, a 3270 terminal logs on to TSO and shows the ISPF menu. Then MVS is shut down and the shell's prompt is back.](docs/images/ferrite-run.gif)

<sub>MVS 3.8j from the download to the shutdown. Made with version
1.0.0, the waits shortened.</sub>

Two commands do it:

```sh
ferrite cpc new MVSCE --from mvsce --fetch
ferrite run MVSCE
```

The first makes a **Central Processor Complex (CPC)**, with its
processors, storage, channels and devices, and fetches the system from
its publisher. The second powers it on and loads the system. Type both in
a terminal; a double-click on `ferrite` starts no system. In the window of
`ferrite run` a line that begins with `/` goes to the system, as in `/D
A,L`; any other is a command to Ferrite, and `help` lists those.

**New here?** [First steps](docs/first-cpc.md) leads you through it, from
the installation to the shutdown. The **User's Guide** is the book to go
on with: a PDF that comes with each release.

## Installing

Ferrite runs on Linux (x86-64, and aarch64 such as a Raspberry Pi 4 or 5
with a 64-bit system), macOS (Apple silicon) and Windows 10 1809 or later
(x86-64). A release has an archive for each, with two programs:
`ferrite`, the emulator, and `ferritectl`, the operator's commands for its
Support Element. Your browser may ask whether to keep the downloaded
file: keep it, and check it against the `.sha256` file beside it. Unpack
it, and copy the programs into a directory on your `PATH`:

```sh
mkdir -p ~/.local/bin
install -m 755 ferrite ferritectl ~/.local/bin/
```

On macOS, if a browser fetched the archive, first take the mark of the
download off, or macOS refuses to start them:

```sh
xattr -d com.apple.quarantine ferrite ferritectl
```

macOS does not have `~/.local/bin` on the `PATH` by itself. Add this line
to `~/.zprofile` and open a new terminal:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

On Windows, put the directory of the unpacked zip on your `PATH`. If
Windows says at a program's first start that it "protected your PC", as
the programs are not signed, choose "More info", then "Run anyway". The
User's Guide, appendix A, says what else differs there.

The displays need a TN3270 client such as `c3270` or `x3270`.

To build Ferrite yourself you need Rust 1.89 or newer and a C compiler
(`cc`; on Windows Visual Studio's build tools). The programs are then in
`target/release/`:

```sh
cargo build --release -p ferrite -p ferritectl
```

## What runs

These systems run from their IPL to their own shutdown, with the devices
of their configuration but for the [known limits](docs/known-limits.md):

- by their name, made and fetched by one command: MVS 3.8j as MVS/CE
  (`mvsce`), TK5 (`tk5`) and TK4- (`tk4`), and VM/370 Community Edition
  (`vm370ce`);
- from your own Hercules configuration, with `ferrite import hercules`:
  OS/360 MVT 21.8F, OS/VS1 6.7, OS/VS2 SVS 1.7L, DOS/VS Release 34, and
  MTS D6.0;
- as guests of VM: MVS 3.8j, OS/VS1 and DOS/VS.

Ferrite ships no byte of any system; please respect the licence terms of
the software you run.

370-XA and ESA/370 are planned. No version of Ferrite has them yet.

## What it has

- **The CPU**: the instructions of the System/370 Principles of
  Operation, one or more CPUs, and as optional facilities the assists for
  MVS and VM and what Hercules adds to S/370 (`ferrite facilities` lists
  them).
- **Disks** from the 2314 to the 3390 and the FBA disks, on images as
  Hercules writes them (CKD, CCKD, CCKD64, FBA, CFBA), with shadow files,
  and shared between CPCs. **Tapes** (3420, 3480) on AWS and HET images.
- **3270 displays** for any TN3270 client, 3215 and telnet consoles, card
  readers and punches, printers.
- **Communication**: channel-to-channel adapters, also to Hercules, TCP/IP
  for MVS and VM, NJE over TCP, start/stop and BSC lines.
- **Tools for looking inside**: display and alter, address compare, a
  trace, dumps, and errors set on a disk to see how a system takes them.
- **A Support Element with an API**, for systems that stay up: the next
  section.

Its behaviour is checked against IBM's manuals and, instruction by
instruction, against
[Hercules](https://github.com/SDL-Hercules-390/hyperion) as a black box.

## Systems that stay up

![A terminal in three parts: the consoles of MVS and VM/370 above, the operator's commands below. Both systems are started and take a command each. The Support Element of MVS is ended and MVS runs on; started again, it takes MVS over. Powering off is refused while MVS is up. Both systems are shut down and powered off.](docs/images/ferrite-se.gif)

<sub>Two CPCs under their Support Elements. Made with version 1.0.0, the
waits shortened.</sub>

`ferrite se <CPC>` runs a CPC with a **Support Element (SE)** instead of a
window. The CPC is then a process of its own: end the SE and the system
runs on, start it again and it takes the CPC over. You operate it with
`ferritectl`, from another terminal or, if you set it up so, from another
host. Your own programs can do the same through
[the SE's API](docs/se-api/openapi.yaml), which stays compatible through
every 1.x.

## Documentation

| | |
|---|---|
| [First steps](docs/first-cpc.md) | From nothing to a running MVS 3.8j |
| **User's Guide**, ML12-0001 | The book: installing, operating, your own CPC, your Hercules system, disks and tapes, connections, VM, trouble. A PDF with each release; its source is in [docs/books](docs/books) |
| [Known limits](docs/known-limits.md) | What Ferrite does not do |
| [Changelog](CHANGELOG.md) | What is new in each version |
| [Commands](docs/reference/commands.md) | `ferrite`, `ferritectl` and the operator's commands |
| [Configuration](docs/reference/configuration.md) | Every file and key of a CPC directory |
| [Devices](docs/reference/devices.md) | Every device type and what of it is modelled |
| [Messages](docs/messages.md) | Every message by its number |
| [SE API](docs/se-api/openapi.yaml) | The OpenAPI document of the Support Element's API |
| [Overview](docs/overview.md) | How Ferrite is built, for those who work on it |

A CPC is a directory of text files; [`examples/cpc/echo`](examples/cpc/echo/README.md)
is the smallest one.

## Why "Ferrite"?

Ferrite is iron, as in *big iron*. The main storage of the early machines
Ferrite starts with was made of **ferrite cores**. And ferrite is an iron
oxide: iron that has turned to **rust**.

## Contributing

`cargo test` runs the tests. Contributions are accepted under the
[Developer Certificate of Origin](CONTRIBUTING.md); the comparison with
Hercules is described in [`tools/oracle`](tools/oracle/README.md).

Ferrite is meant for retrocomputing, hobby use, teaching and learning. It
is **not** intended for production work and comes with no support for it.

## Contributors

Thanks to **Bob Polmanter**, whose good ideas have moved Ferrite forward.
His experience, his tests and his fault reports have been a great help.

## License

[MIT](LICENSE).

"IBM", "System/370" and other names are trademarks of their respective
owners and are used here only to identify the architectures being
emulated. Ferrite is not affiliated with or endorsed by IBM.
