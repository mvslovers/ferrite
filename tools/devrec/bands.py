"""The ports a check listens on: a band of its own for each device.
`check all` runs the checks side by side, so no two of them may draw
the same port.

- TCP alone: ctct, ctce, tcpnje and console. Each machine of a run takes
  fresh ports, because a port the run used before may still be in
  TIME_WAIT and Hercules binds lport as a source port. A run therefore
  walks its band upwards from a base drawn at random, which also keeps
  two runs one after the other apart.
- UDP alone: ctci, with its fixed ports: the host's peer at 9998 and
  Ferrite's forward at 19999. TCP and UDP ports are separate, so no band
  meets them, and no other check binds UDP.
- None: printer, whose output is a file.

The bands lie below Linux's ephemeral ports (32768 to 60999). The system
gives those to outgoing connections, to Ferrite's NAT and to a listener
on port 0: the machines' TN3270 port, where a check does not set one.
Such a port never takes one of a band. Hercules' console port 3291
(machine.py) is bound only by `record`, which runs one device at a time
and never beside a check."""
import random

# device: (first, end) of its band, the end excluded.
BANDS = {
    'tcpnje': (12000, 16000),
    'console': (16000, 18000),
    'ctct': (20000, 25000),
    'ctce': (25000, 30000),
}


class Band:
    """A device's ports. next() gives the base of a machine's ports, 10
    above the base before it. The machine uses the ports from base to
    base + reach. The first base is drawn from the lower part of the
    band, which leaves `room` for the run's machines. A run that would
    leave its band stops with an error rather than take a port of
    another device."""

    def __init__(self, device, reach, room=1000):
        self.device = device
        self.first, self.end = BANDS[device]
        self.reach = reach
        self.base = random.randrange(self.first, self.end - reach - room, 10)

    def next(self):
        b = self.base
        if b + self.reach >= self.end:
            raise RuntimeError('%s: its ports %d to %d are used up'
                               % (self.device, self.first, self.end - 1))
        self.base += 10
        return b
