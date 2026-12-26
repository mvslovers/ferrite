"""The two backends that run the core (core.py): Hercules over its console
(`r ADDR=HEX`, `r ADDR.LEN`, `savecore`, `restart`) and Ferrite over the
operator commands of `ferrite run --plain` (`stop`, `alter storage
absolute`, `display storage absolute`, `restart`). Both give
the same calls: alter, read, io (one I/O instruction from an entry of the
core), interrupts and wait_int (the I/O interruptions the core logged)."""
import os
import queue
import re
import subprocess
import threading
import time

import core

T0 = time.monotonic()

# The lines of Ferrite's replies to `display storage` and `alter storage`.
STORAGE = r'([0-9A-F]{6})  ((?:[0-9A-F]{8} ?){4})'
ALTERED = r'[0-9A-F]{6} .*bytes altered$'


def now():
    return round(time.monotonic() - T0, 3)


def ccw(code, addr, flags, count):
    return bytes([code]) + addr.to_bytes(3, 'big') + bytes([flags, 0]) + count.to_bytes(2, 'big')


class Machine:
    """The calls on top of each backend's alter, read and restart."""

    seen = core.LOG_AT

    def alters(self, pieces):
        for addr, data in pieces:
            self.alter(addr, data)

    def resume(self):
        """Lets the CPU run on after an alter, so that it takes the
        interruptions a case waits for (Hercules alters while it runs)."""

    def io(self, entry, dev, ccws=None, at=0x1000, timeout=5):
        """One I/O instruction on `dev`: the condition code, and the CSW the
        instruction stored (cc 1)."""
        pieces = []
        if ccws:
            pieces += [(at, b''.join(ccw(*c) for c in ccws)), (0x48, at.to_bytes(4, 'big'))]
        pieces += [(core.DEVICE_AT, dev.to_bytes(4, 'big')), (core.CSW_AT, bytes(8)),
                   (core.CC_AT - 3, bytes.fromhex('000000FF')),
                   (0, bytes.fromhex('00000000') + entry.to_bytes(4, 'big'))]
        self.alters(pieces)
        self.restart()
        t = now()
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            r = self.read(core.CSW_AT, 16)
            if r[15] != 0xFF:
                out = {'t': t, 'cc': r[15]}
                if r[15] == 1:
                    out['csw'] = r[0:8].hex()
                return out
            time.sleep(0.02)
        return {'t': t, 'cc': None}

    def interrupts(self):
        """The I/O interruptions logged since the last call."""
        nxt = int.from_bytes(self.read(core.NEXT_AT, 4), 'big')
        out = []
        if nxt > self.seen:
            b = self.read(self.seen, nxt - self.seen)
            for i in range(0, len(b), 32):
                psw, csw = b[i:i + 8], b[i + 8:i + 16]
                tod = int.from_bytes(b[i + 16:i + 24], 'big')
                out.append({'dev': '%04X' % int.from_bytes(psw[2:4], 'big'), 'csw': csw.hex(),
                            'tod': round(tod / 4096e6 - 2208988800, 4),
                            'status': csw[4:6].hex(), 'residual': int.from_bytes(csw[6:8], 'big'),
                            'ccw': '%06X' % int.from_bytes(csw[1:4], 'big')})
            self.seen = nxt
        return out

    def wait_int(self, timeout=5, count=1):
        got = []
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            got += self.interrupts()
            if len(got) >= count:
                break
            time.sleep(0.05)
        for g in got:
            g['t'] = now()
        return got


class Hercules(Machine):
    """SDL Hercules with `devices` (lines of its configuration), the core
    loaded by `ipl core.txt`."""

    def __init__(self, binary, workdir, devices, port=3291):
        self.binary = binary
        os.makedirs(workdir, exist_ok=True)
        self.workdir = workdir
        core.write(workdir)
        cnf = os.path.join(workdir, 'devrec.cnf')
        with open(cnf, 'w') as f:
            f.write('ARCHMODE  S/370\nNUMCPU    1\nMAINSIZE  1\nCNSLPORT  %d\n' % port)
            f.write(''.join(d + '\n' for d in devices))
        self.logname = os.path.join(workdir, 'hercules.log')
        self.log = open(self.logname, 'w')
        env = dict(os.environ, PATH=os.path.dirname(binary) + ':' + os.environ['PATH'])
        self.h = subprocess.Popen([binary, '-d', '-f', cnf], cwd=workdir, stdin=subprocess.PIPE,
                                  stdout=self.log, stderr=subprocess.STDOUT, text=True, env=env)
        try:
            self.pos = 0
            time.sleep(3)
            self.cmd('ipl ' + os.path.join(workdir, 'core.txt'))
            time.sleep(1.5)
            self.seen = core.LOG_AT
        except BaseException:
            # No Hercules left running when the start fails.
            self.h.kill()
            self.h.wait()
            raise

    def version(self):
        for line in open(self.logname, errors='replace'):
            m = re.search(r'HHC01413I Hercules version (\S+)', line)
            if m:
                return m.group(1)
        return None

    def cmd(self, c):
        self.h.stdin.write(c + '\n')
        self.h.stdin.flush()

    def lines(self):
        """The complete lines of the log since the last call: a line
        Hercules is still writing is left for the next call."""
        with open(self.logname, 'rb') as f:
            f.seek(self.pos)
            t = f.read()
        end = t.rfind(b'\n') + 1
        self.pos += end
        return t[:end].decode('utf-8', 'replace').splitlines()

    def read(self, addr, n):
        if n > 256:
            return self.save(addr, n)
        self.lines()
        n4 = max(4, (n + 3) // 4 * 4)
        self.cmd('r %X.%X' % (addr, n4))
        got = {}
        end = time.monotonic() + 5 + n / 1000
        while time.monotonic() < end:
            for line in self.lines():
                m = re.search(r'R:([0-9A-F]{8})  ', line)
                if m:
                    base = int(m.group(1), 16)
                    col = m.end()
                    for k in range(4):
                        w = line[col + 9 * k:col + 9 * k + 8]
                        if re.fullmatch(r'[0-9A-F]{8}', w):
                            a = base + 4 * k
                            if addr <= a < addr + n4:
                                got[a] = bytes.fromhex(w)
            data = b''.join(got[a] for a in sorted(got))
            if len(data) >= n:
                return data[:n]
            time.sleep(0.05)
        raise RuntimeError('no storage display for %X' % addr)

    def save(self, addr, n):
        """Storage by savecore, for larger areas."""
        path = os.path.join(self.workdir, 'save.bin')
        for _ in range(5):
            if os.path.exists(path):
                os.remove(path)
            self.cmd('stop')
            time.sleep(0.3)
            self.cmd('savecore %s %X %X' % (path, addr, addr + n - 1))
            time.sleep(0.2)
            self.cmd('start')
            end = time.monotonic() + 5
            while time.monotonic() < end:
                if os.path.exists(path) and os.path.getsize(path) >= n:
                    time.sleep(0.05)
                    with open(path, 'rb') as f:
                        return f.read()[:n]
                time.sleep(0.05)
        raise RuntimeError('savecore of %X failed' % addr)

    def alter(self, addr, data):
        for i in range(0, len(data), 16):
            self.cmd('r %X=%s' % (addr + i, data[i:i + 16].hex().upper()))
        time.sleep(0.05 + 0.01 * (len(data) // 16))

    def restart(self):
        self.cmd('restart')

    def close(self):
        try:
            self.cmd('quit')
            time.sleep(2)
        finally:
            self.h.kill()
            self.h.wait()


class FerriteError(RuntimeError):
    pass


class Ferrite(Machine):
    """`ferrite run --plain` on a CPC directory made in `workdir`: 1 MiB,
    one CPU, the core loaded by list-directed IPL; `iocp` the IOCDS A0,
    `emio` the devices' backends (emio.toml), `devices` more of cpc.toml
    (a device's hardware), `port` the TN3270 port (0: any)."""

    def __init__(self, binary, workdir, iocp, emio, devices='', port=0):
        self.binary = binary
        for d in ('iocds', os.path.join('profiles', 'load'), 'printers', 'punchcards'):
            os.makedirs(os.path.join(workdir, d), exist_ok=True)
        core.write(workdir)

        def put(name, text):
            with open(os.path.join(workdir, name), 'w') as f:
                f.write(text)
        put('cpc.toml', 'name = "DEVREC"\nmodel = "3033"\nstorage = 1\n\n[tn3270]\nport = %d\n' % port
            + devices)
        put('emio.toml', emio)
        put(os.path.join('iocds', 'A0.iocp'), iocp)
        put(os.path.join('profiles', 'load', 'default.toml'), 'ldipl = "core.txt"\n')
        self.messages = queue.Queue()
        self.transcript = open(os.path.join(workdir, 'ferrite.log'), 'w')
        self.p = subprocess.Popen([binary, 'run', workdir, '--plain'], cwd=workdir,
                                  stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.PIPE, text=True)
        try:
            threading.Thread(target=self._reader, daemon=True).start()
            self.wait_for('FE0201I', 30)
            self.stopped = False
            self.seen = core.LOG_AT
            # The load runs on: wait for the core's enabled wait.
            end = time.monotonic() + 10
            while time.monotonic() < end:
                if 'wait' in self.command('display cpu 0', 'FE0306I')[0]:
                    break
                time.sleep(0.05)
        except BaseException:
            # No ferrite left running when the start fails.
            self.p.kill()
            self.p.wait()
            raise

    def _reader(self):
        for line in self.p.stderr:
            line = line.rstrip('\n')
            self.transcript.write(line + '\n')
            self.transcript.flush()
            self.messages.put(line)
        self.messages.put(None)

    def wait_for(self, ident, timeout=10, lines=1, like=''):
        """The message `ident` (FEnnnnX) and its next `lines - 1` lines;
        FerriteError for an error message (E) first, or if they have not
        all come within `timeout` seconds, whatever else Ferrite says.
        What has come by then counts, also if it is only read later.
        The next lines have no identifier and match `like`; one with an
        address that does not, as for storage that is not there, is an
        error too. A message
        between them, as of a client that connects, is Ferrite's own and
        is left out with its own further lines."""
        end = time.monotonic() + timeout
        got, come = [], None
        while len(got) < lines:
            left = end - time.monotonic()
            if left <= 0 and come is None:
                come = self.messages.qsize()
            try:
                if come is None:
                    line = self.messages.get(timeout=left)
                elif come > 0:
                    come -= 1
                    line = self.messages.get_nowait()
                else:
                    raise queue.Empty
            except queue.Empty:
                if come is None:
                    continue
                raise FerriteError('no %s within %s s' % (ident, timeout) if not got else
                                   '%s has %d of %d lines after %s s'
                                   % (ident, len(got), lines, timeout)) from None
            if line is None:
                # Whoever asks next is told so too.
                self.messages.put(None)
                raise FerriteError('ferrite ended')
            if not got and line.startswith(ident):
                got.append(line[len(ident) + 1:])
            elif re.match(r'FE\d{4}E ', line):
                raise FerriteError(line)
            elif got and not re.match(r'FE\d{4}[A-Z] ', line):
                line = line.strip()
                if re.match(like, line):
                    got.append(line)
                elif re.match(r'[0-9A-F]{6} ', line):
                    raise FerriteError('%s: %s' % (ident, line))
        return got

    def command(self, text, ident, lines=1, timeout=10, like=''):
        self.p.stdin.write(text + '\n')
        self.p.stdin.flush()
        return self.wait_for(ident, timeout, lines, like)

    def stop(self):
        """Stops the CPU in the core's wait. The stop function is performed
        after the interruptions pending for which the CPU is enabled
        (GA22-7000-10 p. 4-2), so the CPU can stop with an I/O
        interruption's new PSW in place and the core's handler, which
        logs the interruption, not yet run: the restart of the next I/O
        instruction would leave it out of the log. Such a CPU runs on to
        its wait and is stopped there."""
        for _ in range(100):
            if self.stopped:
                return
            self.command('stop', 'FE0211I')
            psw = re.search(r'PSW ([0-9A-F]{8})', self.command('display cpu 0', 'FE0306I')[0])
            if psw and int(psw.group(1), 16) & 0x00020000:
                self.stopped = True
            else:
                self.command('start', 'FE0301I')
                time.sleep(0.01)
        raise FerriteError('the CPU does not stop in its wait')

    def alter(self, addr, data):
        self.stop()
        for i in range(0, len(data), 0x800):
            piece = data[i:i + 0x800]
            first, last = addr + i, addr + i + len(piece) - 1
            pieces = last // 2048 - first // 2048 + 1
            self.command('alter storage abs %X %s' % (first, piece.hex().upper()), 'FE0315I',
                         lines=pieces, like=ALTERED)

    def alters(self, pieces):
        for addr, data in pieces:
            self.alter(addr, data)

    def restart(self):
        self.command('restart', 'FE0301I')
        self.stopped = False

    def resume(self):
        if self.stopped:
            self.command('start', 'FE0301I')
            self.stopped = False

    def read(self, addr, n):
        out = bytearray()
        at, end = addr, addr + n
        while at < end:
            k = min(0x1000, end - at)
            first, last = at & ~15, (at + k + 15) & ~15
            got = self.command('display storage abs %X %X' % (at, k), 'FE0306I',
                               lines=(last - first) // 16, like=STORAGE)
            area = bytearray()
            for line in got:
                m = re.match(STORAGE, line)
                if not m:
                    raise FerriteError('storage line %r' % line)
                area += bytes.fromhex(m.group(2).replace(' ', ''))
            out += area[at - first:at - first + k]
            at += k
        return bytes(out)

    def version(self):
        """What `ferrite --version` says."""
        r = subprocess.run([self.binary, '--version'], capture_output=True, text=True)
        return r.stdout.strip() or None

    def close(self):
        try:
            self.p.stdin.write('quit\n')
            self.p.stdin.flush()
            self.p.wait(10)
        except Exception:
            self.p.kill()
            self.p.wait()
