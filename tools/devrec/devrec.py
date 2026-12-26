"""devrec: a device's behaviour on SDL Hercules, recorded as the reference,
and Ferrite checked against it (README.md).

usage:
  devrec.py record DEVICE HERCULES [OUT]    the reference, on Linux as root
  devrec.py run DEVICE FERRITE OUT          Ferrite's observations
  devrec.py compare DEVICE REFERENCE OBSERVED
  devrec.py check DEVICE FERRITE            run, then compare with ref/DEVICE.json
  devrec.py check all FERRITE               the checks of all devices, side by side

DEVICE is a module of this directory with run(backend, binary, workdir):
ctci, ctct, ctce, tcpnje or console. The reference ref/DEVICE.json carries its provenance; the
known differences are expected/DEVICE.json. Exit code 0 when every
difference is a known one."""
import datetime
import importlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

DEVICES = ('ctci', 'ctct', 'ctce', 'tcpnje', 'console')

# Not compared: times, and keys that begin with `_` (kept for reading).
IGNORED = {'t', 'tod', 'delay_ms'}


def observe(device, backend, binary, good=lambda data: True):
    """A run of the device's cases. Its directory is kept, with what it
    observed, if it fails or if `good` says no."""
    module = importlib.import_module(device)
    work = tempfile.mkdtemp(prefix='devrec-%s-%s-' % (device, backend))
    try:
        cases, version = module.run(backend, binary, work)
    except BaseException:
        print('the run failed; its directory is kept: %s' % work, file=sys.stderr)
        raise
    data = {'device': device, 'backend': backend,
            'provenance': {'version': version, 'binary': os.path.basename(binary),
                           'host': '%s %s' % (platform.system(), platform.machine()),
                           'interface': getattr(module, 'INTERFACE', {
                               'hercules': 'tun0', 'ferrite': 'built-in NAT'})[backend],
                           'date': datetime.date.today().isoformat(),
                           'masked': getattr(module, '__doc__', '').split('\n\n')[-1].strip()},
            'cases': cases}
    if good(data):
        shutil.rmtree(work, ignore_errors=True)
    else:
        write(os.path.join(work, 'observed.json'), data)
        print('the directory of the run is kept: %s' % work)
    return data


# The lines marked for the analysis below: whoever starts the tool names on its
# command line the program to be checked and the files to be read and written,
# and does it with their own rights. No name comes from outside.


def write(path, data):
    with open(path, 'w') as f:  # NOSONAR(S8707) the user's own
        json.dump(data, f, indent=1, sort_keys=True)
        f.write('\n')


def flatten(value, path=''):
    """The leaves of an observation by their path, without ignored keys."""
    if isinstance(value, dict):
        out = {}
        for k, v in value.items():
            if k in IGNORED or k.startswith('_'):
                continue
            out.update(flatten(v, '%s.%s' % (path, k) if path else k))
        return out
    if isinstance(value, list):
        out = {'%s.#' % path: len(value)}
        for i, v in enumerate(value):
            out.update(flatten(v, '%s[%d]' % (path, i)))
        return out
    return {path: value}


def known(expected, case, path):
    for e in expected:
        if e['case'] == case and (e.get('path', '*') == '*' or path.startswith(e['path'])):
            return e
    return None


def compare(device, reference, observed):
    with open(os.path.join(HERE, 'expected', device + '.json')) as f:  # NOSONAR(S8707) the user's own
        expected = json.load(f)['differences']
    ref, got = reference['cases'], observed['cases']
    bad = known_n = 0
    for case in sorted(set(ref) | set(got)):
        if case not in ref or case not in got:
            print('%s: only in %s' % (case, 'the reference' if case in ref else 'the run'))
            bad += 1
            continue
        a, b = flatten(ref[case]), flatten(got[case])
        diffs = [(p, a.get(p), b.get(p)) for p in sorted(set(a) | set(b)) if a.get(p) != b.get(p)]
        if not diffs:
            continue
        for p, x, y in diffs:
            e = known(expected, case, p)
            if e:
                known_n += 1
            else:
                bad += 1
                print('%s: %s: Hercules %r, Ferrite %r' % (case, p, x, y))
        reasons = sorted({known(expected, case, p)['why'] for p, _, _ in diffs
                          if known(expected, case, p)})
        for r in reasons:
            print('%s: known: %s' % (case, r))
    n = len(set(ref) & set(got))
    print('%d cases compared; %d known differences, %d not explained' % (n, known_n, bad))
    return bad == 0


def check_all(binary):
    """The check of each device in a process of its own, all at once; what
    they say, one after the other. True if every one passed."""
    begun, running = time.monotonic(), {}
    for device in DEVICES:
        out = tempfile.TemporaryFile('w+', encoding='utf-8')
        running[device] = out, subprocess.Popen(  # NOSONAR(S8705) the user's own
            [sys.executable, os.path.abspath(__file__), 'check', device, binary],
            stdout=out, stderr=subprocess.STDOUT)
    results = []
    for device, (out, process) in running.items():
        code = process.wait()
        out.seek(0)
        print('== %s\n%s' % (device, out.read()))
        out.close()
        results.append((device, code))
    for device, code in results:
        print('%s  %s' % ('FAIL' if code else 'PASS', device))
    print('%d s' % (time.monotonic() - begun))
    return not any(code for _, code in results)


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    verb, device = argv[1], argv[2]
    if verb in ('record', 'run', 'check') and len(argv) > 3:
        # Each machine runs in a directory of its own.
        argv[3] = os.path.abspath(argv[3])
    if verb == 'record':
        out = argv[4] if len(argv) > 4 else os.path.join(HERE, 'ref', device + '.json')
        data = observe(device, 'hercules', argv[3])
        write(out, data)
        print('reference of %d cases in %s' % (len(data['cases']), out))
        return 0
    if verb == 'run':
        data = observe(device, 'ferrite', argv[3])
        write(argv[4], data)
        print('%d cases in %s' % (len(data['cases']), argv[4]))
        return 0
    if verb == 'compare':
        with open(argv[3]) as f:  # NOSONAR(S8707) the user's own
            ref = json.load(f)
        with open(argv[4]) as f:  # NOSONAR(S8707) the user's own
            got = json.load(f)
        return 0 if compare(device, ref, got) else 1
    if verb == 'check' and device == 'all' and len(argv) > 3:
        return 0 if check_all(argv[3]) else 1
    if verb == 'check':
        with open(os.path.join(HERE, 'ref', device + '.json')) as f:
            ref = json.load(f)
        print('reference: Hercules %s on %s, %s' % (ref['provenance']['version'],
              ref['provenance']['host'], ref['provenance']['date']))
        fits = []

        def good(got):
            fits.append(compare(device, ref, got))
            return fits[0]

        observe(device, 'ferrite', argv[3], good)
        return 0 if fits[0] else 1
    print(__doc__)
    return 2


if __name__ == '__main__':
    sys.exit(main(sys.argv))
