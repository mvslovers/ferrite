#!/usr/bin/env python3
"""Two more runs of the acceptance, beside accept.py's, whose parts it uses.
The workflow "Release archives" makes them on Windows.

  U   a CPC directory made by an earlier release's programs (--old DIRECTORY)
      runs unchanged with these ones: MVS/CE. On every host. Its run writes
      logs/run.log, which is changed for a new file during the IPL while
      another program follows it: `tail -F`, on Windows PowerShell's
      `Get-Content -Wait`.
  W   Windows: TK5 at the window of wc3270 (--wc3270 DIRECTORY). What is
      typed goes to its console as key events, and what it shows is read
      from the console's screen buffer, with the colors: a logon, ISPF and
      IMON/370 in color, the logoff after TSO's SHUTDOWN.

    python more.py U W --old DIR --wc3270 DIR --programs DIR [accept.py's options]
"""
import argparse, collections, ctypes, hashlib, json, os, re, shutil, subprocess, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import accept as a

COLORS = ('black blue green cyan red magenta yellow white gray light-blue light-green '
          'light-cyan light-red light-magenta light-yellow bright-white').split()

PF3 = 'PF(3)'

# ---------------------------------------------------------------- another program's console
# A process has one console, so each look at wc3270's is a process of its own.


def console(pid, keys):
    """Type `keys`, [virtual key, character, control state], at the console
    of the process; or without any give its size and cells."""
    from ctypes import wintypes as w
    k = ctypes.WinDLL('kernel32', use_last_error=True)

    class Key(ctypes.Structure):
        _fields_ = [('down', w.BOOL), ('repeat', w.WORD), ('vk', w.WORD), ('scan', w.WORD),
                    ('char', w.WCHAR), ('state', w.DWORD)]

    class Record(ctypes.Structure):
        _fields_ = [('type', w.WORD), ('key', Key)]

    class Cell(ctypes.Structure):
        _fields_ = [('char', w.WCHAR), ('attr', w.WORD)]

    class Info(ctypes.Structure):
        _fields_ = [('size', w._COORD), ('cursor', w._COORD), ('attr', w.WORD),
                    ('window', w.SMALL_RECT), ('max', w._COORD)]

    def good(result):
        if not result:
            raise ctypes.WinError(ctypes.get_last_error())
        return result
    k.CreateFileW.restype = w.HANDLE
    k.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE]
    k.ReadConsoleOutputW.argtypes = [w.HANDLE, w.LPVOID, w._COORD, w._COORD,
                                     ctypes.POINTER(w.SMALL_RECT)]
    k.GetConsoleScreenBufferInfo.argtypes = [w.HANDLE, w.LPVOID]
    k.WriteConsoleInputW.argtypes = [w.HANDLE, w.LPVOID, w.DWORD, w.LPVOID]
    k.FreeConsole()
    good(k.AttachConsole(pid))

    def handle(name):
        h = k.CreateFileW(name, 0xC0000000, 3, None, 3, 0, None)
        if h in (None, w.HANDLE(-1).value):
            raise ctypes.WinError(ctypes.get_last_error())
        return h
    if keys:
        records = (Record * (2 * len(keys)))()
        for i, (vk, char, state) in enumerate(keys):
            for j, down in enumerate((1, 0)):
                r = records[2 * i + j]
                r.type, r.key.down, r.key.repeat = 1, down, 1
                r.key.vk, r.key.char, r.key.state = vk, chr(char), state
        done = w.DWORD()
        good(k.WriteConsoleInputW(handle('CONIN$'), records, len(records), ctypes.byref(done)))
        return {'typed': done.value // 2}
    out, info = handle('CONOUT$'), Info()
    good(k.GetConsoleScreenBufferInfo(out, ctypes.byref(info)))
    cols, rows, text, attrs = info.size.X, min(info.size.Y, 70), [], []
    for y in range(rows):
        line, area = (Cell * cols)(), w.SMALL_RECT(0, y, cols - 1, y)
        good(k.ReadConsoleOutputW(out, line, w._COORD(cols, 1), w._COORD(0, 0),
                                  ctypes.byref(area)))
        text.append(''.join(c.char if c.char >= ' ' else ' ' for c in line))
        attrs.append([c.attr for c in line])
    return {'cols': cols, 'rows': rows, 'text': text, 'attrs': attrs}


class Window(a.Display):
    """wc3270 in a console window of its own."""

    def __init__(self, run, program, port, lu):
        # `localhost`, as the User's Guide has it, and not 127.0.0.1.
        command = [program, '%s@localhost:%d' % (lu, port)]
        a.LOG.write('START', ' '.join(command))
        self.proc = subprocess.Popen(command, env=run.env, cwd=run.home,
                                     creationflags=subprocess.CREATE_NEW_CONSOLE)
        self.tag = 'S3270'
        run.programs.append(self)
        time.sleep(3)

    def ask(self, keys=None):
        if not self.running():
            raise a.Failed('wc3270 ended, exit code %s' % self.proc.returncode)
        try:
            p = subprocess.run([sys.executable, os.path.abspath(__file__), '--console',
                                str(self.proc.pid), json.dumps(keys or [])], capture_output=True,
                               encoding='utf-8', timeout=60,
                               creationflags=subprocess.CREATE_NO_WINDOW)
        except subprocess.TimeoutExpired:
            raise a.Failed('wc3270\'s console gives no answer')
        if p.returncode:
            raise a.Failed('wc3270\'s console: ' + (p.stderr.strip().splitlines() or ['?'])[-1])
        return json.loads(p.stdout)

    def text(self, seconds=10, must=False):
        return '\n'.join(l.rstrip() for l in self.ask()['text'])

    def do(self, action, seconds=10, must=False):
        """The few actions the acceptance needs, by their keys."""
        m = re.match(r'String\("(.*)"\)$', action)
        if m:
            keys = [[0, ord(c), 0] for c in m.group(1)]
        else:
            keys = {'Enter()': [[0x0D, 13, 0]], 'Clear()': [[0x43, ord('c'), 2]],
                    'Reset()': [[0x52, ord('r'), 2]], PF3: [[0x72, 0, 0]]}[action]
        self.ask(keys)
        time.sleep(0.3)
        return []

    def colors(self):
        """How many characters the window shows in each color."""
        shown, seen = self.ask(), {}
        for line, attrs in zip(shown['text'], shown['attrs']):
            for c, attr in zip(line, attrs):
                if c != ' ':
                    fore, back = attr & 15, attr >> 4 & 15
                    if attr & 0x4000:
                        fore, back = back, fore
                    name = COLORS[fore] + (' on ' + COLORS[back] if back else '')
                    seen[name] = seen.get(name, 0) + 1
        return seen


# ---------------------------------------------------------------- the runs


def files(directory):
    """The configuration, by its files' SHA-256."""
    found = {}
    for root, dirs, names in os.walk(directory):
        dirs[:] = [d for d in dirs if d not in ('run', 'printers', 'punch', 'log')]
        for n in names:
            if n.endswith('.toml'):
                path = os.path.join(root, n)
                with open(path, 'rb') as f:
                    found[os.path.relpath(path, directory)] = hashlib.sha256(f.read()).hexdigest()
    return found


# ---------------------------------------------------------------- the log of a run

LIMIT = 8 << 20             # at this size run.log becomes run.log.1
ROOM = 3 << 10              # what the run writes before: less than an IPL
FILLER = '00:00:00  a line of an earlier run'


def read(path):
    """The log's text, which has a line at least."""
    if not os.path.exists(path):
        raise a.Failed('there is no ' + path)
    with open(path, encoding='utf-8', newline='\n') as f:
        text = f.read()
    if not text:
        raise a.Failed('nothing is in ' + path)
    return text


def fill(log, room=ROOM):
    """An earlier run's log, full but for `room`. Its group can read it, and the
    run is to take that away."""
    os.makedirs(os.path.dirname(log), exist_ok=True)
    line = FILLER + '\n'
    with open(log, 'w', encoding='utf-8', newline='\n') as f:
        f.write(line * ((LIMIT - room) // len(line)))
    if not a.WINDOWS:
        os.chmod(log, 0o640)


def commands(log):
    """The programs that the reference names, from the log's last line on."""
    if not a.WINDOWS:
        return {'tail': ['tail', '-n', '1', '-F', log]}
    # Windows' own PowerShell, and the newer one where it is installed. The
    # older one reads and writes UTF-8 only when told to.
    script = ('[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; '
              "Get-Content -LiteralPath '%s' -Encoding UTF8 -Wait -Tail 1"
              % log.replace("'", "''"))
    found = {shell: [shell, '-NoProfile', '-Command', script]
             for shell in ('powershell', 'pwsh') if shutil.which(shell)}
    if not found:
        raise a.Failed('no PowerShell found')
    return found


def follow(run, wanted):
    """Starts these programs. Each has shown the log's last line."""
    found = {name: a.Program(run, command, name) for name, command in wanted.items()}
    for name, program in found.items():
        a.until('a line of the log by ' + name, 60, lambda: program.find('^' + FILLER))
    return found


def shown(line):
    """A line of the terminal as the log has it."""
    return ''.join(c if c >= ' ' and not '\x7f' <= c <= '\x9f' or c == '\t' else '.'
                   for c in line)


def texts(log):
    """The log's lines without their times."""
    return [line if line.startswith('*** ') else line[10:] for line in log.splitlines()]


def all_logged(program, log):
    """Each line that the program showed is in the log, as often."""
    left = collections.Counter(shown(l).rstrip() for l in program.lines)
    left.subtract(l.rstrip() for l in texts(log))
    missing = [l for l, n in left.items() if l and n > 0]
    if missing:
        raise a.Failed('%d lines are not in the log, the first: %s' % (len(missing), missing[0]))


def steps_told(log):
    """The run's end is in its log: FE0220I. A message of another thread can
    come after it, such as FE0311I, the end of the script that quit."""
    lines = texts(log)
    end = max((n for n, l in enumerate(lines) if l.startswith('FE0220I ')), default=None)
    if end is None:
        raise a.Failed('FE0220I is not in run.log, whose last line is: ' + lines[-1])
    for l in lines[end + 1:]:
        if not re.match(r'FE\d{4}[IW] ', l):
            raise a.Failed('after FE0220I, and no message: ' + l)
        a.LOG.say('  after FE0220I: ' + l)


def followed(name, program, before, after):
    """What a follower showed of the two files. It goes on in the new one.
    On Windows, where the file is copied and emptied, it can miss the last
    lines before that, which is told."""
    old = [l for l in before.splitlines() if l != FILLER]
    new = after.splitlines()
    end = time.monotonic() + 20 * a.OPT.slow    # it looks about once a second
    while new[-1] not in program.lines and time.monotonic() < end:
        time.sleep(0.3)
    # Both files begin with the same words, so what was shown is divided at
    # the new one's first line, which says that it goes on from the other.
    lines = list(program.lines)
    at = lines.index(new[0]) if new[0] in lines else len(lines)
    shown_old, shown_new = collections.Counter(lines[:at]), collections.Counter(lines[at:])
    count = lambda lines, seen: sum(1 for l in lines if seen[l])
    last = next((n for n, l in enumerate(reversed(old)) if shown_old[l]), len(old))
    a.LOG.say('  %s showed %d of %d lines of this run before the change of files, not the last %d, '
              '%d of %d after it%s' % (
                  name, count(old, shown_old), len(old), last, count(new, shown_new), len(new),
                  '' if program.running()
                  else '; it ended, exit code %s' % program.proc.returncode))
    for line in [l for l in old[:len(old) - last] if not shown_old[l]][:5]:
        a.LOG.say('    missed before those: ' + line)
    known = {FILLER, *old, *new}
    for line in [l for l in program.lines if l not in known][:5]:
        a.LOG.say('    shown, but not in the log so: ' + line)
    if last and not a.WINDOWS:
        raise a.Failed('%s did not show the last lines before the change' % name)
    if count(new, shown_new) < len(new):
        raise a.Failed('%s did not go on in the new file' % name)


def run_u(run, _):
    old = os.path.join(os.path.abspath(ARGS.old), os.path.basename(a.OPT.ferrite))
    with run.step('U1 a CPC made by the earlier release'):
        a.LOG.say('  ' + run.command([old, '--version'], 30).out.strip())
        a.give_release(run, 'mvsce')
        run.command([old, 'cpc', 'new', 'OLD', '--from', 'mvsce', '--fetch', '--free-ports'],
                    a.OPT.download)
        a.keep_release(run, 'mvsce')
    cpc = a.ByCli(run, 'OLD', 'mvsce')
    before = files(cpc.dir)
    a.LOG.say('  its files: ' + ', '.join(sorted(before)))
    if not before:
        raise a.Failed('no files of the CPC found')
    line = 'FERRITE ACCEPTANCE OLD %d' % time.time()
    with run.step('U2 checked by the new program'):
        run.ferrite('cpc', 'check', 'OLD').has(r'FE0837I')
    log = os.path.join(cpc.dir, 'logs', 'run.log')
    fill(log)
    with run.step('U3 the IPL, its log followed by another program'):
        programs = follow(run, commands(log))
        cpc.power_on()
        cpc.wait(r'FE0238I', 60)
        a.ipl(cpc)
    with run.step('U4 work from the reader'):
        a.job(cpc, line, True)
    a.display(run, cpc, 'U4 a logon at a display', False)
    with run.step('U5 the shutdown'):
        a.shut_down(run, cpc)
    with run.step('U6 its configuration files are the same'):
        after = files(cpc.dir)
        changed = sorted(k for k in {**before, **after} if before.get(k) != after.get(k))
        if changed:
            raise a.Failed('changed: ' + ', '.join(changed))
    with run.step('U7 the log, in two files'):
        first = cpc.program
        before, after = read(log + '.1'), read(log)
        if not before.startswith(FILLER) or len(before.encode()) > LIMIT + 4096:
            raise a.Failed('run.log.1 is not the file before')
        if 'goes on from run.log.1' not in after.splitlines()[0]:
            raise a.Failed('run.log does not say that it goes on')
        if first.find(r'FE0239W'):
            raise a.Failed(first.find(r'FE0239W').string)
        all_logged(first, before + after)
        if not any(l.startswith('==> /S SHUTDOWN') for l in texts(after)):
            raise a.Failed('what was typed is not in the log')
        steps_told(after)
        if not a.WINDOWS:
            for path in (log, log + '.1'):
                mode = os.stat(path).st_mode & 0o777
                if mode != 0o600:
                    raise a.Failed('the mode of %s is %03o, not 600' % (path, mode))
    with run.step('U8 what the other program showed'):
        for name, program in programs.items():
            followed(name, program, before, after)
            if not program.find(r'IEA'):
                raise a.Failed('%s showed nothing of the IPL' % name)
            program.kill()
    with run.step('U9 the next run, ended by Ctrl-C'):
        second = a.Program(run, [a.OPT.ferrite, 'run', 'OLD', '--plain', '--no-load'], 'CPC',
                           stdin=True)
        a.until('FE0204I', 60, lambda: second.find(r'FE0204I'))
        a.interrupt(second.proc)
        code = second.ended(60)
        if code != 0:
            raise a.Failed('exit code %s' % code)
        now = read(log)
        if not now.startswith(after):
            raise a.Failed('the log was not gone on with')
        all_logged(second, now[len(after):])
        if not any(l.startswith('FE0223I') for l in texts(now[len(after):])):
            raise a.Failed('no FE0223I in the log')
        steps_told(now[len(after):])
    # On Windows it is the program that follows the log which decides whether
    # the file is renamed or copied, so each has a run for itself.
    for name, command in commands(log).items():
        with run.step('U10 a change of files with %s alone' % name):
            os.remove(log + '.1')
            fill(log, 1 << 10)
            program = follow(run, {name: command})[name]
            third = a.Program(run, [a.OPT.ferrite, 'run', 'OLD', '--plain', '--no-load'], 'CPC',
                              stdin=True)
            a.until('FE0204I', 60, lambda: third.find(r'FE0204I'))
            third.type('help')
            third.type('quit')
            code = third.ended(60)
            if code != 0:
                raise a.Failed('exit code %s' % code)
            followed(name, program, read(log + '.1'), read(log))
            program.kill()


def picture(what):
    """The screen, for somebody who looks at it, in --out/pictures."""
    d = os.path.join(a.OPT.out, 'pictures')
    os.makedirs(d, exist_ok=True)
    env = dict(os.environ, PICTURE=os.path.join(d, what + '.png'))
    p = subprocess.run(['powershell', '-NoProfile', '-Command', """
        Add-Type -AssemblyName System.Drawing, System.Windows.Forms
        $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds
        $i = New-Object Drawing.Bitmap $b.Width, $b.Height
        [Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size)
        $i.Save($env:PICTURE)"""], env=env, capture_output=True, encoding='utf-8',
                       errors='replace', timeout=120)
    if p.returncode or not os.path.exists(env['PICTURE']):
        a.LOG.say('  no picture: ' + p.stderr.strip()[:300])


def run_w(run, _):
    try:
        at_wc3270(run)
    except a.Failed:
        a.attempt('no picture', picture, 'failed')
        raise


def at_wc3270(run):
    program = os.path.join(os.path.abspath(ARGS.wc3270), 'wc3270.exe')
    with run.step('W1 the CPC made, the IPL'):
        a.give_release(run, 'tk5')
        run.ferrite('cpc', 'new', 'TK5', '--from', 'tk5', '--fetch', '--free-ports',
                    seconds=a.OPT.download)
        a.keep_release(run, 'tk5')
        cpc = a.ByCli(run, 'TK5', 'tk5')
        cpc.power_on()
        a.ipl(cpc)
    menu = r'(?i:primary option menu)'
    with run.step('W2 a logon at wc3270'):
        d = Window(run, program, a.number(cpc.dir, 'cpc.toml', 'tn3270'), 'VTAM')
        try:
            a.first_screen(d, 'tk5')
        except a.Failed:            # the first key can come before the connection
            a.first_screen(d, 'tk5')
        d.enter('HERC01')
        d.wait(r'PASSWORD', 60)
        d.enter('CUL8TR')
        for _ in range(10):
            text = d.wait(r'\*\*\*|' + menu, 90)
            if '***' not in text:
                break
            d.enter()
    with run.step('W3 ISPF in color'):
        colored(d, 'ISPF', 'light-cyan')
    with run.step('W4 IMON/370 in color'):
        d.enter('M')
        d.wait(r'Additional.applications', 30)
        d.enter('3')
        # Blanks that are underlined are `_` in wc3270's window.
        d.wait(r'INTERACTIVE.MONITORING.PROGRAM', 60)
        time.sleep(1)
        colored(d, 'IMON', 'light-cyan', 'light-magenta', 'light-yellow')
    with run.step('W5 no FE0511I: the display has the client\'s attributes'):
        found = [l for l in cpc.program.lines if 'FE0511I' in l]
        if found:
            raise a.Failed(found[0])
    with run.step('W6 out by PF3, TSO\'s SHUTDOWN, the logoff'):
        d.key(PF3)
        d.wait(r'Additional.applications', 30)
        d.key(PF3)
        d.wait(menu, 30)
        d.enter('=X')
        d.wait(r'READY', 60)
        cpc.begin()
        d.do('Clear()')
        d.enter('SHUTDOWN')
        d.wait(r'SUBMITTED', 60)
        time.sleep(3)
        d.enter('LOGOFF')
        d.wait(r'Logon ===>|LOGGED OFF', 60)
    with run.step('W7 the system down'):
        cpc.wait(r'(?i:script) .*(?i:shutdown)', 120)
        cpc.wait(r'HASP085', 240)
        cpc.wait(r'IEE334I', 90)
        cpc.wait(r'disabled wait', 90)
        cpc.down(True)


def colored(d, name, *least):
    """The window has these colors. A display without extended attributes
    shows green, red, blue and white alone, by its fields' attributes."""
    a.attempt('no picture', picture, name)
    seen = d.colors()
    a.LOG.say('  %s in wc3270\'s window: %s' % (name, ', '.join(
        '%d %s' % (n, c) for c, n in sorted(seen.items(), key=lambda x: -x[1]))))
    missing = [c for c in least if c not in seen]
    if missing:
        raise a.Failed('no ' + ', no '.join(missing))


def main():
    global ARGS
    if len(sys.argv) == 4 and sys.argv[1] == '--console':
        print(json.dumps(console(int(sys.argv[2]), json.loads(sys.argv[3]))))
        return 0
    p = argparse.ArgumentParser(description=__doc__, epilog='Every other option is accept.py\'s.',
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('runs', nargs='+', choices=['U', 'W'])
    p.add_argument('--old', metavar='DIR', help='U: the programs of the earlier release')
    p.add_argument('--wc3270', metavar='DIR', help='W: the directory of wc3270.exe')
    ARGS, rest = p.parse_known_args()
    if 'U' in ARGS.runs and not ARGS.old:
        p.error('U needs --old')
    if 'W' in ARGS.runs and not (a.WINDOWS and ARGS.wc3270):
        p.error('W needs Windows and --wc3270')
    # They are two more of accept.py's runs, which does the rest.
    a.C_RUNS.update(U=run_u, W=run_w)
    sys.argv[1:] = ARGS.runs + rest
    return a.main()


if __name__ == '__main__':
    sys.exit(main())
