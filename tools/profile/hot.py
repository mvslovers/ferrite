#!/usr/bin/env python3
"""The hot instructions of a function in a callgrind profile, with their
counts per unit of work, beside their disassembly.

    valgrind --tool=callgrind --dump-instr=yes --callgrind-out-file=cg.out \\
        target/release/examples/speed 400000 off lr
    tools/profile/hot.py cg.out target/release/examples/speed 'speed::main' 400000

The last argument divides the counts (e.g. the instructions executed), so
that a count of 1.0 is once per instruction. Only addresses executed at
least 0.7 times per unit are shown. Costs of calls are not counted at the
call instruction.
"""
import collections
import re
import subprocess
import sys

profile, binary, function, per = sys.argv[1], sys.argv[2], sys.argv[3], float(sys.argv[4])

names = {}
counts = collections.Counter()
inside = False
skip = False
address = 0
for line in open(profile):
    m = re.match(r'c?fn=\((\d+)\)(?: (.*))?', line.strip())
    if m and m.group(2):
        names[m.group(1)] = m.group(2)
    if line.startswith('fn='):
        inside = function in names.get(m.group(1), '')
        continue
    if line.startswith('calls='):
        skip = True
        continue
    if line.startswith(('cfn=', 'cfi=', 'cob=', 'jump=', 'jcnd=', 'fi=', 'fe=', 'fl=', 'ob=')):
        continue
    m = re.match(r'^(0x[0-9a-f]+|\+\d+|-\d+|\*)\s+(\S+)\s+(\d+)', line)
    if not m:
        continue
    a = m.group(1)
    if a.startswith('0x'):
        address = int(a, 16)
    elif a.startswith('+'):
        address += int(a[1:])
    elif a.startswith('-'):
        address -= int(a[1:])
    if skip:
        skip = False
        continue
    if inside:
        counts[address] += int(m.group(3))

hot = sorted(a for a, c in counts.items() if c >= 0.7 * per)
if not hot:
    sys.exit('no hot instructions in ' + function)
print(len(hot), 'hot instructions, per unit', round(sum(counts[a] for a in hot) / per, 1))
dump = subprocess.run(
    ['objdump', '-d', '--no-show-raw-insn', '-C', binary,
     f'--start-address={hot[0]}', f'--stop-address={hot[-1] + 16}'],
    capture_output=True, text=True).stdout
for line in dump.splitlines():
    m = re.match(r'\s+([0-9a-f]+):\s+(.*)', line)
    if m and counts.get(int(m.group(1), 16), 0) >= 0.7 * per:
        print(f'{counts[int(m.group(1), 16)] / per:5.1f} {line.strip()[:110]}')
