"""Messages that nobody should send, over a real network, while two phones talk.

crates/office and the fuzz targets in crates/sip send many more, in fake time.
Here is what only the real engine has: its sockets, its threads and its memory.
"""

import os
import random
import re
import socket
import time

from .audio import TONE_A, TONE_B
from .link import Server
from .results import check, run, wait_until
from .served import Talkers
from .site import Site, sip_answers

NUMBERS = {"101": 1, "102": 1, "103": 1, "104": 1}
CASES = os.path.join(os.path.dirname(__file__), "odd_messages.txt")
FLOOD_SECONDS = 10
REQUESTS = 20_000
MOST_KB = 512  # more than that, and the engine has kept something of each message. Measured: 70
NASTY = [b"99999999999999999999", b"-1", b"\0", b"%", b"\r\n", b'"', b"<", b";", b",", b"\xff",
         b"Content-Length: 4294967296\r\n", b"\r\n\r\n", b"a" * 9000,
         b"\r\nVia: SIP/2.0/UDP a" * 200]


def everything():
    site = Site.load()
    wait_until(sip_answers, 10, "the engine to answer SIP")
    with site.phone("101", TONE_A) as first, site.phone("102", TONE_B) as second, \
         Server.when_it_lets_us_in() as server:
        for phone in (first, second):
            phone.wait_registered()
        talkers = Talkers(first, second)
        run("h1", odd_messages, site, server, talkers)
        run("h2", nonsense, site, server, talkers)
        run("h3", without_signature, site, server, talkers)


def cases():
    """See the top of odd_messages.txt."""
    with open(CASES) as f:
        for case in f.read().split("\n=== ")[2:]:
            first, _, message = case.partition("\n")
            name, *codes = first.split(" | ")
            has = []
            while re.match("[=#] ", message):
                line, _, message = message.partition("\n")
                if line.startswith("= has "):
                    has.append(line.removeprefix("= has "))
                elif line.startswith("= still "):
                    codes, has = [line.removeprefix("= still ")], []
            yield name, [0 if code == "nothing" else int(code) for code in codes], has, message


class Sender:
    """One socket. The phone signs, and does nothing else."""

    def __init__(self, phone, n):
        self.phone, self.n = phone, n
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind((phone.ip, 0))
        self.at = f"{phone.ip}:{self.sock.getsockname()[1]}"

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.sock.close()

    def fill(self, text):
        sdp = (f"v=0\no=- 1 1 IN IP4 {self.phone.ip}\ns=-\nc=IN IP4 {self.phone.ip}\nt=0 0\n"
               "m=audio 29998 RTP/AVP 8 0\na=sendrecv")
        for name, value in {"office": self.phone.server, "me": self.at, "n": str(self.n),
                            "user": self.phone.username, "long": "abcdefghij" * 10,
                            "sdp": sdp}.items():
            text = text.replace(f"{{{name}}}", value)
        return text

    def write(self, message, challenge=None):
        head, _, body = (message.rstrip("\n") + "\n").partition("\n\n")
        head, body = self.fill(head.rstrip("\n")), as_bytes(self.fill(body))
        signature = ""
        if challenge:
            method, uri, _ = head.split(" ", 2)
            signature = self.phone.authorization(method, uri, challenge).strip() + "\n"
        head = head.replace("{sign}\n", signature).replace("{length}", str(len(body)))
        return as_bytes(head + "\n\n") + body

    def send(self, data):
        self.sock.sendto(data, (self.phone.server, self.phone.port))

    def replies(self, timeout):
        """What comes within this time, or soon after the first one."""
        found = []
        self.sock.settimeout(timeout)
        while True:
            try:
                data = self.sock.recv(65536)
            except TimeoutError:
                return found
            reply = self.phone.parse(data.decode("utf-8", "replace"))
            check(reply and reply.status, f"this is not a reply: {data!r}")
            # After the phone has moved here, it also gets again what it has not confirmed before.
            if reply.get("call-id").startswith(f"odd-{self.n}"):
                found.append(reply)
                self.sock.settimeout(0.05)


def as_bytes(text):
    """Every line gets its whole end, and \\x07 becomes that byte."""
    data = text.replace("\n", "\r\n").encode()
    return re.sub(rb"\\x(..)", lambda byte: bytes([int(byte[1], 16)]), data)


def odd_messages(site, server, talkers):
    count = 0
    with talkers, site.sip("103") as phone:
        for name, codes, has, message in cases():
            count += 1
            with Sender(phone, 2 * count) as sender:
                last = None
                for code in codes:
                    sender.send(sender.write(message, last))
                    # 100 says only that the real reply comes later.
                    got = [r for r in sender.replies(0.3) if r.status != 100]
                    statuses = [r.status for r in got] or [0]
                    check(statuses == [code], f"{name}: the replies are {statuses}, not {code}")
                    last = got[0] if got else None
                    sender.n += 1
                sender.n -= 1
                lines = [f"{name}: {value}".lower() for name, value in last.headers] if last \
                    else []
                for wanted in has:
                    wanted = sender.fill(wanted)
                    check(any(wanted.lower() in line for line in lines),
                          f"{name}: no {wanted!r} in {lines}")
        check(count >= 49, f"the RFC has 49 cases, and there are {count}")
        works_as_before(site, server)
    return f"{count} messages. Meanwhile\n{talkers.heard}"


def works_as_before(site, server):
    # The two that talk, once a call that nobody has confirmed is over.
    wait_until(lambda: server.status()["legs"] == 2, 40, "only one call to be left")
    with site.sip("103", register=True) as caller, site.sip("104", register=True):
        got = caller.invite("104")
        check(got.answered, f"103 could not call 104: {got}")


def flood(phone, server, next_packet, is_over, rest=0):
    """Send from 20 sockets, with this rest after every 100 packets. Returns how many packets, how
    many replies, and how much the memory has grown."""
    before = server.status()["memory_kb"]
    senders = [Sender(phone, n) for n in range(20)]
    for sender in senders:
        sender.sock.setblocking(False)
    sent = heard = 0
    while not is_over(sent):
        sender = senders[sent % len(senders)]
        try:
            sender.send(next_packet(sender, sent))
        except BlockingIOError:
            time.sleep(0.001)
        except OSError as e:  # larger than any packet can be
            check(e.errno == 90, str(e))
        sent += 1
        if rest and sent % 100 == 0:
            time.sleep(rest)
        try:
            heard += bool(sender.sock.recv(65536))
        except BlockingIOError:
            pass
    for sender in senders:
        sender.sock.close()
    grown = server.status()["memory_kb"] - before
    check(grown <= MOST_KB, f"{sent} packets have made the memory grow by {grown} KB")
    return sent, heard, grown


def nonsense(site, server, talkers):
    """Good messages that are spoilt, and bytes without any sense."""
    seed = random.randrange(1 << 32)
    chance = random.Random(seed)
    with talkers, site.sip("103") as phone:
        with Sender(phone, 1) as sender:
            good = [sender.write(message) for *_, message in cases()]

        def next_packet(*_):
            if chance.random() < 0.1:
                return chance.randbytes(chance.randrange(1500))
            message = chance.choice(good)
            for _ in range(chance.randrange(1, 5)):
                start = chance.randrange(len(message) + 1)
                end = start + chance.choice([0, 1, 40])
                message = message[:start] + chance.choice([b"", *NASTY]) + message[end:]
            return message

        end = time.monotonic() + FLOOD_SECONDS
        sent, heard, grown = flood(phone, server, next_packet, lambda _: time.monotonic() > end)
        works_as_before(site, server)
    return (f"{sent} packets (seed {seed}), {heard} replies, {grown} KB more memory. Meanwhile\n"
            f"{talkers.heard}")


def without_signature(site, server, talkers):
    """Each one gets a challenge, and nothing may be kept of it."""
    message = next(message for name, *_, message in cases() if name == "3.3.15")
    with talkers, site.sip("103") as phone:
        def next_packet(sender, n):
            sender.n = n
            return sender.write(message)

        # Without a rest, most of them are lost before the engine can read them.
        sent, heard, grown = flood(phone, server, next_packet, lambda sent: sent == REQUESTS, 0.01)
        check(heard > REQUESTS / 2, f"only {heard} replies, so it has not seen many of them")
        check(server.status()["legs"] == 2, f"{server.status()['legs']} legs, although one calls")
        works_as_before(site, server)
    return (f"{sent} calls without a signature, {heard} replies, {grown} KB more memory. "
            f"Meanwhile\n{talkers.heard}")
