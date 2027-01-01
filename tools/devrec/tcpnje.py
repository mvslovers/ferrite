"""A 2703 BSC line whose other end is NJE over TCP: device 0602 against a
partner of this tool, run the same on either backend: Hercules' `TCPNJE`,
Ferrite's 2703 line with the far station `tcpnje`. The partner speaks the
wire as the recordings of Hercules have it: a control record of 33 bytes
(OPEN, ACK, NAK), then blocks of records. Each case runs on a fresh machine
and gives the machine's observations (condition codes, interruptions, what
the Reads stored) and what the partner received.

An interruption's time is given as when it came after its program began:
`at once` (within 1.2 s), `after a wait` (1.2 to 4.5 s: the far station's
own answer, about 3 s on Hercules, 2.5 s on Ferrite) or `later`; no
interruption within the case's wait is `none`. The partner's received
control records and blocks are compared whole, the addresses in them as
whether they are 127.0.0.1."""
import socket
import struct
import threading
import time

import bands
from core import SIO, HIO
import machine

CC, SLI, CD = 0x40, 0x20, 0x80
DEV = 0x602
BUF = 0x10000

INTERFACE = {'hercules': 'TCP', 'ferrite': 'TCP'}

FERRITE_IOCP = """         ID    MSG1='DEVREC TCPNJE'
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
         CNTLUNIT CUNUMBR=060,PATH=06,SHARED=N,UNIT=2703,              X
               UNITADD=((02,1))
         IODEVICE ADDRESS=602,UNIT=2703,CUNUMBR=060
"""

FERRITE_LINE = '\n[device."602"]\nterminal_control = "bsc"\nswitched = false\n'

SYN4 = b'\x32' * 4
SOH_ENQ, ACK0, ETB, NAK = b'\x01\x2d', b'\x10\x70', b'\x10\x26', b'\x3d'
SYN_NAK = b'\x32\x3d'

# A machine's lport is the base; the partner's rport is base + 1, the
# TN3270 port base + 2, and base + 5 is the port nobody listens at
# (bands.py).
_band = bands.Band('tcpnje', reach=5)


def ports():
    return _band.next()


def eb(s, n=8):
    return s.ljust(n).encode('cp037')


def nje(bcb, rcb, srcb, rest=b''):
    return bytes([0x10, 0x02, bcb, 0x8F, 0xCF, rcb, srcb]) + rest


IREC = nje(0x80, 0xF0, 0xC9, bytes([0x29]) + eb('PART') + bytes.fromhex(
    '0100000000000003f4404040404040404040404040404040400010000000'))
JREC = nje(0x80, 0xF0, 0xD1, bytes([0x29]) + eb('PART') + bytes.fromhex(
    '01ffffffff000003f4404040404040404040404040404040400010000000'))


def nmr(bcb, text):
    return nje(bcb, 0x9A, 0x80, eb(text) + b'\x00')


class Partner:
    """The far side: listens at `rport` (unless `listen` is false) and
    connects to the machine's `lport`; logs what it receives."""

    def __init__(self, rport, listen=True):
        self.log, self.c, self.lock = [], None, threading.Lock()
        self.conns = []
        self.s = None
        if listen:
            self.s = socket.socket()
            self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            self.s.bind(('127.0.0.1', rport))
            self.s.listen(4)
            threading.Thread(target=self._accept, daemon=True).start()

    def note(self, **kw):
        with self.lock:
            self.log.append(kw)

    def _accept(self):
        while True:
            try:
                c, _ = self.s.accept()
            except OSError:
                return
            self.c = c
            self.conns.append(c)
            threading.Thread(target=self._read, args=(c,), daemon=True).start()

    def connect(self, lport):
        c = socket.create_connection(('127.0.0.1', lport), timeout=5)
        c.settimeout(None)
        self.c = c
        self.conns.append(c)
        threading.Thread(target=self._read, args=(c,), daemon=True).start()
        return c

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
        while True:
            h = self._exact(c, 1)
            if h is None:
                self.note(what='closed')
                return
            if h[0] != 0:
                r = h + (self._exact(c, 32) or b'')
                local = bytes([127, 0, 0, 1])
                self.note(what='control', kind=r[0:8].decode('cp037').strip(),
                          rhost=r[8:16].decode('cp037').strip(), rip=r[16:20] == local,
                          ohost=r[20:28].decode('cp037').strip(), oip=r[28:32] == local,
                          reason=r[32] if len(r) > 32 else None)
                continue
            h = h + (self._exact(c, 7) or b'')
            if len(h) < 8:
                self.note(what='closed')
                return
            n = struct.unpack('>H', h[2:4])[0]
            body = self._exact(c, n - 8) if n > 8 else b''
            recs, i = [], 0
            while body and i + 4 <= len(body):
                m = struct.unpack('>H', body[i + 2:i + 4])[0]
                if m == 0:
                    break
                recs.append(body[i + 4:i + 4 + m].hex())
                i += 4 + m
            self.note(what='block', records=recs)

    def control(self, kind, rhost='PART', ohost='HERE', reason=0, c=None):
        (c or self.c).sendall(eb(kind) + eb(rhost) + bytes([127, 0, 0, 1]) + eb(ohost) +
                              bytes([127, 0, 0, 1]) + bytes([reason]))

    def block(self, *recs):
        body = b''.join(struct.pack('>HH', 0, len(r)) + r for r in recs) + bytes(4)
        self.c.sendall(struct.pack('>HHI', 0, 8 + len(body), 0) + body)

    def wait(self, what, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            with self.lock:
                if any(e['what'] == what for e in self.log):
                    return True
            time.sleep(0.02)
        return False

    def take(self, wait=0.3):
        time.sleep(wait)
        with self.lock:
            out, self.log = self.log, []
        return out

    def close(self):
        if self.s:
            try:
                self.s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        for c in self.conns:
            try:
                c.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            c.close()
        if self.s:
            self.s.close()


def when(delta):
    if delta < 1.2:
        return 'at once'
    if delta < 4.5:
        return 'after a wait'
    return 'later'


class Case:
    """A fresh machine with the line at 602 and its partner."""

    def __init__(self, backend, binary, workdir, partner_listens=True):
        base = ports()
        self.lport, self.rport = base, base + 1
        rport = self.rport if partner_listens else base + 5
        self.p = Partner(self.rport, partner_listens)
        try:
            if backend == 'hercules':
                self.m = machine.Hercules(binary, workdir, [
                    '0602 TCPNJE 2703 LNODE=HERE RNODE=PART LPORT=%d RPORT=%d RHOST=127.0.0.1'
                    % (self.lport, rport)], port=base + 2)
            else:
                self.m = machine.Ferrite(
                    binary, workdir, FERRITE_IOCP,
                    '[device."602"]\nbackend = "tcpnje"\nlnode = "HERE"\nrnode = "PART"\n'
                    'lport = %d\nrhost = "127.0.0.1"\nrport = %d\n' % (self.lport, rport),
                    FERRITE_LINE)
        except BaseException:
            # No partner left when the start fails.
            self.p.close()
            raise
        self.reads, self.begun = [], None

    def start(self, ccws):
        """Starts a channel program (code, data or a Read's count, flags):
        its condition code."""
        prog, at = [], BUF
        self.reads = []
        for code, d, fl in ccws:
            n = d if isinstance(d, int) else len(d)
            self.m.alter(at, b'\xEE' * n if isinstance(d, int) else d)
            prog.append((code, at, fl, n))
            if code & 3 == 2 or code & 0x0F == 4:
                self.reads.append((at, n))
            at += (n + 255) & ~255
        self.m.resume()
        self.begun = time.time()
        r = self.m.io(SIO, DEV, prog)
        return r.get('cc')

    def ints(self, wait=6):
        got = self.m.wait_int(wait)
        out = {'ints': [{'status': i['status'], 'residual': i['residual'],
                         'when': when(i['tod'] - self.begun)} for i in got]}
        if not got:
            out['ints'] = 'none'
        out['stored'] = []
        for a, n in self.reads:
            b = self.m.read(a, n + 16)[:n]
            out['stored'].append(b.rstrip(b'\xEE').hex())
        return out

    def io(self, ccws, wait=6):
        out = {'cc': self.start(ccws)}
        if out['cc'] == 0:
            out.update(self.ints(wait))
        return out

    def enable(self):
        return self.io([(0x2F, b'\x04', CC | SLI), (0x23, b'\x00', CC | SLI), (0x27, b'\x04', SLI)])

    def soh_enq(self):
        """SOH ENQ and a Read of 2 (begun, not waited for)."""
        return self.start([(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)])

    def connect(self, res):
        """The link opened by the machine: OPEN, ACK, SOH ENQ, ACK 0."""
        self.enable()
        out = {'cc': self.soh_enq()}
        self.p.wait('control')
        out['partner'] = self.p.take(0.1)
        self.p.control('ACK')
        self.p.wait('block')
        out['partner after ACK'] = self.p.take(0.1)
        self.p.block(ACK0)
        out.update(self.ints(4))
        res['connection: the machine opens the link'] = out

    def signon(self, res=None):
        """The machine's I, the partner's J, the machine's ACK 0 after it."""
        self.connect({})
        out = {'cc': self.start([(0x01, SYN4, CD | SLI), (0x01, IREC, CC | SLI),
                                 (0x01, ETB, CC | SLI), (0x02, 1012, SLI)])}
        self.p.wait('block')
        out['partner'] = self.p.take(0.1)
        self.p.block(JREC)
        out.update(self.ints(4))
        ack = {'cc': self.start([(0x01, SYN4 + ACK0, CC | SLI), (0x03, 1, CC | SLI),
                                 (0x02, 1012, SLI)])}
        ack.update(self.ints(6))
        ack['partner'] = self.p.take(0.1)
        if res is not None:
            res['signon: I, J, ACK 0 after J'] = {'I and J': out, 'ACK 0': ack}

    def idle(self, wait=6):
        out = self.io([(0x01, SYN4 + ACK0, CC | SLI), (0x03, 1, CC | SLI), (0x02, 1012, SLI)], wait)
        out['partner'] = self.p.take(0.1)
        return out

    def close(self):
        try:
            self.m.close()
        finally:
            self.p.close()


def case_connect(c, res):
    c.connect(res)


def case_refused(c, res):
    c.enable()
    res['connection: no one at the partner\'s port'] = c.io(
        [(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)], 4)


def case_signon_timeout(c, res):
    c.connect({})
    out = c.io([(0x01, SYN4, CD | SLI), (0x01, IREC, CC | SLI), (0x01, ETB, CC | SLI),
                (0x02, 1012, SLI)], 8)
    out['partner'] = c.p.take(0.1)
    res['signon: the partner does not answer I'] = out


def case_signon(c, res):
    c.signon(res)


def case_idle(c, res):
    c.signon()
    res['data: an idle link'] = [c.idle(), c.idle()]


def case_blocks_out(c, res):
    c.signon()
    out = {}
    for k, txt in enumerate(('FIRST', 'SECOND')):
        o = c.io([(0x01, SYN4, CD | SLI), (0x01, nmr(0x81 + k, txt), CC | SLI),
                  (0x01, ETB, CC | SLI), (0x02, 1012, SLI)])
        o['partner'] = c.p.take(0.1)
        out['block ' + txt] = o
    out['ACK 0'] = c.idle()
    res['data: the machine\'s blocks, then ACK 0'] = out


def case_blocks_in(c, res):
    c.signon()
    out = {'cc': c.start([(0x01, SYN4 + ACK0, CC | SLI), (0x03, 1, CC | SLI),
                          (0x02, 1012, SLI)])}
    time.sleep(0.3)
    c.p.block(nmr(0x81, 'ONE'), nmr(0x82, 'TWO'))
    out.update(c.ints(6))
    res['data: two records in a block, read 1'] = out
    res['data: two records in a block, read 2'] = c.idle()
    c.p.block(nmr(0x83, 'THREE'))
    time.sleep(1.5)
    res['data: a record that comes while no Read runs'] = c.idle()


def case_signoff_out(c, res):
    c.signon()
    o = c.io([(0x01, SYN4, CD | SLI), (0x01, nje(0x81, 0xF0, 0xC2, b'\x00'), CC | SLI),
              (0x01, ETB, CC | SLI), (0x02, 1012, SLI)])
    o['partner'] = c.p.take(0.2)
    res['data: the machine signs off'] = o


def case_signoff_in(c, res):
    c.signon()
    c.p.block(nje(0x81, 0xF0, 0xC2, b'\x00'))
    time.sleep(0.5)
    res['data: the partner signs off'] = c.idle()


def case_enq_nak(c, res):
    c.signon()
    out = {}
    for name, ch in (('ENQ', b'\x2d'), ('NAK', NAK)):
        o = c.io([(0x01, SYN4 + ch, CC | SLI), (0x02, 1012, SLI)])
        o['partner'] = c.p.take(0.1)
        out[name] = o
    res['data: the machine writes ENQ, then NAK'] = out


def case_partner_closes(c, res):
    c.signon()
    out = {'cc': c.start([(0x01, SYN4 + ACK0, CC | SLI), (0x03, 1, CC | SLI),
                          (0x02, 1012, SLI)])}
    time.sleep(0.3)
    c.p.close()
    out.update(c.ints(4))
    res['loss: the partner closes while the machine reads'] = {
        'read': out, 'next read': c.idle(4)}


def case_passive(c, res):
    # The machine's connect is refused (no one at the partner's port):
    # then the partner opens the link.
    c.enable()
    out = {'first SOH ENQ': c.io([(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)], 4)}
    s = c.p.connect(c.lport)
    c.p.control('OPEN', c=s)
    c.p.wait('control')
    out['partner'] = c.p.take(0.1)
    c.p.block(SOH_ENQ)
    time.sleep(0.5)
    out['SOH ENQ'] = c.io([(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)], 4)
    o = c.io([(0x01, ACK0, CC | SLI), (0x02, 1012, SLI)], 0.5)
    c.p.wait('block')
    o['partner'] = c.p.take(0.1)
    out['ACK 0'] = o
    res['connection: the partner opens the link'] = out


def case_syn_nak(c, res):
    # The partner opens the link as VM's RSCS does: after the ACK it sends
    # SYN NAK and waits for the machine's SOH ENQ. The guest's first SOH
    # ENQ gets the SYN NAK and does not cross; its next ones cross.
    c.enable()
    read = [(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)]
    out = {'first SOH ENQ': c.io(read, 4)}
    s = c.p.connect(c.lport)
    c.p.control('OPEN', c=s)
    c.p.wait('control')
    out['partner'] = c.p.take(0.1)
    c.p.block(SYN_NAK)
    time.sleep(0.5)
    for k in (1, 2):
        o = c.io(read, 5)
        o['partner'] = c.p.take(0.2)
        out['SOH ENQ %d after SYN NAK' % k] = o
    c.p.block(ACK0)
    time.sleep(0.3)
    o = c.io(read, 4)
    o['partner'] = c.p.take(0.2)
    out['SOH ENQ after the partner ACK 0'] = o
    res['connection: the partner opens with SYN NAK'] = out


def case_silent(c, res):
    # The partner opens the link and sends nothing: the guest's SOH ENQ
    # does not cross.
    c.enable()
    read = [(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)]
    out = {'first SOH ENQ': c.io(read, 4)}
    s = c.p.connect(c.lport)
    c.p.control('OPEN', c=s)
    c.p.wait('control')
    out['partner'] = c.p.take(0.1)
    for k in (1, 2):
        o = c.io(read, 5)
        o['partner'] = c.p.take(0.2)
        out['SOH ENQ %d' % k] = o
    res['connection: the partner opens and says nothing'] = out


def case_no_program(c, res):
    # No program drives the line: the partner
    # opens the link before the machine's first SOH ENQ, and again some
    # seconds after its last turn.
    def opens():
        try:
            s = c.p.connect(c.lport)
        except OSError:
            return 'refused'
        c.p.control('OPEN', c=s)
        c.p.wait('control', 3)
        got = c.p.take(0.1)
        try:
            s.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        s.close()
        c.p.take(0.3)
        return got or 'no answer'
    c.enable()
    out = {'before the first SOH ENQ': opens()}
    out['first SOH ENQ'] = c.io([(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)], 4)
    time.sleep(8)
    out['8 s after the last turn'] = opens()
    res['connection: the partner opens while no program drives the line'] = out


def case_start_over(c, res):
    # The program stopped and started: the machine signs off without a
    # Read for the answer to it, then starts over with Disable, Enable and
    # SOH ENQ. Its Read gets the answer to that SOH ENQ and nothing older.
    c.signon()
    out = {'signoff': c.io([(0x01, SYN4, CD | SLI), (0x01, nje(0x81, 0xF0, 0xC2, b'\x00'), CC | SLI),
                            (0x01, ETB, SLI)])}
    out['partner'] = c.p.take(0.5)
    c.enable()
    out['partner after Enable'] = c.p.take(0.5)
    o = {'cc': c.start([(0x01, SOH_ENQ, CC | SLI), (0x02, 1012, SLI)])}
    c.p.wait('control')
    o['partner at once'] = c.p.take(0.2)
    c.p.control('ACK')
    c.p.wait('block')
    o['partner after ACK'] = c.p.take(0.2)
    c.p.block(ACK0)
    o.update(c.ints(4))
    out['SOH ENQ'] = o
    res['restart: the machine starts over after a signoff it read no answer to'] = out


def case_wrong_nodes(c, res):
    c.enable()
    c.io([(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)], 4)
    out = {}
    for name, rhost, ohost in (('RHOST', 'OTHER', 'HERE'), ('OHOST', 'PART', 'OTHER')):
        s = c.p.connect(c.lport)
        c.p.control('OPEN', rhost=rhost, ohost=ohost, c=s)
        out['wrong ' + name] = c.p.take(1)
    res['connection: an OPEN for other nodes'] = out


def case_commands(c, res):
    out = {'Sense on a fresh line': c.io([(0x04, 1, SLI)], 3),
           'Write without Enable': c.io([(0x01, SOH_ENQ, SLI)], 3)}
    out['Sense after it'] = c.io([(0x04, 1, SLI)], 3)
    res['commands: Sense, a Write without Enable'] = out


def case_halt(c, res):
    c.signon()
    out = {'cc': c.start([(0x01, SYN4 + ACK0, CC | SLI), (0x03, 1, CC | SLI),
                          (0x02, 1012, SLI)])}
    time.sleep(0.5)
    r = c.m.io(HIO, DEV)
    out['HIO cc'] = r.get('cc')
    out.update(c.ints(3))
    res['commands: HALT I/O on a waiting Read'] = out


def case_disable(c, res):
    c.signon()
    out = c.io([(0x2F, b'\x04', SLI)], 3)
    out['partner'] = c.p.take(1.5)
    res['connection: Disable on a signed-on link'] = out


def case_busy(c, res):
    c.signon()
    s = c.p.connect(c.lport)
    c.p.control('OPEN', c=s)
    res['connection: an OPEN while the link is up'] = {'partner': c.p.take(1.5)}


def case_null_blocks(c, res):
    """RSCS's pattern on a signed-on link: between its
    blocks, null blocks (BCB, FCS, RCB X'00' alone), each answered at once;
    the BCB counts up through both."""
    c.signon()
    out = {}
    for kind, bcb in (('data', 0x81), ('null', 0x82), ('data', 0x83), ('null', 0x84),
                      ('null', 0x85), ('data', 0x86), ('data', 0x87), ('null', 0x88)):
        rec = (bytes([0x10, 0x02, bcb, 0x8F, 0xCF, 0x00]) if kind == 'null'
               else nmr(bcb, 'D%02X' % bcb))
        o = c.io([(0x01, SYN4, CD | SLI), (0x01, rec, CC | SLI), (0x01, ETB, CC | SLI),
                  (0x02, 1012, SLI)])
        o['partner'] = c.p.take(0.3)
        out['%s %02X' % (kind, bcb)] = o
    res["data: RSCS's null blocks between the machine's blocks"] = out


def _close_while_reading(c):
    """The partner closes the signed-on link while the machine's DLE ACK 0
    waits for its answer. What that Read got."""
    out = {'cc': c.start([(0x01, SYN4 + ACK0, CC | SLI), (0x03, 1, CC | SLI),
                          (0x02, 1012, SLI)])}
    time.sleep(0.3)
    c.p.close()
    out.update(c.ints(4))
    return out


def _closes(c):
    """The partner closes the signed-on link while the machine reads; a
    new partner listens at the same port afterwards. What the Reads got."""
    res = {'read at the close': _close_while_reading(c), 'next read': c.idle(4)}
    time.sleep(0.5)
    c.p = Partner(c.rport)
    return res


def _opens(c):
    """The partner opens the link: the answer to its OPEN, or refused."""
    try:
        s = c.p.connect(c.lport)
    except OSError:
        return 'refused'
    c.p.control('OPEN', c=s)
    c.p.wait('control', 3)
    return c.p.take(0.1) or 'no answer'


def case_loss_reopen(c, res):
    """After the partner closed: the machine reads on,
    then is silent; 8 s later the partner opens again and sends SOH ENQ."""
    c.signon()
    out = _closes(c)
    out['a read after'] = c.idle(4)
    time.sleep(8)
    out['the partner opens 8 s after the last turn'] = _opens(c)
    c.p.block(SOH_ENQ)
    out['read after the partner\'s SOH ENQ'] = c.idle(4)
    res['loss: the partner closes, then opens again'] = out


def case_loss_signoff(c, res):
    """After the partner closed, the machine signs off itself; 8 s later
    the partner opens again: the end of listening."""
    c.signon()
    out = _closes(c)
    out['the machine signs off'] = c.io([(0x01, SYN4, CD | SLI),
                                         (0x01, nje(0x81, 0xF0, 0xC2, b'\x00'), CC | SLI),
                                         (0x01, ETB, CC | SLI), (0x02, 1012, SLI)])
    time.sleep(8)
    out['the partner opens 8 s after the signoff'] = _opens(c)
    res['loss: the partner closes, the machine signs off'] = out


def _block(c, rec):
    """A block of the machine and a Read; what the partner got."""
    o = c.io([(0x01, SYN4, CD | SLI), (0x01, rec, CC | SLI), (0x01, ETB, CC | SLI),
              (0x02, 1012, SLI)])
    o['partner'] = c.p.take(0.3)
    return o


def _null(bcb):
    return bytes([0x10, 0x02, bcb, 0x8F, 0xCF, 0x00])


def case_null_before_signon(c, res):
    """A null block before the signon (RSCS's null block of the old session
    on a link the partner opened anew): it does not cross, and the block
    after it has its count reset."""
    c.connect({})
    c.p.take(0.1)
    res['signon: a null block before I'] = {'null 80': _block(c, _null(0x80)),
                                             'I': _block(c, IREC)}


def case_loss_idle(c, res):
    """The partner closes while no turn of the machine runs:
    the machine's turns 3 s later, then the partner opens again."""
    c.signon()
    c.p.take(0.1)
    out = {'null 81': _block(c, _null(0x81))}
    c.p.close()
    time.sleep(3)
    c.p = Partner(c.rport)
    out['null 82, 3 s after the close'] = _block(c, _null(0x82))
    out['null 83'] = _block(c, _null(0x83))
    out['the partner opens'] = _opens(c)
    res['loss: the partner closes while no turn runs'] = out


def case_loss_records(c, res):
    """The partner sends three records and closes before the machine reads
    the first: the machine's turns after it, a block of its own among them."""
    c.signon()
    c.p.take(0.1)
    for k in range(3):
        c.p.block(nmr(0x81 + k, 'REC%d' % k))
    time.sleep(0.3)
    c.p.close()
    time.sleep(0.5)
    c.p = Partner(c.rport)
    out = {'first read': c.idle(4),
           'block 81': _block(c, nmr(0x81, 'OUT'))}
    for name in ('third read', 'next read', 'a read after'):
        out[name] = c.idle(4)
    res['loss: the partner closes while its records wait'] = out


def case_loss_open_early(c, res):
    """The partner closes while no turn of the machine runs and opens again
    3 s later, before the machine's next turn."""
    c.signon()
    c.p.take(0.1)
    out = {'null 81': _block(c, _null(0x81))}
    c.p.close()
    time.sleep(3)
    c.p = Partner(c.rport)
    out['the partner opens'] = _opens(c)
    out['null 82'] = _block(c, _null(0x82))
    out['null 83'] = _block(c, _null(0x83))
    res['loss: the partner opens again before the next turn'] = out


def _syn_nak_after_loss(c, out, signoff):
    """The partner closes while the machine reads; with `signoff` the
    machine reads once more; 0.5 s later the partner opens again and sends
    SYN NAK, as RSCS does; three null blocks of the machine, then
    its SOH ENQ. What each Read got and what crossed."""
    c.signon()
    c.p.take(0.1)
    out['read at the close'] = _close_while_reading(c)
    if signoff:
        out['next read'] = c.idle(4)
    time.sleep(0.5)
    c.p = Partner(c.rport)
    out['the partner opens'] = _opens(c)
    c.p.block(SYN_NAK)
    for bcb in (0x82, 0x83, 0x84):
        out['null %02X' % bcb] = _block(c, _null(bcb))
    o = c.io([(0x01, SOH_ENQ, CC | SLI), (0x02, 2, SLI)], 5)
    o['partner'] = c.p.take(0.5)
    out['SOH ENQ'] = o


def case_loss_syn_nak(c, res):
    """After the loss's DLE NAK the partner opens again with SYN NAK: the
    machine's next Read gets the made-up signoff the loss owes, the one
    after it the SYN NAK."""
    out = {}
    res['loss: the partner opens again with SYN NAK'] = out
    _syn_nak_after_loss(c, out, False)


def case_loss_signoff_syn_nak(c, res):
    """As case_loss_syn_nak, but the machine has read a made-up signoff
    before the partner opens again: its next Read gets the SYN NAK."""
    out = {}
    res['loss: the machine reads the signoff, the partner opens again with SYN NAK'] = out
    _syn_nak_after_loss(c, out, True)


CASES = [case_connect, case_refused, case_signon_timeout, case_signon, case_idle, case_blocks_out,
         case_blocks_in, case_signoff_out, case_signoff_in, case_enq_nak, case_partner_closes,
         case_passive, case_syn_nak, case_silent, case_no_program, case_start_over, case_wrong_nodes,
         case_commands, case_halt, case_disable, case_busy, case_null_blocks,
         case_loss_reopen, case_loss_signoff, case_null_before_signon, case_loss_idle,
         case_loss_records, case_loss_open_early, case_loss_syn_nak, case_loss_signoff_syn_nak]

# The cases whose partner does not listen: the machine's connect is refused.
REFUSED = {case_refused, case_passive, case_syn_nak, case_silent, case_no_program, case_wrong_nodes}


def run(backend, binary, workdir):
    """All cases on `backend`; the observations by case, and the version."""
    res, version = {}, None
    for f in CASES:
        c = Case(backend, binary, '%s/%s' % (workdir, f.__name__[5:]),
                 partner_listens=f not in REFUSED)
        try:
            version = version or c.m.version()
            f(c, res)
        finally:
            c.close()
    return res, version
