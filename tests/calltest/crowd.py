"""One of several clients that together take every place of a front, and read nothing.

    python3 -m calltest.crowd <front> <path of something large> <how many never finish their
        handshake> [<first of my addresses> <how many I have>] <my number> <how many we are>

On most of its connections it asks for more than it takes, until nothing more goes either way. The
others never finish their handshake. When one has gone, the next one comes, but not while newcomers
do. Several times a second, it writes down how many it has. The test can send those who come from then
on to another front, and then only they count. See the tests from b14 on.
"""

import json
import os
import socket
import struct
import sys
import time

from .addresses import addresses
from .office import NAME, as_a_browser
from .results import WORK
from .site import has_a_way_out

# As in src/limits.rs of crates/front: the places after a handshake and those before it, and what one
# may send before it has finished.
PLACES, UNFINISHED, HANDSHAKE_BYTES = 256, 100, 16 * 1024
# A browser that has sent this much goes. Far less waits on a connection that nobody takes from.
ENOUGH = 4_000_000
TOGETHER = 6  # seconds
BURST = f"{WORK}/burst"  # is there while newcomers come. See newcomers.py
NEXT = f"{WORK}/next-front"  # the name of the other front, if there is one
ESTABLISHED = 1  # as Linux counts, see tcp(7)


def connect(front, source=""):
    """From one of its own addresses, if it has more than one."""
    connection = socket.socket()
    # Small, so that what nobody reads waits in the front and behind it, and not here.
    connection.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
    connection.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 4096)
    connection.settimeout(5)
    connection.bind((source, 0))
    connection.connect((front, 8443))
    return connection


def is_open(connection):
    """Whether neither side has let it go. Nothing is read for that."""
    if connection.fileno() < 0:
        return False
    return connection.getsockopt(socket.IPPROTO_TCP, socket.TCP_INFO, 1)[0] == ESTABLISHED


class Browser:
    """It asks and asks, and takes no answer."""

    def __init__(self, source, front, path):
        self.front, self.source = front, source
        self.connection = as_a_browser().wrap_socket(connect(front, source), server_hostname=NAME)
        self.connection.setblocking(False)
        self.requests = f"GET {path} HTTP/1.1\r\nHost: {NAME}\r\n\r\n".encode() * 100
        self.left = b""
        self.sent, self.went_at = 0, time.monotonic()

    def send(self):
        """One piece, if there is room for it on the way."""
        self.left = self.left or self.requests
        went = self.connection.send(self.left)
        self.left, self.sent = self.left[went:], self.sent + went
        self.went_at = time.monotonic()

    def ask(self):
        """Sends as much as goes, and goes itself once that was enough. Returns whether nothing has
        been sent for a second.
        """
        try:
            while self.sent < ENOUGH:
                self.send()
            self.connection.close()
        except OSError:
            pass  # there is no room, or the front has let it go, and is_open sees that
        return time.monotonic() - self.went_at > 1


class Stranger:
    """It sends nearly as much as it may, and that is not the end of its first message."""

    def __init__(self, source, front):
        self.source = source
        self.connection = connect(front, source)
        record = struct.pack("!BHH", 22, 0x0303, 16384) + struct.pack("!BBH", 1, 0, 0xff00)
        self.connection.sendall(record.ljust(HANDSHAKE_BYTES - 1024, b"\0"))


def still_open(them):
    for each in them:
        if not is_open(each.connection):
            each.connection.close()
    return [each for each in them if each.connection.fileno() >= 0]


def fill(them, number, kind, sources, *where):
    """Each comes from the address that the fewest of them have."""
    try:
        while len(them) < number:
            taken = [each.source for each in them]
            them.append(kind(min(sources, key=taken.count), *where))
    except OSError:
        pass  # the front takes only so many in a second


def main():
    assert not has_a_way_out(), "this network has a way to others"
    (front, path, unfinished, *own), (number, all_of_us) = sys.argv[1:-2], map(int, sys.argv[-2:])
    sources = addresses(*own) if own else [""]
    browsers, strangers, turn = [], [], None
    with open(f"{WORK}/crowd-{number}", "w", buffering=1) as f:
        while True:
            if os.path.exists(NEXT):
                with open(NEXT) as other:
                    front = other.read()
            browsers, strangers = still_open(browsers), still_open(strangers)
            stuck = sum(each.ask() and each.front == front for each in browsers)
            f.write(json.dumps({"at": time.time(), "holds": [stuck, len(strangers)]}) + "\n")
            if not os.path.exists(BURST):
                fill(browsers, PLACES // all_of_us, Browser, sources, front, path)
            # The front gives them 5 seconds. So all come at once, also those of the others.
            if turn != (turn := time.time() // TOGETHER):
                fill(strangers, int(unfinished) // all_of_us, Stranger, sources, front)
            time.sleep(0.1)


if __name__ == "__main__":
    main()
