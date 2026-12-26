#!/usr/bin/env python3
"""The acceptance of Ferrite's systems (D247 step 7).

Someone with nothing but the two programs `ferrite` and `ferritectl` gets
each system up, works in it, shuts it down and takes it off again: by the
command line and through the Support Element (SE), on Linux, macOS and
Windows. This script does that and writes one log file.

To start it: Python 3.8 or newer, nothing else to install. Put this file
beside the two programs (it shows which it takes), open a terminal in that
directory, and give

    python3 accept.py          (on Windows: py accept.py)

It downloads the releases from their publishers, under their terms: 0.7 GB
on Windows, 1.6 GB elsewhere. The runs themselves take less than an hour.
It needs 5 GB of free disk, no administrator's rights, and nobody at the
keyboard. Should the firewall ask about `ferrite`, either answer will do:
the systems are reached from this host alone. At the end it names the log
file, the one to send.

What it does stays in one new directory, `ferrite-acceptance-<time>`,
beside the log: each run has a home of its own there, for Ferrite's files
and for the programs' HOME, so that no CPC, setting or token of yours is
read or changed. A run that passes removes its home; one that fails keeps
it, and the log names it. The ports are free ones of this host.

The runs:

  A   by the command line, one for each system: `ferrite cpc new --from
      <system> --fetch`, the check, `ferrite run`, the IPL, a job (or, for
      VM/370, a reader file) from the socket reader, a logon at a TN3270
      display, the system's own shutdown, a second IPL that finds what the
      first left, a display that s3270 connects as it starts, the shutdown,
      `ferrite image remove`. The bases are the same before and after.
  B   the same through the SE, with `ferritectl` alone once `ferrite se`
      runs; in the middle the SE ends and starts again while the system
      is up; no answer names a directory of the host.
  C1  the network is cut in the download, by the CLI and by the SE; the
      try after it succeeds. C2, in the same run: the download interrupted
      and cancelled.
  C3  a file system with too little room: refused before the download.
  C4  a byte changed in a base: its drive left out, the base named.
      C7, in the same run: no upload over a base, and no delete of one.
  C5  a system on hardware that does not fit: refused, nothing written.
  C6  two CPCs of one release up at once, one base for both.
  D   `--standalone`: the CPC directory copied elsewhere runs there with
      the media library gone, and is written beside the log as a .zip for
      another host, on which `--take <file>.zip` runs it. (`accept.py D
      --d-system mvsce`: with MVS/CE.)

Which of them run without a word depends on the host (PLAN below); `--list`
shows them, and naming some runs these: `accept.py mvsce-A C4`, `accept.py
B`, `accept.py tk5`.

The first step that fails ends its run; the state is written to the log and
the next run goes on. `BY HAND` marks what the script cannot do on this
host. The exit code is 0 when no run failed.

A copy on a stick (FAT or exFAT), or one made by Finder or Explorer:
unpack the .zip of run D there, or copy the unpacked directory with them,
and give the directory in place of the .zip: `--take E:\\standalone`. It is
checked and run where it is, and written to. A VM/370 can go on to the next
host, and back; an MVS's data set is deleted by the first `--take`.
"""
import argparse, datetime, getpass, hashlib, json, os, platform, queue, re, shlex, shutil
import signal, socket, stat, subprocess, sys, threading, time, urllib.parse, zipfile

WINDOWS = os.name == 'nt'
MACOS = sys.platform == 'darwin'
HOST = 'windows' if WINDOWS else 'macos' if MACOS else 'linux'
MIB = 1 << 20

# ---------------------------------------------------------------- the systems

MVS_JOB = """\
//ACCEPT{n}  JOB (1),'FERRITE',CLASS=A,MSGCLASS=A,MSGLEVEL=(1,1),
//             USER={user},PASSWORD={password}
"""
# The first run's job writes a data set of its own, uncataloged, and prints
# it; the second run's, after another IPL, prints it again and deletes it.
MVS_WRITE = """\
//WRITE    EXEC PGM=IEBGENER
//SYSPRINT DD SYSOUT=*
//SYSIN    DD DUMMY
//SYSUT2   DD DSN={user}.FERRITE,DISP=(NEW,KEEP),
//             UNIT={unit},VOL=SER={volume},SPACE=(TRK,(1,1)),
//             DCB=(RECFM=FB,LRECL=80,BLKSIZE=3120)
//SYSUT1   DD *
{line}
/*
"""
MVS_PRINT = """\
//PRINT    EXEC PGM=IEBGENER
//SYSPRINT DD SYSOUT=*
//SYSIN    DD DUMMY
//SYSUT2   DD SYSOUT=*
//SYSUT1   DD DSN={user}.FERRITE,DISP=({disp}),
//             UNIT={unit},VOL=SER={volume}
//
"""

SYSTEMS = {
    'mvsce': dict(kind='mvs', image='MVS1', template='3033-mvsce', other='3033-tk5',
                  up=r'IKT007I', user='IBMUSER', password='SYS1',
                  unit='3390', volume='PUB001', printer='printers/prt00e.txt', lu='TSO',
                  base='DASD/smp000.3350', name='MVS/CE'),
    'tk4': dict(kind='mvs', image='TK4', template='3033-tk4', other='3033-mvsce',
                up=r'MVS038J', user='HERC01', password='CUL8TR',
                unit='3390', volume='PUB003', printer='printers/prt00e.txt',
                base='dasd/smp001.149', name='TK4-'),
    'tk5': dict(kind='mvs', image='TK5', template='3033-tk5', other='3033-mvsce',
                up=r'MVS038J', user='HERC01', password='CUL8TR',
                unit='3390', volume='TSO001', printer='printers/prt00e.txt', lu='VTAM',
                base='dasd/work01.290', name='TK5'),
    'vm370ce': dict(kind='vm', image='VM1', template='4381-vm370ce', other='3033-mvsce',
                    up=r'DMKCPI966I', user='MAINT', password='CPCMS',
                    base=None, name='VM/370 CE'),
}

# The runs of each host, in their order. TK5 begins with B, so that the SE
# fetches one release itself; the others' B takes what A fetched.
PLAN = {
    'linux': 'mvsce-A mvsce-B tk5-B tk5-A tk4-A vm370ce-A vm370ce-B C1 C3 C4 C5 C6 D',
    'macos': 'mvsce-A mvsce-B tk5-B tk5-A tk4-A vm370ce-A vm370ce-B C1 C3',
    'windows': 'mvsce-A mvsce-B tk5-B tk5-A C4 C6',
}
# The run whose home has a blank and a letter beyond ASCII in its name.
ODD = 'mvsce-B'

# ---------------------------------------------------------------- the log


class Log:
    """The one log file: every line with the seconds since the start."""

    def __init__(self, path):
        self.path = path
        self.t0 = time.monotonic()
        self.file = open(path, 'w', encoding='utf-8', errors='replace', newline='\n')
        self.lock = threading.Lock()
        self.lost = None            # why lines are missing: the disk is full

    def write(self, tag, text):
        at = time.monotonic() - self.t0
        with self.lock:
            try:
                for line in str(text).splitlines() or ['']:
                    self.file.write('%8.1f %-5s %s\n' % (at, tag, line))
                self.file.flush()
            except OSError as e:    # the runs are to end what they started
                self.lost = self.lost or e

    def say(self, text):
        """To the terminal, where it is still there, and to the log."""
        self.write('', text)
        try:
            print(text, flush=True)
        except (OSError, ValueError):
            pass


LOG = None
OPT = None


def attempt(what, act, *args):
    """act(*args), at the end of a run: a fault of it is told as `what`, and
    what comes after it is done all the same."""
    try:
        act(*args)
    except Exception as e:
        LOG.say('  %s: %r' % (what, e))


class Failed(Exception):
    """A step that did not do what it has to."""


def stop_by_signals():
    """SIGTERM, and SIGHUP when the terminal or the ssh line goes, end the
    script as Ctrl-C does: what it started has sessions of its own, and would
    run on. A SIGHUP that nohup has it ignore stays ignored."""
    def stop(number, _):
        for s in taken:             # the end is under way: no second one
            signal.signal(s, signal.SIG_IGN)
        raise KeyboardInterrupt(signal.Signals(number).name)
    taken = [s for s in (signal.SIGTERM, getattr(signal, 'SIGHUP', None))
             if s and signal.getsignal(s) == signal.SIG_DFL]
    for s in taken:
        signal.signal(s, stop)
    # A shell without job control starts what it puts in the background with
    # SIGINT ignored, and a program would inherit that and not end by
    # interrupt(). A handler is not inherited: the program gets the default,
    # and this script still takes no notice of a Ctrl-C.
    if not WINDOWS and signal.getsignal(signal.SIGINT) == signal.SIG_IGN:
        signal.signal(signal.SIGINT, lambda *_: None)


# ---------------------------------------------------------------- processes


def new_group():
    """A process group of its own: the terminal's Ctrl-C is this script's
    alone, and the script can interrupt the program by itself."""
    if WINDOWS:
        return {'creationflags': subprocess.CREATE_NEW_PROCESS_GROUP}
    return {'start_new_session': True}


def interrupt(proc):
    """What Ctrl-C at the program's terminal does (Windows: Ctrl-Break, as a
    process group of its own takes no Ctrl-C)."""
    if proc.poll() is None:
        try:
            proc.send_signal(signal.CTRL_BREAK_EVENT if WINDOWS else signal.SIGINT)
        except (OSError, SystemError) as e:     # Python on Windows gives the latter
            raise Failed('no Ctrl-Break to the program (is the script in a terminal?): %s'
                         % (e.__cause__ or e))


def end_se(program, directory):
    """End the SE of the CPC directory as the end of its user's session does:
    SIGTERM (Windows: Ctrl-Break; a SIGINT is an SE's only at a terminal).
    It takes its address away as it goes, which a killed one does not."""
    if WINDOWS:
        interrupt(program.proc)
    else:
        program.proc.terminate()
    program.ended(30)
    if os.path.exists(os.path.join(directory, 'run', 'se.address')):
        raise Failed('the SE left its run/se.address')


class Program:
    """A program that goes on while the script does other things. Its lines
    come to `lines` as they are written, and to the log."""

    def __init__(self, run, args, tag, stdin=False, env=None):
        self.args, self.tag, self.lines = args, tag, []
        LOG.write('START', '%s: %s' % (tag, ' '.join(map(str, args))))
        self.proc = subprocess.Popen(
            [str(a) for a in args], env=env or run.env, cwd=run.home,
            stdin=subprocess.PIPE if stdin else subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding='utf-8',
            errors='replace', bufsize=1, **new_group())
        run.programs.append(self)
        self.readers = [threading.Thread(target=self._read, args=a, daemon=True)
                        for a in ((self.proc.stdout, tag), (self.proc.stderr, tag + '!'))]
        for r in self.readers:
            r.start()

    def _read(self, stream, tag):
        try:
            for line in stream:
                line = line.rstrip('\r\n')
                LOG.write(tag, line)
                self.lines.append(line)
        except ValueError:
            pass                    # closed while it was read, at the end

    def find(self, pattern, since=0):
        for line in self.lines[since:]:
            m = re.search(pattern, line)
            if m:
                return m
        return None

    def type(self, text):
        LOG.write('TYPE', text)
        try:
            self.proc.stdin.write(text + '\n')
            self.proc.stdin.flush()
        except (OSError, ValueError) as e:
            raise Failed('%s took no input: %s' % (self.tag, e))

    def running(self):
        return self.proc.poll() is None

    def ended(self, seconds):
        """Its exit code, or Failed when it runs on."""
        try:
            code = self.proc.wait(seconds * OPT.slow)
        except subprocess.TimeoutExpired:
            raise Failed('%s still runs after %d s' % (self.tag, seconds * OPT.slow))
        for r in self.readers:
            r.join(5)
        LOG.write('END', '%s: exit code %s' % (self.tag, code))
        return code

    def kill(self):
        if self.running():
            self.proc.kill()
            LOG.write('KILL', self.tag)
        try:
            self.proc.wait(20)
        except subprocess.TimeoutExpired:
            pass


def until(what, seconds, test, every=0.3):
    """Wait until test() is true and give its value; `what` for the error."""
    end = time.monotonic() + seconds * OPT.slow
    while True:
        value = test()
        if value:
            return value
        if time.monotonic() > end:
            raise Failed('not seen within %d s: %s' % (seconds * OPT.slow, what))
        time.sleep(every)


def like(path):
    """A pattern of the path as a list of processes shows it: `ps` in a C
    locale writes a letter beyond ASCII in its own way."""
    return ''.join(re.escape(part) if part.isascii() else '.{1,16}'
                   for part in re.findall(r'[\x00-\x7f]+|[^\x00-\x7f]+', path))


def strays(home):
    """The `ferrite` processes whose command line names this run's home: a
    CPC process outlives its SE by design. No other program's: an editor or
    a `tail` may name a file there. (pid, command line)"""
    env = None
    if WINDOWS:
        query = ['powershell', '-NoProfile', '-Command',
                 '[Console]::OutputEncoding=[Text.Encoding]::UTF8;'
                 'Get-CimInstance Win32_Process -Filter "Name=\'ferrite.exe\'" | '
                 'ForEach-Object { "$($_.ProcessId) $($_.CommandLine)" }']
    else:
        query = ['ps', '-axww', '-o', 'pid=,command=']
        env = dict(os.environ, LC_ALL='en_US.UTF-8' if MACOS else 'C.UTF-8')
    try:
        out = subprocess.run(query, stdin=subprocess.DEVNULL, capture_output=True, timeout=60,
                             env=env, encoding='utf-8', errors='replace').stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    either = lambda path: '(?:%s)' % '|'.join(
        like(p) for p in sorted({str(path), os.path.realpath(path)}))
    ours = re.compile(either(home) if WINDOWS else
                      '%s .*%s' % (either(OPT.ferrite), either(home)), re.S)
    found = []
    for line in out.splitlines():
        pid, _, command = line.strip().partition(' ')
        command = command.strip()
        if pid.isdigit() and (ours.search if WINDOWS else ours.match)(command):
            found.append((int(pid), command))
    return found


# ---------------------------------------------------------------- a run


class Run:
    """One run: its home, its environment, the programs it started."""

    def __init__(self, name):
        self.name = name
        self.steps = []             # (step, result, seconds, why)
        self.programs = []
        self.step_name = 'the start'
        self.replies = []           # what ferritectl answered, for B9
        folder = 'Ferrite für %s' % name if name == ODD else name
        self.home = os.path.join(OPT.work, folder)
        user = os.path.join(self.home, 'user')
        self.tmp = os.path.join(self.home, 'tmp')
        local = os.path.join(user, 'AppData', 'Local')
        self.places = [user, self.tmp]
        # Nothing of the user's: no FERRITE_*, no HOME.
        env = {k: v for k, v in os.environ.items()
               if not k.upper().startswith(('FERRITE', 'XDG_'))}
        env.update(HOME=user, TMPDIR=self.tmp, TEMP=self.tmp, TMP=self.tmp)
        if WINDOWS:
            self.places += [local, os.path.join(user, 'AppData', 'Roaming')]
            env.update(USERPROFILE=user, LOCALAPPDATA=local,
                       APPDATA=os.path.join(user, 'AppData', 'Roaming'))
        # A run by the SE has no FERRITE_HOME: Ferrite's default place, in
        # this run's own HOME.
        if name.endswith('-B'):
            self.ferrite_home = (os.path.join(local, 'Ferrite') if WINDOWS
                                 else os.path.join(user, '.local', 'share', 'ferrite'))
        else:
            self.ferrite_home = os.path.join(self.home, 'ferrite')
            env['FERRITE_HOME'] = self.ferrite_home
        self.env = env

    def make(self):
        """Its home."""
        for d in self.places:
            os.makedirs(d)
        if OPT.systems:
            shutil.copytree(OPT.systems, os.path.join(self.ferrite_home, 'systems'))

    # -- steps

    def step(self, name):
        return Step(self, name)

    def record(self, result, seconds, why=''):
        self.steps.append((self.step_name, result, seconds, why))
        LOG.say('  %-7s %6.1f s  %s%s' % (result, seconds, self.step_name,
                                         ': ' + why if why else ''))

    def by_hand(self, name, why):
        self.step_name = name
        self.record('BY HAND', 0, why)

    # -- commands

    def command(self, args, seconds, code=0, env=None):
        """A command to its end; its output. `code` is the exit code it has
        to have, 'any', or 'not 0'."""
        args = [str(a) for a in args]
        LOG.write('RUN', ' '.join(args))
        t = time.monotonic()
        p = subprocess.Popen(args, env=env or self.env, cwd=self.home, stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding='utf-8',
                             errors='replace', **new_group())
        try:
            out, err = p.communicate(timeout=seconds * OPT.slow)
        except subprocess.TimeoutExpired:
            p.kill()
            out, err = p.communicate()
            LOG.write('OUT', out)
            LOG.write('OUT!', err)
            raise Failed('no end within %d s: %s' % (seconds * OPT.slow, ' '.join(args)))
        except BaseException:
            p.kill()
            raise
        if out:
            LOG.write('OUT', out)
        if err:
            LOG.write('OUT!', err)
        LOG.write('EXIT', '%s after %.1f s' % (p.returncode, time.monotonic() - t))
        good = {'any': True, 'not 0': p.returncode != 0}.get(code, p.returncode == code)
        if not good:
            last = (err or out).strip().splitlines()
            raise Failed('exit code %s, not %s: %s%s' % (
                p.returncode, code, ' '.join(args), ' (%s)' % last[-1] if last else ''))
        return Reply(p.returncode, out, err)

    def ferrite(self, *args, seconds=120, code=0, env=None):
        return self.command([OPT.ferrite] + list(args), seconds, code, env)

    def ctl(self, *args, seconds=120, code=0, env=None):
        reply = self.command([OPT.ferritectl] + list(args), seconds, code, env)
        self.replies.append((' '.join(map(str, args)), reply.text))
        return reply

    # -- places

    def cpc(self, name):
        return os.path.join(self.ferrite_home, 'cpcs', name)

    def media(self):
        return os.path.join(self.ferrite_home, 'media')

    def downloads(self):
        return os.path.join(self.ferrite_home, 'downloads')

    # -- the end

    def state(self):
        """What a failed run leaves, to the log."""
        LOG.write('STATE', 'home %s, kept as it is' % self.home)
        for pid, command in strays(self.home):
            LOG.write('STATE', 'process %d: %s' % (pid, command))
        for p in self.programs:
            if p.tag == 'SE' and p.running():
                for args in (['status'], ['jobs'], ['log', '--last', '40']):
                    try:
                        self.command([OPT.ferritectl] + args, 20, 'any')
                    except (Failed, OSError) as e:
                        LOG.write('STATE', e)
        cpcs = os.path.join(self.ferrite_home, 'cpcs')
        for root, _, files in os.walk(cpcs):
            for f in sorted(files):
                path = os.path.join(root, f)
                try:
                    size = os.path.getsize(path)
                except OSError:
                    continue
                LOG.write('STATE', '%10d %s' % (size, os.path.relpath(path, self.home)))
                if size and ('printers' in root or f.endswith('.log')):
                    LOG.write('TAIL', tail(path, 40))

    def finish(self, keep):
        """End what still runs, and remove the home of a run that passed."""
        for p in reversed(self.programs):
            attempt('%s not ended' % p.tag, self.end, p)
        # Those that are still there: asked to end, then killed.
        for number in (signal.SIGTERM, getattr(signal, 'SIGKILL', signal.SIGTERM)):
            left = strays(self.home)
            for pid, command in left:
                LOG.write('KILL', '%d by %s: %s' % (pid, signal.Signals(number).name, command))
                try:
                    os.kill(pid, number)
                except OSError:
                    pass
            end = time.monotonic() + 20
            while left and time.monotonic() < end:
                time.sleep(0.5)
                left = strays(self.home)
        if not keep:
            remove_tree(self.home)

    def end(self, p):
        """End a program that still runs: asked first, then killed."""
        try:
            if p.running() and p.tag == 'SE':
                # The CPC process has no terminal: its SE powers it off. By
                # the CPC's name, without which ferritectl changes nothing.
                try:
                    listed = self.command([OPT.ferritectl, '--plain', 'list'], 20, 'any')
                    for line in listed.out.splitlines():
                        self.command([OPT.ferritectl, 'deactivate', line.split('\t')[0],
                                      '--force'], 60, 'any')
                except (Failed, OSError):
                    pass
            if p.running() and p.tag != 'S3270':
                try:
                    if p.tag == 'CPC':
                        p.type('quit force')
                    elif p.tag == 'SE' and not WINDOWS:
                        p.proc.terminate()
                    else:
                        interrupt(p.proc)
                    p.proc.wait(30)
                except (Failed, OSError, subprocess.TimeoutExpired):
                    pass
        finally:
            p.kill()


class Step:
    """`with run.step('A2 ...'):` tells how the step ended, and how long it
    took."""

    def __init__(self, run, name):
        self.run, self.name = run, name

    def __enter__(self):
        self.run.step_name = self.name
        self.t = time.monotonic()
        LOG.write('STEP', '%s %s' % (self.run.name, self.name))

    def __exit__(self, kind, error, trace):
        if kind is None:
            self.run.record('ok', time.monotonic() - self.t)
        elif issubclass(kind, (Failed, OSError)):
            self.run.record('FAILED', time.monotonic() - self.t, str(error))
        return False


class Reply:
    def __init__(self, code, out, err):
        self.code, self.out, self.err = code, out, err
        self.text = out + err

    def has(self, pattern):
        """Failed unless the reply has it."""
        m = re.search(pattern, self.text)
        if not m:
            raise Failed('the answer lacks "%s"' % pattern)
        return m


# ---------------------------------------------------------------- files


def tail(path, lines):
    try:
        with open(path, encoding='utf-8', errors='replace') as f:
            return '\n'.join(f.read().splitlines()[-lines:])
    except OSError as e:
        return 'not read: %s' % e


def writable(path):
    """Take the read-only attribute off a file, as a removal on Windows
    needs."""
    os.chmod(path, stat.S_IRUSR | stat.S_IWUSR)


def remove_tree(path):
    def again(function, name, _):
        writable(name)
        function(name)
    # On Windows a file that was just closed may be in use for a moment
    # still, by the virus scanner.
    for left in (3, 2, 1, 0):
        try:
            if os.path.isdir(path):
                if sys.version_info >= (3, 12):
                    shutil.rmtree(path, onexc=again)
                else:
                    shutil.rmtree(path, onerror=again)
            return
        except OSError as e:
            if not left:
                LOG.say('  not removed: %s (%s)' % (path, e))
            time.sleep(2)


def files_below(path):
    return sorted(os.path.join(root, f) for root, _, files in os.walk(path) for f in files)


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for block in iter(lambda: f.read(MIB), b''):
            h.update(block)
    return h.hexdigest()


def bases(directory):
    """The bases below `directory`, each with its SHA-256; the records that
    begin with a dot are not bases."""
    found = {os.path.relpath(p, directory): sha256(p) for p in files_below(directory)
             if not os.path.basename(p).startswith('.')}
    if not found:
        raise Failed('no base in %s' % directory)
    return found


def same_bases(directory, before):
    now = bases(directory)
    changed = [p for p in sorted(set(now) | set(before)) if now.get(p) != before.get(p)]
    if changed:
        raise Failed('bases changed: ' + ', '.join(changed))


def read_only(directory):
    for p in files_below(directory):
        if not os.path.basename(p).startswith('.') and os.stat(p).st_mode & 0o222:
            raise Failed('the base can be written: ' + p)


def number(cpc, file, table, key='port'):
    """A port of cpc.toml or emio.toml. (Python has a TOML reader from 3.11
    on only.)"""
    with open(os.path.join(cpc, file), encoding='utf-8') as f:
        text = f.read()
    m = re.search(r'^\[%s\][^\[]*?^%s\s*=\s*(\d+)' % (re.escape(table), key), text, re.M | re.S)
    if not m:
        raise Failed('no %s of [%s] in %s' % (key, table, file))
    return int(m.group(1))


# ---------------------------------------------------------------- the releases


def give_release(run, system):
    """Put the release that an earlier run fetched where Ferrite puts a
    fetched one, so that each is downloaded once on this host."""
    for d in os.listdir(OPT.releases) if os.path.isdir(OPT.releases) else []:
        if d.startswith(system + '-'):
            to = os.path.join(run.downloads(), d)
            if not os.path.isdir(to):
                LOG.write('NOTE', '%s from %s' % (d, OPT.releases))
                shutil.copytree(os.path.join(OPT.releases, d), to)
            return True
    return False


def keep_release(run, system):
    """Keep what this run fetched for the next ones."""
    os.makedirs(OPT.releases, exist_ok=True)
    for d in os.listdir(run.downloads()):
        to = os.path.join(OPT.releases, d)
        if d.startswith(system + '-') and not os.path.exists(to):
            shutil.copytree(os.path.join(run.downloads(), d), to + '.new')
            os.rename(to + '.new', to)


# ---------------------------------------------------------------- the displays


class Display:
    """A TN3270 display by s3270. With `argument` its host is on s3270's
    command line, without it s3270 is told to connect once it runs."""

    def __init__(self, run, port, lu=None, argument=False):
        self.answers = queue.Queue()
        host = '%s127.0.0.1:%d' % (lu + '@' if lu else '', port)
        command = [OPT.s3270, '-model', '3279-2'] + ([host] if argument else [])
        LOG.write('START', 's3270 to %s%s' % (port, ', by its command line' if argument else ''))
        self.proc = subprocess.Popen(command, env=run.env,
                                     cwd=run.home, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.STDOUT, encoding='utf-8', errors='replace',
                                     bufsize=1, **new_group())
        self.tag = 'S3270'
        run.programs.append(self)
        threading.Thread(target=self._read, daemon=True).start()
        if argument:
            return
        self.do('Connect(%s)' % host, 20)
        self.do('Wait(10,InputField)', 15)

    def _read(self):
        for line in self.proc.stdout:
            self.answers.put(line.rstrip('\r\n'))

    def running(self):
        return self.proc.poll() is None

    def kill(self):
        if self.running():
            self.proc.kill()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            pass

    def do(self, action, seconds=10, must=False):
        """One action; the lines it gave. With `must` an action that s3270
        answers with `error` fails."""
        try:
            self.proc.stdin.write(action + '\n')
            self.proc.stdin.flush()
        except (OSError, ValueError):
            raise Failed('s3270 ended')
        data, end = [], time.monotonic() + seconds * OPT.slow
        while True:
            try:
                line = self.answers.get(timeout=max(0.01, end - time.monotonic()))
            except queue.Empty:
                raise Failed('s3270 did not answer to ' + action)
            if line == 'error' and must:
                raise Failed('s3270 answered to %s with an error: %s' % (action, ' '.join(data)))
            if line in ('ok', 'error'):
                return data
            if line.startswith('data: '):
                data.append(line[6:].rstrip())

    def text(self, seconds=10, must=False):
        return '\n'.join(self.do('Ascii()', seconds, must))

    def wait(self, pattern, seconds):
        """The screen, once it has the pattern."""
        last = [None]

        def seen():
            text = self.text()
            if text != last[0]:
                last[0] = text
                LOG.write('3270', '\n'.join(l for l in text.splitlines() if l))
            return text if re.search(pattern, text) else None
        return until('"%s" at the display' % pattern, seconds, seen, 0.5)

    def enter(self, text=None):
        self.key('Enter()', text)

    def key(self, key, text=None):
        """Type and press the key, once the screen has been quiet: what is
        typed while the system still writes is lost."""
        before = None
        for _ in range(20):
            now = self.text()
            if now == before:
                break
            before = now
            time.sleep(0.7)
        self.do('Reset()')
        LOG.write('3270', 'KEYS %s%s' % (text + ' ' if text else '', key))
        if text is not None:
            self.do('String("%s")' % text)
        self.do(key, 20)


class Typewriter:
    """A TSO session at a TWX line (a 33, by telnet), as TK4- and TK5 have
    them: it needs no TN3270 client, so that TSO's SHUTDOWN can be given on
    every host."""

    def __init__(self, port):
        self.sock = socket.create_connection(('127.0.0.1', port), 10)
        self.sock.settimeout(0.3)
        self.text, self.rest = '', b''

    def _pump(self):
        try:
            data = self.sock.recv(4096)
        except socket.timeout:
            return
        if not data:
            raise Failed('the TWX line was closed')
        data = self.rest + data
        self.rest, clean, i = b'', bytearray(), 0
        while i < len(data):
            if data[i] != 255:
                clean.append(data[i])
                i += 1
            elif i + 2 >= len(data):
                self.rest = data[i:]
                break
            else:                   # each option the line offers is refused
                if data[i + 1] in (251, 252):
                    self.sock.sendall(bytes([255, 254, data[i + 2]]))
                elif data[i + 1] in (253, 254):
                    self.sock.sendall(bytes([255, 252, data[i + 2]]))
                i += 3
        text = clean.decode('latin-1')
        if text.strip():
            LOG.write('TWX', text.replace('\r', ''))
        self.text += text

    def wait(self, pattern, seconds):
        def seen():
            m = re.search(pattern, self.text)
            if not m:
                self._pump()
            return m
        return until('"%s" at the TWX line' % pattern, seconds, seen, 0)

    def line(self, text, shown=None):
        LOG.write('TWX', '> ' + (shown or text))
        self.text = ''
        self.sock.sendall((text + '\r').encode('latin-1'))

    def close(self):
        self.sock.close()


# ---------------------------------------------------------------- the CPC, by the CLI and the SE


class ByCli:
    """`ferrite run`: the CPC and its operator in one program."""

    def __init__(self, run, name, system):
        self.run, self.name, self.system = run, name, system
        self.dir = name if os.path.isabs(name) else run.cpc(name)
        self.program, self.mark = None, 0

    def power_on(self):
        self.program = Program(self.run, [OPT.ferrite, 'run', self.name, '--plain'], 'CPC',
                               stdin=True)

    def begin(self):
        """What comes from here on is what wait() looks at."""
        self.mark = len(self.program.lines)

    def wait(self, pattern, seconds):
        def seen():
            m = self.program.find(pattern, self.mark)
            if not m and not self.program.running():
                time.sleep(1)
                m = self.program.find(pattern, self.mark)
                if not m:
                    raise Failed('ferrite run ended, exit code %s, before "%s"' % (
                        self.program.proc.returncode, pattern))
            return m
        return until('"%s"' % pattern, seconds, seen)

    def size(self):
        return len(self.program.lines)

    def type(self, text):
        self.program.type('/' + text)

    def cpus(self):
        """The CPUs' PSWs, for a system that says nothing."""
        mark = len(self.program.lines)
        self.program.type('status')
        time.sleep(2)
        return '\n'.join(l for l in self.program.lines[mark:] if 'PSW' in l)

    def down(self, by_script):
        """The system is down: its script ends the run, or `quit` does."""
        if not by_script:
            self.program.type('quit')
        code = self.program.ended(90)
        if code != 0:
            raise Failed('ferrite run ended with exit code %s' % code)


class BySe:
    """`ferrite se` and `ferritectl`."""

    def __init__(self, run, name, system):
        self.run, self.name, self.system = run, name, system
        self.dir = run.cpc(name)
        self.console = self.events = None
        self.start_se()

    def start_se(self):
        self.se = Program(self.run, [OPT.ferrite, 'se', self.name], 'SE')

        def listens():
            if not self.se.running():
                raise Failed('ferrite se ended, exit code %s' % self.se.proc.returncode)
            return self.se.find(r'FE0840I')
        until('FE0840I, the SE listens', 30, listens)

    def end_se(self):
        end_se(self.se, self.dir)
        for p in (self.console, self.events):
            if p:
                p.ended(30)

    def follow(self):
        """The CPC's console and messages, as they come. The console's
        earlier lines come first."""
        self.events = Program(self.run, [OPT.ferritectl, 'events', self.name, '--topic',
                                         'messages'], 'MSG')
        self.console = Program(self.run, [OPT.ferritectl, 'console', self.name, '--lines', '0',
                                          '--follow'], 'CON')
        self.begin()

    def power_on(self):
        self.run.ctl('activate', self.name, seconds=180)
        if not (self.console and self.console.running()):
            self.follow()

    def begin(self):
        self.mark = (len(self.console.lines), len(self.events.lines)) if self.console else (0, 0)

    def wait(self, pattern, seconds):
        def seen():
            m = (self.console.find(pattern, self.mark[0])
                 or self.events.find(pattern, self.mark[1]))
            if not m and not self.console.running():
                raise Failed('the console was lost before "%s"' % pattern)
            return m
        return until('"%s"' % pattern, seconds, seen)

    def size(self):
        return len(self.console.lines) + len(self.events.lines)

    def type(self, text):
        self.run.ctl('do', self.name, '/' + text, seconds=30)

    def cpus(self):
        return self.run.ctl('status', self.name, seconds=30).text

    def down(self, by_script):
        """The system is down, the CPC still has its power."""
        # After its script MVS's CPU is reset; VM/370 stays in its disabled wait.
        until('not-operating, or the disabled wait', 60, lambda: re.search(
            r'not-operating|disabled-wait', self.run.ctl(
                'status', self.name, seconds=30).text), 2)
        self.run.ctl('deactivate', self.name, seconds=90)


# ---------------------------------------------------------------- the work in a system


def quiet_wait(cpc, pattern, seconds):
    """Wait for a message of the IPL. MVS with two CPUs can lose a wakeup in
    NIP, on Hercules as well: with nothing written for a minute and
    both CPUs in the enabled wait, a line at the console sets it going."""
    end = time.monotonic() + seconds * OPT.slow
    while True:
        size = cpc.size()
        try:
            return cpc.wait(pattern, min(60, max(1, (end - time.monotonic()) / OPT.slow)))
        except Failed:
            if time.monotonic() >= end or 'ended' in str(sys.exc_info()[1]):
                raise
            if cpc.size() == size:
                state = cpc.cpus()
                if state.upper().replace(' ', '').count('070E000000000000') >= 2:
                    LOG.say('  note: NIP lost a wakeup; a line at the console sets it going')
                    cpc.type('')


def ipl(cpc):
    """From the power to the system's own "up"."""
    system = SYSTEMS[cpc.system]
    if system['kind'] == 'vm':
        m = quiet_wait(cpc, r'DMKCPI966I|DMKWRM920I', 300)
        if 'DMKWRM920I' in m.group(0):
            cpc.type('CKPT')        # the warm start's data is gone: a checkpoint start
            quiet_wait(cpc, r'DMKCPI966I', 300)
        time.sleep(5)
        return
    quiet_wait(cpc, r'IEA101A', 300)
    time.sleep(1)
    cpc.type('')
    m = quiet_wait(cpc, system['up'] + r'|HASP426', 600)
    if 'HASP426' in m.group(0):     # JES2 asks for its options
        cpc.type('r 0,noreq')
        quiet_wait(cpc, system['up'], 600)
    if cpc.system != 'mvsce':
        quiet_wait(cpc, r'IKT005I', 180)


def send_deck(cpc, deck):
    """A deck to the reader 00C, by its socket: no client is needed."""
    LOG.write('DECK', deck)
    with socket.create_connection(('127.0.0.1', number(cpc.dir, 'emio.toml', 'device."00C"')),
                                  10) as c:
        c.sendall(deck.encode('ascii'))


def printed(cpc, line):
    path = os.path.join(cpc.dir, *SYSTEMS[cpc.system]['printer'].split('/'))
    if not os.path.exists(path):
        return 0
    with open(path, encoding='utf-8', errors='replace') as f:
        return f.read().count(line)


def job(cpc, line, first):
    """The proof of work: an MVS job whose data set the next IPL finds, or a
    file in the reader of VM's MAINT."""
    system = SYSTEMS[cpc.system]
    if system['kind'] == 'vm':
        cpc.begin()
        if first:
            cpc.type('start 00c')       # CP leaves its reader drained
            cpc.wait(r'(?i)00C +STARTED', 30)
            cpc.begin()
            send_deck(cpc, 'USERID %s\n%s\n' % (system['user'], line))
            cpc.wait(r'RDR .*MAINT', 60)
        cpc.begin()
        cpc.type('query reader %s all' % system['user'])
        # The release leaves MAINT files of its own, from a punch.
        cpc.wait(r'MAINT +\d+ A RDR ', 30)
        return
    values = dict(system, n=1 if first else 2, line=line, disp='SHR' if first else 'OLD,DELETE')
    before = printed(cpc, line)
    send_deck(cpc, (MVS_JOB + (MVS_WRITE if first else '') + MVS_PRINT).format(**values))
    until('the job\'s line on the printer 00E', 180, lambda: printed(cpc, line) > before, 1)


def first_screen(d, name):
    """What the system itself writes to a display, once it is asked."""
    if name == 'mvsce':
        d.enter()
        d.wait(r'Logon', 60)
    elif SYSTEMS[name]['kind'] == 'vm':
        d.wait(r'VM/370 Online', 60)
        d.enter()
    else:
        d.do('Clear()')
        d.wait(r'Logon ===>', 60)


def logon(run, cpc, stay):
    """A logon at a TN3270 display, a command, and with `stay` no logoff: the
    shutdown meets a user."""
    system = SYSTEMS[cpc.system]
    port = number(cpc.dir, 'cpc.toml', 'tn3270')
    d = Display(run, port, system.get('lu'))
    first_screen(d, cpc.system)
    if cpc.system == 'mvsce':
        d.enter('LOGON ' + system['user'])
        d.wait(r'PASSWORD', 60)
        d.enter(system['password'])
        for _ in range(6):
            text = d.wait(r'READY|\*\*\*', 90)
            if 'READY' in text:
                break
            d.enter()
        d.enter('TIME')
        d.wait(r'TIME-|IKJ56650I', 60)
        if stay:
            return
        d.enter('LOGOFF')
        d.wait(r'LOGGED OFF|[Ll]ogon', 60)
    elif system['kind'] == 'vm':
        d.enter('LOGON ' + system['user'])
        d.wait(r'ENTER PASSWORD|PASSWORD', 60)
        d.enter(system['password'])
        text = d.wait(r'Ready|VM READ|MORE', 120)
        if 'Ready' not in text:
            d.do('Clear()')
            d.enter()
            d.wait(r'Ready', 60)
        d.do('Clear()')
        d.enter('QUERY DISK')
        d.wait(r'191', 60)
        d.do('Clear()')
        d.enter('LOGOFF')
        d.wait(r'LOGOFF AT|VM/370|Online', 60)
    else:
        d.enter(system['user'])
        d.wait(r'PASSWORD', 60)
        d.enter(system['password'])
        for _ in range(10):         # the broadcast's pages, then the menu
            text = d.wait(r'\*\*\*|READY|(?i:primary option menu|tso applications)', 90)
            if '***' not in text:
                break
            d.enter()
        for _ in range(6):          # out of the menu to READY
            if 'READY' in text:
                break
            if '***' in text:
                d.enter()
            elif cpc.system == 'tk4':
                d.key('PF(3)')
            else:
                d.enter('=X')
            text = d.wait(r'\*\*\*|READY|(?i:primary option menu|tso applications)', 60)
        d.enter('TIME')
        d.wait(r'TIME-|IKJ56650I', 60)
        d.enter('LOGOFF')
        d.wait(r'Logon ===>|LOGGED OFF', 60)
    d.do('Disconnect()')
    d.kill()


def by_argument(run, cpc):
    """s3270 with its host on the command line, as many scripts start it. It
    takes no command before it has what it takes for the first screen, so the
    order of the first records decides whether it ever answers."""
    lu = SYSTEMS[cpc.system].get('lu')
    d = Display(run, number(cpc.dir, 'cpc.toml', 'tn3270'), lu, argument=True)
    d.text(30, must=True)           # it answers once the first screen is there
    first_screen(d, cpc.system)
    d.do('Disconnect()')
    d.kill()


def shut_down(run, cpc):
    """The system's own shutdown, to the disabled wait and its script's end."""
    system = SYSTEMS[cpc.system]
    cpc.begin()
    if system['kind'] == 'vm':
        cpc.type('shutdown')
        cpc.wait(r'DMKCKP961W', 120)
        cpc.wait(r'disabled wait', 60)
        cpc.down(False)
        return
    if cpc.system == 'mvsce':
        cpc.type("S SHUTDOWN,TYPE='SHUTFAST'")
    else:
        t = Typewriter(number(cpc.dir, 'emio.toml', 'device."680"'))
        for left in (2, 1, 0):      # TCAM may not have the line open yet
            time.sleep(3)
            t.line('logon ' + system['user'].lower())
            try:
                t.wait(r'PASSWORD', 30)
                break
            except Failed:
                if not left:
                    raise
        t.line(system['password'], 'the password')
        t.wait(r'READY', 90)
        t.line('shutdown')
        t.wait(r'READY', 60)        # after SUBMITTED: a line before it is lost
        t.line('logoff')
        try:
            t.wait(r'LOGGED OFF', 30)
        finally:
            t.close()
    cpc.wait(r'(?i:script) .*(?i:shutdown)', 120)
    cpc.wait(r'HASP085', 240)
    cpc.wait(r'IEE334I', 90)
    cpc.wait(r'disabled wait', 90)
    cpc.down(True)


# ---------------------------------------------------------------- the runs


def run_a(run, system):
    """By the command line."""
    info = SYSTEMS[system]
    name = system.upper()
    line = 'FERRITE ACCEPTANCE %s %d' % (name, time.time())
    with run.step('A1 the system is listed'):
        run.ferrite('systems').has(r'(?m)^\W*%s\b' % system)
    with run.step('A2 the CPC made, its release fetched'):
        give_release(run, system)
        run.ferrite('cpc', 'new', name, '--from', system, '--fetch', '--free-ports',
                    seconds=OPT.download)
        keep_release(run, system)
        read_only(run.media())
        before = bases(run.media())
    with run.step('A3 the bases checked'):
        run.ferrite('cpc', 'check', name).has(r'FE0837I')
    cpc = ByCli(run, name, system)
    with run.step('A4 the IPL'):
        cpc.power_on()
        ipl(cpc)
    with run.step('A5 work from the reader'):
        job(cpc, line, True)
    display(run, cpc, 'A5 a logon at a display', system == 'mvsce')
    with run.step('A6 the shutdown%s' % (
            ' with a user logged on' if system == 'mvsce' and OPT.s3270 else '')):
        shut_down(run, cpc)
    with run.step('A7 a second IPL'):
        cpc = ByCli(run, name, system)
        cpc.power_on()
        ipl(cpc)
    with run.step('A7 the work is still there'):
        job(cpc, line, False)
    if OPT.s3270:
        with run.step('A7 a display by s3270\'s command line'):
            by_argument(run, cpc)
    with run.step('A7 the shutdown'):
        shut_down(run, cpc)
    with run.step('A8 the bases are the same'):
        same_bases(run.media(), before)
        run.ferrite('cpc', 'check', name).has(r'FE0837I')
    with run.step('A9 the image is removed on a yes only'):
        image = os.path.join(cpc.dir, 'images', info['image'])
        run.ferrite('image', 'remove', info['image'], '--cpc', name, code='not 0').has(r'dasd')
        if not os.path.isdir(image):
            raise Failed('the image is gone without a yes')
        run.ferrite('image', 'remove', info['image'], '--cpc', name, '--yes').has(r'FE0835I')
        if os.path.exists(image):
            raise Failed('the image is still there')
        same_bases(run.media(), before)


def display(run, cpc, name, stay):
    if not OPT.s3270:
        run.by_hand(name, 'no s3270 on this host; docs/first-cpc.md has the logon')
        return
    with run.step(name):
        logon(run, cpc, stay)


def run_b(run, system):
    """Through the Support Element."""
    info = SYSTEMS[system]
    name = system.upper()
    image = info['image']
    line = 'FERRITE ACCEPTANCE %s %d' % (name, time.time())
    with run.step('B1 the CPC made from its template, the SE started'):
        given = give_release(run, system)
        run.ferrite('cpc', 'new', name, '--template', info['template'], '--free-ports')
        cpc = BySe(run, name, system)
    with run.step('B2 the system is listed'):
        run.ctl('list').has(name)
        run.ctl('systems', name).has(r'(?m)^\W*%s\b' % system)
    with run.step('B3 the hardware fits'):
        run.ctl('images', name, 'check', system)
    with run.step('B4 the system put on the CPC%s' % (
            '' if given else ', its release fetched by the SE')):
        run.ctl('images', name, 'new', system, '--fetch', seconds=OPT.download)
        keep_release(run, system)
        run.ctl('images', name).has(image)
        read_only(run.media())
        before = bases(run.media())
    with run.step('B5 the IPL'):
        cpc.power_on()
        ipl(cpc)
    with run.step('B5 work from the reader'):
        job(cpc, line, True)
    display(run, cpc, 'B5 a logon at a display', system == 'mvsce')
    if info['kind'] == 'mvs':
        with run.step('B5 a command of the operator by %s' % (
                'PowerShell and by cmd' if WINDOWS else 'the shell')):
            shells(run, cpc)
    with run.step('B6 no power-off and no removal while the system is up'):
        run.ctl('deactivate', name, code=1)
        run.ctl('images', name, 'remove', image, '--discard-changes', code=1)
    with run.step('B6 the shutdown%s, and the power off' % (
            ' with a user logged on' if system == 'mvsce' and OPT.s3270 else '')):
        shut_down(run, cpc)
    with run.step('B7 a second IPL'):
        cpc.begin()
        cpc.power_on()
        ipl(cpc)
    with run.step('B7 the SE ended and started again, the system up all the while'):
        cpc.end_se()
        cpc.start_se()
        until('the CPC is operating', 30, lambda: re.search(
            r'(?<!not-)operating', run.ctl('status', name).text), 1)
        cpc.follow()
        for args in (['devices', name], ['media', name, 'list']):
            run.ctl('--json', *args)        # for B9, with the drives attached
    with run.step('B7 the work is still there'):
        job(cpc, line, False)
    with run.step('B7 the shutdown, and the power off'):
        shut_down(run, cpc)
    with run.step('B8 the image is removed on a yes only'):
        run.ctl('images', name, 'remove', image, code=1).has(r'has-shadows')
        run.ctl('images', name, 'remove', image, '--discard-changes', seconds=60).has(r'FE0835I')
        if os.path.exists(os.path.join(cpc.dir, 'images', image)):
            raise Failed('the image is still there')
        same_bases(run.media(), before)
    with run.step('B9 no answer names a directory of the host'):
        for args in (['status', name], ['devices', name], ['images', name], ['systems', name],
                     ['media', name, 'list'], ['jobs', name], ['log', name, '--last', '10000'],
                     ['messages', name], ['host', name]):
            run.ctl('--json', *args)
        no_host_paths(run)
    with run.step('B9 the SE ends'):
        cpc.end_se()


def shells(run, cpc):
    """An operator's command with quotes, as docs/first-cpc.md gives it."""
    ctl = OPT.ferritectl
    for shell in ('powershell', 'cmd') if WINDOWS else ('sh',):
        cpc.begin()
        if shell == 'sh':
            run.command(['sh', '-c', '%s do %s "/D A,L"' % (shlex.quote(ctl), cpc.name)], 60)
        elif shell == 'powershell':
            run.command(['powershell', '-NoProfile', '-Command', "& '%s' do %s \"/D A,L\"" % (
                ctl.replace("'", "''"), cpc.name)], 60)
        else:
            # cmd takes the line as it is: through a file, so that nothing
            # else quotes it.
            batch = os.path.join(run.tmp, 'operator.cmd')
            with open(batch, 'w', encoding='utf-8') as f:
                f.write('@chcp 65001 >nul\n@"%s" do %s "/D A,L"\n' % (ctl, cpc.name))
            run.command(['cmd', '/d', '/c', batch], 60)
        cpc.wait(r'IEE102I|IEE104I', 30)


def no_host_paths(run):
    """The answers of ferritectl name neither this run's home nor the user's
    directory."""
    user = getpass.getuser()
    needles = {run.home, run.home.replace('\\', '/'), run.home.replace('\\', '\\\\'),
               json.dumps(run.home)[1:-1]}
    for command, text in run.replies:
        for n in needles:
            if n in text:
                at = text.index(n)
                raise Failed('"ferritectl %s" names the home: %r' % (
                    command, text[max(0, at - 60):at + len(n) + 60]))
        m = re.search(r'[/\\](home|Users)[/\\]+%s\b' % re.escape(user), text)
        if m:
            raise Failed('"ferritectl %s" names %s' % (command, m.group(0)))


class Cutter(threading.Thread):
    """A proxy on this host (CONNECT) that lets `limit` bytes of a download
    through and then cuts the connection; with no limit it passes `rate`
    bytes a second. A proxy the user has set is used in turn."""

    def __init__(self, limit=None, rate=None):
        super().__init__(daemon=True)
        self.limit, self.rate, self.passed = limit, rate, 0
        self.listener = socket.create_server(('127.0.0.1', 0))
        self.url = 'http://127.0.0.1:%d' % self.listener.getsockname()[1]
        up = os.environ.get('HTTPS_PROXY') or os.environ.get('https_proxy')
        self.up = urllib.parse.urlsplit(up) if up else None
        self.start()

    def env(self, run):
        env = {k: v for k, v in run.env.items()
               if k.upper() not in ('HTTPS_PROXY', 'HTTP_PROXY', 'ALL_PROXY', 'NO_PROXY')}
        env['HTTPS_PROXY'] = self.url
        if not WINDOWS:
            env['https_proxy'] = self.url
        return env

    def run(self):
        while True:
            try:
                client, _ = self.listener.accept()
            except OSError:
                return
            threading.Thread(target=self._serve, args=(client,), daemon=True).start()

    def _serve(self, client):
        server = None
        try:
            head = b''
            while b'\r\n\r\n' not in head:
                part = client.recv(4096)
                if not part:
                    return
                head += part
            host, _, port = head.split(b' ')[1].decode().rpartition(':')
            LOG.write('PROXY', 'CONNECT %s:%s' % (host, port))
            if self.up:
                server = socket.create_connection((self.up.hostname, self.up.port or 80), 30)
                server.sendall(head)
            else:
                server = socket.create_connection((host, int(port)), 30)
                client.sendall(b'HTTP/1.1 200 Connection established\r\n\r\n')
            back = threading.Thread(target=self._pass, args=(client, server), daemon=True)
            back.start()
            self._pass(server, client, True)
        except OSError as e:
            LOG.write('PROXY', e)
        finally:
            for s in (client, server):
                if s:
                    try:
                        s.shutdown(socket.SHUT_RDWR)
                    except OSError:
                        pass
                    s.close()

    def _pass(self, a, b, counted=False):
        a.settimeout(None)
        while True:
            try:
                data = a.recv(65536)
                if not data:
                    return
                if counted:
                    self.passed += len(data)
                    if self.limit and self.passed > self.limit:
                        LOG.write('PROXY', 'cut after %d bytes' % self.passed)
                        return
                    if self.rate:
                        time.sleep(len(data) / self.rate)
                b.sendall(data)
            except OSError:
                return


def nothing_fetched(run):
    left = os.listdir(run.downloads()) if os.path.isdir(run.downloads()) else []
    if left:
        raise Failed('left in downloads: ' + ', '.join(left))


def run_c1(run, system):
    """The network cut in the download, and the download ended by the user."""
    with run.step('C1 the network cut, by the CLI'):
        cut = Cutter(limit=5 * MIB)
        run.ferrite('systems', 'fetch', system, seconds=300, code='not 0', env=cut.env(run))
        if cut.passed < 5 * MIB:
            raise Failed('the fetch did not come through the proxy')
        nothing_fetched(run)
    with run.step('C2 the fetch interrupted, by the CLI'):
        slow = Cutter(rate=2 * MIB)
        p = Program(run, [OPT.ferrite, 'systems', 'fetch', system], 'FETCH', env=slow.env(run))
        until('3 MiB fetched', 120, lambda: slow.passed > 3 * MIB)
        interrupt(p.proc)
        if p.ended(30) == 0:
            raise Failed('an interrupted fetch says it is done')
        LOG.write('NOTE', 'left: %s' % (os.listdir(run.downloads())
                                        if os.path.isdir(run.downloads()) else []))
    name = 'FETCH'
    with run.step('C1 the network cut, by the SE'):
        run.ferrite('cpc', 'new', name, '--template', SYSTEMS[system]['template'], '--free-ports')
        cut = Cutter(limit=5 * MIB)
        plain, run.env = run.env, cut.env(run)
        cpc = BySe(run, name, system)
        run.env = plain
        run.ctl('systems', name, 'fetch', system, seconds=300, code=1)
        if cut.passed < 5 * MIB:
            raise Failed('the SE\'s fetch did not come through the proxy')
        nothing_fetched(run)
    with run.step('C2 the fetch cancelled, by the SE'):
        cut.limit, cut.passed, cut.rate = None, 0, 2 * MIB
        reply = run.ctl('--plain', 'systems', name, 'fetch', system, '--no-wait')
        number_of_job = reply.out.split()[0]
        until('3 MiB fetched', 120, lambda: cut.passed > 3 * MIB)
        run.ctl('cancel', name, number_of_job)
        until('the job cancelled', 60,
              lambda: 'cancelled' in run.ctl('job', name, number_of_job, code='any').text, 1)
        nothing_fetched(run)
    if OPT.no_download:
        run.by_hand('C1 the try after it succeeds', '--no-download')
    else:
        with run.step('C1 the try after it succeeds'):
            cut.rate = None
            run.ctl('systems', name, 'fetch', system, seconds=OPT.download)
            keep_release(run, system)
    with run.step('C1 the SE ends'):
        cpc.end_se()


def run_c3(run, system):
    """Too little room."""
    size = 300
    small = os.path.join(run.home, 'small')
    os.makedirs(small)
    name = 'SMALL'
    # The CPC directory is outside, the downloads and the media library in
    # the small file system.
    outside = os.path.join(run.home, 'cpc')
    ended = None
    if MACOS:
        disk = os.path.join(run.home, 'small.dmg')
        run.command(['hdiutil', 'create', '-size', '%dm' % size, '-fs', 'HFS+', '-volname',
                     'FerriteSmall', disk], 120)
        run.command(['hdiutil', 'attach', disk, '-mountpoint', small, '-nobrowse'], 60)
        ended = ['hdiutil', 'detach', '-force', small]
        wrap = []
    else:
        # A tmpfs in a mount namespace of the user's own, without a right of
        # the administrator's; not every host allows it.
        mount = 'mount -t tmpfs -o size=%dm none "$0" && exec "$@"' % size
        wrap = ['unshare', '--user', '--map-root-user', '--mount', 'sh', '-c', mount, small]
        try:
            run.command(wrap + ['true'], 20)
        except (Failed, OSError):
            run.by_hand('C3 too little room', 'this host allows no user namespaces')
            return
    run.ferrite_home = small
    run.env['FERRITE_HOME'] = small
    room = r'(?i)room|space|free'
    try:
        with run.step('C3 too little room, by the CLI'):
            run.command(wrap + [OPT.ferrite, 'cpc', 'new', name, '--from', system, '--fetch'],
                        60, 'not 0').has(room)
        with run.step('C3 too little room, by the SE'):
            run.ferrite('cpc', 'new', name, '--template', SYSTEMS[system]['template'],
                        '--free-ports', '--dir', outside)
            se = Program(run, wrap + [OPT.ferrite, 'se', outside], 'SE')
            until('FE0840I, the SE listens', 30, lambda: se.find(r'FE0840I'))
            run.ctl('systems', name, 'fetch', system, seconds=60, code=1).has(r'no-space')
            run.ctl('images', name, 'new', system, '--fetch', seconds=60,
                    code=1).has(r'no-space')
            end_se(se, outside)
    finally:
        if ended:
            run.finish(True)
            run.command(ended, 60, 'any')


def placed(run, system, *more):
    """A CPC of the system, with the release fetched before or now."""
    give_release(run, system)
    name = system.upper()
    run.ferrite('cpc', 'new', name, '--from', system, '--fetch', '--free-ports', *more,
                seconds=OPT.download)
    keep_release(run, system)
    return name


def run_c4(run, system):
    """A byte changed in a base; and the bases against uploads and deletes."""
    with run.step('C4 a CPC made'):
        name = placed(run, system)
        directory = run.media()
        victim = next(p for p in files_below(directory)
                      if not os.path.basename(p).startswith('.') and os.path.getsize(p) > MIB)
        what = re.escape(os.path.basename(victim))
        mode = os.stat(victim).st_mode

    def flip():
        writable(victim)
        with open(victim, 'r+b') as f:
            f.seek(os.path.getsize(victim) // 2)
            byte = f.read(1)
            f.seek(-1, os.SEEK_CUR)
            f.write(bytes([byte[0] ^ 0xFF]))
        os.chmod(victim, stat.S_IMODE(mode))
    with run.step('C4 a byte changed: its drive left out by the CLI, the base named'):
        flip()
        run.ferrite('cpc', 'check', name, code=1).has(what)
        # The drive of that base stays out, before the IPL; the others are
        # attached (FE0819E).
        cli = ByCli(run, name, system)
        cli.power_on()
        cli.wait(r'FE0819E.*' + what, 60)
        cli.program.type('quit force')
        cli.program.ended(60)
    cpc = BySe(run, name, system)
    with run.step('C4 a byte changed: its drive left out by the SE, the base named'):
        run.ctl('activate', name, '--no-load', code=1).has(r'FE0819E.*' + what)
        run.ctl('log', name).has(r'FE0819E.*' + what)
        run.ctl('deactivate', name, code='any')
    with run.step('C4 the byte put back: taken again'):
        flip()
        run.ferrite('cpc', 'check', name).has(r'FE0837I')
        run.ctl('activate', name, '--no-load')
    with run.step('C7 no upload over a base, and no delete of one'):
        files = [l.split('\t') for l in run.ctl('--plain', 'media', name, 'list',
                                                'shared').out.splitlines()]
        path = next(f[1] for f in files if f[1].endswith(os.path.basename(victim)))
        # The base of a drive of this CPC, which has its power off for this.
        run.ctl('deactivate', name)
        files = [l.split('\t') for l in run.ctl('--plain', 'media', name, 'list',
                                                'shared').out.splitlines()]
        etag = next(f[5] for f in files if f[1] == path)
        small = os.path.join(run.tmp, 'upload')
        with open(small, 'wb') as f:
            f.write(b'no volume')
        run.ctl('media', name, 'put', 'shared/' + path, small, '--if-match', etag,
                code=1).has(r'wrong-state')
        run.ctl('media', name, 'delete', 'shared/' + path, '--if-match', etag,
                code=1).has(r'wrong-state')
        run.ferrite('cpc', 'check', name).has(r'FE0837I')
    with run.step('C4 the SE ends'):
        cpc.end_se()


def run_c5(run, system):
    """A system on hardware that does not fit it."""
    info = SYSTEMS[system]
    with run.step('C5 refused by the CLI, nothing written'):
        run.ferrite('cpc', 'new', 'WRONG', '--from', system, '--template', info['other'],
                    '--fetch', code='not 0').has(r'FE0831E')
        if os.path.exists(run.cpc('WRONG')):
            raise Failed('the CPC directory is there')
        nothing_fetched(run)
    with run.step('C5 refused by the SE, nothing written'):
        run.ferrite('cpc', 'new', 'OTHER', '--template', info['other'], '--free-ports')
        cpc = BySe(run, 'OTHER', system)
        run.ctl('images', 'OTHER', 'check', system, code=1)
        run.ctl('images', 'OTHER', 'new', system, '--fetch', code=1)
        if os.listdir(os.path.join(cpc.dir, 'images')):
            raise Failed('images/ is not empty')
        nothing_fetched(run)
        cpc.end_se()


def run_c6(run, system):
    """Two CPCs of one release, up at once."""
    line = 'FERRITE ACCEPTANCE TWO %d' % time.time()
    with run.step('C6 two CPCs made'):
        placed(run, system)
        before = bases(run.media())
        run.ferrite('cpc', 'new', 'SECOND', '--from', system, '--free-ports')
        same_bases(run.media(), before)
    one, two = ByCli(run, system.upper(), system), ByCli(run, 'SECOND', system)
    with run.step('C6 both up'):
        for cpc in (one, two):
            cpc.power_on()
        ipl(one)
        ipl(two)
    with run.step('C6 what one writes, the other does not see'):
        job(one, line, True)
        if SYSTEMS[system]['kind'] == 'vm':
            two.begin()
            two.type('query reader %s all' % SYSTEMS[system]['user'])
            two.wait(r'ORIGINID|NO RDR FILES', 30)
            time.sleep(1)
            if two.program.find(r'MAINT +\d+ A RDR ', two.mark):
                raise Failed('the second CPC has the first one\'s reader file')
        else:
            two.begin()
            values = dict(SYSTEMS[system], n=2, line=line, disp='OLD,DELETE')
            send_deck(two, (MVS_JOB + MVS_PRINT).format(**values))
            two.wait(r'IEF453I ACCEPT2|IEF450I ACCEPT2|JCL ERROR', 120)
            if printed(two, line):
                raise Failed('the second CPC read the first one\'s data set')
        job(one, line, False)
    with run.step('C6 both shut down, the bases the same'):
        shut_down(run, one)
        shut_down(run, two)
        same_bases(run.media(), before)


def run_d(run, system):
    """A CPC with its bases in its own directory."""
    line = 'FERRITE ACCEPTANCE %s %d' % (system.upper(), time.time())
    with run.step('D1 a standalone CPC made'):
        name = placed(run, system, '--standalone')
        own = os.path.join(run.cpc(name), 'images', SYSTEMS[system]['image'], 'bases')
        before = bases(own)
        read_only(own)
    with run.step('D1 the IPL, and work'):
        cpc = ByCli(run, name, system)
        cpc.power_on()
        ipl(cpc)
        job(cpc, line, True)
    with run.step('D1 the shutdown'):
        shut_down(run, cpc)
    moved = os.path.join(run.home, 'ein anderer Ort für %s' % name)
    with run.step('D2 the directory copied, the media library and the original gone'):
        shutil.copytree(run.cpc(name), moved)
        for d in (run.media(), run.cpc(name)):
            if os.path.isdir(d):
                os.rename(d, d + '.gone')
        run.ferrite('cpc', 'check', moved).has(r'FE0837I')
    with run.step('D2 written as a .zip for another host'):
        pack(moved, system)
    standalone_there(run, moved, system)
    with run.step('D3 the SE keeps its bases from uploads and deletes'):
        se = Program(run, [OPT.ferrite, 'se', moved], 'SE')
        until('FE0840I, the SE listens', 30, lambda: se.find(r'FE0840I'))
        files = [l.split('\t') for l in run.ctl('--plain', 'media', name, 'list',
                                                'image').out.splitlines()]
        path, etag = next((f[1], f[5]) for f in files if f[1].startswith('bases/'))
        run.ctl('media', name, 'delete', 'image/' + path, '--if-match', etag,
                code=1).has(r'wrong-state')
        end_se(se, moved)
        same_bases(os.path.join(moved, 'images', SYSTEMS[system]['image'], 'bases'), before)


def pack(directory, system):
    """The CPC directory as a .zip beside the log, for `--take` on another
    host; its name tells where it was made."""
    archive = os.path.join(OPT.out, 'standalone-%s-%s.zip' % (system, HOST))
    with zipfile.ZipFile(archive, 'w', zipfile.ZIP_STORED, allowZip64=True) as z:
        for root, dirs, files in os.walk(directory):
            if root == directory:           # of this host alone
                dirs[:] = [d for d in dirs if d not in ('run', 'logs')]
            for name in dirs + files:
                path = os.path.join(root, name)
                inside = os.path.relpath(path, directory).replace(os.sep, '/')
                if name in dirs:
                    z.writestr(inside + '/', '')
                elif inside != 'se.token':  # a copy has a token of its own
                    z.write(path, inside)
    LOG.say('  for `accept.py --take` on another host: %s' % archive)


def ports_free(directory):
    """Failed when a port of the CPC, which a copy keeps, is in use here."""
    taken = []
    for file in ('cpc.toml', 'emio.toml'):
        with open(os.path.join(directory, file), encoding='utf-8-sig') as f:
            for m in re.finditer(r'^(?:port\s*=\s*|listen\s*=\s*"[^"]*:)(\d+)', f.read(), re.M):
                with socket.socket() as s:
                    if s.connect_ex(('127.0.0.1', int(m.group(1)))) == 0:
                        taken.append(m.group(1))
    if taken:
        raise Failed('a copy keeps the ports of the original, and here a program has %s '
                     'already: end it, or change them in cpc.toml and emio.toml'
                     % ', '.join(taken))


def standalone_there(run, directory, system):
    """The copy of a standalone CPC, with what was done in the original."""
    with run.step('D2 the copy: the IPL, and the work is there'):
        cpc = ByCli(run, directory, system)
        cpc.power_on()
        ipl(cpc)
        if SYSTEMS[system]['kind'] == 'vm':
            job(cpc, '', False)
        else:
            job(cpc, 'FERRITE ACCEPTANCE', False)
    with run.step('D2 the copy: the shutdown'):
        shut_down(run, cpc)


def run_take(run):
    """The .zip of another host's run D, or a directory made of it."""
    directory = OPT.take
    if not os.path.isdir(directory):
        directory = os.path.join(run.home, 'von einem anderen Rechner, für hier')
        with run.step('D2 the .zip of another host unpacked'):
            with zipfile.ZipFile(OPT.take) as z:
                z.extractall(directory)
    with run.step('D2 the bases of the copy checked'):
        if not os.path.isfile(os.path.join(directory, 'cpc.toml')):
            raise Failed('no CPC directory, it has no cpc.toml: ' + directory)
        images = os.path.join(directory, 'images')
        system = None
        for image in os.listdir(images):
            manifest = os.path.join(images, image, 'image.toml')
            if os.path.isfile(manifest):    # no ._x of macOS
                with open(manifest, encoding='utf-8-sig') as f:
                    m = re.search(r'^system\s*=\s*"([^"]+)"', f.read(), re.M)
                system = m and m.group(1)
        if system not in SYSTEMS:
            raise Failed('no system that this script knows: %s' % system)
        ports_free(directory)
        run.ferrite('cpc', 'check', directory, seconds=900).has(r'FE0837I')
    standalone_there(run, directory, system)
    if directory != OPT.take:
        with run.step('D2 written as a .zip for the way back'):
            pack(directory, system)


C_RUNS = {'C1': run_c1, 'C3': run_c3, 'C4': run_c4, 'C5': run_c5, 'C6': run_c6}

# ---------------------------------------------------------------- the whole


def expand(words):
    """The runs that the words of the command line name."""
    plan = PLAN[HOST].split()
    if not words:
        return plan
    every = ['%s-%s' % (s, k) for s in SYSTEMS for k in 'AB'] + list(C_RUNS) + ['D']
    names = []
    for w in words:
        found = [r for r in every if r.lower() == w.lower()]
        if not found:       # `A`, `C`, `tk5`: of the plan, else of all
            def of(runs):
                return [r for r in runs if w.lower() in (r.lower(), r.split('-')[0].lower(),
                                                         r.split('-')[-1].lower(), r[0].lower())
                        and not (len(w) == 1 and '-' in r and r[-1].lower() != w.lower())]
            found = of(plan) or of(every)
        if not found:
            sys.exit('no run "%s"; the runs: %s' % (w, ' '.join(every)))
        names += [r for r in found if r not in names]
    return names


def one(name):
    """A run, from its home to its end. Whatever it meets, what it started is
    ended, and the next run goes on; Ctrl-C alone goes to the caller."""
    LOG.say('')
    LOG.say('%s  %s' % (name, datetime.datetime.now().strftime('%H:%M:%S')))
    run = RESULTS[name] = Run(name)
    good = False
    try:
        run.make()
        if name == 'take':
            run_take(run)
        elif name in C_RUNS:
            C_RUNS[name](run, OPT.c_system)
        elif name == 'D':
            run_d(run, OPT.d_system)
        else:
            system, _, kind = name.partition('-')
            (run_a if kind == 'A' else run_b)(run, system)
        good = True
    except (Failed, OSError) as e:
        if not run.steps or run.steps[-1][1] != 'FAILED':
            run.record('FAILED', 0, str(e))
        attempt('its state not told', run.state)
    except KeyboardInterrupt as e:
        run.record('STOPPED', 0, str(e) or 'Ctrl-C')
        raise
    except Exception as e:          # a fault of this script: told, not hidden
        import traceback
        LOG.write('ERROR', traceback.format_exc())
        run.record('FAILED', 0, 'the script itself: %r' % e)
        attempt('its state not told', run.state)
    finally:                        # also after a Ctrl-C while the state is told
        try:
            attempt('not cleaned up', run.finish, OPT.keep or not good)
        except KeyboardInterrupt:   # once more, for what still runs
            attempt('not cleaned up', run.finish, True)
            raise
    if not good:
        LOG.say('  kept: %s' % run.home)


RESULTS = {}


def summary(names):
    LOG.say('')
    LOG.say('Result, %s' % HOST)
    bad = False
    for name in names:
        run = RESULTS.get(name)
        if not run:
            LOG.say('  %-10s not run' % name)
            bad = True
            continue
        failed = [s for s in run.steps if s[1] in ('FAILED', 'STOPPED')]
        by_hand = [s for s in run.steps if s[1] == 'BY HAND']
        bad = bad or bool(failed)
        LOG.say('  %-10s %s  %d steps, %d s%s%s' % (
            name, 'FAILED' if failed else 'passed',
            len(run.steps), sum(s[2] for s in run.steps),
            '; %s: %s' % (failed[0][0], failed[0][3]) if failed else '',
            '; by hand: ' + ', '.join(s[0] for s in by_hand) if by_hand else ''))
    return bad


def program(name):
    """The program: in --programs, beside this script, here, or on the PATH."""
    file = name + ('.exe' if WINDOWS else '')
    places = [OPT.programs] if OPT.programs else [
        os.path.dirname(os.path.abspath(__file__)), os.getcwd()]
    for d in places:
        path = os.path.abspath(os.path.join(d, file))
        if os.path.isfile(path):
            return path
    path = None if OPT.programs else shutil.which(name)
    if not path:
        sys.exit('%s is not there: put this script beside %s, or give --programs DIRECTORY'
                 % (file, file))
    return os.path.abspath(path)


def main():
    global LOG, OPT
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('runs', nargs='*', metavar='RUN', help='the runs (default: the host\'s plan)')
    p.add_argument('--programs', metavar='DIR', help='the directory of ferrite and ferritectl')
    p.add_argument('--out', metavar='DIR', default='.',
                   help='where the log and the runs\' directory go (default: here)')
    p.add_argument('--releases', metavar='DIR',
                   help='releases fetched before, as `ferrite systems fetch` leaves them')
    p.add_argument('--systems', metavar='DIR',
                   help='descriptions of systems in place of the built-in ones, each '
                        'DIR/<system>/system.toml (to try this script with another release)')
    p.add_argument('--take', metavar='ZIP|DIR',
                   help='run the .zip that run D wrote on another host, or the directory '
                        'it was unpacked to, where it is')
    p.add_argument('--c-system', default='tk5', choices=SYSTEMS, help='the system of the runs C')
    p.add_argument('--d-system', default='vm370ce', choices=SYSTEMS, help='the system of run D')
    p.add_argument('--slow', type=float, default=1, metavar='N',
                   help='take N times the time for every wait, on a slow host')
    p.add_argument('--no-download', action='store_true',
                   help='C1 without its last step, the whole download')
    p.add_argument('--no-s3270', action='store_true', help='as on a host without s3270')
    p.add_argument('--keep', action='store_true', help='keep the homes of runs that pass')
    p.add_argument('--list', action='store_true', help='show the runs and end')
    OPT = p.parse_args()
    if OPT.take and not os.path.exists(OPT.take):
        p.error('not there: ' + OPT.take)
    names = ['take'] if OPT.take and not OPT.runs else expand(OPT.runs)
    if OPT.take and 'take' not in names:
        names.append('take')
    if OPT.list:
        print(' '.join(names))
        return 0
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, 'reconfigure'):
            stream.reconfigure(errors='replace')
    stamp = datetime.datetime.now().strftime('%Y%m%d-%H%M%S')
    OPT.out = os.path.abspath(OPT.out)
    OPT.take = OPT.take and os.path.abspath(OPT.take)
    OPT.ferrite, OPT.ferritectl = program('ferrite'), program('ferritectl')
    OPT.s3270 = None if OPT.no_s3270 else shutil.which('s3270')
    OPT.download = 3600                 # seconds, for a release over a slow line
    OPT.work = os.path.join(OPT.out, 'ferrite-acceptance-%s' % stamp)
    OPT.releases = os.path.abspath(OPT.releases or os.path.join(OPT.work, 'releases'))
    os.makedirs(OPT.work)
    LOG = Log(os.path.join(OPT.out, 'ferrite-acceptance-%s-%s.log' % (HOST, stamp)))
    LOG.say('Ferrite\'s acceptance on %s; the runs: %s' % (platform.platform(), ' '.join(names)))
    LOG.write('', 'python %s, %s, %s CPUs, arguments %s' % (
        platform.python_version(), platform.machine(), os.cpu_count(), sys.argv[1:]))
    for path in (OPT.ferrite, OPT.ferritectl):
        out = subprocess.run([path, '--version'], stdin=subprocess.DEVNULL, capture_output=True,
                             encoding='utf-8', errors='replace', timeout=60)
        LOG.say('%s: %s' % (path, (out.stdout + out.stderr).strip()))
        LOG.write('', '%s sha256 %s' % (path, sha256(path)))
    LOG.write('', 's3270: %s' % OPT.s3270)
    free = shutil.disk_usage(OPT.work).free
    LOG.say('free disk: %.1f GiB' % (free / (1 << 30)))
    if free < 5 << 30:
        LOG.say('too little: the runs need 5 GiB free')
        return 1
    stop_by_signals()
    try:
        for name in names:
            one(name)
    except KeyboardInterrupt as e:
        LOG.say('stopped by %s' % (str(e) or 'Ctrl-C'))
    bad = summary(names)
    if not bad and not OPT.keep:
        remove_tree(OPT.work)
    LOG.say('')
    if LOG.lost:
        LOG.say('lines are missing in the log: %s' % LOG.lost)
    LOG.say('The log, the file to send: %s' % LOG.path)
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
