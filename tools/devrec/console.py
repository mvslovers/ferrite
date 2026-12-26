"""The console printer-keyboards 0009 (a 3215) and 000A (a 1052) for telnet
clients in line mode, run the same on either backend. Hercules: `0009
3215`, `000A 1052 noprompt` and a 3270 at 00C0, so that its console port is
open; Ferrite: 009 and 00A with the backend `telnet` (009 with `prompt =
true`) on the TN3270 port. The client is a line-mode telnet client of this
tool: it refuses every option but the terminal type, which it gives with a
suffix (`ANSI@0009`, `ANSI@000A`).

What a client receives is compared as text with the telnet commands taken
out; what the two machines say of themselves (Hercules' HHC lines,
Ferrite's FE0219I and FE0501I) is kept for reading only (keys that begin
with `_`)."""
import socket
import time

import bands
from core import SIO, HIO, HDV, TCH

# The core's TEST CHANNEL entry, made TEST I/O by `start`.
TIO = TCH
import machine

SLI, CC, PCI = 0x20, 0x40, 0x08
DATA, READ = 0x2800, 0x2A00
IAC, DONT, DO, WONT, WILL, SB, SE = 255, 254, 253, 252, 251, 250, 240
TERMINAL_TYPE = 24

INTERFACE = {'hercules': 'TCP', 'ferrite': 'TCP'}

FERRITE_IOCP = """         ID    MSG1='DEVREC CONSOLE'
         CHPID PATH=((00,0,0)),TYPE=BY
         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X
               UNITADD=((0C,1))
         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000
         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X
               UNITADD=((09,2))
         IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=001
         IODEVICE ADDRESS=00A,UNIT=1052,CUNUMBR=001
"""

FERRITE_EMIO = """[device."009"]
backend = "telnet"
prompt = true
[device."00A"]
backend = "telnet"
"""


def enc(text):
    return text.encode('cp037')


class Client:
    """A line-mode telnet client: it answers DO TERMINAL-TYPE with WILL
    and SEND with `terminal_type`, refuses every other option, and keeps
    the text it receives."""

    def __init__(self, port, terminal_type):
        self.s = socket.create_connection(('127.0.0.1', port))
        self.s.settimeout(0.1)
        self.terminal_type = terminal_type.encode()
        self.text = bytearray()
        self.pending = b''

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                b = self.s.recv(4096)
            except socket.timeout:
                continue
            except OSError:
                return
            if not b:
                return
            self.feed(b)

    def feed(self, b):
        buf = self.pending + b
        i = 0
        while i < len(buf):
            c = buf[i]
            if c != IAC:
                self.text.append(c)
                i += 1
                continue
            if i + 1 >= len(buf):
                break
            verb = buf[i + 1]
            if verb in (DO, DONT, WILL, WONT):
                if i + 2 >= len(buf):
                    break
                opt = buf[i + 2]
                if verb == DO and opt == TERMINAL_TYPE:
                    self.s.sendall(bytes([IAC, WILL, TERMINAL_TYPE]))
                elif verb == DO:
                    self.s.sendall(bytes([IAC, WONT, opt]))
                elif verb == WILL:
                    self.s.sendall(bytes([IAC, DONT, opt]))
                i += 3
            elif verb == SB:
                j = buf.find(bytes([IAC, SE]), i)
                if j < 0:
                    break
                if buf[i + 2:i + 4] == bytes([TERMINAL_TYPE, 1]):
                    self.s.sendall(bytes([IAC, SB, TERMINAL_TYPE, 0]) + self.terminal_type
                                   + bytes([IAC, SE]))
                i = j + 2
            elif verb == IAC:
                self.text.append(IAC)
                i += 2
            else:
                i += 2
        self.pending = buf[i:]

    def take(self, seconds=0.8):
        """The text received within `seconds`, with what came before."""
        self.pump(seconds)
        t = bytes(self.text).decode('latin-1')
        self.text.clear()
        return t

    def send(self, data):
        self.s.sendall(data)

    def close(self):
        self.s.close()


# The TN3270 port, where the clients reach both consoles (bands.py).
_band = bands.Band('console', reach=0)


def start(backend, binary, workdir):
    port = _band.next()
    if backend == 'hercules':
        m = machine.Hercules(binary, workdir, ['0009 3215', '000A 1052 noprompt', '00C0 3270'],
                             port=port)
    else:
        m = machine.Ferrite(binary, workdir, FERRITE_IOCP, FERRITE_EMIO, port=port)
    time.sleep(0.3)
    # TIO 0(1) for TCH 0(1) at the core's X'2C0' entry: TEST I/O for the
    # PCI cases.
    m.alter(TCH + 4, bytes.fromhex('9D001000'))
    m.resume()
    m.interrupts()
    return m, port


def interruption(i):
    return {'dev': i['dev'], 'status': i['status'], 'residual': i['residual']}


def ints(m, wait=1.5, count=1):
    return [interruption(i) for i in m.wait_int(wait, count)]


def csws(m, wait=1.5, count=1):
    """The interruptions with their whole CSW, for the PCI's CCW address."""
    return [{'dev': i['dev'], 'csw': i['csw']} for i in m.wait_int(wait, count)]


def pci_read(m, client, ccws, typed):
    """A program whose Read waits: the interruptions before the line,
    TEST I/O meanwhile, the interruptions after it."""
    m.alter(READ, bytes(32))
    r = m.io(SIO, 0x009, ccws)
    out = {'cc': r['cc'], 'before': csws(m, 2.0, 9)}
    out['test i/o meanwhile'] = m.io(TIO, 0x009)['cc']
    client.send(typed)
    out['after'] = csws(m, 2.5, 1)
    out['stored'] = m.read(READ, 16).hex()
    client.take(0.3)
    return out


def sio(m, dev, ccws, wait=1.5):
    r = m.io(SIO, dev, ccws)
    out = {'cc': r['cc']}
    if r['cc'] == 1:
        out['status'] = r['csw'][8:12]
    else:
        out['ints'] = ints(m, wait)
    return out


def write(m, client, dev, code, flags, data):
    m.alter(DATA, data + bytes(16))
    out = sio(m, dev, [(code, DATA, flags, len(data))])
    out['text'] = client.take() if client else ''
    return out


def read(m, client, dev, count, flags, typed, wait=2.0):
    m.alter(READ, bytes(32))
    r = m.io(SIO, dev, [(0x0A, READ, flags, count)])
    out = {'cc': r['cc']}
    out['_prompt'] = client.take(0.8)
    if typed is not None:
        client.send(typed)
    out['ints'] = ints(m, wait)
    out['stored'] = m.read(READ, 16).hex()
    return out


def stop(backend, m):
    if backend == 'hercules':
        m.cmd('stop')
        time.sleep(0.4)
    else:
        m.stop()


def run(backend, binary, workdir):
    """All cases on `backend`; the observations by case, and the version."""
    res = {}
    m, port = start(backend, binary, workdir + '/main')
    try:
        version = m.version()
        # Without a client.
        res['no client: write 009'] = write(m, None, 0x009, 0x09, SLI, enc('HELLO'))
        r = sio(m, 0x009, [(0x04, DATA, SLI, 1)])
        r['sense'] = m.read(DATA, 1).hex()
        res['no client: sense 009'] = r
        res['no client: no-op 009'] = sio(m, 0x009, [(0x03, DATA, SLI, 1)])
        # A client for 009: device end.
        c = Client(port, 'ANSI@0009')
        c.pump(3)
        res['connect 009'] = {'ints': ints(m, 2, 2), '_greeting': c.take(0.5)}
        r = sio(m, 0x009, [(0x04, DATA, SLI, 1)])
        r['sense'] = m.read(DATA, 1).hex()
        res['sense after connect 009'] = r
        res['write 01 sli'] = write(m, c, 0x009, 0x01, SLI, enc('HELLO WORLD'))
        res['write 09 no sli'] = write(m, c, 0x009, 0x09, 0, enc('HELLO WORLD'))
        res['write lower case and NL'] = write(m, c, 0x009, 0x09, SLI,
                                               bytes.fromhex('81828340C1C2C315D7D8'))
        res['write 130'] = write(m, c, 0x009, 0x09, SLI, enc('X' * 130))
        res['write with X00'] = write(m, c, 0x009, 0x09, SLI, enc('AB') + b'\0' + enc('CD'))
        res['alarm'] = write(m, c, 0x009, 0x0B, SLI, b'\0')
        # Reads.
        res['read: a line'] = read(m, c, 0x009, 16, 0, b'abc Def\r\n')
        res['read: an empty line'] = read(m, c, 0x009, 16, SLI, b'\r\n')
        res['read: longer than the count'] = read(m, c, 0x009, 4, 0, b'ABCDEFGH\r\n')
        res['read: CANCEL by IP'] = read(m, c, 0x009, 16, SLI, bytes([IAC, 244]))
        res['read: CANCEL by BREAK'] = read(m, c, 0x009, 16, SLI, bytes([IAC, 243]))
        # A line typed while no read waits: attention; the next read
        # takes it at once.
        write(m, c, 0x009, 0x01, SLI, enc('X'))
        c.send(b'D A,L\r\n')
        res['typed ahead: attention'] = {'ints': ints(m, 2)}
        res['typed ahead: the read'] = read(m, c, 0x009, 16, SLI, None)
        # With the CPU stopped, a line typed: HALT I/O and HALT DEVICE find
        # the attention in the subchannel, TEST I/O takes it.
        for name, entry in (('HIO', HIO), ('HDV', HDV)):
            stop(backend, m)
            c.send(b'D T\r\n')
            time.sleep(1.0)
            r = m.io(entry, 0x009)
            res['attention pending: %s' % name] = {'cc': r['cc'], 'ints': ints(m, 2)}
            read(m, c, 0x009, 16, SLI, None)
        # Commands that are none of the console's.
        res['sense id'] = sio(m, 0x009, [(0xE4, DATA, SLI, 16)])
        res['command 02'] = sio(m, 0x009, [(0x02, DATA, SLI, 1)])
        # The PCI: a Read with PCI that waits, a No-op
        # with PCI chained to such a Read, a Write with PCI, a No-op with
        # PCI alone.
        c.take(0.3)
        res['pci: a read that waits'] = pci_read(m, c, [(0x0A, READ, PCI | SLI, 16)],
                                                 b'PCI\r\n')
        res['pci: a no-op chained to a read'] = pci_read(
            m, c, [(0x03, DATA, PCI | CC | SLI, 1), (0x0A, READ, SLI, 16)], b'CHAINED\r\n')
        m.alter(DATA, enc('PCI') + bytes(13))
        r = m.io(SIO, 0x009, [(0x09, DATA, PCI | SLI, 3)])
        res['pci: a write'] = {'cc': r['cc'], 'ints': csws(m, 2.0, 9), 'text': c.take()}
        r = m.io(SIO, 0x009, [(0x03, DATA, PCI | SLI, 1)])
        res['pci: a no-op alone'] = {'cc': r['cc'], 'csw': r.get('csw'),
                                     'ints': csws(m, 2.0, 9)}
        # The 1052 at 00A by its number, without a prompt.
        d = Client(port, 'ANSI@000A')
        d.pump(3)
        res['connect 00A'] = {'ints': ints(m, 2, 2), '_greeting': d.take(0.5)}
        r = read(m, d, 0x00A, 16, 0, b'LOGON\r\n')
        r['prompt'] = r.pop('_prompt')
        res['read 00A without a prompt'] = r
        res['write 00A'] = write(m, d, 0x00A, 0x09, SLI, enc('READY'))
        # The client goes while a read waits.
        m.alter(READ, bytes(32))
        r = m.io(SIO, 0x00A, [(0x0A, READ, SLI, 16)])
        d.take(0.5)
        d.close()
        res['client goes during a read'] = {'cc': r['cc'], 'ints': ints(m, 3)}
        res['write after the client went'] = write(m, None, 0x00A, 0x09, SLI, enc('X'))
        c.close()
    finally:
        m.close()
    return res, version
