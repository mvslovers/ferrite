"""An adapter side whose other side is a Hercules CTCE: device 0500 against
a CTCE partner of this tool, run the same on either backend. The partner
speaks CTCE's wire as the recordings of Hercules have it: it listens at
rport for the machine's connections and reads their frames; it connects to
the machine's lport with a first hello, which makes the machine renew its
connection, and sends its frames there. Each case gives the machine's
observations (condition codes, interruptions, storage) and the frames the
partner received; keys that begin with `_` are kept for reading only.

The partner's received frames are compared by command byte, state, count,
length and the first bytes of the data; No-op frames (Hercules sends one
for each No-op) and the frames before a case (Hercules' start) are left
out; the frames' counters are kept for reading only."""
import socket
import struct
import threading
import time

import bands
from core import SIO, HIO, HDV
import machine

CC, SLI, CD = 0x40, 0x20, 0x80
BUF, BUF2 = 0x10000, 0x18000
DEV = 0x500

INTERFACE = {'hercules': 'TCP', 'ferrite': 'TCP'}

# The IOCP wants a card reader (or a tape): 00C, without a backend; and
# consecutive channels, so 1 to 4 without devices.
FERRITE_IOCP = """         ID    MSG1='DEVREC CTCE'
         CHPID PATH=((00,0,0)),TYPE=BY
         CHPID PATH=((01,1,0)),TYPE=BL
         CHPID PATH=((02,2,0)),TYPE=BL
         CHPID PATH=((03,3,0)),TYPE=BL
         CHPID PATH=((04,4,0)),TYPE=BL
         CHPID PATH=((05,5,0)),TYPE=BL
         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X
               UNITADD=((0C,1))
         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000
         CNTLUNIT CUNUMBR=050,PATH=05,SHARED=N,UNIT=3088,              X
               UNITADD=((00,1))
         IODEVICE ADDRESS=500,UNIT=3088,CUNUMBR=050
"""

# A machine takes lport; its partner takes rport = lport + 1000
# (bands.py).
_band = bands.Band('ctce', reach=1000)


def ports():
    return _band.next()


def hello(flags, port, device=DEV):
    return bytes(flags) + struct.pack('<H', port) + bytes([127, 0, 0, 1]) + \
        struct.pack('<HH', 16, device) + b'\x01\x00\x00\x00'


class Partner:
    """The CTCE partner: listens at `rport` for the machine's connections,
    connects to its `lport`."""

    def __init__(self, rport, lport):
        self.rport, self.lport = rport, lport
        self.lock = threading.Lock()
        self.hellos, self.frames, self.conns = [], [], []
        self.out, self.counter = None, 0
        self.s = socket.socket()
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.s.bind(('127.0.0.1', rport))
        self.s.listen(8)
        threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self):
        while True:
            try:
                c, _ = self.s.accept()
            except OSError:
                return
            self.conns.append(c)
            threading.Thread(target=self._read, args=(c,), daemon=True).start()

    def _exact(self, c, n):
        b = b''
        while len(b) < n:
            try:
                d = c.recv(n - len(b))
            except OSError:
                return None
            if not d:
                return None
            b += d
        return b

    def _read(self, c):
        h = self._exact(c, 16)
        if h is None:
            return
        with self.lock:
            self.hellos.append(h)
        while True:
            h = self._exact(c, 16)
            if h is None:
                return
            n = struct.unpack('<H', h[8:10])[0]
            if n < 16:
                with self.lock:
                    self.frames.append({'bad': h.hex()})
                return
            d = self._exact(c, n - 16) if n > 16 else b''
            if d is None:
                return
            with self.lock:
                self.frames.append({'cmd': '%02X' % h[0], 'state': h[1],
                                    'count': struct.unpack('<H', h[2:4])[0], 'len': n,
                                    'data': d[:16].hex(), 'last': d[-4:].hex(),
                                    '_counter': h[4]})

    def connections(self, n, timeout=30):
        end = time.monotonic() + timeout
        while len(self.hellos) < n and time.monotonic() < end:
            time.sleep(0.02)
        return len(self.hellos) >= n

    def connect(self, flags=(0, 0), port=None):
        """Connects to the machine's lport with a hello: whether it was
        taken."""
        end = time.monotonic() + 30
        while True:
            c = socket.socket()
            try:
                c.connect(('127.0.0.1', self.lport))
                break
            except OSError:
                c.close()
                if time.monotonic() > end:
                    return False
                time.sleep(0.1)
        c.sendall(hello(flags, self.rport if port is None else port))
        self.out, self.counter = c, 0
        return True

    def send(self, cmd, state, count=0, data=b''):
        self.counter = (self.counter + 1) & 0xFF
        f = bytes([cmd, state]) + struct.pack('<H', count) + bytes([self.counter, 0, 0, 1]) + \
            struct.pack('<HH', 16 + len(data), DEV) + b'\x01\x00\x00\x00' + data
        self.out.sendall(f)

    def take(self, wait=0.4):
        """The frames received since the last take, No-ops left out."""
        time.sleep(wait)
        with self.lock:
            out, self.frames = self.frames, []
        return [f for f in out if not (f.get('cmd') == '03' and f.get('state') == 4)]

    def shut(self, c):
        try:
            c.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        c.close()

    def close(self):
        for c in self.conns + ([self.out] if self.out else []):
            self.shut(c)
        # On Linux close() does not wake the accepting thread, and the port
        # stays bound until it returns.
        self.shut(self.s)


def start(backend, binary, workdir):
    """The machine, connected both ways to its partner; what the hellos
    said. Neither is left when the start fails."""
    b = ports()
    lport, rport = b, b + 1000
    p, m = Partner(rport, lport), None
    try:
        if backend == 'hercules':
            m = machine.Hercules(binary, workdir, ['0500 CTCE %d 127.0.0.1 %d' % (lport, rport)])
        else:
            m = machine.Ferrite(binary, workdir, FERRITE_IOCP,
                                '[device."500"]\nbackend = "ctce"\nlport = %d\n'
                                'rhost = "127.0.0.1"\nrport = %d\n' % (lport, rport))
        first = p.connections(1)
        taken = p.connect()
        renewed = p.connections(2)
        if not (first and taken and renewed):
            raise RuntimeError('no connection with the partner: the machine\'s %s, the '
                               'partner\'s %s, the machine\'s renewed %s' % (first, taken, renewed))
        time.sleep(0.3)
        p.take(0)
        m.interrupts()
    except BaseException:
        close(m, p)
        raise
    hellos = []
    for h in p.hellos[:2]:
        hellos.append({'flags': h[0:2].hex(), 'port is lport': struct.unpack('<H', h[2:4])[0] == lport,
                       'address': h[4:8].hex(), 'length': struct.unpack('<H', h[8:10])[0],
                       'device': '%04X' % struct.unpack('<H', h[10:12])[0], 'tail': h[12:16].hex()})
    return m, p, {'first connection': first, 'partner taken': taken, 'renewed': renewed,
                  'hellos': hellos}


def close(m, p):
    """The machine, if there is one, and its partner closed."""
    try:
        if m:
            m.close()
    finally:
        p.close()


def interruption(i):
    return {'dev': i['dev'], 'status': i['status'], 'residual': i['residual'], 'ccw': i['ccw']}


def sio(r):
    return {k: v for k, v in r.items() if k != 't'}


class Suite:
    def __init__(self, m, p):
        self.m, self.p = m, p

    def ints(self, wait=1.5, count=1):
        return [interruption(i) for i in self.m.wait_int(wait, count)]

    def io(self, ccws, entry=SIO, wait=1.5):
        r = sio(self.m.io(entry, DEV, ccws))
        out = {'sio': r}
        if r.get('cc') == 0 or entry != SIO:
            out['ints'] = self.ints(wait)
        return out

    def start(self, ccws):
        """Starts `ccws` and leaves them waiting: the condition code only."""
        return sio(self.m.io(SIO, DEV, ccws))

    def put(self, data, at=BUF):
        self.m.alter(at, data)
        self.m.resume()

    def get(self, n=16, at=BUF):
        # Hercules' storage display is by words: read from a word.
        a = at & ~15
        return self.m.read(a, (at - a + n + 15) & ~15)[at - a:at - a + n].hex()

    def warm(self):
        """A No-op, so that Hercules presents attention (it does only to a
        side that has executed a command)."""
        self.m.io(SIO, DEV, [(0x03, 0, SLI, 1)])
        self.ints(1)
        self.p.take(0.2)


def cases_data(s, res):
    s.warm()
    for name, read, write in (('equal counts', 8, 8), ('read 64, write 8', 64, 8),
                              ('read 4, write 8', 4, 8)):
        s.put(bytes(16))
        out = {'sio': s.start([(0x02, BUF, 0, read)]), 'frames': s.p.take()}
        s.p.send(0x01, 4, write, b'ABCDEFGH'[:write])
        out['ints'] = s.ints()
        out['data'] = s.get()
        res['data: the machine reads, the partner writes, ' + name] = out
    s.put(b'\xAA' * 16)
    s.p.send(0x01, 3, 8, b'WRITTEN!')
    out = {'attention': s.ints()}
    out['sense command byte'] = s.io([(0x14, BUF, SLI, 8)])
    out['sense data'] = s.get(8)
    s.put(bytes(16))
    out['read'] = s.io([(0x02, BUF, 0, 8)])
    out['data'] = s.get()
    out['frames'] = s.p.take()
    res['data: the partner writes first, the machine reads'] = out
    s.put(b'MACHINE1')
    out = {'sio': s.start([(0x01, BUF, 0, 8)]), 'frames': s.p.take(),
           'before': s.ints(1)}
    s.p.send(0x02, 4, 8)
    out['ints'] = s.ints()
    res['data: the machine writes first, the partner reads'] = out
    s.p.send(0x02, 2, 16)
    out = {'attention': s.ints()}
    s.put(b'MACHINE2')
    out['write'] = s.io([(0x01, BUF, 0, 8)])
    out['frames'] = s.p.take()
    res['data: the partner reads 16 first, the machine writes 8'] = out
    # Crossings: the partner's Write comes as one that waits (state 3)
    # while the machine's Read waits already, and its Read while the
    # machine's Write waits. A Read sends one frame: the waiting one,
    # nothing more when the data come.
    s.put(bytes(16))
    out = {'sio': s.start([(0x02, BUF, 0, 8)]), 'frames': s.p.take()}
    s.p.send(0x01, 3, 8, b'CROSSED1')
    out['ints'] = s.ints()
    out['data'] = s.get()
    out['frames after'] = s.p.take()
    res['data: the machine reads, the partner writes as if no Read waited'] = out
    s.put(b'MACHINE3')
    out = {'sio': s.start([(0x01, BUF, 0, 8)]), 'frames': s.p.take()}
    s.p.send(0x02, 2, 16)
    out['ints'] = s.ints()
    out['frames after'] = s.p.take()
    res['data: the machine writes, the partner reads as if no Write waited'] = out


def cases_control(s, res):
    out = {'sio': s.start([(0x07, BUF, SLI, 1)]), 'ints': s.ints(1), 'frames': s.p.take()}
    s.p.send(0x14, 4, 8)
    out['after'] = s.ints()
    res['control: the machine\'s, read by the partner'] = out
    s.p.send(0x07, 1, 1)
    out = {'attention': s.ints()}
    s.put(b'\xAA' * 8)
    out['sense command byte'] = s.io([(0x14, BUF, SLI, 8)])
    out['sense data'] = s.get(8)
    out['frames'] = s.p.take()
    res['control: the partner\'s, read by the machine'] = out


def cases_mismatch(s, res):
    s.p.send(0x02, 2, 8)
    out = {'attention': s.ints(), 'read': s.io([(0x02, BUF, 0, 8)]), 'frames': s.p.take()}
    res['mismatch: a read against the partner\'s waiting read'] = out
    s.p.send(0x00, 5)
    s.ints(1)
    s.put(b'\xAA' * 8)
    out = {'sense': s.io([(0x04, BUF, SLI, 8)]), 'data': s.get(8)}
    res['sense: after the partner\'s reset'] = out
    s.p.send(0x01, 3, 4, b'PPPP')
    out = {'attention': s.ints(), 'write': s.io([(0x01, BUF, 0, 4)]), 'frames': s.p.take()}
    s.put(bytes(8))
    out['read'] = s.io([(0x02, BUF, 0, 4)])
    out['data'] = s.get(8)
    out['frames after'] = s.p.take()
    res['mismatch: a write against the partner\'s waiting write'] = out


def cases_halt(s, res):
    out = {'sio': s.start([(0x02, BUF, 0, 8)]), 'frames': s.p.take()}
    s.p.send(0x00, 5)
    out['ints'] = s.ints()
    s.put(b'\xAA' * 8)
    out['sense'] = s.io([(0x04, BUF, SLI, 8)])
    out['sense data'] = s.get(8)
    res['halt: the partner\'s reset while the machine reads'] = out
    out = {'sio': s.start([(0x02, BUF, 0, 8)]), 'hdv': sio(s.m.io(HDV, DEV)), 'ints': s.ints(),
           'frames': s.p.take()}
    res['halt: HALT DEVICE on a waiting read'] = out
    s.put(b'HALTWRIT')
    out = {'sio': s.start([(0x01, BUF, 0, 8)]), 'hio': sio(s.m.io(HIO, DEV)), 'ints': s.ints(),
           'frames': s.p.take()}
    res['halt: HALT I/O on a waiting write'] = out
    out = {'hdv': sio(s.m.io(HDV, DEV)), 'ints': s.ints(1), 'frames': s.p.take()}
    res['halt: HALT DEVICE with nothing waiting'] = out


def cases_chaining(s, res):
    s.put(bytes(16))
    s.put(bytes(16), BUF2)
    out = {'sio': s.start([(0x02, BUF, CC, 4), (0x02, BUF2, 0, 4)]), 'frames': s.p.take()}
    s.p.send(0x01, 4, 4, b'ONE.')
    out['frames 2'] = s.p.take()
    s.p.send(0x01, 4, 4, b'TWO.')
    out['ints'] = s.ints()
    out['data'] = [s.get(8), s.get(8, BUF2)]
    res['chaining: read, command-chained read'] = out
    s.put(bytes(16))
    s.put(bytes(16), BUF2)
    out = {'sio': s.start([(0x02, BUF, CD, 3), (0x02, BUF2, 0, 5)]), 'frames': s.p.take()}
    s.p.send(0x01, 4, 8, b'ONE.TWO.')
    out['ints'] = s.ints()
    out['frames after'] = s.p.take()
    out['data'] = [s.get(8), s.get(8, BUF2)]
    res['chaining: read, data-chained read'] = out
    # The rest of the data-chained Read, if it waits (Hercules), is
    # cleared by a reset frame.
    s.p.send(0x00, 5)
    s.ints(1)
    s.put(bytes(16), BUF2)
    out = {'sio': s.start([(0x07, BUF, CC | SLI, 1), (0x02, BUF2, SLI, 16)]),
           'frames': s.p.take()}
    s.p.send(0x14, 4, 8)
    out['frames 2'] = s.p.take()
    s.p.send(0x01, 4, 8, b'CHAINED!')
    out['ints'] = s.ints()
    out['data'] = s.get(8, BUF2)
    res['chaining: control, command-chained read (as XNET)'] = out


def cases_sense(s, res):
    out = {}
    for code, n in ((0x04, 8), (0x14, 8), (0xE4, 16)):
        s.put(b'\xAA' * 16)
        out['%02X' % code] = s.io([(code, BUF, SLI, n)])
        out['%02X data' % code] = s.get(16)
    res['sense: on an idle side'] = out


def cases_large(s, res):
    for n in (4096, 65519):
        s.put(bytes([n % 251]) * 16)
        s.put(bytes([n % 251]) * 16, BUF + n - 16)
        out = {'sio': s.start([(0x01, BUF, SLI, n)]), 'frames': s.p.take(1)}
        s.p.send(0x02, 4, n)
        out['ints'] = s.ints()
        s.put(bytes(16))
        data = bytes([n % 249]) * n
        out['read'] = {'sio': s.start([(0x02, BUF, SLI, n)]), 'frames': s.p.take()}
        s.p.send(0x01, 4, n, data)
        out['read']['ints'] = s.ints(3)
        out['read']['data'] = [s.get(4), s.get(4, BUF + n - 4)]
        res['large: a block of %d bytes each way' % n] = out


def cases_extended(backend, binary, workdir, res):
    m, p, _ = start(backend, binary, workdir + '/extended')
    s = Suite(m, p)
    try:
        s.warm()
        out = {'C3': s.io([(0xC3, 0, SLI, 1)]), 'frames': s.p.take()}
        s.p.send(0x02, 2, 8)
        out['attention'] = s.ints()
        s.put(b'EOFDATA!')
        out['81'] = s.io([(0x81, BUF, SLI, 8)])
        out['frames after'] = s.p.take()
        res['extended: the machine sets it and writes end-of-file'] = out
        s.put(b'\xAA' * 8)
        out = {'04': s.io([(0x04, BUF, SLI, 8)]), 'data': s.get(8)}
        res['extended: X\'04\''] = out
        s.put(b'\xAA' * 8)
        out = {'sio': s.start([(0x02, BUF, 0, 8)]), 'frames': s.p.take()}
        s.p.send(0x81, 4, 8)
        out['ints'] = s.ints()
        out['data'] = s.get(8)
        res['extended: the partner writes end-of-file while the machine reads'] = out
    finally:
        close(m, p)


def cases_first(backend, binary, workdir, res):
    """Attention to a side that has executed no command (Hercules gives
    none)."""
    m, p, _ = start(backend, binary, workdir + '/first')
    s = Suite(m, p)
    try:
        s.p.send(0x01, 3, 8, b'NOCMDYET')
        out = {'attention': s.ints()}
        s.put(bytes(16))
        out['read'] = s.io([(0x02, BUF, 0, 8)])
        out['data'] = s.get()
        out['frames'] = s.p.take()
        res['attention: before the first command'] = out
    finally:
        close(m, p)


def cases_backward(backend, binary, workdir, res):
    """Read Backward, on a machine of its own: Hercules' stores the data
    of the Read before it, and leaves its own for the next Read."""
    m, p, _ = start(backend, binary, workdir + '/backward')
    s = Suite(m, p)
    try:
        s.warm()
        s.put(b'\xAA' * 32)
        out = {'sio': s.start([(0x0C, BUF + 15, 0, 8)]), 'frames': s.p.take()}
        s.p.send(0x01, 4, 8, b'ABCDEFGH')
        out['ints'] = s.ints()
        out['data'] = s.get(32)
        res['read backward'] = out
    finally:
        close(m, p)


def cases_wrap(backend, binary, workdir, res):
    """A write of 65,535 bytes: more than a frame holds."""
    m, p, _ = start(backend, binary, workdir + '/wrap')
    s = Suite(m, p)
    try:
        s.warm()
        s.p.send(0x02, 2, 65535)
        s.ints()
        s.put(b'W' * 16)
        out = {'write': s.io([(0x01, BUF, SLI, 65535)], wait=3), 'frames': s.p.take(1)}
        res['large: a write of 65535 bytes against a read of 65535'] = out
    finally:
        close(m, p)


def cases_connection(backend, binary, workdir, res, setup):
    res['connection: the hellos'] = setup
    m, p, _ = start(backend, binary, workdir + '/connection')
    s = Suite(m, p)
    try:
        s.warm()
        stranger = socket.socket()
        stranger.settimeout(3)
        out = {}
        try:
            stranger.connect(('127.0.0.1', p.lport))
            stranger.sendall(hello((0, 0), p.rport + 1))
            out['another port is closed'] = stranger.recv(16) == b''
        except OSError as e:
            out['another port is closed'] = type(e).__name__
        stranger.close()
        s.put(bytes(16))
        out['sio'] = s.start([(0x02, BUF, 0, 8)])
        out['frames'] = s.p.take()
        s.p.shut(s.p.out)
        out['partner closed'] = s.ints(2)
        out['frames after the close'] = s.p.take(1)
        out['partner again'] = s.p.connect()
        time.sleep(1)
        out['frames after the new connection'] = s.p.take()
        s.p.send(0x01, 4, 8, b'AGAINDAT')
        out['ints'] = s.ints()
        out['data'] = s.get()
        res['connection: the partner closes while the machine reads, and comes back'] = out
    finally:
        close(m, p)


def run(backend, binary, workdir):
    """All cases on `backend`; the observations by case, and the version."""
    res = {}
    m, p, setup = start(backend, binary, workdir + '/main')
    s = Suite(m, p)
    try:
        version = m.version()
        for group in (cases_data, cases_control, cases_mismatch, cases_halt, cases_chaining,
                      cases_sense, cases_large):
            group(s, res)
    finally:
        close(m, p)
    cases_extended(backend, binary, workdir, res)
    cases_first(backend, binary, workdir, res)
    cases_backward(backend, binary, workdir, res)
    cases_wrap(backend, binary, workdir, res)
    cases_connection(backend, binary, workdir, res, setup)
    return res, version
