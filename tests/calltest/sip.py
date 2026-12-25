"""A small SIP phone for the checks a real phone will not make.

A phone tidies up what it is asked to dial. This one sends the exact bytes,
which is what an attacker would do, and shows every response. It can also hold
many calls at once, and treat incoming calls in any way a test needs. It sends
no audio: calls that need audio use softphone.py.
"""

import base64
import hashlib
import os
import queue
import re
import secrets
import socket
import threading
import time
import urllib.parse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field

from .softphone import PhoneError, local_address_towards


@dataclass
class Message:
    """A SIP request or response, with only the parts the tests look at."""

    start: str
    headers: list  # (lower case name, value), in order
    body: str = ""

    def get(self, name):
        return next((v for n, v in self.headers if n == name), "")

    @property
    def status(self):
        return int(self.start.split(" ")[1]) if self.start.startswith("SIP/2.0 ") else None

    @property
    def reason(self):
        return self.start.split(" ", 2)[2]

    @property
    def method(self):
        return self.start.split(" ")[0]

    def __str__(self):
        return self.start.removeprefix("SIP/2.0 ")


@dataclass
class Attempt:
    """The responses to a request: to the first try, then to the signed one.

    They are kept apart so that silence after signing in cannot be mistaken
    for the refusal that came before it.
    """

    first: list
    signed: list = None  # None when the phone had no password or no challenge
    seconds: float = 0
    call: "Call" = None  # Set when the call was answered

    @property
    def responses(self):
        return self.first if self.signed is None else self.signed

    @property
    def status(self):
        """The final status, or None if there was none."""
        last = self.responses[-1] if self.responses else None
        return last.status if last and last.status >= 200 else None

    @property
    def answered(self):
        return self.status is not None and self.status < 300

    @property
    def progress(self):
        """Ringing or early audio before the final answer."""
        return [r.status for r in self.responses if r.status in (180, 183)]

    @property
    def refused(self):
        """A clear refusal: a final error, and no sign of progress before it."""
        return self.status is not None and self.status >= 400 and not self.progress

    def __str__(self):
        def show(responses):
            return " > ".join(map(str, responses)) or "no response"
        if self.signed is None:
            return show(self.first)
        return f"{show(self.first)} > signed in > {show(self.signed)}"


@dataclass
class Call:
    """A call that is up."""

    phone: "SipPhone"
    id: str
    local: str  # our From or To value, with its tag
    remote: str
    target: str  # where to send requests
    cseq: int
    ended: threading.Event = field(default_factory=threading.Event)
    ended_at: float = None
    bye: Message = None  # what the other side ended the call with
    notices: list = field(default_factory=list)  # progress of a transfer

    def hangup(self):
        if not self.ended.is_set():
            self.over()
            self._send("BYE")

    def over(self):
        self.ended_at = time.monotonic()
        self.ended.set()

    def offer_again(self, contact):
        """Send a new offer with this address, as phones do to keep a call up or move it."""
        return self._send("INVITE", "Content-Type: application/sdp\r\n", self.phone._sdp(), contact)

    def transfer(self, number, replacing=None):
        """Ask the other side to call a number, or to join another of our calls."""
        uri = f"sip:{number}@{self.phone.server}"
        if replacing:
            tag = r";tag=([^;>\s]+)"
            theirs, ours = (re.search(tag, v)[1] for v in (replacing.remote, replacing.local))
            uri += "?Replaces=" + urllib.parse.quote(
                f"{replacing.id};to-tag={theirs};from-tag={ours}", safe="")
        # When a call has only just connected, an engine may refuse with 400
        # or 500, so ask again for a moment. Any other answer counts at once.
        deadline = time.monotonic() + 1
        while True:
            before = len(self.notices)
            attempt = self._send("REFER", f"Refer-To: <{uri}>\r\n"
                                          f"Referred-By: <{self.phone.address}>\r\n")
            if attempt.answered:
                attempt.responses.extend(self._outcome(before))
            if attempt.status not in (400, 500) or time.monotonic() > deadline:
                return attempt
            time.sleep(0.1)

    def _outcome(self, before):
        """The notice that says how a transfer went, if it comes within a second.

        An engine can accept a transfer and only then say that it failed.
        """
        deadline = time.monotonic() + 1
        while time.monotonic() < deadline:
            for notice in self.notices[before:]:
                message = Message(notice.splitlines()[0], [])
                if message.status and message.status >= 200:
                    return [message]
            time.sleep(0.01)
        return []

    def _send(self, method, extra="", body="", contact=None):
        head = {"from": self.local, "to": self.remote, "call-id": self.id}
        extra += f"Contact: <{contact or self.phone.contact}>\r\n"
        attempt = self.phone.request(method, self.target, head, extra, body, cseq=self.cseq + 1)
        self.cseq += 2 if attempt.signed is not None else 1
        return attempt


class Incoming:
    """A call that has reached this phone and has not been answered yet."""

    def __init__(self, phone, invite):
        self.phone, self.invite = phone, invite
        self.at = time.monotonic()
        self.to = f"{invite.get('to')};tag={secrets.token_hex(6)}"
        self.cancelled = threading.Event()
        self.cancel = None  # the request that stopped the ringing
        self.call = None

    def reply(self, status, extra="", body=""):
        self.phone.reply(self.invite, status, extra, body, to=self.to)

    def ring(self):
        self.reply("180 Ringing", f"Contact: <{self.phone.contact}>\r\n")

    def answer(self):
        contact = re.search(r"<([^>]+)>", self.invite.get("contact"))
        self.call = Call(self.phone, self.invite.get("call-id"), self.to,
                         self.invite.get("from"), contact[1], 1)
        self.phone.calls[self.call.id] = self.call
        self.phone.reply_with_audio(self.invite, self.to)

    @property
    def answered_elsewhere(self):
        """Whether the caller's side said so when it stopped the ringing."""
        return any(name == "reason" and re.search(r"\bSIP\s*;\s*cause\s*=\s*200\b", value)
                   for name, value in self.cancel.headers)


class Dialling:
    """A call that is being placed while the test does something else.

    Leaving the with block hangs up, whether or not anyone has answered.
    """

    def __init__(self, phone, target):
        self.started = time.monotonic()
        self._stop = threading.Event()
        self._pool = ThreadPoolExecutor(1)
        self._attempt = self._pool.submit(phone.invite, target, 30, True, self._stop)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.hang_up()
        self._pool.shutdown()

    def wait(self, timeout):
        """Wait for the final answer."""
        try:
            return self._attempt.result(timeout)
        except TimeoutError:
            raise PhoneError(f"the call had no final answer after {timeout} s") from None

    def hang_up(self):
        self._stop.set()
        attempt = self._attempt.result()
        if attempt.call:
            attempt.call.hangup()


def answer(incoming):
    incoming.answer()


def ring(incoming):
    incoming.ring()


def reject(status):
    return lambda incoming: incoming.reply(status)


def forward(uri):
    return lambda incoming: incoming.reply("302 Moved Temporarily", f"Contact: <{uri}>\r\n")


def challenge(response):
    """Return the digest challenges in a response as a list of dicts."""
    found = []
    for name, value in response.headers:
        if name in ("www-authenticate", "proxy-authenticate"):
            found.append({k.lower(): v.strip('"') for k, v in
                          re.findall(r'(\w+)=("[^"]*"|[^\s,]+)', value)})
    return found


class SipPhone:
    """One UDP socket, one user. Use it as a context manager.

    on_call decides what happens to incoming calls. The default answers them.
    """

    transport = "UDP"
    model = "Rusterisk test phone"

    def __init__(self, server, username="anonymous", password=None, on_call=answer, port=5060):
        self.server, self.port = server, port
        self.username, self.password = username, password
        self.on_call = on_call
        self.ip, _ = local_address_towards(server)
        self.sock = self._open()
        self.sock.settimeout(0.2)
        self.local = f"{self.ip}:{self.sock.getsockname()[1]}"
        self.contact = f"sip:{username}@{self.local}"
        self.address = f"sip:{username}@{server}"
        self.incoming = []
        self.calls = {}
        self._waiting = {}  # (call ID, CSeq) of a request to the queue for its responses
        self._changed = threading.Condition()
        self._closing = False
        self._reader = threading.Thread(target=self._read, daemon=True)
        self._reader.start()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        """Hang up and disconnect, without unregistering."""
        for call in list(self.calls.values()):
            call.hangup()
        self._closing = True
        self._reader.join()
        self.sock.close()

    # -- what a test can do ------------------------------------------------

    def options(self, timeout=2):
        """Any answer at all shows that SIP is being served."""
        uri = f"sip:{self.server}"
        return self._transact("OPTIONS", uri, self._head(uri), "", "", 1, timeout)

    def register(self, expires=60, timeout=5):
        """Register for a while, or for expires=0, unregister."""
        return self.request("REGISTER", f"sip:{self.server}", self._head(self.address),
                            f"Contact: <{self.contact}>\r\nExpires: {expires}\r\n"
                            f"User-Agent: {self.model}\r\n",
                            timeout=timeout)

    def dialling(self, target):
        """Start a call and carry on. Use it in a with statement."""
        return Dialling(self, target)

    def invite(self, target, timeout=8, keep=False, stop=None):
        """Call sip:<target>@server with the target sent exactly as given.

        An answered call is hung up straight away, unless keep is set. A call
        that gets no final answer in time is cancelled, and so is one that is
        still ringing when the event "stop" is set.
        """
        uri = f"sip:{target}@{self.server}"
        head = self._head(uri)
        extra = f"Contact: <{self.contact}>\r\nContent-Type: application/sdp\r\n"
        attempt = self.request("INVITE", uri, head, extra, self._sdp(), timeout, stop=stop)
        if attempt.answered:
            final = attempt.responses[-1]
            contact = re.search(r"<([^>]+)>", final.get("contact"))
            attempt.call = Call(self, head["call-id"], head["from"], final.get("to"),
                                contact[1] if contact else uri, int(final.get("cseq").split()[0]))
            self.calls[attempt.call.id] = attempt.call
            if not keep:
                attempt.call.hangup()
        return attempt

    def wait_incoming(self, count=1, timeout=5):
        """Wait until this many calls in total have reached the phone."""
        with self._changed:
            if not self._changed.wait_for(lambda: len(self.incoming) >= count, timeout):
                raise PhoneError(f"{self.username} got {len(self.incoming)} calls, not {count}")
        return self.incoming[count - 1]

    # -- requests ----------------------------------------------------------

    def _head(self, to):
        return {"from": f"<{self.address}>;tag={secrets.token_hex(6)}", "to": f"<{to}>",
                "call-id": secrets.token_hex(12)}

    def _sdp(self):
        return (f"v=0\r\no=- 1 1 IN IP4 {self.ip}\r\ns=-\r\nc=IN IP4 {self.ip}\r\n"
                "t=0 0\r\nm=audio 29998 RTP/AVP 0 8 9\r\na=sendrecv\r\n")

    def request(self, method, uri, head, extra="", body="", timeout=5, cseq=1, stop=None):
        started = time.monotonic()
        attempt = Attempt(self._transact(method, uri, head, extra, body, cseq, timeout, stop))
        if attempt.status in (401, 407) and self.password:
            header = self.authorization(method, uri, attempt.first[-1])
            if header:
                attempt.signed = self._transact(method, uri, head, extra + header, body,
                                                cseq + 1, timeout, stop)
        attempt.seconds = time.monotonic() - started
        return attempt

    def authorization(self, method, uri, response):
        hashes = {"MD5": hashlib.md5, "SHA-256": hashlib.sha256}
        for c in challenge(response):
            algorithm = c.get("algorithm", "MD5").upper()
            if algorithm not in hashes:
                continue

            def h(text, new=hashes[algorithm]):
                return new(text.encode()).hexdigest()

            ha1 = h(f"{self.username}:{c['realm']}:{self.password}")
            ha2 = h(f"{method}:{uri}")
            fields = {"username": self.username, "realm": c["realm"],
                      "nonce": c["nonce"], "uri": uri}
            if "auth" in c.get("qop", "").split(","):
                cnonce = secrets.token_hex(8)
                fields["response"] = h(f"{ha1}:{c['nonce']}:00000001:{cnonce}:auth:{ha2}")
                fields["cnonce"] = cnonce
                bare = ", qop=auth, nc=00000001"
            else:
                fields["response"] = h(f"{ha1}:{c['nonce']}:{ha2}")
                bare = ""
            if "opaque" in c:
                fields["opaque"] = c["opaque"]
            name = "Authorization" if response.status == 401 else "Proxy-Authorization"
            quoted = ", ".join(f'{k}="{v}"' for k, v in fields.items())
            return f"{name}: Digest {quoted}, algorithm={algorithm}{bare}\r\n"
        return None

    def _request(self, method, uri, head, extra, body, cseq, branch):
        return (f"{method} {uri} SIP/2.0\r\n"
                f"Via: SIP/2.0/{self.transport} {self.local};branch={branch};rport\r\n"
                f"Max-Forwards: 70\r\nFrom: {head['from']}\r\nTo: {head['to']}\r\n"
                f"Call-ID: {head['call-id']}\r\nCSeq: {cseq} {method}\r\n"
                f"{extra}Content-Length: {len(body)}\r\n\r\n{body}").encode()

    def _open(self):
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind((self.ip, 0))
        return sock

    def _send(self, data):
        self.sock.sendto(data, (self.server, self.port))

    def _receive(self):
        return self.sock.recv(65536)

    def _transact(self, method, uri, head, extra, body, cseq, timeout, stop=None):
        """Send one request and collect the responses up to the final one."""
        branch = "z9hG4bK" + secrets.token_hex(8)
        request = self._request(method, uri, head, extra, body, cseq, branch)
        key = (head["call-id"], f"{cseq} {method}")
        inbox = self._waiting[key] = queue.Queue()
        self._send(request)

        responses = []
        deadline = time.monotonic() + timeout
        interval, resend = 0.5, time.monotonic() + 0.5
        cancelled = False
        while True:
            now = time.monotonic()
            hung_up = stop and stop.is_set() and responses and not cancelled
            if now >= deadline or hung_up:
                if method != "INVITE" or cancelled or not responses:
                    return responses
                # Do not leave the far end ringing.
                self._send(self._request("CANCEL", uri, head, "", "", cseq, branch))
                cancelled, deadline = True, now + 2
            if not responses and now >= resend:
                self._send(request)
                interval *= 2
                resend = now + interval
            try:
                response = inbox.get(timeout=0.05)
            except queue.Empty:
                continue
            if method == "INVITE" and response.status >= 200:
                self._acknowledge(uri, head, response, branch, cseq)
            if cancelled:
                if response.status >= 200:
                    return responses
                continue
            if not responses or responses[-1].status != response.status:
                responses.append(response)
            if response.status >= 200:
                return responses

    def _acknowledge(self, uri, head, response, branch, cseq):
        head = dict(head, to=response.get("to"))
        if response.status < 300:
            contact = re.search(r"<([^>]+)>", response.get("contact"))
            uri = contact[1] if contact else uri
            branch = "z9hG4bK" + secrets.token_hex(8)
        self._send(self._request("ACK", uri, head, "", "", cseq, branch))

    # -- what arrives ------------------------------------------------------

    def _read(self):
        while not self._closing:
            try:
                message = self.parse(self._receive().decode("utf-8", "replace"))
            except TimeoutError:
                continue
            except OSError:
                return
            if message is None:
                continue
            if message.status is None:
                self._handle(message)
            elif waiting := self._waiting.get((message.get("call-id"), message.get("cseq"))):
                waiting.put(message)

    @staticmethod
    def parse(data):
        head, _, body = data.partition("\r\n\r\n")
        lines = head.split("\r\n")
        if not re.search(r"^SIP/2\.0 \d{3}| SIP/2\.0$", lines[0]):
            return None  # an empty keep-alive packet
        headers = []
        for line in lines[1:]:
            name, colon, value = line.partition(":")
            if colon:
                headers.append((name.strip().lower(), value.strip()))
        return Message(lines[0], headers, body)

    def reply(self, request, status, extra="", body="", to=None):
        lines = [f"SIP/2.0 {status}"]
        for name, value in request.headers:
            if name in ("via", "from", "to", "call-id", "cseq", "record-route"):
                lines.append(f"{name}: {to if name == 'to' and to else value}")
        self._send(("\r\n".join(lines) + f"\r\n{extra}Content-Length: {len(body)}"
                    f"\r\n\r\n{body}").encode())

    def reply_with_audio(self, request, to=None):
        self.reply(request, "200 OK", f"Contact: <{self.contact}>\r\n"
                   "Content-Type: application/sdp\r\n", self._sdp(), to)

    def _handle(self, request):
        method, call_id = request.method, request.get("call-id")
        call = self.calls.get(call_id)
        if method == "ACK":
            return
        if method == "INVITE" and call:
            self.reply_with_audio(request)
        elif method == "INVITE":
            if any(i.invite.get("call-id") == call_id for i in self.incoming):
                return  # sent again because our answer was slow
            # List the call before answering it. A test may look for it as soon
            # as the caller hears the answer.
            incoming = Incoming(self, request)
            self.incoming.append(incoming)
            self.on_call(incoming)
            with self._changed:
                self._changed.notify_all()
        elif method == "CANCEL":
            self.reply(request, "200 OK")
            for incoming in self.incoming:
                if incoming.invite.get("call-id") == call_id and not incoming.call:
                    incoming.reply("487 Request Terminated")
                    incoming.cancel = request
                    incoming.cancelled.set()
        else:
            self.reply(request, "200 OK")
            if method == "BYE" and call:
                call.bye = request
                call.over()
            elif method == "NOTIFY" and call and "sipfrag" in request.get("content-type"):
                call.notices.append(request.body.strip())


class EchoPhone(SipPhone):
    """Sends back all the sound that it gets.

    So the phone that it talks to hears itself, if sound gets through both ways.
    """

    def __init__(self, *args, **options):
        super().__init__(*args, **options)
        self._sound = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self._sound.bind((self.ip, 0))
        self._sound.settimeout(0.2)
        self._echo = threading.Thread(target=self._send_back, daemon=True)
        self._echo.start()

    def close(self):
        super().close()
        self._echo.join()
        self._sound.close()

    def _sdp(self):
        return super()._sdp().replace(" 29998 ", f" {self._sound.getsockname()[1]} ")

    def _send_back(self):
        while not self._closing:
            try:
                packet, sender = self._sound.recvfrom(2048)
                self._sound.sendto(packet, sender)
            except OSError:  # nothing came, or nobody is there any more
                continue


class AppPhone(SipPhone):
    """Connects as the mobile app does, with SIP over WebSocket (RFC 7118).

    It rings, but it cannot answer: that needs encrypted audio, which is what
    MobilePhone in softphone.py is for.

    While answers_checks is False, it ignores the engine when that checks the
    connection, like an app that the phone has suspended.
    """

    transport = "WS"

    def __init__(self, server, username, password, on_call=ring, port=8088,
                 answers_checks=True):
        self.answers_checks = answers_checks
        self.passed = []  # when it answered a check
        self._unread = b""
        self._sending = threading.Lock()
        super().__init__(server, username, password, on_call, port)
        self.contact += ";transport=ws"

    def _open(self):
        sock = socket.create_connection((self.server, self.port), 5)
        key = base64.b64encode(os.urandom(16)).decode()
        sock.sendall((f"GET /ws HTTP/1.1\r\nHost: {self.server}:{self.port}\r\n"
                      "Upgrade: websocket\r\nConnection: Upgrade\r\n"
                      f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
                      "Sec-WebSocket-Protocol: sip\r\n\r\n").encode())
        while b"\r\n\r\n" not in self._unread:
            data = sock.recv(65536)
            if not data:
                break
            self._unread += data
        head, _, self._unread = self._unread.partition(b"\r\n\r\n")
        if b" 101 " not in head.split(b"\r\n")[0]:
            sock.close()
            raise PhoneError(f"no WebSocket: {head[:80]!r}")
        return sock

    def _send(self, data, kind=1):
        size = len(data)
        length = bytes([0x80 | size]) if size < 126 else b"\xfe" + size.to_bytes(2)
        mask = os.urandom(4)
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        with self._sending:
            self.sock.sendall(bytes([0x80 | kind]) + length + mask + masked)

    def _receive(self):
        """The next message. Each one comes in a single frame."""
        while (frame := self._next_frame()) is None:
            data = self.sock.recv(65536)
            if not data:
                raise ConnectionError("the engine closed the connection")
            self._unread += data
        kind, data = frame
        if kind == 9:  # ping
            self._send(data, 10)
        return data if kind in (1, 2) else b""

    def _handle(self, request):
        if request.method == "OPTIONS":
            if not self.answers_checks:
                return
            self.passed.append(time.monotonic())
        super()._handle(request)

    def _next_frame(self):
        data = self._unread
        if len(data) < 2:
            return None
        size, start = data[1] & 0x7F, 2
        if size >= 126:
            start = 4 if size == 126 else 10
            if len(data) < start:
                return None
            size = int.from_bytes(data[2:start])
        if len(data) < start + size:
            return None
        self._unread = data[start + size:]
        return data[0] & 0x0F, data[start:start + size]
