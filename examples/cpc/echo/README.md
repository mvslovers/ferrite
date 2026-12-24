# Example CPC: echo

A CPC directory for the first
runnable stage of Ferrite: one S/370 CPU, a byte multiplexer channel 0
with a card reader and a printer, and eight 3278 displays at 240-247 on
channel 2 for TN3270 sessions. The load profile loads the interactive
bare-metal program `echo` (`tests/baremetal/s370/interactive`).

```sh
cargo run --release -p ferrite -- run examples/cpc/echo
c3270 240@localhost:3270
```

The program waits until a display is ready, asks for a name, and writes
it back; then the CPU enters a disabled wait with the code X'AAAAAA' and
Ferrite ends.

| File | Contents |
|---|---|
| `cpc.toml` | The CPC: name, model, storage, TN3270 port |
| `iocds/A0.iocp` | The I/O configuration as IOCP source; `ferrite run` builds `A0.iocds`, the IOCDS that the power-on reset reads, and `A0.report` from it when there is none or the source has changed (D223) |
| `emio.toml` | The host side: the TN3270 displays, the print file |
| `profiles/load/default.toml` | What to load |
