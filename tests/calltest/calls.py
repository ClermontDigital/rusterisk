"""The tests of the engine alone: how calls between desk phones begin and end.

crates/office tests the same in fake time, with lost packets and with many more
cases. Here real softphones do it, over a real network, and at once means within
a second. The numbers of the two agree.
"""

import os
import socket
import struct
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from .audio import TONE_A, TONE_B, measure
from .results import check, wait_until
from .sip import EchoPhone, SipPhone, reject, ring
from .softphone import connect, end_call, talk
from .tests import AT_ONCE, RING_SECONDS, TALK_SECONDS, confirm, rings_nobody, strangers

# Extension to its number of phones. Tests run at the same time, so each has its own.
NUMBERS = {
    "101": 1, "102": 1, "103": 1, "104": 1,
    "121": 1, "122": 1, "123": 1, "124": 1,
    "131": 1, "132": 1, "133": 1, "134": 1, "135": 1, "136": 1,
    "141": 1, "142": 3,
    "151": 1, "152": 1, "153": 1,
    "161": 1, "162": 1,
    "171": 1, "172": 1, "173": 1,
}
UNKNOWN = "199"


def legs_with_sound():
    """How many legs the engine has ports for. See run.sh."""
    first, last = map(int, os.environ["RUSTERISK_TEST_SOUND_PORTS"].split("-"))
    return (last - first + 1) // 2


def ended_at_once(phone, since, what):
    """Returns how long it took."""
    at = phone.wait("CALL_CLOSED", since=phone.since, timeout=5)["at"]
    check(at - since < AT_ONCE, f"{phone.name} heard of it only {at - since:.1f} s after {what}")
    return max(at - since, 0)


def hangs_up(site):
    """2e. First the caller hangs up, then the one who was called."""
    took = []
    with site.phone("121", TONE_A) as a, site.phone("122", TONE_B) as b:
        for phone in (a, b):
            phone.wait_registered()
        for first, second in ((a, b), (b, a)):
            connect(a, b, "122")
            talk(1, a, b)
            started = time.monotonic()
            first.hangup()
            took.append(ended_at_once(second, started, f"{first.name} hung up"))
            first.wait("CALL_CLOSED", since=first.since, timeout=5)
    return "the other phone heard of it after " + " and ".join(f"{t * 1000:.0f} ms" for t in took)


def gives_up(site):
    """2f."""
    with site.phone("123", TONE_A) as caller, site.phone("124", TONE_B, manual=True) as desk:
        for phone in (caller, desk):
            phone.wait_registered()
            phone.since = phone.mark()
        caller.dial("124")
        desk.wait("CALL_INCOMING", since=desk.since, timeout=5)
        caller.wait("CALL_RINGING", since=caller.since, timeout=2)
        time.sleep(1)
        check(not desk.seen("CALL_CLOSED", since=desk.since), "124 stopped ringing by itself")
        started = time.monotonic()
        caller.hangup()
        took = ended_at_once(desk, started, "the caller gave up")
        for phone in (caller, desk):
            check(not phone.seen("CALL_ESTABLISHED", since=phone.since), "someone was connected")
    return f"the phone stopped after {took * 1000:.0f} ms"


def turned_down(site):
    """2g. What the caller gets when nobody takes the call."""
    cases = {
        "declines": ("131", 486), "busy": ("132", 486), "does not exist": (UNKNOWN, 404),
        "never signed in": ("133", 480), "nobody answers": ("134", 480),
        "000, without a line": ("000", 503),
    }

    def attempt(case):
        with site.sip("135") as phone:
            return phone.invite(cases[case][0], timeout=RING_SECONDS + 5)

    with site.sip("131", register=True, on_call=reject("603 Decline")), \
         site.sip("132", register=True, on_call=reject("486 Busy Here")), \
         site.sip("134", register=True, on_call=ring) as ringing, \
         ThreadPoolExecutor(len(cases)) as pool:
        got = dict(zip(cases, pool.map(attempt, cases)))
        for case, (_, status) in cases.items():
            check(got[case].status == status, f"{case} should get {status}: {got[case]}")
            if case != "nobody answers":
                check(got[case].seconds < AT_ONCE, f"{case} took {got[case].seconds:.1f} s")
        slow = got["nobody answers"]
        check(abs(slow.seconds - RING_SECONDS) < 1,
              f"134 rang for {slow.seconds:.1f} s, not {RING_SECONDS} s")
        check(slow.progress, "the caller was not told that 134 was ringing")
        check(ringing.incoming[0].cancelled.wait(1), "134 went on ringing after that")
    softphone = declines_by_hand(site)
    lines = [f"{case}: {a.responses[-1]} after {a.seconds:.1f} s" for case, a in got.items()]
    return "\n".join([*lines, softphone])


def declines_by_hand(site):
    with site.phone("135", TONE_A) as caller, site.phone("136", TONE_B, manual=True) as desk:
        for phone in (caller, desk):
            phone.wait_registered()
            phone.since = phone.mark()
        caller.dial("136")
        desk.wait("CALL_INCOMING", since=desk.since, timeout=5)
        started = time.monotonic()
        desk.hangup()
        ended_at_once(caller, started, "136 declined")
        why = str(caller.seen("CALL_CLOSED", since=caller.since)[0].get("param"))
        check("486" in why, f"the softphone was told {why!r}, not 486")
    return f"a softphone declines, and the other one shows {why!r}"


def one_of_three(site):
    """2h. Two of three phones answer at the same moment, three times."""
    names = ["desk", "desk2", "desk3"]
    with site.phone("141", TONE_A) as caller, \
         site.phone("142", TONE_B, manual=True, device=names[0]) as one, \
         site.phone("142", TONE_B, manual=True, device=names[1]) as two, \
         site.phone("142", TONE_B, manual=True, device=names[2]) as three:
        desks = [one, two, three]
        for phone in (caller, *desks):
            phone.wait_registered()
        found = [answered_twice(caller, desks, quiet) for quiet in reversed(desks)]
    return "\n".join(found)


def answered_twice(caller, desks, quiet):
    for phone in (caller, *desks):
        phone.since = phone.mark()
        if os.path.exists(phone.wav):
            os.remove(phone.wav)
    caller.dial("142")
    for desk in desks:
        desk.wait("CALL_INCOMING", since=desk.since, timeout=5)
    fast = [desk for desk in desks if desk is not quiet]
    together = threading.Barrier(len(fast))

    def pick_up(desk):
        together.wait()
        desk.answer()

    started = time.monotonic()
    with ThreadPoolExecutor(len(fast)) as pool:
        list(pool.map(pick_up, fast))
    caller.wait("CALL_ESTABLISHED", since=caller.since, timeout=5)
    ended_at_once(quiet, started, "the others had answered")

    def talking():
        return [d for d in desks if d.seen("CALL_ESTABLISHED", since=d.since)
                and not d.seen("CALL_CLOSED", since=d.since)]
    wait_until(lambda: len(talking()) == 1 and all(
        d.seen("CALL_CLOSED", since=d.since) for d in desks if d not in talking()),
        AT_ONCE, "exactly one of the phones to have the call")
    winner = talking()[0]
    talked = talk(TALK_SECONDS, caller, winner)
    detail = confirm(end_call(caller, winner, (TONE_A, TONE_B), talked))
    for desk in desks:
        if desk is not winner:
            heard = measure(desk.wav).seconds[TONE_A]
            check(heard < 0.5, f"{desk.name} lost, but heard the caller for {heard:.1f} s")
    # Two mean that the answers did cross. With one, the engine was faster than the second phone.
    thought = sum(bool(d.seen("CALL_ESTABLISHED", since=d.since)) for d in desks)
    return (f"{winner.name} was first, and the others stopped. {thought} of the {len(fast)} that "
            f"answered thought that they had the call\n{detail}")


def nothing_left(site):
    """2i. More calls than there are ports, hung up, given up and refused in turn.

    If only one ending kept a leg or its port, there would be none left for the
    last calls.
    """
    rounds = legs_with_sound() + 5
    with site.sip("151", register=True) as caller, site.sip("152", register=True), \
         site.sip("153", register=True, on_call=ring) as silent:
        for n in range(rounds):
            answered = caller.invite("152")
            check(answered.answered, f"round {n + 1}: 152 did not get the call: {answered}")
            with caller.dialling("153"):
                silent.wait_incoming(n + 1)
            check(silent.incoming[-1].cancelled.wait(2), f"round {n + 1}: 153 went on ringing")
            unknown = caller.invite(UNKNOWN)
            check(unknown.status == 404, f"round {n + 1}: {UNKNOWN} got {unknown}")
            time.sleep(0.2)  # A phone can begin 20 things a second, and a round has three calls.
    return f"{3 * rounds} calls, with ports for {legs_with_sound()} legs"


def needs_a_password(site):
    """5."""
    with site.phone("173", TONE_B) as bystander:
        return rings_nobody(site, bystander, lambda site: strangers(site, "172", "173"),
                            "172", "173")


class Speaker(SipPhone):
    """Has a port for its sound, and leaves it to the test what goes in and out there."""

    def __init__(self, *args, **options):
        super().__init__(*args, **options)
        self.sound = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sound.bind((self.ip, 0))

    def close(self):
        super().close()
        self.sound.close()

    def _sdp(self):
        return super()._sdp().replace(" 29998 ", f" {self.sound.getsockname()[1]} ")

    def say(self, port, number, words):
        head = struct.pack(">BBHII", 0x80, 0, number, number * 160, 7)
        self.sound.sendto(head + words.ljust(160, b"\xff"), (self.server, port))

    def hears(self, words, timeout):
        deadline = time.monotonic() + timeout
        while (left := deadline - time.monotonic()) > 0:
            self.sound.settimeout(left)
            try:
                if self.sound.recv(2048)[12:].startswith(words):
                    return True
            except TimeoutError:
                break
        return False


def first_words(site):
    """2j. The caller speaks as soon as it has the answer, sooner than anybody could."""
    calls, lost = 50, []
    with site.sip("161", register=True, kind=Speaker) as caller, \
         site.sip("162", register=True, kind=EchoPhone):
        for n in range(calls):
            got = caller.invite("162", keep=True)
            check(got.answered, f"161 could not call 162: {got}")
            port = int(got.responses[-1].body.split("m=audio ")[1].split()[0])
            words = f"hello {n}.".encode()
            caller.say(port, 1, words)
            if not caller.hears(words, 0.2):
                lost.append(n)
                caller.say(port, 2, words)
                check(caller.hears(words, 1), f"call {n} has no sound at all")
            got.call.hangup()
            time.sleep(0.15)  # a phone can ask 20 times a second, and a call has three requests
    check(not lost, f"nobody heard the first words of {len(lost)} in {calls} calls: {lost}")
    return f"the first packet arrived in all {calls} calls"
