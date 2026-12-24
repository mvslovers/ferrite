#!/usr/bin/env python3
"""The facilities whose instructions a workload executed, from a report
of the interpreter's counters (cargo feature `stats` of
ferrite-arch-s370, written where FERRITE_STATS says): for each facility of
the catalogue but the base, its instructions that were begun, and how
often.

    cargo build --release -p ferrite --features ferrite-arch-s370/stats
    FERRITE_STATS=/tmp/run target/release/ferrite ...
    tools/profile/facilities.py /tmp/run.000123 [/tmp/run.000045]

A report is written every 65,536 runs of instructions, to the name
FERRITE_STATS gives and a sequence number; the last one has the workload
but its last runs. With a second, earlier report the counts are the
difference, the part of the workload between the two.

An instruction is counted when it is begun, before the check of its
facility (`Cpu::operation`), so an instruction of a facility that is not
installed is counted too: a system that tests for a facility by issuing
one of its instructions shows here, whether the facility is installed or
not. An instruction that a program interruption nullifies is counted
again when it is begun again; the target of EXECUTE is counted. Where two
instructions share an operation code (X'84', X'85'), both are named. An
operation code of two facilities (X'84' and X'85'; E600 to E615 of
cp-assist and cp-assist-vmsp) is counted once, under both together
("cp-assist or cp-assist-vmsp"), as the counter cannot tell them apart.
The counters name E600 to E615 by their second byte; a report of an
earlier build has all of them as E600.

An operation code outside GA22-7000-10's instruction list that a system
issues is named with what Ferrite decided for it (OUTSIDE); any
other is "not in the catalogue".
"""
import collections
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
CATALOG = ROOT / "crates" / "isa" / "catalog"

# Operation codes outside GA22-7000-10's instruction list that the
# systems measured issue, by the counter's key, with what Ferrite does.
# Each is an operation exception. VM/SP HPO's CP tries X'B217' at its
# IPL and on its attached processor (DMKTOD, DMKAPI) with a program-new
# PSW that skips it and X'B216' after it: without the RPQ it goes on
# without them.
OUTSIDE = {
    "B216": "set the TOD-clock synchronization-selection (SS) register, remote-TOD-clock-synchronization RPQ",
    "B217": "store the TOD-clock synchronization-selection (SS) register, remote-TOD-clock-synchronization RPQ",
    "B220": "SERVICE CALL, the service-signal facility absent (D115)",
    "B2F0": "IUCV, which CP simulates for its virtual machines (D138, H132)",
}


def key(opcode):
    """The counter's key of a catalogue opcode (src/stats.rs, `opcode`):
    the first byte in the high byte, the second where it is part of the
    opcode, and the four bits of A7x and C0x."""
    if len(opcode) == 2:
        return opcode + "00"
    if len(opcode) == 3:
        return opcode[:2] + "0" + opcode[2]
    return opcode


def counts(path):
    found = {}
    for line in open(path):
        m = re.match(r"executed ([0-9A-F]{4}) \S+\s+(\d+)$", line.strip())
        if m:
            found[m.group(1)] = int(m.group(2))
    return found


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    executed = counts(sys.argv[1])
    if len(sys.argv) == 3:
        before = counts(sys.argv[2])
        executed = {k: n - before.get(k, 0) for k, n in executed.items()}
        executed = {k: n for k, n in executed.items() if n > 0}
    insns = tomllib.loads((CATALOG / "s370.toml").read_text())["insn"]
    facilities = tomllib.loads((CATALOG / "s370-facilities.toml").read_text())["facility"]
    state = {f["id"]: f["state"] for f in facilities}
    by_key = collections.defaultdict(list)
    for i in insns:
        by_key[key(i["opcode"])].append(i)
    used = collections.defaultdict(list)
    unknown = []
    for k, n in executed.items():
        entries = by_key.get(k)
        if not entries:
            unknown.append((k, n))
            continue
        names = "|".join(dict.fromkeys(e["mnemonic"] for e in entries))
        fid = " or ".join(dict.fromkeys(e["facility"] for e in entries))
        used[fid].append((n, k, names))
    order = [f["id"] for f in facilities]

    def rank(fid):
        first = fid.split(" or ")[0]
        return (order.index(first) if first in order else len(order), fid)

    for fid in sorted(used, key=rank):
        if fid == "base":
            continue
        listed = "; ".join(f"{k} {names} {n}" for n, k, names in sorted(used[fid], reverse=True))
        states = "/".join(state.get(f, "?") for f in fid.split(" or "))
        print(f"{fid} ({states}): {listed}")
    base = sum(n for n, _, _ in used.get("base", []))
    print(f"base: {base} instructions begun, {len(used.get('base', []))} operation codes")
    for k, n in sorted(unknown):
        if k in OUTSIDE:
            print(f"outside S/370, an operation exception: {k} {OUTSIDE[k]} {n}")
        else:
            print(f"not in the catalogue: {k} {n}")


main()
