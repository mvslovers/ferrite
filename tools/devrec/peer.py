"""The host's side of a network device: a UDP socket that receives what the
guest sends to the host's address and sends datagrams to the guest.

On Hercules the CTCI pair ends in the host's tun0 (Hercules, as root, gives
it the host's address): the socket binds that address, and the guest is
reached at its own address. On Ferrite the built-in NAT stands for the
host: the guest's datagrams to the host's address come to 127.0.0.1, and
the guest is reached through a port forward of emio.toml."""
import socket
import threading
import time


class Peer:
    def __init__(self, bind, guest):
        """`bind` (address, port) to receive on; `guest` (address, port)
        where the guest's port is reached."""
        self.guest = guest
        self.rx = []
        self.lock = threading.Lock()
        self.s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        for _ in range(50):
            try:
                self.s.bind(bind)
                break
            except OSError:
                time.sleep(0.2)   # tun0 not up yet
        else:
            self.s.bind(bind)
        # The receiving thread looks for the stop every 0.2 s: a socket
        # closed under a thread in recvfrom does not wake it everywhere.
        self.s.settimeout(0.2)
        self.stop = threading.Event()
        self.tx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.thread = threading.Thread(target=self._receive, daemon=True)
        self.thread.start()

    def _receive(self):
        while not self.stop.is_set():
            try:
                data, _ = self.s.recvfrom(65536)
            except socket.timeout:
                continue
            except OSError:
                break
            with self.lock:
                self.rx.append(data)

    def close(self):
        """The receiving thread stopped and both sockets closed, so that
        the next peer can bind the address: macOS and the BSDs refuse a
        second bind of a UDP port that is still bound, even with
        SO_REUSEADDR, where Linux allows it."""
        self.stop.set()
        self.thread.join(2)
        self.s.close()
        self.tx.close()

    def send(self, data):
        self.tx.sendto(data, self.guest)

    def received(self):
        """The datagrams received since the last call."""
        with self.lock:
            out, self.rx = self.rx, []
        return out
