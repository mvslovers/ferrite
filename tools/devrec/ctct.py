"""The CTCT pair 0610/0611, run the same on either backend. Each address
has a TCP partner of this tool: it listens at rport, the address connects
from lport (lport, lport + 1 and rport = lport + 1000, rport + 1, fresh
ports for each machine, as Hercules binds lport as the source port). Each
case gives observations that compare as they are; keys that begin with `_`
are kept for reading only.

A Read's block is compared by its structure (hwOffset, the segment's
length, type and reserved halfword, the data's length, first and last
bytes, what follows); a Write by the bytes the partner received."""
import socket
import struct
import threading
import time

import bands
from core import SIO, HIO, HDV, TCH
import machine

CC, SLI, CD = 0x40, 0x20, 0x80
BUF, BUF2, WBUF = 0x10000, 0x18000, 0x30000

INTERFACE = {'hercules': 'TCP', 'ferrite': 'TCP'}

# The IOCP wants a card reader (or a tape): 00C, without a backend; and
# consecutive channels, so 1 to 5 without devices.
FERRITE_IOCP = """         ID    MSG1='DEVREC CTCT'
         CHPID PATH=((00,0,0)),TYPE=BY
         CHPID PATH=((01,1,0)),TYPE=BL
         CHPID PATH=((02,2,0)),TYPE=BL
         CHPID PATH=((03,3,0)),TYPE=BL
         CHPID PATH=((04,4,0)),TYPE=BL
         CHPID PATH=((05,5,0)),TYPE=BL
         CHPID PATH=((06,6,0)),TYPE=BL
         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X
               UNITADD=((0C,1))
         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000
         CNTLUNIT CUNUMBR=060,PATH=06,SHARED=N,UNIT=3088,              X
               UNITADD=((10,2))
         IODEVICE ADDRESS=(610,2),UNIT=3088,CUNUMBR=060
"""

# A machine takes lport and lport + 1; its partners take rport = lport +
# 1000 and rport + 1 (bands.py).
_band = bands.Band('ctct', reach=1001)


def ports():
    return _band.next()


class Partner:
    """The TCP partner of one address: listens at `port` (unless
    `listen` is false), keeps what it receives."""

    def __init__(self, port, listen=True):
        self.port, self.conn, self.rx, self.eof = port, None, bytearray(), False
        self.lock = threading.Lock()
        self.s = None
        if listen:
            self.s = socket.socket()
            self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            self.s.bind(('127.0.0.1', port))
            self.s.listen(4)
            threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self):
        try:
            c, _ = self.s.accept()
        except OSError:
            return
        self._serve(c)

    def _serve(self, c):
        self.conn, self.eof = c, False
        self.reader = threading.Thread(target=self._read, args=(c,), daemon=True)
        self.reader.start()

    def _read(self, c):
        while True:
            try:
                b = c.recv(65536)
            except OSError:
                b = b''
            if not b:
                self.eof = True
                return
            with self.lock:
                self.rx += b

    def connected(self, timeout=30):
        """Waits for the machine's connection."""
        end = time.monotonic() + timeout
        while self.conn is None:
            if time.monotonic() > end:
                raise RuntimeError('no connection to the partner at port %d within %s s'
                                   % (self.port, timeout))
            time.sleep(0.02)

    def send(self, data):
        self.conn.sendall(data)

    def take(self):
        with self.lock:
            out, self.rx = bytes(self.rx), bytearray()
        return out.hex()

    def _end(self, how):
        """Stops listening, wakes the reading thread with `how` (on Linux
        close() does not end a connection while another thread reads it)
        and closes the connection, if there is one, once that thread is
        done."""
        if self.s:
            try:
                # On Linux close() does not wake the accepting thread, and
                # the port stays bound until it returns.
                self.s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            self.s.close()
        if self.conn is None:
            return
        try:
            self.conn.shutdown(how)
        except OSError:
            pass    # the machine has ended the connection
        self.reader.join(2)
        self.conn.close()

    def close(self):
        """Closes the connection (FIN) and stops listening."""
        self._end(socket.SHUT_RDWR)

    def reset(self):
        """Closes the connection with a reset (RST) and stops listening."""
        if self.conn:
            self.conn.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack('ii', 1, 0))
        self._end(socket.SHUT_RD)

    def connect_from(self, src, dst, timeout=2):
        """Connects from the port `src` to `dst`: whether it was taken."""
        c = socket.socket()
        c.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            c.bind(('127.0.0.1', src))
            c.settimeout(timeout)
            c.connect(('127.0.0.1', dst))
            c.settimeout(None)
        except OSError:
            c.close()
            return False
        self._serve(c)
        return True


def emio(b, bufsize):
    return ''.join('[device."%X"]\nbackend = "ctct"\nlport = %d\nrhost = "127.0.0.1"\n'
                   'rport = %d\nbufsize = %d\n' % (0x610 + k, b + k, b + 1000 + k, bufsize)
                   for k in (0, 1))


def start(backend, binary, workdir, bufsize=1024, listen=True):
    """The machine and the two partners; none of them left when the start
    fails."""
    b = ports()
    m, partners = None, []
    try:
        for k in (0, 1):
            partners.append(Partner(b + 1000 + k, listen))
        if backend == 'hercules':
            m = machine.Hercules(binary, workdir, [
                '0610 CTCT %d 127.0.0.1 %d %d' % (b, b + 1000, bufsize),
                '0611 CTCT %d 127.0.0.1 %d %d' % (b + 1, b + 1001, bufsize)])
        else:
            m = machine.Ferrite(binary, workdir, FERRITE_IOCP, emio(b, bufsize))
        if listen:
            for p in partners:
                p.connected()
        time.sleep(0.3)
        m.interrupts()
    except BaseException:
        close(m, *partners)
        raise
    return m, partners[0], partners[1], b


def close(m, *partners):
    """The machine, if there is one, and its partners closed."""
    try:
        if m:
            m.close()
    finally:
        for p in partners:
            p.close()


def interruption(i):
    return {'dev': i['dev'], 'status': i['status'], 'residual': i['residual'], 'ccw': i['ccw']}


def sio(r):
    return {k: v for k, v in r.items() if k != 't'}


def block(b):
    """A Read's block by its structure."""
    out = {'n': len(b)}
    if len(b) >= 8:
        end = int.from_bytes(b[0:2], 'big')
        seg = int.from_bytes(b[2:4], 'big')
        data = b[8:min(2 + seg, len(b))]
        out.update({'hwOffset': end, 'seglen': seg, 'type': b[4:6].hex(), 'rsv': b[6:8].hex(),
                    'data': {'len': len(data), 'first': data[:8].hex(), 'last': data[-8:].hex()},
                    'after': b[2 + seg:2 + seg + 4].hex()})
    else:
        out['bytes'] = b.hex()
    return out


def frame(payloads, kind=b'\x08\x00', rsv=b'\0\0', end=True):
    segs = b''.join((len(p) + 6).to_bytes(2, 'big') + kind + rsv + p for p in payloads)
    blk = (2 + len(segs)).to_bytes(2, 'big') + segs
    return blk + (b'\0\0' if end else b'')


class Suite:
    def __init__(self, m, p0, p1):
        self.m, self.p = m, (p0, p1)

    def ints(self, wait=2, count=1):
        return [interruption(i) for i in self.m.wait_int(wait, count)]

    def start_read(self, dev=0x610, count=1034, flags=0, at=BUF):
        self.m.alter(at, bytes(64))
        return sio(self.m.io(SIO, dev, [(0x02, at, flags, count)]))

    def ended(self, count, wait=3, at=BUF, n_ints=1):
        out = {'ints': self.ints(wait, n_ints)}
        if out['ints'] and out['ints'][0]['dev'] == '0610':
            n = count - out['ints'][0]['residual']
            if n > 0:
                out['block'] = block(self.m.read(at, n))
        return out

    def read(self, count=1034, flags=0, send=None, wait=3):
        out = {'sio': self.start_read(count=count, flags=flags)}
        if send:
            time.sleep(0.3)
            self.p[0].send(send)
        out.update(self.ended(count, wait))
        return out

    def write(self, blk, flags=0, count=None, dev=0x611, code=0x01):
        self.m.alter(WBUF, blk + bytes(16))
        r = self.m.io(SIO, dev, [(code, WBUF, flags, len(blk) if count is None else count)],
                      at=0x1040)
        out = {'sio': sio(r), 'ints': self.ints(3) if r['cc'] == 0 else []}
        time.sleep(0.4)
        out['partner'] = self.p[dev & 1].take()[:128]
        return out

    def op(self, dev, ccws, wait=1.5, at=0x1000):
        r = self.m.io(SIO, dev, ccws, at=at)
        out = {'sio': sio(r)}
        if r['cc'] == 0:
            out['ints'] = self.ints(wait)
        return out


def cases_reads(s, res):
    res['read: 1024 sent at once, count 1034'] = s.read(send=b'A' * 1024)
    out = {'sio': s.start_read()}
    time.sleep(0.3)
    s.p[0].send(b'B' * 512)
    out['after 512'] = s.ints(1.5)
    s.p[0].send(b'C' * 512)
    out.update(s.ended(1034))
    res['read: 512, a wait, 512'] = out
    s.p[0].send(b'D' * 1024 + b'E' * 1024)
    time.sleep(0.5)
    res['read: 2048 sent before, two reads'] = [s.read(), s.read()]
    for count, flags in ((1033, 0), (1035, 0), (1034, SLI), (1024, SLI), (2000, SLI)):
        s.p[0].send(bytes(range(256)) * 4)
        time.sleep(0.3)
        res['read: count %d %s' % (count, 'SLI' if flags else 'no SLI')] = s.read(count, flags)
    out = {'sio': s.start_read()}
    time.sleep(0.3)
    s.p[0].send(b'P' * 28)
    s.p[0].send(b'Q' * 40)
    out['after 68'] = s.ints(1.5)
    s.p[0].send(b'R' * (1024 - 68))
    out.update(s.ended(1034))
    res['read: 28 and 40 bytes wait for 1024'] = out
    s.p[1].send(b'O' * 1024)
    time.sleep(0.3)
    out = {'sio': s.start_read(), 'after 1024 on 611': s.ints(1.5)}
    s.p[0].send(b'S' * 1024)
    out.update(s.ended(1034))
    s.m.alter(BUF2, bytes(16))
    out['read on 611'] = s.op(0x611, [(0x02, BUF2, SLI, 1034)], at=0x1040)
    out['read on 611']['data'] = s.m.read(BUF2, 16).hex()
    res['read: each address reads its own connection'] = out


def cases_writes(s, res):
    res['write: two segments'] = s.write(frame([b'ONE', b'TWO']))
    res['write: on 610'] = s.write(frame([b'ON610']), dev=0x610)
    res['write: type 86DD, reserved 1234'] = s.write(frame([b'TYPE'], b'\x86\xdd', b'\x12\x34'))
    res['write: no trailer'] = s.write(frame([b'NOEND'], end=False))
    blk = frame([b'LONGER'])
    res['write: count 16 longer'] = s.write(blk, count=len(blk) + 16)
    cut = frame([b'CUT'])
    res['write: count less than hwOffset'] = s.write(cut, count=6)
    res['write: count less than hwOffset, SLI'] = s.write(cut, flags=SLI, count=6)
    res['write: segment length 4'] = s.write(b'\x00\x0c\x00\x04\x08\x00\x00\x00ABCD\x00\x00')
    res['write: segment past hwOffset'] = s.write(b'\x00\x0c\x00\x20\x08\x00\x00\x00ABCD\x00\x00')
    res['write: segment of 6 bytes'] = s.write(frame([b'']))
    res['write: hwOffset 0, count 2'] = s.write(b'\x00\x00')
    res['write: count 1'] = s.write(b'\x00', flags=SLI)
    res['write: payload of 2000'] = s.write(frame([b'Z' * 2000]))
    res['write: good after bad'] = s.write(frame([b'AFTER BAD']))
    out = s.write(b'\x00', flags=SLI)
    s.m.alter(0x1100, b'\xAA' * 32)
    out['sense'] = s.op(0x611, [(0x04, 0x1100, SLI, 24)], at=0x1080)
    out['sense']['data'] = s.m.read(0x1100, 32).hex()
    res['write: unit check, then sense'] = out


def cases_commands(s, res):
    table = {}
    for code in (0x03, 0x04, 0x07, 0x14, 0x17, 0x1B, 0x23, 0x24, 0x2B, 0x34, 0x43, 0x44, 0x64,
                 0x83, 0xC3, 0xE4, 0xFF, 0x05, 0x09, 0x0D, 0x02, 0x06, 0x0A, 0x0C, 0x0E):
        for dev in (0x610, 0x611):
            wr = code & 3 == 1
            s.m.alter(BUF, b'\xAA' * 64 if not wr else frame([b'ABCDEFGHIJ']) + bytes(46))
            if not wr and (code & 3 == 2 or code & 0x0F == 0x0C):
                s.p[dev & 1].send(bytes([code]) * 1024)
                time.sleep(0.3)
            count = 18 if wr else 64
            r = s.op(dev, [(code, BUF, SLI, count)])
            if r.get('ints') and not wr:
                r['data'] = s.m.read(BUF, 16).hex()
            time.sleep(0.2)
            r['partner'] = s.p[dev & 1].take()[:64]
            table['%02X on %X' % (code, dev)] = r
    res['commands: by code'] = table


def cases_chaining(s, res):
    one, two = frame([b'ONE']), frame([b'TWF'])
    s.m.alter(WBUF, one)
    s.m.alter(WBUF + 0x800, two)
    r = s.op(0x611, [(0x01, WBUF, CC, len(one)), (0x01, WBUF + 0x800, 0, len(two))], at=0x1040)
    time.sleep(0.3)
    r['partner'] = s.p[1].take()
    res['chaining: write, command-chained write'] = r
    r = s.op(0x611, [(0x01, WBUF, CD, 5), (0x01, WBUF + 5, 0, len(one) - 5)], at=0x1040)
    time.sleep(0.3)
    r['partner'] = s.p[1].take()
    res['chaining: write data-chained'] = r
    s.p[0].send(b'N' * 1024)
    time.sleep(0.3)
    r = s.op(0x610, [(0x02, BUF, CC | SLI, 2000), (0x03, 0, SLI, 1)])
    r['block'] = block(s.m.read(BUF, 1034))
    res['chaining: read, command-chained no-op'] = r


def cases_halt(s, res):
    out = {'sio': s.start_read(), 'hdv': sio(s.m.io(HDV, 0x610)), 'ints': s.ints(1.5),
           'tch': sio(s.m.io(TCH, 0x610)), 'hio': sio(s.m.io(HIO, 0x610)),
           'ints2': s.ints(1.5)}
    s.p[0].send(b'H' * 1024)
    out.update(s.ended(1034))
    out['next'] = s.read(send=b'I' * 1024)
    res['halt: HDV, TCH, HIO on an armed read, then data'] = out
    res['halt: HDV, HIO, TCH with nothing outstanding'] = {
        'hdv': sio(s.m.io(HDV, 0x610)), 'ints1': s.ints(1.5), 'hio': sio(s.m.io(HIO, 0x610)),
        'ints2': s.ints(1.5), 'tch': sio(s.m.io(TCH, 0x610)), 'hdv611': sio(s.m.io(HDV, 0x611)),
        'ints3': s.ints(1.5)}


def cases_fresh(backend, binary, workdir, res):
    """X'27' on a pair just started, each address (as on CTCI, X'27'
    after other commands is left to its own case)."""
    for dev in (0x610, 0x611):
        m, p0, p1, _ = start(backend, binary, '%s/x27-%X' % (workdir, dev))
        s = Suite(m, p0, p1)
        try:
            m.alter(BUF, bytes(64))
            res['commands: X\'27\' on %X of a pair just started' % dev] = s.op(
                dev, [(0x27, BUF, SLI, 64)])
        finally:
            close(m, p0, p1)


def cross(s, reader, other, ccws, rdata=False):
    """A Read waits on `reader` (count 1034, no SLI); then `ccws` on
    `other`, its Read's data there if `rdata`."""
    s.m.alter(BUF2, b'\xAA' * 16)
    out = {'sio': sio(s.m.io(SIO, reader, [(0x02, BUF2, 0, 1034)], at=0x1080)),
           'before': s.ints(1)}
    if rdata:
        s.p[other & 1].send(b'R' * 1024)
        time.sleep(0.3)
    s.m.alter(WBUF, frame([b'CROSS']) + bytes(16))
    s.m.alter(BUF, b'\xAA' * 16)
    out['other sio'] = sio(s.m.io(SIO, other, ccws, at=0x1040))
    out['ints'] = sorted(s.ints(3, 2), key=lambda i: i['dev'])
    out['other data'] = s.m.read(BUF, 16).hex()
    time.sleep(0.3)
    out['partner'] = s.p[other & 1].take()
    return out


def cases_cross(backend, binary, workdir, res):
    """A command on one address while a Read waits on the other: each on
    a machine of its own, as Hercules ends the waiting Read only the
    first time in a run."""
    write = [(0x01, WBUF, 0, 14)]
    for name, reader, other, ccws, rdata in (
            ('a write on 611 while 610 reads', 0x610, 0x611, write, False),
            ('a no-op on 610 while 611 reads', 0x611, 0x610, [(0x03, BUF, SLI, 16)], False),
            ('a read on 611 without its data while 610 reads', 0x610, 0x611,
             [(0x02, BUF, SLI, 1034)], False),
            ('a read on 610 with its data while 611 reads', 0x611, 0x610,
             [(0x02, BUF, SLI, 1034)], True)):
        m, p0, p1, _ = start(backend, binary, '%s/cross-%X-%X' % (workdir, other, reader))
        s = Suite(m, p0, p1)
        try:
            out = cross(s, reader, other, ccws, rdata)
            if name.startswith('a write'):
                # The second time in the run.
                out['again'] = cross(s, reader, other, ccws)
                s.p[reader & 1].send(b'E' * 1024)
                out['again']['after its data'] = s.ints(3)
            res['cross: ' + name] = out
        finally:
            close(m, p0, p1)
    m, p0, p1, _ = start(backend, binary, workdir + '/data-chained')
    s = Suite(m, p0, p1)
    try:
        s.p[0].send(b'S' * 1024 + b'T' * 1024)
        time.sleep(0.3)
        s.m.alter(BUF, bytes(32))
        s.m.alter(BUF2, bytes(32))
        r = s.op(0x610, [(0x02, BUF, CD, 10), (0x02, BUF2, SLI, 2000)])
        r['data'] = [s.m.read(BUF, 10).hex(), s.m.read(BUF2, 16).hex()]
        res['chaining: read data-chained to a read'] = r
    finally:
        close(m, p0, p1)


def cases_connection(backend, binary, workdir, res):
    # No partner at rport: the address listens on lport, and takes only
    # rhost:rport.
    m, p0, p1, b = start(backend, binary, workdir + '/listen', listen=False)
    s = Suite(m, p0, p1)
    try:
        time.sleep(1)
        out = {'write before a connection': s.write(frame([b'EARLY']))}
        stranger = socket.socket()
        stranger.settimeout(3)
        try:
            stranger.connect(('127.0.0.1', b + 1))
            out['a stranger is closed'] = stranger.recv(16) == b''
        except OSError as e:
            out['a stranger is closed'] = type(e).__name__
        stranger.close()
        out['partner from rport'] = [p0.connect_from(b + 1000, b), p1.connect_from(b + 1001, b + 1)]
        time.sleep(0.3)
        out['write'] = s.write(frame([b'HELLO WORLD']))
        out['read'] = s.read(send=b'P' * 1024)
        res['connection: no partner at rport, then the partner connects to lport'] = out
    finally:
        close(m, p0, p1)
    # The partner closes (FIN): the armed Read is not ended; Writes end
    # normally, their data lost.
    m, p0, p1, b = start(backend, binary, workdir + '/close')
    s = Suite(m, p0, p1)
    try:
        out = {'sio': s.start_read()}
        time.sleep(0.3)
        p0.close()
        p1.close()
        out['ints'] = s.ints(2)
        out['next sio'] = sio(s.m.io(SIO, 0x610, [(0x02, BUF, 0, 1034)]))
        out['next'] = s.ints(2)
        out['write'] = s.write(frame([b'GONE']))
        out['write again'] = s.write(frame([b'GONE AGAIN']))
        res['connection: the partner closes'] = out
    finally:
        close(m, p0, p1)
    # The partner resets (RST); then it connects again from rport.
    m, p0, p1, b = start(backend, binary, workdir + '/reset')
    s = Suite(m, p0, p1)
    try:
        out = {'sio': s.start_read()}
        time.sleep(0.3)
        p0.reset()
        p1.reset()
        out['ints'] = s.ints(2)
        out['tch'] = sio(s.m.io(TCH, 0x610))
        out['next sio'] = sio(s.m.io(SIO, 0x610, [(0x02, BUF, 0, 1034)]))
        out['next'] = s.ints(2)
        out['write'] = s.write(frame([b'LOST']))
        out['write again'] = s.write(frame([b'LOST AGAIN']))
        time.sleep(0.5)
        out['partner from rport again'] = p1.connect_from(b + 1001, b + 1)
        time.sleep(0.3)
        out['write after'] = s.write(frame([b'BACK']))
        res['connection: the partner resets, then connects again'] = out
    finally:
        close(m, p0, p1)


def run(backend, binary, workdir):
    """All cases on `backend`; the observations by case, and the version."""
    res = {}
    m, p0, p1, _ = start(backend, binary, workdir + '/main')
    s = Suite(m, p0, p1)
    try:
        version = m.version()
        for group in (cases_reads, cases_writes, cases_commands, cases_chaining, cases_halt):
            group(s, res)
    finally:
        close(m, p0, p1)
    cases_fresh(backend, binary, workdir, res)
    cases_cross(backend, binary, workdir, res)
    cases_connection(backend, binary, workdir, res)
    return res, version
