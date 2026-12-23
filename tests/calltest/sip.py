"""A small SIP phone for the checks a real phone will not make.

A phone tidies up what it is asked to dial. This one sends the exact bytes,
which is what an attacker would do, and shows every response. It can also hold
many calls at once, and treat incoming calls in any way a test needs. It sends
no audio: calls that need audio use softphone.py.
"""

import hashlib
import queue
import re
import secrets
import socket
import threading
import time
import urllib.parse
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
    notices: list = field(default_factory=list)  # progress of a transfer

    def hangup(self):
        if not self.ended.is_set():
            self.over()
            self._send("BYE")

    def over(self):
        self.ended_at = time.monotonic()
        self.ended.set()

    def transfer(self, number, replacing=None):
        """Ask the other side to call a number, or to join another of our calls."""
        uri = f"sip:{number}@{self.phone.server}"
        if replacing:
            tag = r";tag=([^;>\s]+)"
            theirs, ours = (re.search(tag, v)[1] for v in (replacing.remote, replacing.local))
            uri += "?Replaces=" + urllib.parse.quote(
                f"{replacing.id};to-tag={theirs};from-tag={ours}", safe="")
        # When a call has only just connected, Asterisk sometimes refuses with 400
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

        Asterisk can accept a transfer and only then say that it failed.
        """
        deadline = time.monotonic() + 1
        while time.monotonic() < deadline:
            for notice in self.notices[before:]:
                message = Message(notice.splitlines()[0], [])
                if message.status and message.status >= 200:
                    return [message]
            time.sleep(0.01)
        return []

    def _send(self, method, extra=""):
        head = {"from": self.local, "to": self.remote, "call-id": self.id}
        extra += f"Contact: <{self.phone.contact}>\r\n"
        attempt = self.phone.request(method, self.target, head, extra, cseq=self.cseq + 1)
        self.cseq += 2 if attempt.signed is not None else 1
        return attempt


class Incoming:
    """A call that has reached this phone and has not been answered yet."""

    def __init__(self, phone, invite):
        self.phone, self.invite = phone, invite
        self.at = time.monotonic()
        self.to = f"{invite.get('to')};tag={secrets.token_hex(6)}"
        self.cancelled = threading.Event()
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


def answer(incoming):
    incoming.answer()


def ring(incoming):
    incoming.ring()


def reject(status):
    return lambda incoming: incoming.reply(status)


def forward(contact):
    return lambda incoming: incoming.reply("302 Moved Temporarily", f"Contact: {contact}\r\n")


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

    def __init__(self, server, username="anonymous", password=None, on_call=answer, port=5060):
        self.server, self.port = server, port
        self.username, self.password = username, password
        self.on_call = on_call
        self.ip, _ = local_address_towards(server)
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind((self.ip, 0))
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
                            f"Contact: <{self.contact}>\r\nExpires: {expires}\r\n",
                            timeout=timeout)

    def invite(self, target, timeout=8, keep=False):
        """Call sip:<target>@server with the target sent exactly as given.

        An answered call is hung up straight away, unless keep is set. A call
        that gets no final answer in time is cancelled.
        """
        uri = f"sip:{target}@{self.server}"
        head = self._head(uri)
        extra = f"Contact: <{self.contact}>\r\nContent-Type: application/sdp\r\n"
        attempt = self.request("INVITE", uri, head, extra, self._sdp(), timeout)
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

    def request(self, method, uri, head, extra="", body="", timeout=5, cseq=1):
        started = time.monotonic()
        attempt = Attempt(self._transact(method, uri, head, extra, body, cseq, timeout))
        if attempt.status in (401, 407) and self.password:
            header = self._authorization(method, uri, attempt.first[-1])
            if header:
                attempt.signed = self._transact(method, uri, head, extra + header, body,
                                                cseq + 1, timeout)
        attempt.seconds = time.monotonic() - started
        return attempt

    def _authorization(self, method, uri, response):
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
                f"Via: SIP/2.0/UDP {self.local};branch={branch};rport\r\n"
                f"Max-Forwards: 70\r\nFrom: {head['from']}\r\nTo: {head['to']}\r\n"
                f"Call-ID: {head['call-id']}\r\nCSeq: {cseq} {method}\r\n"
                f"{extra}Content-Length: {len(body)}\r\n\r\n{body}").encode()

    def _send(self, data):
        self.sock.sendto(data, (self.server, self.port))

    def _transact(self, method, uri, head, extra, body, cseq, timeout):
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
            if now >= deadline:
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
                message = self._parse(self.sock.recv(65536).decode("utf-8", "replace"))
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
    def _parse(data):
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
                    incoming.cancelled.set()
        else:
            self.reply(request, "200 OK")
            if method == "BYE" and call:
                call.over()
            elif method == "NOTIFY" and call and "sipfrag" in request.get("content-type"):
                call.notices.append(request.body.strip())
