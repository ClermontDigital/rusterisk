"""Phones that other people have written, because our own ones make the same mistakes as the engine.

Rsip is made of the library rsipstack, see tests/stand_ins/rsip. Sipp runs SIPp, a tool for tests,
with our own scenarios from tests/stand_ins/sipp. Both send back all sound that they hear. So the
softphone that talks to them has to hear itself.
"""

import os
import re
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from .audio import TONE_A, TONE_B, measure
from .link import Server
from .results import WORK, check, run, wait_until
from .site import Site, engine, sip_answers
from .softphone import PhoneError, Side, local_address_towards, talk, wait_for_recording
from .tests import AT_ONCE

NUMBERS = {str(number): 1 for number in (101, 102, 121, 122, 131, 132, 141, 142, 151, 152, 161, 162,
                                         171, 172, 181, 182)}
SCENARIOS = "/opt/stand_ins/sipp"
GIVES_UP = 32  # seconds until a 200 without an ACK ends the call
PACKETS = 50  # in a second


def everything():
    site = Site.load()
    wait_until(sip_answers, 10, "the engine to answer SIP")
    with Server.when_it_lets_us_in() as server:
        with ThreadPoolExecutor(10) as pool:
            for test, function, *args in (
                    ("t1", library_holds, site, "101", "102"),
                    ("t2", library_is_held, site, "121", "122"),
                    ("t3", caller, site, "131", "132", "late_offer"),
                    ("t4", no_ack, site, "141", "142"),
                    ("t5", caller, site, "151", "152", "odd_headers"),
                    ("t6", callee, site, "161", "162", "answers_at_once"),
                    ("t7", callee, site, "171", "172", "answers_early"),
                    ("t9", libraries_change_codecs, site, "181", "182")):
                pool.submit(run, test, function, *args)
        run("t8", nothing_left, server)


def nothing_left(server):
    wait_until(lambda: server.status()["legs"] == 0, 5, "all legs to be gone")


class StandIn:
    """A program of others that plays the phone of this extension."""

    def __init__(self, site, number):
        login = site.devices[number]["desk"]
        self.number = number
        self.username, self.password = login["username"], login["password"]
        self.server = engine()
        self.ip, _ = local_address_towards(self.server)
        self.dir = f"{WORK}/stand-in-{number}"
        os.makedirs(self.dir)
        self.process = None

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.process and self.process.poll() is None:
            self.process.kill()
            self.process.wait()


class Rsip(StandIn):
    """See the top of tests/stand_ins/rsip/src/main.rs for what it can be told, and what it says."""

    def __enter__(self):
        self.lines, self._changed = [], threading.Condition()
        with open(f"{self.dir}/errors.log", "w") as errors:
            self.process = subprocess.Popen(
                ["rsip", self.ip, self.server, self.username], text=True, stderr=errors,
                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                env=os.environ | {"RSIP_PASSWORD": self.password})
        threading.Thread(target=self._read, daemon=True).start()
        self.wait("signed in")
        return self

    def _read(self):
        for line in self.process.stdout:
            with self._changed:
                self.lines.append(line.strip())
                self._changed.notify_all()

    def wait(self, *starts, timeout=5):
        """The first line that begins with one of these, since the last one that this returned."""
        def find():
            return next((n for n, line in enumerate(self.lines) if line.startswith(starts)), None)
        with self._changed:
            if self._changed.wait_for(lambda: find() is not None, timeout):
                place = find()
                line, self.lines = self.lines[place], self.lines[place + 1:]
                return line
        with open(f"{self.dir}/errors.log") as errors:
            raise PhoneError(f"{self.number} did not say {starts} for {timeout} s, only "
                             f"{self.lines}\n{errors.read()[-500:]}")

    def tell(self, order, *starts):
        self.process.stdin.write(order + "\n")
        self.process.stdin.flush()
        return self.wait(*starts, timeout=15)

    def heard(self):
        """How many packets of the other side have come since the last time."""
        right, strays = map(int, self.tell("heard", "heard ").split()[1:])
        check(not strays, f"{strays} packets came from somewhere else")
        return right

    def heard_for(self, seconds):
        self.heard()
        time.sleep(seconds)
        return self.heard()


def is_up(rsip, when, seconds=2):
    count = rsip.heard_for(seconds)
    check(count > 0.9 * PACKETS * seconds, f"{when}, it heard {count} packets in {seconds} s")


def change(rsip, order, *codecs):
    """The answer to it has to name exactly these codecs, if there are any here."""
    got = rsip.tell(order, "changed")
    wanted = " ".join(["changed 200", *codecs])
    check(got == wanted if codecs else got.startswith(wanted), f"{order}: {got}, not {wanted}")


def changes_codec(rsip, phone, *codecs):
    """The engine exchanges the two kinds of G.711, so the softphone hears nothing of it."""
    since = phone.mark()
    for codec in codecs:
        change(rsip, f"only {codec}", codec)
        time.sleep(0.5)  # for what was on its way
        is_up(rsip, f"after the change to codec {codec}")
    asked = len(phone.seen("CALL_REMOTE_SDP", since=since))
    check(asked == 0, f"{phone.name} was asked {asked} times")


def end(phone, by):
    """The other side has hung up at this time. The phone has to know, and must have heard itself
    until then, since the last thing that happened."""
    at = phone.wait("CALL_CLOSED", since=phone.since, timeout=5)["at"]
    check(at - by < AT_ONCE, f"{phone.name} heard only after {at - by:.1f} s that the call is over")
    return hears_itself(phone)


def hears_itself(phone, seconds=2.0):
    wait_for_recording(phone.wav)
    # The end of a recording can be the moment in which both hang up.
    heard = Side(phone.name, TONE_A, TONE_B, seconds, measure(phone.wav, last=seconds, until=0.2))
    check(heard.ok, str(heard))
    return str(heard)


def library_holds(site, number, other):
    """t1."""
    with site.phone(number, TONE_A) as phone, Rsip(site, other) as rsip:
        phone.wait_registered()
        phone.since = phone.mark()
        got = rsip.tell(f"call {number}", "talking", "refused")
        check(got == "talking", f"{other} calls {number} and is {got}")
        is_up(rsip, "after the answer")
        for order in ("hold", "resume"):
            change(rsip, order)
            time.sleep(0.5)  # for what was on its way
            if order == "hold":
                count = rsip.heard_for(2)
                check(count == 0, f"it is on hold, and {count} packets came")
        is_up(rsip, "after the hold", 3)
        changes_codec(rsip, phone, "0", "8", "0")
        started = time.monotonic()
        rsip.tell("hang up", "ended")
        return end(phone, started)


def library_is_held(site, number, other):
    """t2."""
    with site.phone(number, TONE_A) as phone, Rsip(site, other) as rsip:
        phone.wait_registered()
        phone.since = phone.mark()
        phone.dial(other)
        rsip.wait("talking")
        phone.wait("CALL_ESTABLISHED", since=phone.since, timeout=5)
        is_up(rsip, "after the answer")
        for command in ("hold", "resume"):
            phone.command(command)
            talk(2, phone)
        # The engine does not have to say anything here, but if it does, the library has to agree.
        told = [line for line in rsip.lines if line.startswith("other side")]
        is_up(rsip, "after the hold", 3)
        # The softphone likes 0 best, so that is what both have now.
        changes_codec(rsip, phone, "8", "0", "8")
        phone.hangup()
        rsip.wait("ended", timeout=AT_ONCE)
        phone.wait("CALL_CLOSED", since=phone.since, timeout=5)
        return f"{hears_itself(phone)}\nThe library was told: {', '.join(told) or 'nothing'}"


def libraries_change_codecs(site, number, other):
    """t9. Each of the two wants another codec, and the other one goes on with its own. Then each
    wants longer packets, and the engine has to ask the other one."""
    with Rsip(site, number) as caller, Rsip(site, other) as callee:
        got = caller.tell(f"call {other}", "talking", "refused")
        check(got == "talking", f"{number} calls {other} and is {got}")
        callee.wait("talking")
        caller.tell("speak", "speaking")
        is_up(caller, "after the answer")
        for codec, first, second in (("0", caller, callee), ("8", callee, caller),
                                     ("0", callee, caller), ("8", caller, callee)):
            change(first, f"only {codec}", codec)
            time.sleep(0.5)  # for what was on its way
            # The other one sends back what it hears.
            is_up(caller, f"after the change to codec {codec}")
            told = [line for line in second.lines if line.startswith("other side")]
            check(not told, f"{second.number} was told: {', '.join(told)}")
        for first, second in ((caller, callee), (callee, caller)):
            change(first, "packets 40")
            second.wait("other side sendrecv")
            time.sleep(0.5)  # for what was on its way
            is_up(caller, f"after {first.number} wanted longer packets")
        caller.tell("hang up", "ended")
        callee.wait("ended", timeout=AT_ONCE)


_ports = iter(range(16000, 17000, 10))


class Sipp(StandIn):
    """Each run of a scenario is a process of its own, with the same ports."""

    def __init__(self, site, number):
        super().__init__(site, number)
        self.port = next(_ports)

    def start(self, scenario, dialled=""):
        place = f"{dialled}@{self.server}" if dialled else self.server
        self.log = f"{self.dir}/{scenario}"
        with open(f"{self.log}.out", "w") as out:
            self.process = subprocess.Popen(
                ["sipp", f"{self.server}:5060", "-sf", f"{SCENARIOS}/{scenario}.xml", "-m", "1",
                 "-i", self.ip, "-p", str(self.port), "-mi", self.ip, "-mp", str(self.port + 10000),
                 "-rtp_echo", "-s", dialled or self.username, "-key", "me", self.username,
                 "-au", self.username, "-ap", self.password, "-auth_uri", place, "-nostdin",
                 "-timeout", "60", "-timeout_error", "-trace_err", "-error_file",
                 f"{self.log}.errors", "-trace_msg", "-message_file", f"{self.log}.messages"],
                cwd=self.dir, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT)

    def finish(self, timeout=10):
        """Fails unless everything came as the scenario has it."""
        try:
            code = self.process.wait(timeout)
        except subprocess.TimeoutExpired:
            code = f"not over after {timeout} s"
        if code != 0:
            raise PhoneError(f"SIPp: {code}\n{self._read('errors')[-1500:]}\nThe last messages:\n"
                             f"{self._read('messages')[-2500:]}\n{self._read('out')[-300:]}")

    def _read(self, kind):
        try:
            with open(f"{self.log}.{kind}", errors="replace") as f:
                return f.read()
        except FileNotFoundError:
            return f"(no {kind})"

    def sign_in(self):
        self.start("register")
        self.finish()

    def received(self, first_line, method):
        """How often such a message has come."""
        messages = re.split(r"^-{20,}.*$", self._read("messages"), flags=re.M)
        return sum("message received" in m and first_line in m and f"CSeq: {method}" in
                   re.sub(r"CSeq: \d+ ", "CSeq: ", m) for m in messages)


def caller(site, number, other, scenario):
    """t3 and t5. SIPp calls, talks for 3 seconds and hangs up."""
    with site.phone(number, TONE_A) as phone, Sipp(site, other) as sipp:
        phone.wait_registered()
        sipp.sign_in()
        phone.since = phone.mark()
        sipp.start(scenario, number)
        sipp.finish()
        for event in ("CALL_ESTABLISHED", "CALL_CLOSED"):
            phone.wait(event, since=phone.since, timeout=2)
        again = sipp.received("INVITE sip:", "INVITE")
        return f"{hears_itself(phone)}\nSIPp was asked again {again} times"


def callee(site, number, other, scenario):
    """t6 and t7."""
    with site.phone(number, TONE_A) as phone, Sipp(site, other) as sipp:
        phone.wait_registered()
        sipp.sign_in()
        phone.since = phone.mark()
        sipp.start(scenario)
        time.sleep(0.5)  # it does not say when it is ready
        phone.dial(other)
        phone.wait("CALL_ESTABLISHED", since=phone.since, timeout=5)
        talk(3, phone)
        phone.hangup()
        phone.wait("CALL_CLOSED", since=phone.since, timeout=5)
        sipp.finish()
        return hears_itself(phone)


def no_ack(site, number, other):
    """t4."""
    with site.phone(number, TONE_A) as phone, Sipp(site, other) as sipp:
        phone.wait_registered()
        sipp.sign_in()
        phone.since = phone.mark()
        sipp.start("no_ack", number)
        began = phone.wait("CALL_ESTABLISHED", since=phone.since, timeout=5)["at"]
        ended = phone.wait("CALL_CLOSED", since=phone.since, timeout=GIVES_UP + 8)["at"]
        sipp.finish()
        took, copies = ended - began, sipp.received("SIP/2.0 200", "INVITE")
        check(abs(took - GIVES_UP) < 2, f"the call was over after {took:.1f} s, not {GIVES_UP}")
        check(copies >= 10, f"the 200 came {copies} times")  # RFC 3261, 13.3.1.4 wants 11
        return f"it was over after {took:.1f} s, and the 200 came {copies} times"
