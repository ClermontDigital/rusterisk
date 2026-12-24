"""Drive baresip as a softphone that plays a tone and records what it hears."""

import json
import os
import re
import socket
import struct
import subprocess
import threading
import time
from dataclasses import dataclass

from . import audio

MODULES = "/usr/lib/baresip/modules"
CONTROL_TIMEOUT = 10

# Phones in one container must not share ports. Each gets a block of its own.
_next_slot = 0
_slot_lock = threading.Lock()


class PhoneError(Exception):
    """A phone did not do what the test needed it to do."""


def local_address_towards(host):
    """Return this container's address and interface on the way to a host."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.connect((host, 9))
        address = s.getsockname()[0]
    import fcntl
    for _, name in socket.if_nameindex():
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            try:
                raw = fcntl.ioctl(s.fileno(), 0x8915, struct.pack("256s", name.encode()))
            except OSError:
                continue
        if socket.inet_ntoa(raw[20:24]) == address:
            return address, name
    raise PhoneError(f"no interface has the address {address}")


class Softphone:
    """One baresip process.

    source is what the phone sends: a frequency in Hz, "silence" (packets that
    carry silence), "none" (no packets at all), or ("tone-stops", hz, seconds).
    manual phones ring until told to answer. register is how long to stay
    registered, in seconds: baresip renews shortly before that.
    """

    modules = ()
    settings = ""

    def __init__(self, name, workdir, server, source, username=None, password=None,
                 manual=False, register=60):
        global _next_slot
        with _slot_lock:
            slot = _next_slot
            _next_slot += 1
        self.name = name
        self.dir = os.path.join(workdir, f"phone-{name}")
        self.server = server
        self.source = source
        self.username = username or name
        self.password = password
        self.manual = manual
        self.register = register
        self.ip, self.interface = local_address_towards(server)
        self.sip_port = 15060 + slot
        self.control_port = 14000 + slot
        self.rtp_port = 20000 + slot * 20
        self.wav = os.path.join(self.dir, "heard.wav")
        self.events = []
        self.since = 0  # where the events of the current call begin
        self._changed = threading.Condition()
        self._process = None
        self._control = None

    def _source_line(self):
        if isinstance(self.source, int):
            return f"ausine,{self.source}"
        if self.source == "none":
            return "aubridge,nothing-connected"
        path = os.path.join(self.dir, "source.wav")
        if self.source == "silence":
            audio.write_tone(path, None, 0, 60)
        else:
            _, freq, seconds = self.source
            audio.write_tone(path, freq, seconds, 60)
        return f"aufile,{path}"

    def start(self):
        self.launch()
        self.sign_in()
        return self

    def launch(self):
        """Start baresip, without an account yet."""
        os.makedirs(self.dir, exist_ok=True)
        rate = 48000 if isinstance(self.source, int) else 8000
        # audio_path points nowhere on purpose. baresip plays ringback and busy
        # sounds through the same device as the call, which would overwrite the
        # recording.
        config = f"""
sip_listen {self.ip}:{self.sip_port}
net_interface {self.interface}
rtp_ports {self.rtp_port}-{self.rtp_port + 19}
ctrl_tcp_listen 127.0.0.1:{self.control_port}
audio_path /does/not/exist
audio_source {self._source_line()}
audio_player aufile,{self.wav}
audio_alert aufile,{self.dir}/alert.wav
ausrc_srate {rate}
ausrc_channels 1
auplay_srate 8000
auplay_channels 1
module_path {MODULES}
{self.settings}
{"".join(f"module {name}.so{chr(10)}" for name in self.modules)}
module g722.so
module g711.so
module ausine.so
module aufile.so
module aubridge.so
module_app menu.so
module_app ctrl_tcp.so
statmode_default off
"""
        with open(os.path.join(self.dir, "config"), "w") as f:
            f.write(config)
        for unused in ("accounts", "contacts"):
            open(os.path.join(self.dir, unused), "w").close()
        self._log = open(os.path.join(self.dir, "baresip.log"), "w")
        self._process = subprocess.Popen(
            ["baresip", "-v", "-s", "-f", self.dir],
            stdin=subprocess.DEVNULL, stdout=self._log, stderr=subprocess.STDOUT)
        self._connect()
        threading.Thread(target=self._read_events, daemon=True).start()

    def sign_in(self):
        # The account is added over the control connection, not from the
        # accounts file, so that no registration event can be missed.
        self.command("uanew", self._account())
        # Whoever calls this phone before it has the account gets a 404. This is the first command
        # on the connection, so the first response is about it.
        response = self._first_response()
        if not response.get("ok"):
            raise PhoneError(f"phone {self.name}: no account: {response.get('data')}")

    def _first_response(self, timeout=10):
        deadline = time.monotonic() + timeout
        with self._changed:
            while True:
                for event in self.events:
                    if event.get("response"):
                        return event
                left = deadline - time.monotonic()
                if left <= 0:
                    raise PhoneError(f"phone {self.name}: did not say whether it has the account")
                self._changed.wait(left)

    def _account(self):
        register = self.register if self.password else 0
        mode = "manual" if self.manual else "auto"
        secret = f';auth_pass="{self.password}"' if self.password else ""
        return (f"<sip:{self.username}@{self.server};transport=udp>"
                f";regint={register};answermode={mode}{secret}")

    def _connect(self):
        deadline = time.monotonic() + CONTROL_TIMEOUT
        while True:
            if self._process.poll() is not None:
                raise PhoneError(f"phone {self.name}: baresip exited at start, see its log")
            try:
                self._control = socket.create_connection(("127.0.0.1", self.control_port), 1)
                self._control.settimeout(None)
                return
            except OSError:
                if time.monotonic() > deadline:
                    raise PhoneError(f"phone {self.name}: no control connection") from None
                time.sleep(0.05)

    def _read_events(self):
        buffer = b""
        while True:
            try:
                data = self._control.recv(65536)
            except OSError:
                return
            if not data:
                return
            buffer += data
            while match := re.match(rb"(\d+):", buffer):
                end = match.end() + int(match[1])
                if len(buffer) < end + 1:
                    break
                message = json.loads(buffer[match.end():end])
                buffer = buffer[end + 1:]
                message["at"] = time.monotonic()
                with self._changed:
                    self.events.append(message)
                    self._changed.notify_all()

    def command(self, name, params=None):
        message = {"command": name}
        if params:
            message["params"] = params
        body = json.dumps(message).encode()
        self._control.sendall(b"%d:%s," % (len(body), body))

    def mark(self):
        """A position in the event list, to wait for events after it."""
        with self._changed:
            return len(self.events)

    def seen(self, *types, since=0):
        with self._changed:
            return [e for e in self.events[since:] if e.get("type") in types]

    def wait(self, *types, since=0, timeout=10):
        deadline = time.monotonic() + timeout
        with self._changed:
            while True:
                for event in self.events[since:]:
                    if event.get("type") in types:
                        return event
                left = deadline - time.monotonic()
                if left <= 0:
                    got = [e["type"] for e in self.events[since:] if "type" in e]
                    raise PhoneError(f"phone {self.name}: waited {timeout} s for "
                                     f"{' or '.join(types)}, saw {got or 'nothing'}")
                self._changed.wait(left)

    def wait_registered(self, timeout=10):
        event = self.wait("REGISTER_OK", "REGISTER_FAIL", timeout=timeout)
        if event["type"] == "REGISTER_FAIL":
            raise PhoneError(f"phone {self.name}: registration refused: {event.get('param')}")

    def dial(self, number, port=None):
        host = f"{self.server}:{port}" if port else self.server
        self.command("dial", f"sip:{number}@{host}")

    def answer(self):
        self.command("accept")

    def hangup(self):
        self.command("hangup")

    def stop(self):
        if self._control:
            self._control.close()
        if self._process and self._process.poll() is None:
            self._process.terminate()
            try:
                self._process.wait(3)
            except subprocess.TimeoutExpired:
                self._process.kill()
                self._process.wait()

    def __enter__(self):
        return self.start()

    def __exit__(self, *_):
        self.stop()


class MobilePhone(Softphone):
    """Connects as the mobile app does: SIP over WebSocket, encrypted audio, ICE.

    baresip differs from the app in two ways, and a small relay in this process
    hides both. It always asks for the path "/", while Asterisk serves "/ws".
    And it opens a new connection to the address in Asterisk's Contact header,
    where the app keeps using the one it has.
    """

    modules = ("dtls_srtp", "ice", "srtp")
    settings = "rtcp_mux yes"

    def __init__(self, *args, websocket_port=8088, **options):
        super().__init__(*args, **options)
        self._websocket = (self.server, websocket_port)
        self._relay = socket.create_server((self.ip, 0))
        self._links = []

    def launch(self):
        threading.Thread(target=self._accept, daemon=True).start()
        super().launch()

    def stop(self):
        super().stop()
        self._relay.close()
        for link in self._links:
            link.close()

    def _account(self):
        here = f"{self.ip}:{self._relay.getsockname()[1]};transport=ws"
        return (super()._account().replace(f"{self.server};transport=udp", here)
                + f';outbound="sip:{here}";mediaenc=dtls_srtp;medianat=ice')

    def _accept(self):
        while True:
            try:
                phone, _ = self._relay.accept()
                asterisk = socket.create_connection(self._websocket)
            except OSError:
                return
            self._links += [phone, asterisk]
            for source, sink, change in ((phone, asterisk, self._fix_path),
                                         (asterisk, phone, self._fix_contacts)):
                threading.Thread(target=self._pass_on, args=(source, sink, change),
                                 daemon=True).start()

    def _pass_on(self, source, sink, change):
        try:
            for data in change(source):
                sink.sendall(data)
        except (OSError, EOFError):
            pass
        for end in (source, sink):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    @staticmethod
    def _fix_path(phone):
        yield phone.recv(65536).replace(b"GET / HTTP", b"GET /ws HTTP", 1)
        while data := phone.recv(65536):
            yield data

    def _fix_contacts(self, asterisk):
        """Point Contact headers at this relay, one WebSocket frame at a time."""
        stream = asterisk.makefile("rb")

        def read(count):
            data = stream.read(count)
            if len(data) < count:
                raise EOFError
            return data

        for line in stream:
            yield line
            if line == b"\r\n":
                break
        theirs = b"%s:%d" % (self._websocket[0].encode(), self._websocket[1])
        ours = b"%s:%d" % (self.ip.encode(), self._relay.getsockname()[1])
        while True:
            kind, size = read(2)
            if size == 126:
                size = int.from_bytes(read(2))
            elif size == 127:
                size = int.from_bytes(read(8))
            text = re.sub(rb"(\nContact: *<sip:[^>]*?)" + re.escape(theirs),
                          rb"\g<1>" + ours, read(size))
            length = bytes([len(text)]) if len(text) < 126 else b"\x7e" + len(text).to_bytes(2)
            yield bytes([kind]) + length + text


@dataclass
class Side:
    """What one phone heard during a call, against what it should have heard."""

    listener: str
    expected: int
    unwanted: int
    call_seconds: float
    heard: audio.Heard

    MIN_SHARE = 0.8
    MAX_UNWANTED = 0.1

    @property
    def share(self):
        return self.heard.seconds[self.expected] / self.call_seconds

    @property
    def ok(self):
        unwanted = self.heard.seconds[self.unwanted] / self.call_seconds
        return self.share >= self.MIN_SHARE and unwanted <= self.MAX_UNWANTED

    def __str__(self):
        return (f"{self.listener} heard {self.expected} Hz for {self.share:.0%} of "
                f"{self.call_seconds:.1f} s"
                + ("" if self.ok else
                   f" (needs {self.MIN_SHARE:.0%}; {self.unwanted} Hz for "
                   f"{self.heard.seconds[self.unwanted]:.1f} s, "
                   f"any sound for {self.heard.loud:.1f} s)"))


def connect(caller, callee, number, port=None, before_answer=None, after_dial=None):
    """Make a call, and return once both phones say it is up and audio arrives.

    A manual callee is answered once it rings. after_dial runs while the call is
    being set up, and before_answer just before a manual callee answers.
    """
    for phone in (caller, callee):
        phone.since = phone.mark()
        if os.path.exists(phone.wav):
            os.remove(phone.wav)
    caller.dial(number, port)
    if after_dial:
        after_dial()
    if callee.manual:
        callee.wait("CALL_INCOMING", since=callee.since, timeout=5)
        if before_answer:
            before_answer()
        callee.answer()
    result = caller.wait("CALL_ESTABLISHED", "CALL_CLOSED", since=caller.since, timeout=15)
    if result["type"] == "CALL_CLOSED":
        raise PhoneError(f"call from {caller.name} to {number} was not answered: "
                         f"{result.get('param')}")
    callee.wait("CALL_ESTABLISHED", since=callee.since, timeout=5)
    wait_for_audio(caller, callee)


def wait_for_audio(*phones, limit=2):
    """Encrypted calls need a moment before audio flows.

    A phone that gets none by the limit is not reported here: measuring what it
    heard does that, and says more.
    """
    for phone in phones:
        try:
            phone.wait("CALL_RTPESTAB", since=phone.since, timeout=limit)
        except PhoneError:
            pass


def talk(seconds, *phones):
    """Keep a call up, and make sure that nobody drops out of it."""
    started = time.monotonic()
    time.sleep(seconds)
    dropped = [p.name for p in phones if p.seen("CALL_CLOSED", since=p.since)]
    if dropped:
        raise PhoneError(f"the call dropped early on {', '.join(dropped)}")
    return time.monotonic() - started


def end_call(first, second, tones, talked):
    """Hang up on the first phone, and measure what each heard while talking.

    tones is (what the first should send, what the second should send). It is
    given separately from the phones' real sources so that tests can use a
    faulty phone.
    """
    first.hangup()
    for phone in (first, second):
        phone.wait("CALL_CLOSED", since=phone.since, timeout=5)
        wait_for_recording(phone.wav)
    sent_by_first, sent_by_second = tones
    return (
        Side(first.name, sent_by_second, sent_by_first, talked,
             audio.measure(first.wav, last=talked)),
        Side(second.name, sent_by_first, sent_by_second, talked,
             audio.measure(second.wav, last=talked)),
    )


def place_call(caller, callee, number, tones, seconds=4.0, port=None, **hooks):
    """Call, talk for a while, hang up, and measure both recordings."""
    connect(caller, callee, number, port, **hooks)
    return end_call(caller, callee, tones, talk(seconds, caller, callee))


def wait_for_recording(path, timeout=3):
    """Wait until baresip has written the final header of a recording."""
    deadline = time.monotonic() + timeout
    previous = None
    while time.monotonic() < deadline:
        recorded = audio.measure(path, last=0).recorded
        if recorded and recorded == previous:
            return
        previous = recorded
        time.sleep(0.05)
