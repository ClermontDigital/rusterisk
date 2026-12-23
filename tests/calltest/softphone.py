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
    """

    def __init__(self, name, workdir, server, source, username=None, password=None):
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
        self.ip, self.interface = local_address_towards(server)
        self.sip_port = 15060 + slot
        self.control_port = 14000 + slot
        self.rtp_port = 20000 + slot * 20
        self.wav = os.path.join(self.dir, "heard.wav")
        self.events = []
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

        # The account is added over the control connection, not from the
        # accounts file, so that no registration event can be missed.
        register = 60 if self.password else 0
        secret = f';auth_pass="{self.password}"' if self.password else ""
        self.command("uanew", f"<sip:{self.username}@{self.server};transport=udp>"
                              f";regint={register};answermode=auto{secret}")
        return self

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


def place_call(caller, callee, number, tones, seconds=4.0, port=None):
    """Call, talk for a while, hang up, and measure both recordings.

    tones is (what the caller should send, what the callee should send). It is
    given separately from the phones' real sources so that tests can use a
    faulty phone. Returns what the caller heard and what the callee heard.
    """
    for phone in (caller, callee):
        if os.path.exists(phone.wav):
            os.remove(phone.wav)
    from_caller, from_callee = caller.mark(), callee.mark()

    caller.dial(number, port)
    result = caller.wait("CALL_ESTABLISHED", "CALL_CLOSED", since=from_caller, timeout=15)
    if result["type"] == "CALL_CLOSED":
        raise PhoneError(f"call from {caller.name} to {number} was not answered: "
                         f"{result.get('param')}")
    callee.wait("CALL_ESTABLISHED", since=from_callee, timeout=5)

    started = time.monotonic()
    time.sleep(seconds)
    dropped = [p.name for p, m in ((caller, from_caller), (callee, from_callee))
               if p.seen("CALL_CLOSED", since=m)]
    if dropped:
        raise PhoneError(f"the call dropped early on {', '.join(dropped)}")
    talked = time.monotonic() - started

    caller.hangup()
    caller.wait("CALL_CLOSED", since=from_caller, timeout=5)
    callee.wait("CALL_CLOSED", since=from_callee, timeout=5)

    sent_by_caller, sent_by_callee = tones
    return (
        Side(caller.name, sent_by_callee, sent_by_caller, talked, _finished(caller.wav)),
        Side(callee.name, sent_by_caller, sent_by_callee, talked, _finished(callee.wav)),
    )


def _finished(path, timeout=3):
    """Measure a recording once baresip has written its final header."""
    deadline = time.monotonic() + timeout
    previous = None
    while time.monotonic() < deadline:
        heard = audio.measure(path)
        if previous and heard.recorded == previous.recorded:
            return heard
        previous = heard
        time.sleep(0.1)
    return previous
