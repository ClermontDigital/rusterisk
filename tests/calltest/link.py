"""Plays the server on the engine's socket.

"The link between engine and server" in docs/ARCHITECTURE.md says what the two
say to each other. Only the user 10001 can do this, and these tests run as it.
"""

import json
import socket
import threading
import time

from .results import check
from .site import check_lines

SOCKET = "/run/engine/engine.sock"
PROTOCOL = 1
ALIVE_EVERY = 2
SILENT_AFTER = 5


class Closed(Exception):
    """The engine has closed the connection, or is not there."""


def phones_of(status):
    """The devices that have signed in."""
    return {phone["device"] for phone in status["phones"]}


class Server:
    """One connection. It says that it is alive until it is told to be silent."""

    def __init__(self, path=SOCKET):
        self.events = []  # (when, name, what it says), in order
        self.closed_at = None
        self.is_silent = False
        self._sending = threading.Lock()
        self._changed = threading.Condition()
        self._sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            self._sock.connect(path)
        except OSError as e:
            self._sock.close()
            raise Closed(str(e)) from None
        for work in (self._read, self._beat):
            threading.Thread(target=work, daemon=True).start()

    @classmethod
    def when_it_lets_us_in(cls, timeout=10):
        """Knocks until the engine says hello, and answers."""
        deadline = time.monotonic() + timeout
        while True:
            try:
                server = cls()
                server.greet()
                return server
            except Closed:
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.02)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        """Without a word, as if the server had crashed."""
        try:
            self._sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self._sock.close()

    # -- what the server says ----------------------------------------------

    def greet(self):
        """Returns what the engine has said about itself."""
        hello = self.wait("Hello")
        self.send({"Hello": {"protocol": PROTOCOL, "journal": hello["journal"],
                             "calls_seen": 0, "emergency_seen": 0}})
        self.hello = hello
        return hello

    def send(self, order):
        if "Apply" in order:
            check_lines(order["Apply"]["site"])
        self.send_bytes(json.dumps(order).encode())

    # Nobody checks what these two send. So never a site.

    def send_bytes(self, body):
        self.send_raw(len(body).to_bytes(4) + body)

    def send_raw(self, data):
        try:
            with self._sending:
                self._sock.sendall(data)
        except OSError as e:
            raise Closed(str(e)) from None

    def apply(self, site, **allow):
        """The engine's answer, and how many seconds it took."""
        usual = {"remove_all_phones": False, "other_database": False, "remove_emergency": False}
        since = self.mark()
        started = time.monotonic()
        self.send({"Apply": {"site": site, "allow": usual | allow}})
        name, answer = self.wait_any("Applied", "Rejected", since=since)
        check(answer["revision"] == site["revision"], f"{name} is about another site: {answer}")
        return name, answer, time.monotonic() - started

    def use(self, site):
        """The same for a site that is good. Returns the seconds."""
        name, answer, seconds = self.apply(site)
        check(name == "Applied", f"the engine did not take the site: {answer}")
        return seconds

    def status(self):
        since = self.mark()
        self.send("Status")
        return self.wait("Status", since=since)

    # -- what the engine says ----------------------------------------------

    def mark(self):
        with self._changed:
            return len(self.events)

    def wait(self, name, since=0, timeout=5):
        return self.wait_any(name, since=since, timeout=timeout)[1]

    def wait_any(self, *names, since=0, timeout=5):
        def found():
            return next((e for e in self.events[since:] if e[1] in names), None)
        with self._changed:
            self._changed.wait_for(lambda: found() or self.closed_at, timeout)
            if event := found():
                return event[1:]
            if self.closed_at:
                raise Closed(f"it closed the connection before {' or '.join(names)}")
        raise Closed(f"no {' or '.join(names)} within {timeout} s")

    def wait_closed(self, timeout):
        with self._changed:
            check(self._changed.wait_for(lambda: self.closed_at, timeout),
                  f"the engine did not close the connection within {timeout} s")
        return self.closed_at

    def longest_silence(self, began):
        """The longest time without a word of the engine, from this moment to its last message."""
        times = [began] + [at for at, *_ in self.events if at > began]
        return max((b - a for a, b in zip(times, times[1:])), default=0)

    def _read(self):
        with self._sock.makefile("rb") as stream:
            while (body := self._next(stream)) is not None:
                message = json.loads(body)
                name, says = (message, None) if isinstance(message, str) else \
                    next(iter(message.items()))
                with self._changed:
                    self.events.append((time.monotonic(), name, says))
                    self._changed.notify_all()
                if name == "Journal" and not self.is_silent:
                    self._has_saved(says)
        with self._changed:
            self.closed_at = time.monotonic()
            self._changed.notify_all()

    def _has_saved(self, entry):
        """Otherwise the engine would keep it."""
        try:
            self.send({"Seen": {"store": entry["store"], "seq": entry["seq"]}})
        except Closed:
            pass  # the next read says so

    @staticmethod
    def _next(stream):
        try:
            length = stream.read(4)
            body = stream.read(int.from_bytes(length)) if len(length) == 4 else b""
        except (OSError, ValueError):  # this side has closed it
            return None
        return body or None

    def _beat(self):
        while not self.closed_at:
            if not self.is_silent:
                try:
                    self.send("Alive")
                except Closed:
                    return
            time.sleep(ALIVE_EVERY)
