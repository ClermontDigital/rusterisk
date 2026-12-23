"""A very small SIP client for the checks a real phone will not make.

A phone tidies up what it is asked to dial. This client sends the exact bytes,
which is what an attacker would do, and shows every response.
"""

import hashlib
import re
import secrets
import socket
import time
from dataclasses import dataclass

from .softphone import local_address_towards


@dataclass
class Response:
    status: int
    reason: str
    headers: list  # (lower case name, value), in order

    def get(self, name):
        return next((v for n, v in self.headers if n == name), None)

    def __str__(self):
        return f"{self.status} {self.reason}"


@dataclass
class Attempt:
    """The responses to a request: to the first try, then to the signed one.

    They are kept apart so that silence after signing in cannot be mistaken
    for the refusal that came before it.
    """

    first: list
    signed: list = None  # None when the client had no password or no challenge

    @property
    def responses(self):
        return self.first if self.signed is None else self.signed

    @property
    def final(self):
        last = self.responses[-1] if self.responses else None
        return last if last and last.status >= 200 else None

    @property
    def answered(self):
        return self.final is not None and self.final.status < 300

    @property
    def rang(self):
        return any(r.status in (180, 183) for r in self.responses)

    @property
    def refused(self):
        """A clear refusal: a final error, and no sign of progress before it."""
        return self.final is not None and self.final.status >= 400 and not self.rang

    def __str__(self):
        def show(responses):
            return " > ".join(map(str, responses)) or "no response"
        if self.signed is None:
            return show(self.first)
        return f"{show(self.first)} > signed in > {show(self.signed)}"


def challenge(response):
    """Return the digest challenges in a response as a list of dicts."""
    found = []
    for name, value in response.headers:
        if name in ("www-authenticate", "proxy-authenticate"):
            found.append({k.lower(): v.strip('"') for k, v in
                          re.findall(r'(\w+)=("[^"]*"|[^\s,]+)', value)})
    return found


class SipClient:
    """One UDP socket, one user. Use it as a context manager."""

    def __init__(self, server, username="anonymous", password=None, port=5060):
        self.server, self.port = server, port
        self.username, self.password = username, password
        self.ip, _ = local_address_towards(server)
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind((self.ip, 0))
        self.local = f"{self.ip}:{self.sock.getsockname()[1]}"
        self.cseq = 0

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.sock.close()

    # -- requests ----------------------------------------------------------

    def options(self, timeout=2):
        """Any answer at all shows that SIP is being served."""
        head = self._dialog(f"sip:{self.server}", None)
        responses = self._transact("OPTIONS", f"sip:{self.server}", head, "", timeout)
        return responses[-1] if responses else None

    def register(self, expires=60, timeout=5):
        """Register for a while, or for expires=0, unregister."""
        me = f"sip:{self.username}@{self.server}"
        uri = f"sip:{self.server}"
        head = self._dialog(me, f"<{me}>")
        extra = (f"Contact: <sip:{self.username}@{self.local}>\r\n"
                 f"Expires: {expires}\r\n")
        return self._authenticated("REGISTER", uri, head, extra, "", timeout)

    def invite(self, target, timeout=8):
        """Call sip:<target>@server with the target sent exactly as given.

        If the call is answered it is hung up straight away. If it gets no
        final answer in time it is cancelled.
        """
        uri = f"sip:{target}@{self.server}"
        head = self._dialog(f"sip:{self.username}@{self.server}", f"<{uri}>")
        sdp = (f"v=0\r\no=- 1 1 IN IP4 {self.ip}\r\ns=-\r\nc=IN IP4 {self.ip}\r\n"
               "t=0 0\r\nm=audio 29998 RTP/AVP 0 8 9\r\na=sendrecv\r\n")
        extra = (f"Contact: <sip:{self.username}@{self.local}>\r\n"
                 "Content-Type: application/sdp\r\n")
        return self._authenticated("INVITE", uri, head, extra, sdp, timeout)

    # -- the protocol ------------------------------------------------------

    def _dialog(self, me, to):
        return {"from": f"<{me}>;tag={secrets.token_hex(6)}",
                "to": to or f"<{me}>",
                "call-id": secrets.token_hex(12)}

    def _authenticated(self, method, uri, head, extra, body, timeout):
        first = self._transact(method, uri, head, body, timeout, extra)
        if not first or first[-1].status not in (401, 407) or not self.password:
            return Attempt(first)
        header = self._authorization(method, uri, first[-1])
        if header is None:
            return Attempt(first)
        return Attempt(first, self._transact(method, uri, head, body, timeout, extra + header))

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

    def _request(self, method, uri, head, body, extra, branch, cseq):
        return (f"{method} {uri} SIP/2.0\r\n"
                f"Via: SIP/2.0/UDP {self.local};branch={branch};rport\r\n"
                f"Max-Forwards: 70\r\nFrom: {head['from']}\r\nTo: {head['to']}\r\n"
                f"Call-ID: {head['call-id']}\r\nCSeq: {cseq} {method}\r\n"
                f"{extra}Content-Length: {len(body)}\r\n\r\n{body}").encode()

    def _send(self, data):
        self.sock.sendto(data, (self.server, self.port))

    def _transact(self, method, uri, head, body, timeout, extra=""):
        self.cseq += 1
        cseq, branch = self.cseq, "z9hG4bK" + secrets.token_hex(8)
        request = self._request(method, uri, head, body, extra, branch, cseq)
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
                self._send(self._request("CANCEL", uri, head, "", "", branch, cseq))
                cancelled, deadline = True, now + 2
            if not responses and now >= resend:
                self._send(request)
                interval *= 2
                resend = now + interval
            self.sock.settimeout(0.05)
            try:
                data = self.sock.recv(65536).decode("utf-8", "replace")
            except TimeoutError:
                continue
            response = self._parse(data)
            if response is None or response.get("cseq") != f"{cseq} {method}":
                continue
            if method == "INVITE" and response.status >= 200:
                self._acknowledge(uri, head, response, branch, cseq)
            if cancelled:
                return responses
            if not responses or responses[-1].status != response.status:
                responses.append(response)
            if response.status >= 200:
                return responses

    def _acknowledge(self, uri, head, response, branch, cseq):
        head = dict(head, to=response.get("to"))
        if response.status >= 300:
            self._send(self._request("ACK", uri, head, "", "", branch, cseq))
            return
        contact = re.search(r"<([^>]+)>", response.get("contact") or "")
        target = contact[1] if contact else uri
        new = "z9hG4bK" + secrets.token_hex(8)
        self._send(self._request("ACK", target, head, "", "", new, cseq))
        self._transact("BYE", target, head, "", 2)

    def _parse(self, data):
        start, _, rest = data.partition("\r\n")
        headers = []
        for line in rest.partition("\r\n\r\n")[0].split("\r\n"):
            name, colon, value = line.partition(":")
            if colon:
                headers.append((name.strip().lower(), value.strip()))
        if match := re.match(r"SIP/2\.0 (\d{3}) ?(.*)", start):
            return Response(int(match[1]), match[2], headers)
        # A request from the far end, such as a keep-alive check. Accept it.
        if start and not start.startswith("ACK"):
            keep = [f"{n}: {v}" for n, v in headers
                    if n in ("via", "from", "to", "call-id", "cseq")]
            self._send(("SIP/2.0 200 OK\r\n" + "\r\n".join(keep)
                        + "\r\nContent-Length: 0\r\n\r\n").encode())
        return None
