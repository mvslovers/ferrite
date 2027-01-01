"""The 3203 printer at 000E, run the same on either backend. Hercules:
`000E 3203 FILE`; Ferrite: 00E with the backend `print-file`. Each case is
one channel program; what a case leaves (the buffers, the line of the form)
is there for the next.

Hercules ends a command with channel end and device end in one interruption
and Ferrite with two, as the real printer, so that the status of a case is
that of its CSWs together; the CSWs one by one are kept for reading only
(keys that begin with `_`). The first two sense bytes, all that Hercules
gives, are read after each unit check. The print file is compared as lines
and form feeds, without the blanks at the ends of its lines."""
import os
import time

from core import SIO
import machine

SLI, CC = 0x20, 0x40
PRINTER = 0x00E
DATA, READ, SENSE = 0x8000, 0x9000, 0x9800
CHANNEL_END, DEVICE_END, UNIT_CHECK = 0x08, 0x04, 0x02

INTERFACE = {'hercules': 'a file', 'ferrite': 'a file'}

FERRITE_IOCP = """         ID    MSG1='DEVREC PRINTER'
         CHPID PATH=((00,0,0)),TYPE=BY
         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X
               UNITADD=((0C,1))
         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000
         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3203,              X
               UNITADD=((0E,1))
         IODEVICE ADDRESS=00E,UNIT=3203,MODEL=5,CUNUMBR=001
"""

FERRITE_EMIO = """[device."00E"]
backend = "print-file"
path = "prt00e.txt"
"""

# A form of 12 lines: channel 1 on line 1, 2 on 4, 9 on 6, 12 on 8.
FORM = bytes([1, 0, 0, 2, 0, 9, 0, 12, 0, 0, 0, 0x10])
LETTERS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789'


def enc(text):
    return text.encode('cp037')


TRAIN = (enc(LETTERS) * 7)[:240]


def associative():
    """The associative field for TRAIN, byte c mod 64 for a code c, made
    as the one of GC26-4056-1 p. 173."""
    field = bytearray(64)
    for c in TRAIN:
        field[c & 0x3F] = 0x10
    field[0] = 0xC0
    return bytes(field)


IMAGE = TRAIN + associative()


def program(m, ccws):
    """One channel program to its device end: the condition code and the
    status of its CSWs together."""
    r = m.io(SIO, PRINTER, ccws)
    words = [bytes.fromhex(r['csw'])] if r['cc'] == 1 else []
    end = time.monotonic() + 3
    while time.monotonic() < end:
        unit = 0
        for w in words:
            unit |= w[4]
        if unit & DEVICE_END or (unit & UNIT_CHECK and not unit & CHANNEL_END):
            break
        words += [bytes.fromhex(i['csw']) for i in m.wait_int(0.5)]
    status = [0, 0]
    for w in words:
        status = [status[0] | w[4], status[1] | w[5]]
    return {'cc': r['cc'], 'status': bytes(status).hex(), '_csws': [w.hex() for w in words]}


def checked(m, ccws):
    """A program, and the first two sense bytes if it ends with unit check."""
    out = program(m, ccws)
    if int(out['status'][:2], 16) & UNIT_CHECK:
        program(m, [(0x04, SENSE, SLI, 6)])
        out['sense'] = m.read(SENSE, 6)[:2].hex()
    return out


def give(m, command, data, flags=0):
    """A write or a load of `data`."""
    m.alter(DATA, data or b'\0')
    return checked(m, [(command, DATA, flags, max(1, len(data)))])


def take(m, command, count, flags=0):
    """A read, and what it stored."""
    m.alter(READ, bytes([0xEE]) * count)
    out = checked(m, [(command, READ, flags, count)])
    out['stored'] = m.read(READ, count).hex()
    return out


def address_register(m):
    """Diagnostic Gate and Check Read, chained as VM/370's CP does (DMKCSB)."""
    m.alter(READ, b'\xEE')
    out = checked(m, [(0x07, READ, CC | SLI, 1), (0x06, READ, SLI, 1)])
    out['stored'] = m.read(READ, 1).hex()
    return out


def lines(path):
    """The print file, line by line: a form feed is a line of its own."""
    with open(path, encoding='latin-1', newline='') as f:
        text = f.read()
    text = text.replace('\r', '').replace('\f', '\n\f\n')
    return [line.rstrip(' ') for line in text.split('\n')]


def run(backend, binary, workdir):
    """All cases on `backend`; the observations by case, and the version."""
    work = workdir + '/main'
    path = os.path.join(work, 'prt00e.txt')
    if backend == 'hercules':
        m = machine.Hercules(binary, work, ['000E 3203 ' + path])
    else:
        m = machine.Ferrite(binary, work, FERRITE_IOCP, FERRITE_EMIO)
    res = {}
    try:
        version = m.version()
        m.interrupts()
        res['no-op'] = give(m, 0x03, b'', SLI)
        res['sense'] = take(m, 0x04, 6)
        # Before a load every code prints.
        res['write before a load'] = give(m, 0x09, enc('Before 42'), SLI)
        # The forms control buffer.
        res['load fcb'] = give(m, 0x63, FORM)
        res['load fcb: an index byte'] = give(m, 0x63, b'\x85' + FORM)
        res['load fcb: no last line'] = give(m, 0x63, FORM[:-1], SLI)
        res['load fcb: channel 13'] = give(m, 0x63, b'\x01\x0d\x10', SLI)
        # Hercules 4.9.1 ends by a floating point exception at a skip after a
        # load that it refused, so the form is loaded again.
        res['load fcb: again'] = give(m, 0x63, FORM)
        res['read fcb'] = take(m, 0x12, 12, SLI)
        # Writes and the carriage: the form is at line 1.
        res['write and space 1'] = give(m, 0x09, enc('LINE 1'), SLI)
        res['write and skip to 2'] = give(m, 0x91, enc('LINE 2'), SLI)
        res['write without spacing'] = give(m, 0x01, enc('LINE 4'), SLI)
        res['space 2 to channel 9'] = give(m, 0x13, b'', SLI)
        res['write and space 2 to channel 12'] = give(m, 0x11, enc('LINE 6'), SLI)
        res['write 132 no sli'] = give(m, 0x09, enc('X' * 132))
        res['write 133 no sli'] = give(m, 0x09, enc('Y' * 133))
        res['read plb'] = take(m, 0x02, 132)
        res['skip to 1'] = give(m, 0x8B, b'', SLI)
        res['the line, by gate and check read'] = address_register(m)
        res['skip to a channel not in the form'] = give(m, 0xAB, b'', SLI)
        # The character set buffer.
        res['load ucsb: 239'] = give(m, 0xFB, TRAIN[:239])
        res['load ucsb: 240'] = give(m, 0xFB, TRAIN)
        res['load ucsb: 303'] = give(m, 0xFB, IMAGE[:303])
        res['load ucsb: 305'] = give(m, 0xFB, IMAGE + b'\0')
        res['load ucsb: 304'] = give(m, 0xFB, IMAGE)
        res['read ucsb'] = take(m, 0x0A, 304)
        res['unfold'] = give(m, 0x23, b'', SLI)
        res['a code not on the train'] = give(m, 0x09, enc('A.B'), SLI)
        res['check read'] = take(m, 0x06, 132)
        res['block data check'] = give(m, 0x73, b'', SLI)
        res['a code not on the train, blocked'] = give(m, 0x09, enc('C.D'), SLI)
        res['allow data check'] = give(m, 0x7B, b'', SLI)
        res['fold'] = give(m, 0x43, b'', SLI)
        res['lower case, folded'] = give(m, 0x09, enc('folded'), SLI)
        # Commands the 3203 does not have or does nothing for.
        for code, name in ((0x6B, 'raise cover'), (0x83, 'skip to 0'),
                           (0x05, 'diagnostic write'), (0x06, 'check read'),
                           (0x07, 'diagnostic gate'), (0xEB, 'ucs gate load'),
                           (0xF3, 'load ucs and fold'), (0xE4, 'sense id'),
                           (0xE9, 'write and skip to 13')):
            res['command %02X: %s' % (code, name)] = give(m, code, b'', SLI)
        res['a chain'] = checked(m, [(0x09, DATA, CC | SLI, 1), (0x8B, DATA, SLI, 1)])
    finally:
        m.close()
    res['the print file'] = {'lines': lines(path)}
    return res, version
