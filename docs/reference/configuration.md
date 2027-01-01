# Configuration reference

Every file of a CPC directory and every key Ferrite reads from it,
Ferrite's own settings ([below](#ferritetoml)), and
the CPCs `ferritectl` knows ([below](#ferritectls-cpcstoml)). A key that is not
listed here is refused (`deny_unknown_fields`): a typing error stops the
power-on reset with a message instead of being ignored.

The completeness test `bin/ferrite/tests/reference.rs` checks that every
key of `crates/se/src/config.rs` is in this file.

| File | Contents | Required |
|---|---|---|
| `cpc.toml` | The CPC: name, model, storage, CPUs, facilities, TN3270 server, control-unit and device hardware, diagnostics | yes |
| `iocds/<slot>.iocp` | The I/O configuration as IOCP source, from which `<slot>.iocds` is built | yes, to build |
| `iocds/<slot>.iocds` | The IOCDS that the power-on reset reads, built from the source by `ferrite iocp build`, or by `ferrite run` when it is missing or older than its source | no |
| `iocds/<slot>.report` | The IOCP's listing and reports of the last build | no |
| `emio.toml` | The host side of the devices (EMIO map) | no |
| `profiles/reset/<name>.toml` | A reset profile | no for `default` |
| `profiles/load/<name>.toml` | A load profile | yes, for each load |
| `connect-screen.txt` | The TN3270 connect screen | no |
| `images/<IMAGE>/` | The CPC's image, a system put on it: its record `image.toml`, its README, `dasd/` with the shadow files of its volumes and, made with `--standalone`, `bases/`. Written by `ferrite cpc new --from` and `ferrite image new`, taken off by `ferrite image remove`; not edited by hand | no |
| `run/`, `logs/`, `dumps/` | What Ferrite writes while the CPC runs: its ports, locks and the SE's settings (`run/settings.toml`); the logs, `run.log` of `ferrite run` ([commands](commands.md#the-log-of-a-run)) and those of the SE; the dumps | no |
| `se.token` | The SE API's token, written by the SE ([below](#se)) | no |
| `.gitignore` | `se.token` and `logs/`, so that neither the token nor the logs, which can have passwords in them, go into a repository with the directory; written by `ferrite cpc new` and `ferrite import hercules` | no |

Paths in the files are relative to the CPC directory, except where noted.
On Windows a host path may use `/` or `\`.

## `cpc.toml`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `name` | string | required | The CPC's name; in messages, the window title and the session menu |
| `model` | string | `""` | The processor model, such as `3033`: nothing of the machine follows from it until the model catalogue exists, but a [facility](facilities.md#dual-address-space) that every machine of the model had cannot be removed; the check of a system compares it with the system's (FE0831E, FE0832W) |
| `storage` | integer | required | Main storage in MiB: 1 to 64 with the standard facility `extended-real-addressing`, 1 to 16 without it (GA22-7000-10, pp. 1-1, 1-2) |
| `cpus` | integer | `1` | The number of CPUs, CPU addresses 0 to n-1 |
| `cpu_id` | string | `0000000103700000` | The CPU identification STIDP stores, 16 hexadecimal digits; digits 3-8 are the serial, 9-12 the model (also the connect screen's `CPUSERIAL`, `CPUMODEL`) |
| `facilities` | list of strings | `[]` | Changes to the standard facilities: an id installs an optional facility of the catalogue, with those it requires and those it includes (FE0108I; a facility it includes that is not modelled yet is named, FE0109W); `-id` removes a standard one the catalogue lets be removed (`extended-real-addressing`, `31-bit-idaws` and, unless every machine of the `model` had it, `dual-address-space`; FE0112I); `ferrite facilities` lists them. `["hercules-370-extension", "hercules-ipm-dxr"]` installs what is built of the instructions that Hercules offers beyond S/370 |

### `[tn3270]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `port` | integer | `3270` | The TCP port of the TN3270 server; `0`: a free port the system chooses |
| `bind` | string | `localhost` | The address to bind to. `localhost` is this host only, at 127.0.0.1 and at `::1`, whatever the host's resolver says, so that a client reaches the server by that name whichever of the two it tries. A host without `::1` has 127.0.0.1 alone. A port in use on 127.0.0.1 is an error; one in use on `::1` alone is told (FE0847W), and the server goes on with 127.0.0.1. Another address is taken as it is: `127.0.0.1` is that address only, and a client that tries `::1` does not reach it |
| `connect_screen` | string | `connect-screen.txt` if the directory has one, else Ferrite's own | The connect screen file, or `none` for no screen (the format is below) |
| `menu` | string | `MENU` | The LU name of the session menu, or `none` for no menu |

#### Connections to a port

A connection that has nothing yet takes a place at its port, and there are
only so many. When all are taken and one more comes, the one from which
nothing came for the longest time is closed, and a message names it. What is
in use, such as a display's session, is never closed for this, and the new
connection is always taken.

| Port | Which connections | Places | Time | Message |
|---|---|---|---|---|
| TN3270 server | without a display or console yet | 64, or as many as the CPC has displays and consoles if these are more | 30 s for the negotiation | FE0244W |
| TN3270 server | at the session menu | the same number | none | FE0244W |
| device server | without a request yet | 64 | 10 s | FE0244W |
| `tcpnje` | without an OPEN yet | 16 | 10 s | FE0218W |
| `ctce` | without a hello yet | 16 | 10 s | FE0218W |
| `ctca` with `listen` | without a hello, or waiting while another is in use | 16 | 10 s for the hello | FE0218W |

At the session menu a terminal that is gone without closing its connection,
as one that lost its network or whose computer sleeps, is found after two minutes and gives its place
back. A display's session stays as long as its connection does.

### `[device-server]`

The CPC serves its drives to other Ferrite CPCs, as Hercules' `SHRDPORT`
serves its devices (shared DASD). A drive is served when its storage
control has a channel-switch feature (`[control-unit."nnn"]` below), or is
a 3990: a configuration that could exist physically. Of the FBA drives
only the 3370 is served, the others having one path. Another CPC reaches a
CKD drive with the backend `ckd-remote` of its `emio.toml`, a 3370 with
`fba-remote`. The protocol is Ferrite's own: neither a Hercules client nor
a Hercules server can take part. FE0111I names the address and the drives
served. `devices` names the only drives to serve; without it every drive
that can be served is.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `port` | integer | `3990` | The TCP port; `0`: a free port the system chooses |
| `bind` | string | `127.0.0.1` | The address to bind to |
| `devices` | list of strings | none: every drive that can be served | The device numbers of the only drives to serve, as the IOCP source has them, in hexadecimal: `["154", "190"]`. `[]` serves none |

`devices` takes drives out and adds none: a drive listed still needs the
channel-switch feature or the 3990. One that cannot be served is told with
the reason (FE0122W), and the CPC starts without serving it, as one list
may be for several IOCDSs. If none of the list can be served, none is. An
entry that is not 000 to FFF, or a number given twice (`54` and `054` are
one number), is refused at the power-on reset, and before that where a CPC
is created and where `cpc.toml` is written through the Support Element. A
disk on several channels is listed by its device number, not by another of
its addresses. Another CPC that asks for a drive left out gets the same
answer as for one that does not exist.

There is no authentication: whoever reaches the port reads and writes
every drive served. So name the drives in `devices`: a disk added to the
CPC later is then not served until you add it there. With the default
address only the host's own processes reach it. An address beyond the host gives that access to
everyone who reaches the address, so bind it only on a network you
trust.

### `[se]`

The Support Element of the split mode, `ferrite se`, and its API
(`docs/se-api/openapi.yaml`). `ferrite run` reads `listen`, `host_names`
and `allow_origins` with `--api` alone; `power_off_limit` is
`ferrite se`'s, whose CPC runs in a process of its own.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `listen` | string | `127.0.0.1:9950` | The address and port of the SE API; port `0`: a free port the system chooses, written to `run/se.port` |
| `host_names` | list of strings | `[]` | More names a request's `Host` may give for the SE, besides `127.0.0.1`, `localhost`, `[::1]` and the host of `listen`: the host's own names and addresses, for an SE that listens on a wildcard address (`listen = "0.0.0.0:9950"`, `host_names = ["myhost", "myhost.lan", "192.168.1.5"]`): a client that reaches the SE by the host's address gives that address as `Host`, so it is listed too. Each a name or an address without a port (an IPv6 one in brackets), compared without case on any port, as the others are, and otherwise as written: a name with its trailing dot (`myhost.lan.`) is another name, listed too where clients give it. Any other name is refused (421 `misdirected`), against DNS rebinding. A name with a port, or not a name, refuses the start (FE0803E) |
| `allow_origins` | list of strings | `[]` | The `Origin`s of web pages whose requests the SE serves, each scheme, host and port, compared exactly; a request with any other `Origin` is refused (403 `forbidden`) |
| `power_off_limit` | integer, seconds | `600` | How long the power-off of the CPC process may take in all before the SE kills it (FE0807W); `0`: no limit. The process says every 10 s that its power-off goes on (FE0717I), and the SE kills one that says nothing for 60 s whatever this is; the limit catches a close that hangs while the process still says so |

A client presents the SE's token on every request but `GET /api/version`:
`Authorization: Bearer <token>`, else 401 `unauthenticated`. The SE makes
the token at its first start, 64 lowercase hex digits, and keeps it in
`se.token` of the CPC directory, mode 0600 (on Windows in
`%LOCALAPPDATA%\Ferrite\tokens\<key>.se.token`, beside the control
connection's token); `--new-token` replaces it at a start
([commands](commands.md#the-se-apis-token)). FE0840I names the file at
each start. The SE takes no other file, and nothing of `cpc.toml` changes
the token. A copy of the CPC directory carries the token: start the copy's
SE with `--new-token`. The token crosses the network in clear, as there is
no TLS yet: with the default address only the host's own users reach the
SE; an address beyond the host lets every host that reaches it see the
token on its way (FE0802W), so use the loopback and an SSH port forward
instead.

A power-off closes the media, and closing a large compressed volume packs
the tracks it holds unpacked, which can take minutes on a slow host. A CPC
process killed meanwhile leaves the image "opened" with its tracks
unpacked, for the next run or `ferrite dasd check --repair` to pack. Raise
`power_off_limit`, or set it to `0`, where a volume needs longer.

The SE serves three media libraries, which `listMedia`, `downloadMedium`,
`uploadMedium`, `deleteMedium` and the DASD jobs (`newDasd`, `checkDasd`,
`copyDasd`) name files of, by the library and a path in it with `/`
between directories:

| Library | Root |
|---|---|
| `cpc` | The CPC directory itself, so that a path of `emio.toml` and a path of the library name the same file; without its control entries, in any case (`cpc.toml`, `emio.toml`, `iocds`, `profiles`, `logs`, `run`, `dumps`, `snapshots`, `se.token`, `images`), and without names that begin with a dot |
| `shared` | ferrite.toml's storage root `bases`, `$FERRITE_HOME/media` without one; none for an SE without a `$FERRITE_HOME` (404) |
| `image` | The directory of the CPC's image, `images/<IMAGE>/`, without its record `image.toml` and without names that begin with a dot; none for a CPC with no system put on it (404), and 409 `wrong-state` while the image's storage is not there (FE0842W). Shadow files that the image keeps under the storage root `volumes` are not in it |

No path leaves its library: a path that begins with `/`, a component that
begins with a dot and a symbolic link (on Windows also a junction) at any
level are refused, 403 `outside-media-library`. A new name keeps Windows'
rules on every host, so that a library can move between hosts: printable
ASCII, none of `\: < > " ? * |`, no component that ends in a dot or a
space, no device name (`CON`, `PRN`, `AUX`, `NUL`, `COM0` to `COM9`,
`LPT0` to `LPT9`, with an extension too), no short name's shape (`~` and a
digit), at most 255 characters a component, and none that differs from a
name there only in case (409 `exists`). A name that is there already is
served by the rules of its host. An upload takes at most 64 GiB (413). It
is written to a dot-file beside its file, `.ferrite-upload-<pid>-<n>`,
renamed into place at its end; one that an SE stopped during the upload
leaves is removed at an SE's next start (FE0825I). A volume's sidecar,
`<file>.ferrite.toml` (its home addresses' flags), and its tracks file,
`<file>.ferrite.tracks` (its CE and SA tracks), are files of the library
of their own, listed, downloaded and uploaded, and they go with their
file: a delete removes them, and so does an upload once its file is in
place, as they belong to the volume there before. Upload an image first
and its sidecar after it. `newDasd` and `copyDasd` refuse a new volume
where either is left (409 `exists`), as `ferrite dasd` does. A request
names files of these libraries only; a device's medium that is in none of
them, as `emio.toml` may name one, is shown with the library `host`, by
its path from the CPC directory on where it is in it.

### `[control-unit."nnn"]`

The hardware of the control unit with `CUNUMBR=nnn` of the IOCP, in
hexadecimal: what the IOCP does not say. The type is the control unit's
`UNIT` in the IOCP.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `model` | string | none | The model of the control unit |
| `features` | list of strings | `[]` | Its special features |

Values Ferrite accepts. Others are refused at power-on reset; the section
is not read for control units not in the table.

| Control unit | `model` | `features` |
|---|---|---|
| 3274 (displays) | `1B`, `21B` (B unit); `1D`, `21D`, `31D`, `41D` (D unit, the default); any case | none |
| 2314 storage control (2314, 2319) | `1` for the model 1 (its seek times differ, which only the deterministic mode with virtual time shows: in the real-time mode no device takes its mechanical times); none for the A series | `two-channel-switch` |
| 3830 (3330, 3333, 3340) | `1` (the 3330 models 1 and 2 only; a 3333, a 3330 model 11, a 3340 or a 3344 is refused), `2` (the 3330 behind a 3333, with its Read Sector, devices.md); none: the 3330 models 1 and 2 as on a model 1, the model 11 and the 3340 as on a model 2 | `two-channel-switch`, `two-channel-switch-additional` |
| 3880 (3330, 3333, 3350) | `1`, `2` | `two-channel-switch-pair`, `two-channel-switch-pair-additional`, `eight-channel-switch` (GA26-1661-9 pp. 1-4, 1-5) |
| 3880 (3380) | `2` (the A), `3` | the 3350's; `3380-extended-attachment` (#8173 with #9208: the D and E besides the A); `3380-aj4-ak4-attachment` (feature 3005: the D, E, J and K, not the A), which rules when both are given; `speed-matching-buffer` (the A only, with neither attachment feature) |
| 3880 (3340) | `1`, `2` | `two-channel-switch-pair`, `two-channel-switch-pair-additional` |
| 3880 (3375) | `1`, `2`, `4` | `two-channel-switch` (the Model 4's), `two-channel-switch-pair`, `two-channel-switch-pair-additional`; not `two-channel-switch` with a pair, which no 3880 has both of; `speed-matching-buffer` (not on a model 4) |
| 3880 (3370) | `1`, `2`, `4` | `two-channel-switch` (the Model 4's), `two-channel-switch-pair`, `two-channel-switch-pair-additional`, as for the 3375 |
| 3880 (0671) | `1`, `2`, `4` | none: the 0671 has one path |
| 3880 (3310) | `1`, `2`, `4` | none: the 3310 has no Device Reserve (GA26-1660-1 p. 4-1) |
| 6310 (9332, 9335, 9336) | none | none |
| 3990 (3380, 3390) | none | none |
| 3803 (3420) | not read | `two-channel-switch`: the drive on two channels (GA32-0021-1 pp. 15-16) |
| 2803 (2401, 2420), 3411 (3410), 3480 control unit (3480) | not read | none |
| 2703 (its lines) | none | `2741-break`: the 2741 Break feature of IBM Terminal Control Type I (circled C ends a read without unit exception, a break while sending ends a Write with intervention required, Break is taken); `autocall`: the Autocall feature, Dial on the switched BSC lines (without it Dial is rejected); `terminal-interrupt` is refused: not modelled, as no test bed is configured with it |

A channel-switch feature makes Device Reserve, Device Release and, on the
3880, Unconditional Reserve accepted instead of rejected
([devices](devices.md#dasd)). The 3990 accepts them without a feature. A
drive whose storage control has a channel-switch feature, and a 3990's
drive, is served by `[device-server]`, unless its `devices` leaves the
drive out. The 3380's attachment features are
no channel switch. They choose the models the 3880 takes, its Sense ID,
Read Device Characteristics and, with feature 3005, Set File Mask's access
authorization ([devices](devices.md#dasd)). The speed matching buffer,
`speed-matching-buffer`, is no channel switch either. It gives a director
of 3375s or of 3380 A's Define Extent and Locate Record, Sense ID byte 3
X'C1' or X'C3' and, for the 3380, Read Device Characteristics
([devices](devices.md#dasd)). It is refused with either 3380 attachment
feature ("cannot be used with", GA26-1661-9 p. 1-5) and on a model 4.

A channel-switch feature also gives the number of channels a storage
control attaches to: one without a feature; two with `two-channel-switch`
(the 2314's, the 3830's, the 3880 Model 4's) or `two-channel-switch-pair`;
four with `two-channel-switch-additional` or
`two-channel-switch-pair-additional`; eight with `eight-channel-switch`
(GA26-1617-3 p. 1-2, GA26-1592-5 p. 74, GA26-1661-9 pp. 1-4, 1-5). The
3990 attaches to four without a feature (model choice: IOCP's "Each
logical control unit has one to four channel paths", GC28-1027-7 p. 1-14);
the 0671, the 3310 and the 6310 to one. A disk whose control unit has
paths on more channels of its channel set than that is refused at the
power-on reset; with as many, it answers at each channel's address
([devices](devices.md#dasd)).

A disk on more than one control unit (`IODEVICE CUNUMBR=(070,090)`)
answers through each of them, each control unit's channels checked against
its own channel-switch feature. It is on at most two (the 3330, 3333,
3340, 3344 and 3350 by their string switch, GA26-1617-3 p. 68, GA26-1619-4
p. 3, GA26-1638-0 p. 6; the 3370 by its string switch, GA26-1657-1 p. 2;
the 3380 by its two controllers, GA26-1664-3 pp. 1, 3; the 3380 and 3390
on the 3990 by its two storage directors, GA32-0099-06 1.4.6), the 3375 on
at most four (GA26-1666-2 p. 2); more are refused at the power-on reset.
Its control units are of one kind of storage control, else it answers at
its primary address alone (FE0114W), and the features that shape the drive
agree: a 3375 or 3380 whose 3880s differ in `speed-matching-buffer` ("both
storage directors must have the speed matching buffer feature or neither",
GA26-1661-9 pp. 5-16, 5-17), or a 3380 whose 3880s differ in
`3380-aj4-ak4-attachment` (pp. 1-9, 1-10) or `3380-extended-attachment`
(its Read Device Characteristics), is refused at the power-on reset.
Device Reserve, Device Release and Unconditional Reserve are accepted on
such a drive without a channel-switch feature ("Valid only with channel
switch or string switch feature", GA26-1657-1 pp. 6, 8; GA26-1661-9 p.
3-21); `[device-server]` serves it if one of its control units has a
channel-switch feature or is a 3990. A 3990's subsystem identifier is the
lowest device number of its logical control unit, the control units that
share devices, so that both storage directors give one.

A tape control attaches to one channel, the 3803 with `two-channel-switch`
to two, and the 3480 control unit to four, through its channel adapters A
to D, without a feature (GC35-0042-4 p. 83). The 2803 has no two-channel
switch (A22-6866-4), and no source gives the 3411 one. A tape whose
control unit has paths on more channels than that is refused at the
power-on reset like a disk; with as many, it answers at each channel's
address ([devices](devices.md#tape)). A tape on more than one control
unit answers at its primary address alone (FE0114W).

A control unit of `UNIT=3880` is one storage director. Its devices are of
one disk storage option: the 3340 and the 3344; the 3330, the 3333 and the
3350; the 3370, with the 0671 and the 3310; the 3375; or the 3380
("mutually exclusive on a storage director", GA26-1661-9 p. 1-2). Two
options on one control unit are refused at power-on reset, with a model or
without. The 3880's `model` is checked against its devices and features
(pp. 1-2 to 1-4, 1-9):

- `1` attaches all but the 3380; `2` any option, its 3380s the A
  (AA4, A04, B04); `3` the 3380 only; `4` the 3370 and the 3375 only.
  A model 2 is one director of either kind, as Ferrite does not join
  two control units into one 3880 (a model choice);
- `two-channel-switch` is the model 4's; the pairs,
  `eight-channel-switch` and `speed-matching-buffer` are "not available
  for a 3880 Model 4"; the 3380's attachment features are the model
  3's;
- the models 11, 13, 21 and 23 are not modelled.

The model is a check of the configuration only and changes nothing a
program sees: Sense ID byte 3 is X'01', or X'03' for a 3380 (GA26-1661-9
Fig. 4-3, note 1); with the speed matching buffer X'C1' or X'C3'. Without
a model a director takes any one option, and its features decide as
before.

### `[device."nnn"]`

The hardware of the device with the number `nnn` of the IOCP, in
hexadecimal: its settings and switches, which are not the host side of
`emio.toml`. Only a 3287, a 2703 line, a 3340, a 3344 and a 1403 take
them, each its own keys; a section for another device, or for a number not
in the IOCDS, is refused.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `terminal_control` | string | required for a 2703 line | The terminal control of the line's line set: `twx` (Telegraph Terminal Control Type II, TWX stations; MVS's `ADAPTER=TELE2`), `ibm1` (IBM Terminal Control Type I, the 2741; `ADAPTER=IBM1`) or `bsc` (the Synchronous Terminal Control for EBCDIC, binary synchronous point-to-point lines; `ADAPTER=BSCA`). The lines of a line set, an aligned group of eight start/stop or four BSC addresses, have one terminal control |
| `switched` | boolean | `true` | A 2703 line's data set is on the switched network and answers calls automatically: a call comes only while the line's Enable waits for it; a BSC line with the control unit's `autocall` also calls by Dial. `false`: a leased line, whose terminal or other end can connect at any time (and a BSC line's Enable ends at once, its other end there or not) |
| `buffer` | integer | `1920` | The 3287's buffer size: `960` (480 by default, 960 after Erase/Write Alternate), `1920`, `2560`, `3440` or `3564` (1920 by default, the size itself after Erase/Write Alternate); `3564` not on a 3274 B unit |
| `print_line` | integer | `132` | The maximum print line of an unformatted printout, 1 to 132 print positions |
| `form_lines` | integer | `66` | The lines of a form, from one skip stop to the next, 1 to 99: where a form feed goes |
| `model` | string | IODEVICE's `MODEL=`, else by the image's size | A 3340's data module, `35`, `70` or `70F`, or a 3344's model, `B2` or `B2F`: the 70F and the B2F have fixed heads ([devices](devices.md#dasd)). IOCP's `MODEL=` has one or two characters (GC24-3964-3 p. 2-13) and cannot name them. A `MODEL=` given beside it is documentation, as the IOCP does not validate it, and must be the same or its first two characters (`MODEL=70` with `70F`); otherwise the power-on reset refuses it, naming the device, both values and the valid ones |
| `ucs` | boolean | `false` | The 1403's universal-character-set feature: the UCS commands (gate, load with and without folding, block data check and its reset) and the compare of each code with the UCS storage once a load has written it ([devices](devices.md#1403-printer-unit1403)). `false`: the N1 without the feature, which rejects them. `ferrite import hercules` writes `true` for each 1403 |

### `[diagnostics]`

Settings of the emulator, not of the machine.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `dump_on_disabled_wait` | string | none | A directory: at each disabled wait `ferrite run` writes a dump there, `wait-NNN` with `.keys` and `.txt`, as the operator's `dump` does (FE0214I; FE0215E if it fails). `dumps` or a directory in `dumps/` lies in the directory of `dumps` below, where that names another, so that all of a CPC's dumps are in one place |
| `dumps` | string | `dumps` | The directory of the dumps the CPC's SE takes, `dump-NNN` with their parts: relative to the CPC directory, or absolute, as `ferrite cpc new` writes it, `<dumps>/<cpc>`, where `ferrite.toml` sets the storage root `dumps` ([below](#ferritetoml)); the SE makes it at the first dump, and reads this key at each dump and listing. An empty one is refused. An absolute one ties the CPC directory to this host's storage; the SE API takes one only unchanged, as a client names no host path, and otherwise `dumps/`, a directory in it or one of the CPC's library |
| `run_log` | boolean | `true` | `ferrite run` writes `logs/run.log`, the log of what it shows and of what is typed ([commands](commands.md#the-log-of-a-run)); `false`: no log, and FE0238I does not come. There is no key for its place or its size |

### `[tcpip]`

X'75', the TCP/IP instruction of Hercules, for guest socket libraries such
as libc370's (FTPD, HTTPD and mvsMF on MVS/CE and TK5): installed by the
facility `tcpip` (`facilities = ["tcpip"]`, off by default). With it every
guest program, in the problem state too, can use the host's network
through IPv4 sockets numbered 1 to 255 for the CPC; a system reset or a
load closes them. The section is refused without the facility.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `bind` | string | none: all of the host's addresses | The IPv4 address a guest's BIND to INADDR_ANY binds instead, such as `127.0.0.1` for this host only |

### `[diag8]`

DIAGNOSE X'008', the operator's commands from the program by VM's register
convention, as Hercules' `DIAG8CMD ENABLE`: installed by the facility
`diag8` (`facilities = ["diag8"]`, off by default;
[commands](commands.md#diagnose-x008)). Without it DIAGNOSE is a
specification exception, whatever its code. The section is refused without
the facility.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `shell` | boolean | `false` | The command `sh`, a host shell command in the CPC directory, at the console, in scripts and through DIAGNOSE X'008' (as Hercules' `SHCMDOPT ENABLE DIAG8`). With it, a program of the guest can run any host command as the user of `ferrite run`; without it, `sh` is refused (FE0314E). On Windows it needs a program `sh` on the `PATH`, such as that of Git |

## `iocds/<slot>.iocp`

IOCP source in its card format (GC28-1027-7; `crates/se/src/iocp.rs`):
columns 1-71, a continuation mark in column 72, continuation lines from
column 16. The slot is the reset profile's `iocds` (`A0` by default).
Errors and warnings carry the IOCP's message numbers (ICP*nnn*I); `ferrite
iocp <file>` checks a file alone.

The power-on reset reads the slot's IOCDS, not its source, as the real
machine reads its IOCDS from the processor controller. `ferrite iocp build`
builds it ([commands](commands.md#ferrite-iocp)), and `ferrite run` builds it
before the power-on reset when there is none, when the one there has no
header (it was written by beta.3 or before), or when the source has changed
since its build (FE0116I). The build writes nothing if the source has errors,
and the slot keeps its IOCDS. Under `ferrite se` the SE builds the slot
(`buildIocds`), and before a power-on reset only where there is none or the
one there has no header (FE0814I); the CPC process never builds it.
`cpc.toml` is in neither checksum: a change of it needs no build.

## `iocds/<slot>.iocds`

The compiled configuration as TOML, behind a header of two lines that
says where it comes from:

```
# IOCDS A0, built by ferrite iocp from A0.iocp. Change the source and build it again; do not edit this file.
generated = { format = 1, by = "ferrite 0.9.0", from = "A0.iocp", at = 2026-12-12T09:30:00Z, source = "crc32:89abcdef", iocds = "crc32:01234567" }
```

| Field | Meaning |
|---|---|
| `format` | The IOCDS's own format; a Ferrite refuses one higher than its own (FE0119E) |
| `by` | The Ferrite that built it |
| `from` | Its source, in the slot's directory |
| `at` | When it was written, in UTC |
| `source` | The CRC-32 (IEEE 802.3) of the source file's bytes as read: a different one means the source has changed since the build |
| `iocds` | The CRC-32 of the bytes after the header: a different one means the file was edited by hand, and it is refused (FE0118E) |

The file is written as a new file and renamed into place, so that no
IOCDS is half written. What the power-on reset does with each state of
the slot:

| The slot's IOCDS | `ferrite run` | `ferrite se` |
|---|---|---|
| Missing, or without a header | builds it (FE0116I) | builds it (FE0814I), unless the slot is write-protected or has no source: the reset fails |
| Edited by hand | refuses it (FE0118E): put the change into the source and build again | the same |
| Older than its source | builds it again (FE0116I, with the time of the last build) | uses it as built (FE0813W): build it again with `ferritectl iocds <cpc> build <slot>` (`buildIocds`) |
| Without its source | uses it (FE0120I) | the same |
| Of a newer format, or unreadable | refuses it (FE0119E): build it again with this Ferrite | the same |

A build that cannot write the slot, as in a read-only CPC directory,
leaves the slot as it was; the power-on reset uses the IOCDS as built
(FE0117W). A read-only CPC directory with a current IOCDS needs no write.

## `iocds/<slot>.report`

Written with each build: the listing of the statements, each message under
its statement, then the CHPID summary, the I/O device report and the CHPID
report, laid out as GC28-1027-7 chapter 5 and appendix B: pages of 55
lines, a form feed between them.

| Statement | Keywords | Meaning |
|---|---|---|
| `ID` | `MSG1='...'`, `MSG2='...'` (one of them) | The IOCDS's identification |
| `CHPID` | `PATH=((cc,ch,set),...)`, `TYPE=BL\|BY` | Channel paths: the CHPID `cc`, the S/370 channel number `ch`, the channel set `0` or `1`; block or byte multiplexer |
| `CNTLUNIT` | `CUNUMBR=nnn`, `PATH=(cc,...)` (1 to 4), `UNIT=type`, `UNITADD=((aa,n),...)` (1 to 8 ranges), `SHARED=Y\|YB\|N`, `PROTOCL=D\|S\|S4` (optional) | A control unit: its number, paths, type and unit addresses |
| `IODEVICE` | `ADDRESS=(nnn[,count])`, `CUNUMBR=(nnn,...)` (1 to 4), `UNIT=type` (1 to 5 letters and digits), `MODEL=m` (optional, 1 or 2 letters and digits, GC24-3964-3 p. 2-13; longer is ICP121I, another character ICP139I), `UNITADD=aa` (optional), `TIMEOUT=Y\|N` (optional); `PATH` is accepted and not used | Devices: number, control units, type and model ([devices](devices.md)) |

The MVS SYSGEN keywords of `IODEVICE` (`FEATURE`, `TCU`, `ADAPTER`,
`SETADDR`, `OPTCHAN`) are ignored, as with `IGNORE=YES`. A configuration
needs a card reader or a tape (ICP300I). A device is in the channel set of
its paths: set 0 if it has a path there, else set 1. A disk whose control
unit has paths on several channels of its set (a CKD drive, or a 3370),
and a tape on a 3803 or a 3480 control unit, answers at each channel's
address, the primary address at the lowest (FE0113I); a device number on
another of its channels is an alternate address, and a load of it loads
from the primary (FE0115W). A disk on more than one control unit,
`IODEVICE CUNUMBR=(070,090)`, answers at every channel of every one of
them: the primary address on the lowest channel of all, the others its
alternate addresses, FE0113I naming the control unit of each that comes
through another one. IOCP's rules for it (GC28-1027-7 pp. 1-9, 1-11, 2-5,
2-18): its control units have one `PROTOCL` and one `SHARED` (ICP246I) and
are on different channel paths (ICP247I); a device has at most four
channel paths in all (ICP306I); a logical control unit, the control units
that share devices, has at most four channel paths and four control units
(ICP310I). Another device answers at its primary address alone, and
FE0114W says why: the 0671, the 3310, the 9332, the 9335 and the 9336 have
one path; the 2314, the 2305 and a disk on two kinds of storage control
take one control unit; a tape on a 2803 or a 3411 has no channel switch,
and a tape on more than one control unit takes one; a drive of another CPC
is not a disk drive of this CPC.

## `emio.toml`

The host side of each device, by device number in hexadecimal:

```toml
[device."0C0"]
backend = "tn3270"
lu = "TSO"
```

A device without an entry is attached where its type allows that
(displays, readers, punches, printers, tapes without a tape mounted) and
reported otherwise (FE0104W); of a punch or a printer without its file the
same message says that its output is lost. Which backend a device type
takes is in [devices](devices.md).

A device has one entry. The number may be written without its leading
zeros and with small letters, so `[device."E"]` and `[device."00E"]` are two
entries for the device 00E: an error that names both, and the power-on reset
is refused (FE0001E).

An entry for a device that is not in the IOCDS is passed over. The
power-on reset says so (FE0121W) if no other IOCDS slot of the CPC has the
device either, as one `emio.toml` serves them all. The
backends of adapters and lines (`ctca`, `ctce`, `ctci`, `ctct`,
`telnet-line`, `bsc-line`, `tcpnje`) are an exception: without their device,
a `CTCA` or `3088` or a line of a `2703`, in the IOCDS that the CPC uses,
the power-on reset is refused (FE0001E).

An entry may name the image it belongs to, beside its backend:
`image = "MVS1"`, an image's name (1 to 8 letters A to Z and digits, the
first a letter; lower case is read as upper case).
`ferrite cpc new --from` and `ferrite image new` write it in the entries
of a system's volumes, whose shadow files are the image's, in
`images/<IMAGE>/dasd/`; `ferrite image remove` takes exactly the entries
that name the image. An entry without it is the CPC's.

| `backend` | Keys | Meaning |
|---|---|---|
| `ckd` | `path` (required), `fsync`, `shadow`, `readonly` | A CKD disk image: Hercules CKD, CCKD or CCKD64, locked exclusively while the run has it open; a compressed one with shadow files, the file written locked exclusively and the others shared; with `readonly` and no `shadow`, opened to be read and locked shared |
| `ckd-remote` | `server` (required), `device` | A drive of another Ferrite CPC, served by its `[device-server]` (shared DASD). It is reached at power-on reset: the server gives its image's type, cylinders and heads, and a drive whose type or heads differ from the IOCP's `UNIT`, or that is not served, is refused. A lost connection makes the drive not operational (cc 3) until it connects again, tried at most once a second at the next I/O instruction (FE0218W, FE0217I) |
| `fba-remote` | `server` (required), `device` | A 3370 of another Ferrite CPC, served by its `[device-server]`. It is reached at power-on reset: the server gives the device type and the image's blocks, from which the model comes (or `MODEL=` of `IODEVICE`); a drive that is no 3370, or not served, is refused, as is `fba-remote` for another type: the 0671, the 3310 and the 933x have one path. Its usage counts are the serving CPC's (`offload` refuses it). A lost connection as for `ckd-remote` |
| `fba` | `path` (required), `origin`, `blocks`, `shadow`, `readonly` | An FBA disk image, Hercules' formats: plain, the device's blocks of 512 bytes from offset 0 with no header, or compressed (CFBA), by its header; locked exclusively while the run has it open; a CFBA image with shadow files as for `ckd`, and `readonly` without `shadow` as for `ckd`. The device has the image's blocks (or `blocks` of a plain one), at most its model's |
| `tape` | `path` (required), `format`, `readonly`, `compress`, `method`, `level`, `chunksize` | A tape image, AWS or HET; locked exclusively when writable, shared when read-only |
| `integrated` | none | The integrated console of `ferrite run`, for one 3215 or 1052 |
| `telnet` | `lu`, `group`, `prompt` | A 3215 or 1052 for a telnet client in line mode, on the TN3270 port |
| `tn3270` | `lu`, `group` | A display for TN3270 sessions |
| `card-reader` | `path` (required), `format`, `eof` | A card deck placed in a reader's hopper at power-on reset (`eof`) |
| `socket-reader` | `port` (required), `bind`, `format`, `eof` | A reader that takes a deck from each TCP connection when the sender closes it, within [the limits of the 3505](devices.md#3505-card-reader-unit3505-2540r-2540-2501) (End of File pressed after each, and at the start with `eof`) |
| `print-file` | `path` (required) | A file the printer's lines are appended to as ASCII text, for this device alone; other programs can read it meanwhile; a code with no printable character is a blank, as a 1403 prints nothing for a code not on its chain |
| `punch-file` | `path` (required), `format` | A file the punched cards are appended to, for this device alone; other programs can read it meanwhile |
| `socket-punch` | one of `connect`, `port` (with `bind`); `format`, `pause` | A punch that sends its cards over TCP, a connection for each deck: to an address, or to the client of its port; [what ends a deck, and what becomes of it](devices.md#cards-over-tcp-socket-punch) |
| `ctca` | one of `peer`, `listen` (with `bind`), `connect` | The other side of a channel-to-channel adapter: a device of this CPC, or another Ferrite over TCP |
| `ctci` | `network` (required) | One address of a CTCI pair, as Hercules' `CTCI`: the devices that name the same network share one interface, whose host side is the network (`[network.NAME]` below) |
| `ctct` | `lport`, `rhost`, `rport` (required), `bufsize`, `bind` | One address of a CTCT pair, as Hercules' `CTCT`: both addresses of the pair, the even one and the odd one after it, are `ctct`. Each has a TCP connection of its own: it connects from `lport` (bound as the source port) to `rhost:rport`; if that fails, and after a lost connection, it listens on `lport`, takes only a connection from `rhost:rport`, and connects again about every second. TK5's MVSDDT pair: `610` with `lport = 17610`, `rport = 18610`, `611` with 17611 and 18611 |
| `ctce` | `lport`, `rhost`, `rport` (required), `bind` | One side of a channel-to-channel adapter whose other side is a Hercules `CTCE`, as Hercules' `CTCE lport rhost rport`: the device is the adapter of `ctca`, only the link differs. It listens on `lport` and connects to `rhost:rport`, again every second while the partner is not there. VM/370 CE's XNET pair: `0500 CTCE 30882 127.0.0.1 30880` on one Hercules is `lport = 30880`, `rport = 30882` on the Ferrite that is its partner |
| `telnet-line` | `port` (required), `bind`, `break_key`; for a TWX line `eol`, `parity`, `answerback`, `skip`; for a 2741 line `code`, `element`, `receive_interrupt`, `transmit_interrupt`, `print_inhibit`, `aliases` | The terminal of a 2703 start/stop line for telnet clients, a Teletype (TWX) or an IBM 2741 by the line's terminal control: the lines with the same `port` and `bind` are a group, and a connection is a call on the first of them that answers, or is refused (`BUSY`); the keys of the other terminal are refused |
| `bsc-line` | `port` with `bind`, `connect`: at least one, or a switched line with the control unit's `autocall` | The other end of a 2703 BSC line over TCP, as Hercules carries one: a connection on `port` is a call while the line answers (a switched line's Enable waits, a leased line has none), otherwise it is closed; a leased line calls `connect` while it has no call, every second; a switched line with `autocall` makes its Dials' calls |
| `tcpnje` | `lnode`, `rnode`, `lport`, `rhost`, `rport` (required), `bind` | The far station of a leased 2703 BSC line (`terminal_control = "bsc"`, `switched = false`) whose other end is NJE over TCP, as Hercules' `TCPNJE`: the device is the 2703 line, the station plays its other end as Hercules' does and carries the records over TCP. It listens on `lport` while a program drives the line, and connects to `rhost:rport` when the program begins the link (SOH ENQ). MVS/CE's `0602 TCPNJE 2703 LNODE=SYSA RNODE=SYSB LPORT=1175 RPORT=1175 RHOST=10.10.10.10` is `lnode = "SYSA"`, `rnode = "SYSB"`, `lport = 1175`, `rhost = "10.10.10.10"`, `rport = 1175` |

The files of `ckd`, `fba`, `tape`, `print-file` and `punch-file` are
locked while the run has them open. A file that another process has
locked, and still has after a second's tries, stops the power-on reset
(FE0001E), and `mount` refuses the tape. The second is for a child process
that a Ferrite process starts (the operator's `sh`): it holds the
process's locks from its fork to its exec, a few milliseconds. On Windows
no other program can read a locked file; a print or punch file is there
kept from other writers without a lock, so that it can be read.

The keys of the backends:

| Key | Backends | Type | Default | Meaning |
|---|---|---|---|---|
| `path` | `ckd`, `fba`, `tape`, `card-reader`, `print-file`, `punch-file` | string | required | The file |
| `fsync` | `ckd` | string or integer | `"never"` | When the image file is synchronized with the host's disk, so that a failure of the host loses nothing (a failure of the emulator loses nothing in any case): `"always"`, at the end of every channel program that wrote, before its ending; an integer from 1, at most so many seconds after a write; `"never"`, when the image is closed at the end of the run, as with every setting, and a compressed one once before its first write. What each guards against and costs: [DASD](devices.md#dasd) |
| `shadow` | `ckd`, `fba` | string | none | Hercules' `sf=`: the name of the image's shadow files, relative to the CPC directory. The character before the last `.` of the file name (or its last character, without a `.`) is the shadow's number, 1 to 8: `dasd/vm50-1_*.shadow` names `dasd/vm50-1_1.shadow` and the next. The base needs to be compressed (CCKD, CCKD64 or CFBA). The shadows that exist from 1 on are opened, up to the first that does not; a track is read from the highest file that has it; the highest file is written, unless it is read-only (its permissions, or the base with `readonly`): then a new shadow file above it is made and written (FE0110I). So the base and shadows that are read-only stay as they are; at most eight shadows |
| `readonly` | `ckd`, `fba` | boolean | `false` | Hercules' `ro`: with `shadow`, the base is not written, and a shadow file is. Without `shadow` the drive is read-only: the image is opened to be read, locked shared and never written, also not repaired or closed when a killed run left it open; a write is rejected as the drive's Write Inhibit switch in the Read-Only position rejects it, or the 2314's file mask, or the 3380's and 3390's inhibited path ([devices](devices.md#dasd)). Several drives may have one read-only image |
| `origin` | `fba` | integer | 0 | Hercules' `origin`: the block of a plain image's file that is the device's block 0; refused for a CFBA image |
| `blocks` | `fba` | integer | to the end of the file | Hercules' `numblks`: the device's blocks of a plain image, from `origin` on; refused for a CFBA image |
| `format` | `tape` | string | by the extension: `het` for `.het`, else `aws` | `aws` or `het` |
| `readonly` | `tape` | boolean | `false` | Mounted without a write-enable ring |
| `compress` | `tape` | boolean | `true` | HET: compress the blocks written |
| `method` | `tape` | integer | `1` | HET: `1` zlib, `2` bzip2 |
| `level` | `tape` | integer | `4` | HET: the compression level, 1 to 9 |
| `chunksize` | `tape` | integer | `65535` | HET: the chunk size, 4096 to 65535 |
| `lu` | `tn3270`, `telnet` | string | the device number | The LU name a client asks for (for `telnet`, as its terminal type's suffix, `ansi@NAME`); a name of its own reserves the device for clients that ask for it |
| `group` | `tn3270`, `telnet` | string | none | A group name: a client asking for it gets the first free display or console of the group |
| `prompt` | `telnet` | boolean | `false` | A line FE0501I to the client when a read begins to wait (Hercules prompts unless `noprompt`) |
| `format` | `card-reader`, `socket-reader`, `punch-file`, `socket-punch` | string | `text` | `text`: ASCII, one card a line, translated to and from EBCDIC (a punched card's trailing blanks removed); `binary`: 80 bytes of EBCDIC a card |
| `eof` | `card-reader`, `socket-reader` | boolean | `true` | `card-reader`: End of File is pressed after the deck; `false` leaves the reader not ready after the last card, for more decks. `socket-reader`: End of File is pressed at the power-on reset with the hopper empty, so that a read gets unit exception as after a deck; `false` leaves the reader not ready until its first deck |
| `pause` | `socket-punch` | integer | `10` | A deck ends after so many seconds without a card, 1 to 3600 |
| `port` | `socket-reader`, `socket-punch`, `telnet-line`, `bsc-line` | integer | required (`socket-punch`, `bsc-line`: none) | The TCP port |
| `bind` | `socket-reader`, `socket-punch`, `ctca`, `ctct`, `ctce`, `telnet-line`, `bsc-line`, `tcpnje` | string | `localhost` for `socket-reader`, `socket-punch`, `telnet-line` and `bsc-line`, `127.0.0.1` for the others | The address to bind to. For these four `localhost` is 127.0.0.1 and `::1`, as for `[tn3270]`, and telnet lines of one port on `localhost` and on `127.0.0.1` or `::1` are one group, on both addresses; on a host without `::1` it is on 127.0.0.1 alone, its lines on `::1` too. The others bind one address; for `ctct`, `ctce` and `tcpnje` it is the address `lport` is bound on (a partner on another host needs an address of this host that reaches it) |
| `peer` | `ctca` | string | none | The device number (hexadecimal) of the other side in this CPC, whose own `peer` names this device |
| `listen` | `ctca` | integer | none | The TCP port another Ferrite's side connects to |
| `network` | `ctci` | string | required | The network of `[network.NAME]` the device's interface uses |
| `lport` | `ctct`, `ctce`, `tcpnje` | integer | required | The local port: the port listened on for the partner; for `ctct` also the source port of the connect to it |
| `rhost` | `ctct`, `ctce`, `tcpnje` | string | required | The partner's host, a name or an address (resolved at the start; `ctce` and `tcpnje`: IPv4) |
| `server` | `ckd-remote`, `fba-remote` | string | required | The other CPC's device server, `host:port` |
| `device` | `ckd-remote`, `fba-remote` | string | this device's number | The drive's device number on the other CPC, hexadecimal |
| `rport` | `ctct`, `ctce`, `tcpnje` | integer | required | The partner's port: the one connected to; for `ctct` the only source port a connection to `lport` is taken from, for `ctce` the port a connection's hello must give |
| `lnode` | `tcpnje` | string | required | This side's node, 1 to 8 letters, digits, `@`, `#`, `$` (EBCDIC on the wire): the OPEN this side sends names it first, an OPEN the partner sends must name it second (Hercules' `LNODE`) |
| `rnode` | `tcpnje` | string | required | The partner's node, the same way (Hercules' `RNODE`) |
| `bufsize` | `ctct` | integer | `1024` | The bytes of its stream a Read on the address takes, 1 to 65527; its block is `bufsize` + 10 bytes (MVSDDT needs 1024) |
| `connect` | `ctca`, `bsc-line`, `socket-punch` | string | none | The address (`host:port`) of another Ferrite's side to connect to, tried again every second; for `socket-punch` the address that takes the decks, an IPv6 one in brackets (`[::1]:3505`, `[fe80::1%eth0]:3505`): without them the port is what follows the last colon; for `bsc-line` only on a leased line (`switched = false`), the line's other end |
| `eol` | `telnet-line` | string | `xoff` | What the client's Enter sends to the line: `xoff` (X-OFF, which ends the 2703's read), `cr` (carriage return), `cr-xoff` (both) |
| `parity` | `telnet-line` | string | `mark` | The eighth bit of the characters typed: `mark` (always one, TCAM's TTYC), `space` (always zero), `even`, `odd` |
| `answerback` | `telnet-line` | string | none | The answer-back the terminal sends when the line sends WRU, as the Teletype's answer-back drum; TOML escapes such as `\r` and `\u0011` give control characters |
| `skip` | `telnet-line` (TWX) | list of strings | `[]` | The line's characters, two hexadecimal digits each as the program writes them (the TWX code, the eighth bit in bit 7), that the terminal's printer is not given: a program's idles, such as TCAM's `"DF"` on TK5 (Hercules' `skip=`) |
| `break_key` | `telnet-line` | string | none | A key of the client that is the BREAK key (a 2741's ATTN), `^@` to `^_` (such as `^C`); telnet's BREAK and INTERRUPT PROCESS always are |
| `code` | `telnet-line` (2741) | string | `correspondence` | The 2741's code: `correspondence` (MVS's 2741C), `bcd` or `ebcd` (2741P, PTTC) |
| `element` | `telnet-line` (2741) | string | `courier-72` | The print element of a correspondence 2741: `courier-72` (the "1" key prints 1 and ±) or `manifold-72` (] and [) |
| `receive_interrupt` | `telnet-line` (2741) | boolean | `true` | ATTN while the terminal receives holds the line at space |
| `transmit_interrupt` | `telnet-line` (2741) | boolean | `true` | The 2703's Break locks the keyboard (Transmit Interrupt, GA24-3415-3 p. 13), as TSO recommends it (GC28-0645-4 p. 147); TK5's TCAM sends one before each output, so that ATTN while it prints is the Receive Interrupt |
| `print_inhibit` | `telnet-line` (2741) | boolean | `true` | Bypass from the line stops printing (a password is not shown), restore resumes it |
| `aliases` | `telnet-line` (2741) | table | the code's | Characters the client may type for characters of the print element, as `{ "~" = "¬" }`; added to the code's own (correspondence: `\|` for ±, `<` for ¢, `>` for the degree sign, as TCAM's CR41 takes those keys; BCD: `\|` for ±, `^` for the degree sign). An entry takes the place of the code's own alias for the same typed character; a code's own alias cannot be removed |

**The sidecar of a disk image**. What a disk's program writes beyond the
image's data has no place in a Hercules image: the flag bits 6-7 of a CKD
track's home address (Write Home Address, Write Special Home Address: '10'
a defective track, '01' its alternate) and a 3370's defective blocks
(Locate's Format Defective Block). The drive keeps them in a file beside
the image, `<image file>.ferrite.toml`, which only Ferrite reads and
writes:

```toml
# Ferrite: home address flags of this image. Not part of the image.
version = 1
tracks = [
  { cylinder = 0, head = 1, flag = "10" },
  { cylinder = 404, head = 0, flag = "01" },
]
```

A 3370's has `blocks = [ ... ]` instead: the blocks of the file (`origin`
plus the device's block), in the order Format Defective Block assigned
them, so that 3370s on parts of one plain file keep theirs in one sidecar.
It is made at the first flag that is not '00' (or the first defective
block), by a new file and a rename, and removed when the last track is
written '00'. With `shadow` the drive reads the sidecar of the highest
file of the chain that has one, else the base's, and writes beside the
file its writes go to; a sidecar written empty hides those below it. A
sidecar Ferrite cannot read, a version other than 1, a flag other than
'00' to '11', a track or block outside the image (but for the CE and SA
tracks beyond it, below), and a sidecar at the name of the next shadow
file to be made (it belongs to a shadow file deleted since) are power-on
errors that name the file. `ferrite dasd copy` takes the sidecar along
(with `--shadow`, the one `ferrite run` reads), `dasd init` and `copy`
refuse a target whose sidecar is there, and `dasd check` checks it by the
same rules ([commands](commands.md#ferrite-dasd)). Hercules and
`ferrite import hercules` ignore the file: an image taken to Hercules, or
copied without it, loses its flags and defective blocks. A `ckd-remote` or
`fba-remote` drive has the server's.

**The tracks file of a disk image**. The CE and SA cylinders of a 3340,
3344, 3350, 3375 or 3380 on the 3880 that the image lacks (the 3350's
1,024 and 1,025, the 3380's X'FFFD', and those of a smaller image) are
kept beside it in `<image file>.ferrite.tracks`, each track written in the
image's track format; only Ferrite reads and writes it
([devices](devices.md), "The CE and SA tracks beyond the image"). It is
made when a program first writes such a track, written whole by a new file
and a rename, and follows the chain of `shadow` as the image does: a track
is read from the highest file that has it. Its rules are the sidecar's: a
file Ferrite cannot read, a track that is no CE or SA track beyond the
image, and a file at the name of the next shadow file to be made are
power-on errors that name the file; `dasd init` and `copy` refuse a target
with one, `copy` takes none along, and `dasd check` checks it. The sidecar
may name such a track's flags.

### `[network.NAME]`

The host side of CTCI devices: a NAT built into Ferrite, on a thread of
its own, between the guest's address and the host's own sockets. No
privileges and nothing installed; the same on every host.

```toml
[device."500"]
backend = "ctci"
network = "lan"

[device."501"]
backend = "ctci"
network = "lan"

[network.lan]
guest = "192.168.200.1"
host = "192.168.200.2"
forward = ["tcp:2221:21", "tcp:2323:23", "udp:7777:7"]
```

| Key | Type | Default | Meaning |
|---|---|---|---|
| `guest` | string | required | The guest's IPv4 address |
| `host` | string | required | The host's address as the guest sees it: the guest's gateway and name server. A connection or datagram to it goes to the host's loopback address (127.0.0.1), a datagram to its port 53 to the name server; Ferrite answers its pings |
| `forward` | list of strings | `[]` | The host's ports forwarded to the guest, `PROTOCOL:[ADDRESS:]PORT:GUEST-PORT` with `tcp` or `udp` and the address to bind to (default 127.0.0.1): `tcp:2221:21` makes `ftp localhost 2221` reach the guest's port 21. A connection or datagram to such a port comes to the guest from the `host` address and a port of 49152 to 65535; a port the host does not let Ferrite bind is told (FE0208W) and left out |
| `dns` | string | the first IPv4 `nameserver` of `/etc/resolv.conf`, if any | Where the guest's datagrams to port 53 of the `host` address go: `ADDRESS` or `ADDRESS:PORT` |
| `mtu` | integer | `1500` | The longest IP packet given to the guest, 68 to 20470; a longer datagram from the host is dropped |

What the NAT does: the guest's TCP connections end in a TCP stack of
Ferrite (smoltcp), which answers the guest's SYN once the host has made
the connection to the destination (a reset if it cannot, after 30 s at the
most), and copies the data both ways; a SYN from a guest port whose last
connection is still being ended begins a new one (a TIME-WAIT reclaim, as
nsf370's TSTTCPW makes); UDP datagrams go out on a host socket per guest
port, and the answers come back from where they came from (a flow ends
after 120 s without a datagram). Not in this step: ICMP to other addresses
than `host`, IP fragments (both dropped), IPv6; TCP urgent data passes as
ordinary data. The host reaches the guest only through `forward`; a routed
interface with an address of the guest's own, as Hercules' tun, is to
come.

## `profiles/reset/<name>.toml`

The profile `ferrite run` activates, `default` unless `--reset` names
another; without a file `default` has the defaults below.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `description` | string | none | What the profile is for, shown in the SE's list of profiles; the power-on reset does not read it |
| `iocds` | string | `A0` | The IOCDS slot of the power-on reset |
| `load` | string or boolean | `true` | Load during activation: a load profile's name, `true` for `default`, `false` for no load (the CPUs stay stopped until the operator's `load`); `--load` and `--no-load` come first |
| `load_waits_for` | string | none | The load during activation waits for a client on this device: the device number, hexadecimal, of a TN3270 display or of a 3215 or 1052 with the backend `telnet` |

**`load_waits_for`** is for a system whose console is a 3270 display. The
display is not ready until a client is connected, and MVS that finds no
console ends in the disabled wait 007. At a real machine the operator
switches the display on first. With

```toml
load_waits_for = "010"
```

the CPC is powered on and reset, FE0241I says where to connect, and the load
begins as soon as a client has the display 010 and it is ready. A client at the
session menu or on another display does not start it. If a client is there
already, the load does not wait.

- There is no time limit. Without a client the CPC stays reset and not loaded:
  leave the key out where nobody connects, as in an unattended start.
- `load` at the prompt loads at once. It ends the wait, and so do `start`,
  `restart` and `reset`, after which the load at power-on does not come any
  more (FE0242I). A `load` whose IPL fails has reset the system and ends the
  wait too; one that is refused before, as for a wrong profile, does not.
  [Under `ferrite se`](commands.md#a-load-that-waits-for-a-client)
  the activation's job waits.
- `--load` waits too, as it only names another load profile. `--no-load` and
  `load = false` load nothing, and so nothing waits. A later `load` never
  waits.
- A device that has another backend, as the integrated console, which needs no
  client, is refused before the power-on reset. One that turns out to be no
  display, or is not attached, is FE0243E: the CPC is reset, not loaded.

The SE reads and writes the profiles, cpc.toml, emio.toml and the IOCP
sources through its API; a write in JSON keeps the file it replaced as
`<name>.1`, a TOML write stores the file as sent. A file whose name ends
in anything but `.toml` (`default.toml.1`, an editor's backup) is no
profile.

## `profiles/load/<name>.toml`

One of `address` and `ldipl`, not both, the load type, load and stop, and
the load's script:

| Key | Type | Meaning |
|---|---|---|
| `description` | string | What the profile is for, shown in the SE's list of profiles; the load does not read it |
| `address` | string | The device number to load (IPL) from, hexadecimal |
| `ldipl` | string | A list-directed IPL control file, as Hercules' (`name.bin 0x0` per line: a binary file and the absolute address to load it at, hexadecimal, default 0; `*` and `#` begin comments; files relative to the control file); the PSW is taken from location 0 |
| `clear` | boolean | The load type: `true` is the load-clear key, a clear reset of the configuration before the load (every CPU's initial CPU reset with its general and floating-point registers zero, main storage and the storage keys zero, a subsystem reset; the TOD clock goes on), and the IPL or the list-directed IPL's files then go into the cleared storage; `false`, the default, is the load-normal key, which keeps storage, the keys and the registers. Either load also resets every device, as a system reset does: what was typed ahead at a console is dropped, a switched line is hung up, a TCPNJE connection is closed and reservations end; mounted tapes keep their position, a deck its next card, and TN3270 sessions stay. `load ... clear\|normal` at the prompt overrides it for one load |
| `stop` | boolean | Load and stop: `true` is the rate control at the instruction-step position for the load, so that CPU 0 enters the stopped state after the new PSW is loaded (GA22-7000-10, p. 4-36), with no instruction executed and no interruption taken, until `start`; a device end that the IPL device presents after its channel end stays pending and is taken after the start, if the PSW allows it. A load that fails stays in the load state. `false`, the default, is the process position: CPU 0 operates after the load. `load ... stop` at the prompt sets it for one load; `--load` and the reset profile's `load` take it |
| `script` | string | The load's script: a file of script steps (`script FILE`'s, but not `load` or `script`), relative to the CPC directory, that the service element starts once the load has been initiated, to answer the questions the system asks at its IPL; its waits look from before the load. `load ... noscript`, `--no-script` and a load that a script gives leave it out; a new load, a system reset and the end of the run end it ([commands](commands.md#load-scripts)) |

## `connect-screen.txt`

The screen a TN3270 client sees until the program first writes to the
display, in the format of the Hercules logo file
(`crates/host/src/connect.rs`):

| Line | Meaning |
|---|---|
| `@SBA r,c` | Position to row `r`, column `c`, from 0 |
| `@SF [H][P]` | A field at the position, highlighted (`H`), protected (`P`) |
| `@NL` | To the next line |
| `@ALIGN NONE\|LEFT\|RIGHT\|CENTER` | How the following text lines are placed |
| other text | Written at the position; `$(NAME)` is replaced |

The variables: `CPC` (the name), `MODEL`, `CPUSERIAL`, `CPUMODEL` (from
`cpu_id`), `CUU` and `cuu` (the device number in three hexadecimal
digits, upper and lower case), `CCUU` and `ccuu` (four digits), `LU`,
`GROUP`, `VERSION` (Ferrite's), `HOSTOS`, `HOSTARCH`; any other name is
an environment variable of that name, or nothing.

## Where the files are

What is not in a CPC directory has its place by its kind. The data are in
`$FERRITE_HOME`, the configuration of each program and the records of what
runs where the host keeps its users':

| Place | Linux and macOS | Windows |
|---|---|---|
| `$FERRITE_HOME`, the data: `cpcs/`, `media/`, `downloads/`, and the user's `templates/` and `systems/` | `~/.local/share/ferrite` | `%LOCALAPPDATA%\Ferrite`, the local profile, not the roaming one, as images are large |
| `ferrite`'s configuration: `ferrite.toml` | `~/.config/ferrite` | `%APPDATA%\ferrite` |
| `ferritectl`'s configuration: `cpcs.toml` and the tokens it names | `~/.config/ferritectl` | `%APPDATA%\ferritectl` |
| The records of the SEs that run on this host ([commands](commands.md#the-record-of-an-se-that-runs)) | `~/.local/state/ferrite/run` | `%LOCALAPPDATA%\Ferrite\run` |

The environment variable `FERRITE_HOME` moves the data, not the
configuration or the records. `XDG_CONFIG_HOME` takes the place of
`~/.config` and `XDG_STATE_HOME` that of `~/.local/state`, on macOS too,
where it is an absolute path. On Windows the CPC process and the SE also
keep their tokens in `%LOCALAPPDATA%\Ferrite\tokens\`, whatever
`FERRITE_HOME` is.

## `ferrite.toml`

Ferrite's own settings, in `ferrite`'s configuration directory
([above](#where-the-files-are)): `~/.config/ferrite/ferrite.toml`. Without
the file every part is in its place of today. A key or a table not listed
here is refused, naming the file.

### `[storage]`

The storage roots: where the parts that grow large are written. Each is an
absolute path; a relative one is refused, naming the key. The roots are
read when `ferrite cpc new` or `ferrite image new` makes a CPC or an
image, which name the places under them by their absolute paths; a root
changed later moves nothing that is there. A directory under a root that
is there and not empty, the files of another CPC or image of the same
name, is refused before anything is written. A CPC directory made with a
root set is no longer everything about its CPC in one folder to copy or
share: what is under the roots goes with it only by hand. Without the
roots it is, but for the bases in the shared media library; `--standalone`
([commands](commands.md)) keeps those in the CPC directory too and uses no
root.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `bases` | string | `$FERRITE_HOME/media` | The bases of the systems, at `<bases>/<system>-<version>/`, shared by the CPCs made from them. A CPC directory names them by a path relative to it only where it is `$FERRITE_HOME/cpcs/<cpc>` and the bases are in `$FERRITE_HOME/media/` |
| `volumes` | string | `images/<image>/dasd/` of the CPC directory | The shadow files of an image's volumes, at `<volumes>/<cpc>/<image>/`, made by `image new` (or `cpc new --from`) and named in `emio.toml` and in the image's `image.toml` (`volumes`); `image remove` removes them there, and `<volumes>/<cpc>/` where no other image has a directory in it |
| `output` | string | the CPC directory | The print and punch files of a new CPC's template that have a relative path, at `<output>/<cpc>/<path>`, their directories made there |
| `tapes` | string | none | Read and checked; no system or template has tape files yet |
| `dumps` | string | `dumps/` of the CPC directory | The CPC's dumps, at `<dumps>/<cpc>`, which `cpc new` writes into `cpc.toml` as `[diagnostics] dumps`; the SE makes the directory at the first dump |
| `downloads` | string | `$FERRITE_HOME/downloads` | The releases Ferrite fetches, at `<downloads>/<system>-<version>/` (`ferrite systems fetch`, `--fetch`), which may be removed once the bases are placed |

```toml
[storage]
bases = "/srv/ferrite/bases"
volumes = "/data/ferrite/volumes"
output = "/data/ferrite/output"
```

## `ferritectl`'s `cpcs.toml`

The CPCs `ferritectl` knows by a file and how it reaches their SEs,
without secrets: a `[[cpc]]` table for each, in `ferritectl`'s
configuration directory ([above](#where-the-files-are)):
`~/.config/ferritectl/cpcs.toml`. An SE of the user's own that runs on
this host needs no entry: `ferritectl` finds it by its record
([commands](commands.md#the-record-of-an-se-that-runs)). The SE API's
token is not in the file: an entry names the file that holds it
(`token_file`). `ferritectl login` adds a CPC with its token's file, and
`ferritectl logout` removes them
([commands](commands.md#ferritectl-login-hostport-cpc---as-alias)); each
changes that CPC's table alone, with the comment lines directly above it,
and nothing else of Ferrite writes the file: the rest is the user's. A key
not listed here is refused. The completeness test
`crates/hmc/tests/reference.rs` checks that each key is in this section.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `cpc` | array of tables | `[]` | The CPCs, one table each |
| `name` | string | required | The name `ferritectl` knows the CPC by, in any case; each once, in any case. It is the CPC's own, as its SE names it, unless `cpc_name` gives that |
| `cpc_name` | string | `name` | The CPC's own name, where `name` is another, as for two CPCs of one name at two SEs (`login --as`) |
| `se` | string | required | The SE's host and port, `HOST:PORT` (an IPv6 address in brackets); an SE on another host is reached through the user's own `ssh -L`, the entry naming its local end |
| `token_file` | string | none | The file that holds the SE's token, as its SE wrote it (`se.token`) or its user handed it on, a path relative to the directory of `cpcs.toml`, to the home directory after `~/`, or a full one; `ferritectl` presents it to that SE alone. Without it, it presents no token, and the SE refuses it (401), unless it is the user's own SE that runs on this host, whose token is in its CPC directory |
| `login` | boolean | `false` | Written by `ferritectl login` in an entry that it makes; it and `logout` change only an entry with it, and that one's `token_file` |

```toml
[[cpc]]
name = "MVS1"
se = "127.0.0.1:9950"
token_file = "mvs1.token"

[[cpc]]
name = "VM1"
se = "127.0.0.1:19950"  # ssh -L 19950:127.0.0.1:9950 vmhost
token_file = "vm1.token"
```
