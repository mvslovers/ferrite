"""The CTCI pair 0500/0501, run the same on either backend. Each case gives
observations that compare as they are; keys that begin with `_` are kept
for reading only (raw bytes, times).

Inbound datagrams come from the host's peer to the guest's port 9999,
outbound ones go from the guest's port 9999 to the host's port 9998. The
IP header fields that tun0 and the NAT fill in differently (identification,
flags, TTL, checksums, the host's source port) are not compared."""
import socket
import struct
import time

from core import SIO, HIO, HDV, TCH
import machine
import peer as peers

GUEST, HOST = '192.168.200.1', '192.168.200.2'
GUEST_PORT, HOST_PORT, FORWARD = 9999, 9998, 19999
CC, SLI, CD = 0x40, 0x20, 0x80
BUF, WBUF = 0x10000, 0x30000

# The IOCP wants a card reader (or a tape): 00C, without a backend; and
# consecutive channels, so 1 to 4 without devices.
FERRITE_IOCP = """         ID    MSG1='DEVREC CTCI'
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
               UNITADD=((00,2))
         IODEVICE ADDRESS=(500,2),UNIT=3088,CUNUMBR=050
"""


def ferrite_emio(mtu=None):
    return ('[device."500"]\nbackend = "ctci"\nnetwork = "lan"\n'
            '[device."501"]\nbackend = "ctci"\nnetwork = "lan"\n'
            '[network.lan]\nguest = "%s"\nhost = "%s"\nforward = ["udp:%d:%d"]\n%s'
            % (GUEST, HOST, FORWARD, GUEST_PORT, 'mtu = %d\n' % mtu if mtu else ''))


def start(backend, binary, workdir, mtu=None):
    """The machine and the host's peer, each closed again when the
    other cannot be had, so that a failed start leaves no process and no
    bound port behind. On Ferrite the peer is bound first; on Hercules
    it binds the host's address of tun0, which Hercules makes."""
    if backend == 'hercules':
        opt = '-t %d ' % mtu if mtu else ''
        m = machine.Hercules(binary, workdir, ['0500.2 CTCI %s%s %s' % (opt, GUEST, HOST)])
        try:
            p = peers.Peer((HOST, HOST_PORT), (GUEST, GUEST_PORT))
        except BaseException:
            m.close()
            raise
    else:
        p = peers.Peer(('127.0.0.1', HOST_PORT), ('127.0.0.1', FORWARD))
        try:
            m = machine.Ferrite(binary, workdir, FERRITE_IOCP, ferrite_emio(mtu))
        except BaseException:
            p.close()
            raise
    try:
        time.sleep(0.5)
        m.interrupts()
    except BaseException:
        close(m, p)
        raise
    return m, p


def close(m, p):
    """The machine and its peer closed."""
    try:
        m.close()
    finally:
        p.close()


def ip_header(src, dst, proto, payload_len, ident=1):
    h = struct.pack('!BBHHHBBH4s4s', 0x45, 0, 20 + payload_len, ident, 0, 64, proto, 0,
                    socket.inet_aton(src), socket.inet_aton(dst))
    s = sum(struct.unpack('!10H', h))
    s = (s >> 16) + (s & 0xFFFF)
    s += s >> 16
    return h[:10] + struct.pack('!H', ~s & 0xFFFF) + h[12:]


def udp_packet(data, ident=1, src=GUEST, dst=HOST):
    u = struct.pack('!HHHH', GUEST_PORT, HOST_PORT, 8 + len(data), 0) + data
    return ip_header(src, dst, 17, len(u), ident) + u


def frame(packets, end=True):
    """A block as a guest's TCP/IP builds it: hwOffset, the segments [length incl.
    the 6-byte header][X'0800'][X'0000'][IP packet], X'0000' at the end."""
    segs = b''.join((len(p) + 6).to_bytes(2, 'big') + b'\x08\x00\0\0' + p for p in packets)
    blk = (2 + len(segs)).to_bytes(2, 'big') + segs
    return blk + (b'\0\0' if end else b'')


def block(b):
    """A block read from the guest's side, by its structure: hwOffset, and
    per segment its length, type, reserved halfword and the IP packet's
    fields that both host sides give the same."""
    end = int.from_bytes(b[0:2], 'big')
    segs, pos = [], 2
    while pos < min(end, len(b)) and pos + 2 <= len(b):
        n = int.from_bytes(b[pos:pos + 2], 'big')
        s = {'len': n, 'type': b[pos + 2:pos + 4].hex(), 'rsv': b[pos + 4:pos + 6].hex()}
        ip = b[pos + 6:pos + n]
        if len(ip) >= 28 and ip[0] >> 4 == 4 and ip[9] == 17:
            s['ip'] = {'len': int.from_bytes(ip[2:4], 'big'), 'src': socket.inet_ntoa(ip[12:16]),
                       'dst': socket.inet_ntoa(ip[16:20]),
                       'dport': int.from_bytes(ip[22:24], 'big'),
                       'udplen': int.from_bytes(ip[24:26], 'big'), 'data': ip[28:].hex()}
        segs.append(s)
        if n < 6:
            break
        pos += n
    return {'hwOffset': end, 'segs': segs, 'after': b[end:end + 2].hex()}


def summary(blk):
    """A block's segment count and lengths only, for the long cases."""
    lens = [s['len'] for s in blk['segs']]
    return {'hwOffset': blk['hwOffset'], 'nsegs': len(lens), 'lens': sorted(set(lens))}


def interruption(i):
    return {'dev': i['dev'], 'status': i['status'], 'residual': i['residual'], 'ccw': i['ccw']}


def sio(r):
    return {k: v for k, v in r.items() if k != 't'}


class Suite:
    def __init__(self, m, p):
        self.m, self.p = m, p

    def ints(self, wait=3, count=1):
        return [interruption(i) for i in self.m.wait_int(wait, count)]

    def read(self, count=0x5000, flags=SLI, wait=3, dev=0x500, short=False):
        r = self.m.io(SIO, dev, [(0x02, BUF, flags, count)])
        out = {'sio': sio(r)}
        if r['cc'] == 0:
            out['ints'] = self.ints(wait)
            if out['ints'] and out['ints'][0]['dev'] == '%04X' % dev:
                n = count - out['ints'][0]['residual']
                out['n'] = n
                if n > 0:
                    b = self.m.read(BUF, n)
                    out['block'] = summary(block(b)) if short else block(b)
                    out['_data'] = b[:64].hex()
        return out

    def halt_if_armed(self, out, dev=0x500):
        if out.get('ints') == []:
            out['armed'] = True
            out['hdv'] = sio(self.m.io(HDV, dev))
            out['halt'] = self.ints(2)
        return out

    def drain(self, count=0x5000):
        got = []
        while len(got) < 50:
            r = self.read(count, wait=2, short=True)
            got.append({'n': r.get('n'), 'block': r.get('block')})
            if not r.get('ints'):
                self.m.io(HDV, 0x500)
                self.ints(2)
                break
        return got

    def host(self):
        return [d.hex() for d in self.p.received()]

    def write(self, blk, flags=0, count=None, dev=0x501, code=0x01, wait=0.5):
        self.m.alter(WBUF, blk + bytes(16))
        r = self.m.io(SIO, dev, [(code, WBUF, flags, len(blk) if count is None else count)],
                      at=0x1040)
        out = {'sio': sio(r), 'ints': self.ints(3) if r['cc'] == 0 else []}
        time.sleep(wait)
        out['host'] = self.host()
        return out

    def op(self, dev, ccws, wait=1.5, at=0x1000):
        r = self.m.io(SIO, dev, ccws, at=at)
        out = {'sio': sio(r)}
        if r['cc'] == 0:
            out['ints'] = self.ints(wait)
            self.halt_if_armed(out, dev)
        return out

    def sense(self, dev, count=8, flags=SLI):
        self.m.alter(0x1100, bytes(32))
        r = self.m.io(SIO, dev, [(0x04, 0x1100, flags, count)], at=0x1080)
        return {'sio': sio(r), 'ints': self.ints(2), 'data': self.m.read(0x1100, 8).hex()}


def cases_reads(s, res):
    p = s.p
    res['read: nothing queued, the read waits'] = s.halt_if_armed(s.read(wait=3))
    r = s.m.io(SIO, 0x500, [(0x02, BUF, SLI, 0x5000)])
    time.sleep(0.3)
    p.send(b'HELLO')
    out = {'sio': sio(r), 'ints': s.ints(3)}
    if out['ints']:
        out['block'] = block(s.m.read(BUF, 0x5000 - out['ints'][0]['residual']))
    res['read: a datagram to an armed read'] = out
    for i in range(3):
        p.send(f'PKT{i}'.encode() * (10 * (i + 1)))
    time.sleep(0.5)
    res['read: three queued, one read'] = s.read()
    p.send(bytes(range(100)))
    time.sleep(0.5)
    res['read: short count 20 with SLI, then a read'] = [
        s.read(count=20), s.halt_if_armed(s.read(wait=2))]
    p.send(bytes(range(100)))
    time.sleep(0.5)
    res['read: short count 20 without SLI, then a read'] = [
        s.read(count=20, flags=0), s.halt_if_armed(s.read(wait=2))]
    for i in range(3):
        p.send(bytes([0x41 + i]) * 60)
    time.sleep(0.5)
    res['read: count 100 with SLI, 3 queued, then a read'] = [
        s.read(100), s.halt_if_armed(s.read(wait=2))]
    p.send(bytes(range(100)))
    time.sleep(0.5)
    r = s.read(20, flags=0)
    r['sense'] = s.sense(0x500)
    res['read: count 20 without SLI, then sense'] = r
    p.send(bytes(range(100)))
    time.sleep(0.5)
    res['read: count the block (136) without SLI'] = s.read(136, flags=0)
    p.send(b'X' * 10)
    time.sleep(0.5)
    res['read: count 1 with SLI'] = s.read(1)


def cases_queue(s, res):
    p = s.p
    for count in (0x5000, 0xFFFF):
        for i in range(300):
            p.send(bytes([i % 256]) * 200)
            # Not all at once: 300 datagrams are about what a socket of
            # the host holds, so a receiver that is a few milliseconds
            # late loses some (1000 at once are their own case).
            time.sleep(0.001)
        time.sleep(1)
        got = s.drain(count)
        res['queue: 300 queued, reads of %X' % count] = {
            'blocks': got, 'total': sum((g['block'] or {}).get('nsegs', 0) for g in got)}
    for last in (357, 358, 359, 360):
        for i in range(20):
            p.send(b'L' * (1006 - 34))
        p.send(b'M' * (last - 34))
        p.send(b'END')
        time.sleep(0.5)
        res['queue: the block limit, 20 x 1006 + %d' % last] = s.drain(0xFFFF)
    for i in range(1000):
        p.send(bytes([i % 256]) * 100)
    time.sleep(1)
    got = s.drain(0xFFFF)
    res['queue: 1000 sent at once'] = {
        'total': sum((g['block'] or {}).get('nsegs', 0) for g in got), '_blocks': got}


def cases_writes(s, res):
    pk = udp_packet(b'PING FROM GUEST')
    res['write: one datagram'] = s.write(frame([pk]))
    res['write: two datagrams in one block'] = s.write(
        frame([udp_packet(b'ONE', 2), udp_packet(b'TWO', 3)]))
    blk = frame([udp_packet(b'LONG', 4)])
    res['write: count 16 longer than the block'] = s.write(blk, count=len(blk) + 16)
    res['write: no X\'0000\' after the block'] = s.write(frame([udp_packet(b'NOEND', 5)], end=False))
    p = udp_packet(b'W' * 20, 7)
    blk = frame([p])
    res['write: count 2, hwOffset only'] = s.write(b'\x00\x02')
    res['write: hwOffset 0 and a trailer'] = s.write(b'\x00\x00\x00\x00')
    res['write: count 10 short'] = s.write(blk, count=len(blk) - 10)
    res['write: count 10 short with SLI'] = s.write(blk, flags=SLI, count=len(blk) - 10)
    bad = bytearray(blk)
    bad[2:4] = (len(p) + 6 + 40).to_bytes(2, 'big')
    res['write: a segment longer than the block'] = s.write(bytes(bad))
    bad = bytearray(blk)
    bad[4:6] = b'\x86\xdd'
    res['write: type X\'86DD\' with IPv4'] = s.write(bytes(bad))
    bad = bytearray(blk)
    bad[2:4] = b'\x00\x04'
    res['write: a segment length 4'] = s.write(bytes(bad))
    bad = bytearray(blk)
    bad[0:2] = (len(blk) + 100).to_bytes(2, 'big')
    res['write: hwOffset past the count'] = s.write(bytes(bad))
    res['write: a datagram over the MTU (1628)'] = s.write(frame([udp_packet(b'B' * 1600, 8)]))
    bad = bytearray(blk)
    bad[6] = 0x60
    res['write: not IPv4'] = s.write(bytes(bad))
    res['write: hwOffset 0, count 2'] = s.write(b'\x00\x00')
    res['write: count 1 with SLI'] = s.write(b'\x00', flags=SLI)
    r = s.write(blk, count=len(blk) - 10)
    r['sense'] = s.sense(0x501)
    res['write: unit check, then sense'] = r
    for count, flags in ((1, 0), (32, SLI), (32, 0)):
        s.write(blk, count=len(blk) - 10)
        res['write: sense count %d %s after a unit check' % (count, 'SLI' if flags else 'no SLI')] = \
            s.sense(0x501, count, flags)
    s.host()


def cases_commands(s, res):
    blk = frame([udp_packet(b'CMDTEST', 7)])
    res['commands: write on 500'] = s.write(blk, dev=0x500)
    table = {}
    for code in (0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E,
                 0x0F, 0x13, 0x14, 0x17, 0x1B, 0x23, 0x24, 0x2B, 0x34, 0x43, 0x44, 0x64, 0x83,
                 0xC3, 0xE4, 0xFF):
        for dev in (0x500, 0x501):
            s.m.alter(BUF, blk)
            r = s.op(dev, [(code, BUF, SLI, 64)])
            if code == 0xE4 and r.get('ints'):
                r['data'] = s.m.read(BUF, 8).hex()
            # What a write sent is on its way to the host when the
            # interruption is seen: without the wait it is counted for
            # the next code on a slow host.
            time.sleep(0.2)
            r['host'] = s.host()
            table['%02X on %X' % (code, dev)] = r
    res['commands: by code, count 64 with SLI'] = table


def cases_chaining(s, res):
    p = s.p
    p.send(b'CHAIN1')
    time.sleep(0.3)
    res['chaining: read, command-chained no-op'] = s.op(
        0x500, [(0x02, BUF, SLI | CC, 0x5000), (0x03, 0, SLI, 1)])
    p.send(b'CHAIN2')
    p.send(b'CHAIN3')
    time.sleep(0.3)
    res['chaining: read, command-chained read, 2 queued'] = s.op(
        0x500, [(0x02, BUF, SLI | CC, 0x5000), (0x02, BUF + 0x8000, SLI, 0x5000)])
    p.send(b'CHAIN4')
    time.sleep(0.3)
    res['chaining: read, command-chained read, 1 queued'] = s.op(
        0x500, [(0x02, BUF, SLI | CC, 0x5000), (0x02, BUF + 0x8000, SLI, 0x5000)])
    p.send(b'CHAIN5PAYLOADXYZ')
    time.sleep(0.3)
    s.m.alter(BUF, bytes(64))
    s.m.alter(BUF + 0x8000, bytes(64))
    r = s.op(0x500, [(0x02, BUF, CD, 10), (0x02, BUF + 0x8000, SLI, 0x5000)])
    r['data'] = [s.m.read(BUF, 10).hex(), s.m.read(BUF + 0x8000, 40).hex()]
    res['chaining: read data-chained to a read'] = r
    blk = frame([udp_packet(b'FIRST', 8)])
    blk2 = frame([udp_packet(b'SECOND', 9)])
    s.m.alter(WBUF, blk)
    s.m.alter(WBUF + 0x800, blk2)
    r = s.m.io(SIO, 0x501, [(0x01, WBUF, CC, len(blk)), (0x01, WBUF + 0x800, 0, len(blk2))],
               at=0x1040)
    out = {'sio': sio(r), 'ints': s.ints(3)}
    time.sleep(0.3)
    out['host'] = s.host()
    res['chaining: write, command-chained write'] = out
    s.m.alter(WBUF, blk)
    r = s.m.io(SIO, 0x501, [(0x01, WBUF, CD, 10), (0x01, WBUF + 10, 0, len(blk) - 10)], at=0x1040)
    out = {'sio': sio(r), 'ints': s.ints(3)}
    time.sleep(0.3)
    out['host'] = s.host()
    res['chaining: write data-chained'] = out


def cases_halt(s, res):
    p = s.p
    r = s.m.io(SIO, 0x500, [(0x02, BUF, SLI, 0x5000)])
    time.sleep(1)
    out = {'sio': sio(r), 'hdv': sio(s.m.io(HDV, 0x500)), 'ints': s.ints(3),
           'tch': sio(s.m.io(TCH, 0x500))}
    p.send(b'AFTER HDV')
    time.sleep(0.5)
    out['next'] = s.read()
    res['halt: HDV on an armed read'] = out
    r = s.m.io(SIO, 0x500, [(0x02, BUF, 0, 20)])
    time.sleep(1)
    out = {'sio': sio(r), 'hdv': sio(s.m.io(HDV, 0x500)), 'ints': s.ints(3)}
    res['halt: HDV on an armed read of 20 without SLI'] = out
    r = s.m.io(SIO, 0x500, [(0x02, BUF, SLI, 0x5000)])
    time.sleep(1)
    out = {'sio': sio(r), 'hio': sio(s.m.io(HIO, 0x500)), 'ints': s.ints(3)}
    p.send(b'AFTER HIO')
    time.sleep(0.5)
    out['next'] = s.read()
    res['halt: HIO on an armed read'] = out
    res['halt: HDV, HIO, TCH with nothing outstanding'] = {
        'hdv': sio(s.m.io(HDV, 0x500)), 'ints1': s.ints(2), 'hio': sio(s.m.io(HIO, 0x500)),
        'ints2': s.ints(2), 'tch': sio(s.m.io(TCH, 0x500)), 'hdv501': sio(s.m.io(HDV, 0x501)),
        'ints3': s.ints(2)}
    r = s.m.io(SIO, 0x500, [(0x02, BUF, SLI, 0x5000)])
    time.sleep(0.5)
    w = s.write(frame([udp_packet(b'WHILE ARMED', 6)]))
    out = {'read sio': sio(r), 'write': w, 'tch500': sio(s.m.io(TCH, 0x500))}
    p.send(b'DONE')
    out['ints'] = s.ints(3)
    res['halt: a write on 501 while a read on 500 is armed'] = out
    out = []
    for first, second in ((0x500, 0x501), (0x501, 0x500)):
        a = s.m.io(SIO, first, [(0x02, BUF, SLI, 0x5000)])
        b = s.m.io(SIO, second, [(0x02, BUF + 0x8000, SLI, 0x5000)], at=0x1040)
        time.sleep(0.5)
        p.send(b'WHO1')
        i1 = s.ints(2)
        p.send(b'WHO2')
        i2 = s.ints(2)
        out.append({'armed': ['%X' % first, '%X' % second], 'sio': [sio(a), sio(b)],
                    'first datagram': i1, 'second datagram': i2})
        s.m.io(HDV, 0x500)
        s.m.io(HDV, 0x501)
        s.ints(1, 2)
    res['halt: reads armed on both addresses'] = out
    # The race of a datagram and HDV, which the host's timing decides:
    # either the datagram ends the read first (an ending with the block's
    # residual count, as an interruption or in the CSW that HDV stores)
    # or HDV halts the read first (an ending with the whole count as the
    # residual) and the datagram goes to the next read. Both are right,
    # and which one comes is not the device's: under load the halt can
    # win where it never does on an idle host. What is compared is only
    # that no datagram is lost; each round's outcome is kept, not
    # compared.
    races = []
    for k in range(4):
        s.m.io(SIO, 0x500, [(0x02, BUF, SLI, 0x5000)])
        time.sleep(0.3)
        p.send(b'RACE%d' % k)
        d = s.m.io(HDV, 0x500)
        ints = s.ints(1.5)
        stored = d['cc'] == 1 and d['csw'][8:10] == '0c' and int(d['csw'][12:16], 16) < 0x5000
        if ints and ints[0]['status'] == '0c00' and ints[0]['residual'] < 0x5000 or stored:
            outcome = 'read'
        elif ints and ints[0]['status'] == '0c00' and ints[0]['residual'] == 0x5000:
            nxt = s.read(wait=1.5)
            got = nxt.get('block', {}).get('segs')
            outcome = 'halted, next read got it' if got else 'halted, lost'
        else:
            outcome = 'other'
        races.append(outcome)
    res['halt: a datagram racing HDV'] = {
        'lost': any(o not in ('read', 'halted, next read got it') for o in races),
        '_outcomes': sorted(set(races)), '_each': races}


def cases_mtu(backend, binary, workdir, res):
    m, p = start(backend, binary, workdir, mtu=9000)
    s = Suite(m, p)
    try:
        for size, k in ((8000, 3), (1006, 20)):
            for i in range(k):
                p.send(b'J' * (size - 34))
            p.send(b'M' * (400 - 34))
            time.sleep(0.5)
            res['mtu 9000: %d x %d + 400' % (k, size)] = [g['n'] for g in s.drain(0xFFFF)]
    finally:
        close(m, p)


def cases_fresh(backend, binary, workdir, res):
    """X'27' on a pair just started, each address: after other commands
    Hercules' console stops answering, so this case runs on a machine of
    its own."""
    for dev in (0x500, 0x501):
        m, p = start(backend, binary, '%s/x27-%X' % (workdir, dev))
        s = Suite(m, p)
        try:
            m.alter(BUF, bytes(64))
            res['commands: X\'27\' on %X of a pair just started' % dev] = s.op(
                dev, [(0x27, BUF, SLI, 64)])
        finally:
            close(m, p)


def run(backend, binary, workdir):
    """All cases on `backend`; the observations by case, and the version."""
    res = {}
    m, p = start(backend, binary, workdir + '/main')
    s = Suite(m, p)
    try:
        version = m.version()
        for group in (cases_reads, cases_writes, cases_commands, cases_chaining, cases_halt,
                      cases_queue):
            group(s, res)
    finally:
        close(m, p)
    cases_mtu(backend, binary, workdir + '/mtu', res)
    cases_fresh(backend, binary, workdir, res)
    return res, version
