#!/usr/bin/env python3
"""Two more runs of the acceptance, beside accept.py's, whose parts it uses.
The workflow "Release archives" makes them on Windows.

  U   a CPC directory made by an earlier release's programs (--old DIRECTORY)
      runs unchanged with these ones: MVS/CE. On every host.
  W   Windows: TK5 at the window of wc3270 (--wc3270 DIRECTORY). What is
      typed goes to its console as key events, and what it shows is read
      from the console's screen buffer, with the colors: a logon, ISPF and
      IMON/370 in color, the logoff after TSO's SHUTDOWN.

    python more.py U W --programs DIR --old DIR --wc3270 DIR [--out DIR]
"""
import argparse, ctypes, datetime, hashlib, json, os, re, shutil, subprocess, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import accept as a

COLORS = ('black blue green cyan red magenta yellow white gray light-blue light-green '
          'light-cyan light-red light-magenta light-yellow bright-white').split()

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
        p = subprocess.run([sys.executable, os.path.abspath(__file__), '--console',
                            str(self.proc.pid), json.dumps(keys or [])], capture_output=True,
                           encoding='utf-8', timeout=60,
                           creationflags=subprocess.CREATE_NO_WINDOW)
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
                    'Reset()': [[0x52, ord('r'), 2]], 'PF(3)': [[0x72, 0, 0]]}[action]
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


def run_u(run):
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
    with run.step('U3 the IPL'):
        cpc.power_on()
        a.ipl(cpc)
    with run.step('U4 work from the reader'):
        a.job(cpc, line, True)
    a.display(run, cpc, 'U4 a logon at a display', False)
    with run.step('U5 the shutdown'):
        a.shut_down(run, cpc)
    with run.step('U6 its configuration files are the same'):
        if files(cpc.dir) != before:
            raise a.Failed('changed: %s' % ', '.join(
                sorted(k for k in before if files(cpc.dir).get(k) != before[k])))


def picture(what):
    """The screen, for somebody who looks at it, in --out/pictures. It takes
    the package Pillow; without it there is none."""
    if not a.WINDOWS:
        return
    try:
        from PIL import ImageGrab
        d = os.path.join(a.OPT.out, 'pictures')
        os.makedirs(d, exist_ok=True)
        ImageGrab.grab().save(os.path.join(d, what + '.png'))
    except Exception as e:
        a.LOG.say('  no picture: %r' % e)


def run_w(run):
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
        colored(d, 'ISPF', 3)
    with run.step('W4 IMON/370 in color'):
        d.enter('M')
        d.wait(r'Additional.applications', 30)
        d.enter('3')
        # Blanks that are underlined are `_` in wc3270's window.
        d.wait(r'INTERACTIVE.MONITORING.PROGRAM', 60)
        time.sleep(1)
        colored(d, 'IMON', 5)
    with run.step('W5 no FE0511I: the display has the client\'s attributes'):
        found = [l for l in cpc.program.lines if 'FE0511I' in l]
        if found:
            raise a.Failed(found[0])
    with run.step('W6 out by PF3, TSO\'s SHUTDOWN, the logoff'):
        d.key('PF(3)')
        d.wait(r'Additional.applications', 30)
        d.key('PF(3)')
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


def colored(d, name, least):
    picture(name)
    seen = d.colors()
    a.LOG.say('  %s in wc3270\'s window: %s' % (name, ', '.join(
        '%d %s' % (n, c) for c, n in sorted(seen.items(), key=lambda x: -x[1]))))
    if len({c.split(' on ')[0] for c in seen}) < least:
        raise a.Failed('fewer than %d colors' % least)


def main():
    global ARGS
    if len(sys.argv) == 4 and sys.argv[1] == '--console':
        print(json.dumps(console(int(sys.argv[2]), json.loads(sys.argv[3]))))
        return 0
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('runs', nargs='+', choices=['U', 'W'])
    p.add_argument('--programs', required=True, metavar='DIR',
                   help='the directory of ferrite and ferritectl')
    p.add_argument('--old', metavar='DIR', help='U: the same of the earlier release')
    p.add_argument('--wc3270', metavar='DIR', help='W: the directory of wc3270.exe')
    p.add_argument('--releases', metavar='DIR', help='as with accept.py')
    p.add_argument('--out', default='.', metavar='DIR', help='for the log and the pictures')
    p.add_argument('--slow', type=float, default=1, metavar='N', help='as with accept.py')
    ARGS = a.OPT = p.parse_args()
    if 'U' in ARGS.runs and not ARGS.old:
        p.error('U needs --old')
    if 'W' in ARGS.runs and not (a.WINDOWS and ARGS.wc3270):
        p.error('W needs Windows and --wc3270')
    a.OPT.systems, a.OPT.download = None, 3600
    a.OPT.out = os.path.abspath(a.OPT.out)
    a.OPT.ferrite, a.OPT.ferritectl = a.program('ferrite'), a.program('ferritectl')
    a.OPT.s3270 = shutil.which('s3270')
    stamp = datetime.datetime.now().strftime('%Y%m%d-%H%M%S')
    a.OPT.work = os.path.join(a.OPT.out, 'more-acceptance-' + stamp)
    a.OPT.releases = os.path.abspath(a.OPT.releases or os.path.join(a.OPT.work, 'releases'))
    os.makedirs(a.OPT.work)
    a.LOG = a.Log(os.path.join(a.OPT.out, 'more-acceptance-%s.log' % stamp))
    sys.stdout.reconfigure(errors='replace')
    a.LOG.say(subprocess.run([a.OPT.ferrite, '--version'], capture_output=True,
                             encoding='utf-8').stdout.strip())
    bad = 0
    for name in ARGS.runs:
        a.LOG.say('\n' + name)
        run, good = a.Run(name), False
        try:
            run.make()
            {'U': run_u, 'W': run_w}[name](run)
            good = True
        except (a.Failed, OSError, KeyError) as e:
            if not run.steps or run.steps[-1][1] != 'FAILED':
                run.record('FAILED', 0, repr(e))
            picture(name + '-failed')
            a.attempt('its state not told', run.state)
        finally:
            a.attempt('not cleaned up', run.finish, False)
        a.LOG.say('%s %s' % (name, 'passed' if good else 'FAILED'))
        bad += not good
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
