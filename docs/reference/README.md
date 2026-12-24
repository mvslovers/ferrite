# Reference

What a user of Ferrite can set and type, in one place: the material for
the manual.

| Document | Contents |
|---|---|
| [configuration.md](configuration.md) | Every file of a CPC directory and every key: `cpc.toml`, the IOCP source, `emio.toml`, the reset and load profiles, the connect screen; and Ferrite's own `ferrite.toml` and `ferritectl`'s `cpcs.toml`, with their places |
| [devices.md](devices.md) | Every device type: its IOCP names and models, its control unit and the hardware it takes in `cpc.toml`, its backend, and what of it is modelled |
| [commands.md](commands.md) | The command line (`ferrite run`, `cpc new`, `templates` and `systems`, `iocp`, `dasd`, `import`, `facilities`), the operator's commands of `ferrite run`, the SE API's client `ferritectl`, the environment variables |
| [facilities.md](facilities.md) | Every facility of the CPU: what it is, whether a CPC has it or can have it, what it requires, its limits, its manual and who uses it |
| [../messages.md](../messages.md) | Every message, by its number |

The rule: a change that adds or changes a key, a device type, an option,
an operator command or a message updates this reference in the same
commit. `bin/ferrite/tests/reference.rs` (and for `ferritectl`,
`bin/ferritectl/tests/reference.rs`) reads the names from the source
and fails when one is missing here.

Why a thing is as it is stays in the notes of the code; this reference says
what there is.
