"""One of several clients that hang up in the middle of something, again and again, as browsers do
when a tab is closed or their program is ended.

    python3 -m calltest.leavers <front> <path of something large> <my number> <how many we are>

It only says goodbye as TLS has it, or only ends the connection, or resets it. In the first two cases
it sees when the front ends. For each time, this writes down how many seconds that took, or what went
wrong instead. At last it asks for two things and stays for the answers. See the test b17.
"""

import contextlib
import json
import socket
import ssl
import struct
import sys
import time

from .office import NAME, as_a_browser
from .passwords import wrong
from .results import WORK
from .site import has_a_way_out

# So each client leaves the server in the middle of a request more often than it may have requests
# there at the same time, which is 64.
ROUNDS = 66
SAYS_GOODBYE, ENDS, RESETS = range(3)
EACH = 0.055  # seconds. A front takes 20 in a second from one address
TAKES_NOTHING_FOR = 0.2  # seconds
PATIENCE = 10  # seconds
HANDSHAKE = b"\x16"  # what a record of TLS begins with that belongs to one


def first_message():
    """What a browser says first. Nobody gets it here."""
    from_front, to_front = ssl.MemoryBIO(), ssl.MemoryBIO()
    with contextlib.suppress(ssl.SSLWantReadError):
        as_a_browser().wrap_bio(from_front, to_front, server_hostname=NAME).do_handshake()
    return to_front.read()


def ways(page):
    """Where it hangs up: whether that is after the handshake, what it has sent by then, how the
    answer begins that it has waited for, if there is one, and for how long it takes no more of it.
    """
    hello = first_message()
    return {
        "before its first word": (False, b"", b"", 0),
        "in its first message": (False, hello[:len(hello) // 2], b"", 0),
        "after the certificate": (False, hello, HANDSHAKE, 0),
        "in the head of a request": (True, page[:len(page) // 2], b"", 0),
        # The server says so when it begins to wait for the rest.
        "in the body of a request": (True, wrong("a leaver", "Expect: 100-continue")[:-20],
                                     b"HTTP/1.1 100 ", 0),
        "in the answer": (True, page, b"HTTP/1.1 200 ", 0),
        # Of so many answers, some wait in the front and behind it.
        "in answers that wait": (True, page * 20, b"HTTP/1.1 200 ", TAKES_NOTHING_FOR),
    }


def come(front, is_after_handshake, words, answer, takes_nothing_for=0):
    connection = socket.create_connection((front, 8443), timeout=PATIENCE)
    if is_after_handshake:
        connection = as_a_browser().wrap_socket(connection, server_hostname=NAME)
    connection.sendall(words)
    heard = connection.recv(1024) if answer else b""
    if not heard.startswith(answer):
        raise OSError(f"the answer begins with {heard[:40]}")
    time.sleep(takes_nothing_for)
    return connection


def say_goodbye(connection):
    """Returns the connection without TLS, for what still comes. Python would wait for the goodbye of
    the front, and takes it for a fault if anything else comes first.
    """
    connection.setblocking(False)
    with contextlib.suppress(ssl.SSLError):
        connection.unwrap()
    bare = socket.socket(fileno=connection.detach())
    bare.settimeout(PATIENCE)
    return bare


def hang_up(connection, how):
    """Returns how long the front has held on to it. Whoever resets it does not see that."""
    if how == RESETS:
        connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        connection.close()
        return 0
    started = time.monotonic()
    if how == SAYS_GOODBYE and isinstance(connection, ssl.SSLSocket):
        connection = say_goodbye(connection)
    else:
        connection.shutdown(socket.SHUT_WR)
    with contextlib.suppress(ConnectionResetError):
        while connection.recv(65536):
            pass
    connection.close()
    return time.monotonic() - started


def main():
    assert not has_a_way_out(), "this network has a way to others"
    front, path, me, _ = sys.argv[1:]
    page = f"GET {path} HTTP/1.1\r\nHost: {NAME}\r\n\r\n".encode()
    leaves = [(where, way, turn % 3)
              for turn in range(ROUNDS) for where, way in ways(page).items()]
    with open(f"{WORK}/leavers-{me}", "w", buffering=1) as f:
        def write_down(where, do):
            next_at = time.monotonic() + EACH
            try:
                got = do()
            except Exception as e:  # also when it takes too long. Whatever it is, the test says so
                got = repr(e)
            f.write(json.dumps({"where": where, "got": got}) + "\n")
            time.sleep(max(0, next_at - time.monotonic()))
        for where, way, how in leaves:
            write_down(where, lambda: hang_up(come(front, *way), how))
        # Nothing of all that counts against it.
        for where, words, answer in [
            ("a page", page, b"HTTP/1.1 200 "),
            ("a password", wrong(f"leaver-{me}"), b"HTTP/1.1 403 "),
        ]:
            write_down(where, lambda: come(front, True, words, answer).close())


if __name__ == "__main__":
    main()
