"""devrec: a device's behaviour on SDL Hercules, recorded as the reference,
and Ferrite checked against it (README.md).

usage:
  devrec.py record DEVICE HERCULES [OUT]    the reference, on Linux as root
  devrec.py run DEVICE FERRITE OUT          Ferrite's observations
  devrec.py compare DEVICE REFERENCE OBSERVED
  devrec.py check DEVICE FERRITE            run, then compare with ref/DEVICE.json
  devrec.py check all FERRITE               the checks of all devices, side by side

DEVICE is a module of this directory with run(backend, binary, workdir):
ctci, ctct, ctce, tcpnje, console or printer. The reference ref/DEVICE.json carries its provenance; the
known differences are expected/DEVICE.json. Exit code 0 when every
difference is a known one."""
import datetime
import importlib
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

DEVICES = ('ctci', 'ctct', 'ctce', 'tcpnje', 'console', 'printer')

# Not compared: times, and keys that begin with `_` (kept for reading).
IGNORED = {'t', 'tod', 'delay_ms'}

# A leaf that one side does not have.
ABSENT = '(nothing)'

# Seconds for each check of `check all`, which take under three minutes
# together: less than CI gives the step, so that one that hangs does not cost
# the results of the others.
LIMIT = 600
# And the seconds it then has to say where its directory is and to end its
# machine, which closes within 10.
GRACE = 20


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
        return out or {'%s.{}' % path: '(empty)'}
    if isinstance(value, list):
        out = {'%s.#' % path: len(value)}
        for i, v in enumerate(value):
            out.update(flatten(v, '%s[%d]' % (path, i)))
        return out
    return {path: value}


def same(x, y):
    """Whether two leaves are equal; to Python True is 1 as well."""
    return type(x) is type(y) and x == y


def below(path, top):
    """Whether the leaf `path` is `top` or lies below it; every leaf lies
    below `*`. ints[1 is no part of ints[10]."""
    return top == '*' or path == top or path.startswith((top + '.', top + '['))


def known(entry, ref, got):
    """What an entry of expected/ says of its case: the leaves whose
    difference it explains, and what is wrong with it. `ref` and `got` are
    the case's leaves on Hercules and on Ferrite. The entry holds what
    Ferrite gives at its path, so that it explains this one behaviour and
    not whatever else comes there; only a leaf that `varies` names may have
    any number from the least to the most given with it."""
    top = entry.get('path', '*')
    if 'ferrite' not in entry:
        return set(), ['%s: the entry does not say what Ferrite gives' % top]
    says = flatten(entry['ferrite'], '' if top == '*' else top)
    leaves = {p for p in set(ref) | set(got) | set(says) if below(p, top)}
    explained, wrong, varies = set(), [], entry.get('varies', {})
    for p in sorted(leaves):
        is_, was = got.get(p, ABSENT), says.get(p, ABSENT)
        if p in varies:
            least, most = varies[p]
            explained.add(p)
            if type(is_) is not int or not least <= is_ <= most:
                wrong.append('%s: Hercules %r, Ferrite %r, not from %d to %d as expected'
                             % (p, ref.get(p, ABSENT), is_, least, most))
        elif not same(is_, was):
            wrong.append('%s: Hercules %r, Ferrite %r, not %r as expected'
                         % (p, ref.get(p, ABSENT), is_, was))
        if not same(is_, ref.get(p, ABSENT)):
            # One that is not as expected is told above, and only there.
            explained.add(p)
    if not explained and not wrong:
        wrong.append('%s: expected to differ, and does not: the entry goes' % top)
    return explained, wrong


def compare(device, reference, observed):
    with open(os.path.join(HERE, 'expected', device + '.json')) as f:  # NOSONAR(S8707) the user's own
        expected = json.load(f)['differences']
    ref, got = reference['cases'], observed['cases']
    bad = known_n = 0
    for case in sorted(set(ref) | set(got) | {e['case'] for e in expected}):
        if case not in ref or case not in got:
            print('%s: only in %s' % (case, 'the reference' if case in ref else
                                      'the run' if case in got else 'the expected differences'))
            bad += 1
            continue
        a, b = flatten(ref[case]), flatten(got[case])
        explained, wrong, reasons = set(), [], set()
        for e in expected:
            if e['case'] == case:
                leaves, faults = known(e, a, b)
                explained |= leaves
                wrong += faults
                if not faults:
                    # A leaf that varies may have Hercules' value this time.
                    known_n += sum(not same(a.get(p, ABSENT), b.get(p, ABSENT)) for p in leaves)
                    reasons.add(e['why'])
        for p in sorted(set(a) | set(b)):
            x, y = a.get(p, ABSENT), b.get(p, ABSENT)
            if not same(x, y) and p not in explained:
                wrong.append('%s: Hercules %r, Ferrite %r' % (p, x, y))
        bad += len(wrong)
        for w in wrong:
            print('%s: %s' % (case, w))
        for r in sorted(reasons):
            print('%s: known: %s' % (case, r))
    n = len(set(ref) & set(got))
    print('%d cases compared; %d known differences, %d not explained' % (n, known_n, bad))
    return bad == 0


def ended(process):
    """Whether a check has ended. Its exit code is left for end() to fetch:
    until then no other process gets its number, which is its group's too.
    Windows has no groups, so there it does not matter."""
    if process.returncode is not None or not hasattr(os, 'killpg'):
        return process.poll() is not None
    if hasattr(os, 'waitid'):
        return os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None
    # macOS before Python 3.13.
    state = subprocess.run(['ps', '-o', 'stat=', '-p', str(process.pid)],
                           capture_output=True, text=True).stdout
    return state.strip().startswith('Z')


def ask(process):
    """Asks a check to end. Popen's own terminate() would fetch the exit
    code of one that has just ended by itself: see ended()."""
    if not hasattr(os, 'killpg'):
        process.terminate()
    elif process.returncode is None:
        os.kill(process.pid, signal.SIGTERM)


def end(process):
    """Ends a check that runs still, and the machine it has started, also
    one that a check left behind. The check is asked first (leave_well), so
    that it can say where its directory is; what is left of it after GRACE
    seconds is killed. On Windows what a check has left behind runs on."""
    if not ended(process):
        ask(process)
        for _ in range(int(GRACE * 50)):
            if ended(process):
                break
            time.sleep(0.02)
    if process.returncode is not None:
        return
    if hasattr(os, 'killpg'):
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass  # Nothing is left of it.
    else:
        process.kill()
    process.wait()


def leave_well():
    """From here on a signal that ends the tool ends it as any failure
    does: it closes what it has started and says where its directory is. A
    second signal does not disturb that. One that is ignored, as SIGHUP
    under nohup, stays so."""
    numbers = [n for n in (getattr(signal, name, None) for name in ('SIGTERM', 'SIGHUP', 'SIGINT'))
               if n is not None and signal.getsignal(n) != signal.SIG_IGN]

    def leave(*_):
        for n in numbers:
            signal.signal(n, signal.SIG_IGN)
        raise SystemExit('the check was ended')

    for n in numbers:
        signal.signal(n, leave)


def tell(device, out):
    """What the check of the device has said."""
    out.seek(0)
    print('== %s\n%s' % (device, out.read()))
    out.close()


def check_all(binary):
    """The check of each device in a process of its own, all at once; what
    each says, as soon as it ends. One that does not end within LIMIT
    seconds has failed. True if every one passed."""
    begun, running, failed = time.monotonic(), {}, {}
    try:
        for device in DEVICES:
            out = tempfile.TemporaryFile('w+', encoding='utf-8')
            running[device] = out, subprocess.Popen(  # NOSONAR(S8705) the user's own
                [sys.executable, os.path.abspath(__file__), 'check', device, binary],
                stdout=out, stderr=subprocess.STDOUT, start_new_session=True)
        while running:
            for device, (out, process) in list(running.items()):
                late = False
                if not ended(process):
                    late = time.monotonic() - begun > LIMIT
                    if not late:
                        continue
                end(process)
                tell(device, out)
                if late:
                    print('%s: not done within %s s, ended' % (device, LIMIT))
                sys.stdout.flush()
                failed[device] = late or process.returncode != 0
                del running[device]
            time.sleep(0.1)
    finally:
        # All are asked at once, so that they close side by side, and all
        # have ended before the first print, which fails if the terminal is
        # closed.
        for _, process in running.values():
            ask(process)
        for _, process in running.values():
            end(process)
        for device, (out, _) in running.items():
            tell(device, out)
    for device in DEVICES:
        print('%s  %s' % ('FAIL' if failed[device] else 'PASS', device))
    print('%d s' % (time.monotonic() - begun))
    return not any(failed.values())


def program(name):
    """The program to run by its whole path, as each machine runs in a
    directory of its own: a file, or a name to be found on the PATH."""
    if not os.path.dirname(name) and not os.path.exists(name):
        name = shutil.which(name) or name
    return os.path.abspath(name)


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    verb, device = argv[1], argv[2]
    if verb in ('record', 'run', 'check') and len(argv) > 3:
        argv[3] = program(argv[3])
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
        leave_well()
        return 0 if check_all(argv[3]) else 1
    if verb == 'check':
        with open(os.path.join(HERE, 'ref', device + '.json')) as f:
            ref = json.load(f)
        print('reference: Hercules %s on %s, %s' % (ref['provenance']['version'],
              ref['provenance']['host'], ref['provenance']['date']))
        leave_well()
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
