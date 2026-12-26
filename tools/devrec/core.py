"""The stand-alone core both backends load by list-directed IPL (core.txt,
core.bin at 0): S/370 BC mode, disabled for everything but I/O while it
waits. The driver puts the device address at X'1F8' and the CAW at X'48',
points the restart new PSW at an entry and presses restart:

  X'200' SIO, X'240' HIO, X'280' HDV, X'2C0' TCH, on the device at X'1F8'.

The condition code goes to X'1EF' (X'FF' before), a CSW stored by the
instruction to X'1E0'. Each I/O interruption appends the I/O old PSW, the
CSW and the TOD clock (32 bytes) to the log from X'2000'; X'1E8' holds
the next slot's address."""
import os

SIO, HIO, HDV, TCH = 0x200, 0x240, 0x280, 0x2C0
CC_AT, CSW_AT, NEXT_AT, DEVICE_AT, LOG_AT = 0x1EF, 0x1E0, 0x1E8, 0x1F8, 0x2000
SIZE = 0x3000


def image():
    img = bytearray(SIZE)

    def put(addr, hexs):
        b = bytes.fromhex(hexs.replace(' ', ''))
        img[addr:addr + len(b)] = b

    put(0x000, '00000000 00000200')        # IPL and restart new PSW
    put(0x078, '00000000 00000300')        # I/O new PSW, disabled
    put(NEXT_AT, '%08X' % LOG_AT)          # the next log slot
    put(CC_AT, 'FF')
    put(0x3F0, 'FE020000 00000000')        # enabled wait, channels 0-6

    def entry(at, insn):
        put(at, '5810 01F8')               # L    1,X'1F8'
        put(at + 4, insn)                  # the I/O instruction on 0(1)
        put(at + 8, '4780 %04X' % (at + 0x20))   # cc 0
        put(at + 12, '4740 %04X' % (at + 0x28))  # cc 1
        put(at + 16, '4720 %04X' % (at + 0x38))  # cc 2
        put(at + 20, '9203 01EF 8200 03F0')      # cc 3
        put(at + 0x20, '9200 01EF 8200 03F0')
        put(at + 0x28, 'D207 01E0 0040 9201 01EF 8200 03F0')
        put(at + 0x38, '9202 01EF 8200 03F0')

    entry(SIO, '9C00 1000')                # SIO  0(1)
    entry(HIO, '9E00 1000')                # HIO  0(1)
    entry(HDV, '9E01 1000')                # HDV  0(1)
    entry(TCH, '9F00 1000')                # TCH  0(1)
    # An I/O interruption: log the old PSW and the CSW, back to the wait.
    put(0x300, '5820 01E8')                # L    2,X'1E8'
    put(0x304, 'D207 2000 0038')           # MVC  0(8,2),X'38'
    put(0x30A, 'D207 2008 0040')           # MVC  8(8,2),X'40'
    put(0x310, 'B205 2010')                # STCK 16(2)
    put(0x314, '4122 0020')                # LA   2,32(2)
    put(0x318, '5020 01E8')                # ST   2,X'1E8'
    put(0x31C, '8200 03F0')                # LPSW X'3F0'
    return bytes(img)


def write(directory):
    """core.bin and its list file core.txt in `directory`."""
    with open(os.path.join(directory, 'core.bin'), 'wb') as f:
        f.write(image())
    with open(os.path.join(directory, 'core.txt'), 'w') as f:
        f.write('core.bin 0x0\n')
    return os.path.join(directory, 'core.txt')
