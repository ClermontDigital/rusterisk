"""An engine that breaks on purpose: *990 breaks a call in the exchange, *991 in
SIP, *992 in the sound and *994 in the plan. *993 stalls the exchange. After
*995, the next search for the office of a call for help breaks. Only an image
that is built for these tests has the numbers.
"""

import itertools
import math
import re
import time

from .audio import TONE_A, TONE_B
from .link import Server, phones_of
from .results import Ended, Failed, check, reason, run, wait_until
from .site import Site, sip_answers
from .softphone import PhoneError, connect, end_call, talk
from .tests import confirm

NUMBERS = {"101": 1, "102": 1, "103": 1, "104": 1}
# What the caller gets.
BREAKS_A_CALL = {"*990": 500, "*991": 500, "*992": 500, "*994": 500}
STALLS = "*993"
BREAKS_AN_OFFICE = "*995"
TIMES = 3
# The engine takes no more from a phone in one second.
MOST_REQUESTS = 20
PAUSE = 8  # seconds. After 5 without a word, the engine and the server give each other up.
BACK_WITHIN = 10  # seconds


def everything():
    site = Site.load()
    wait_until(sip_answers, 10, "the engine to answer SIP")
    server = Server.when_it_lets_us_in()
    with site.phone("101", TONE_A) as first, site.phone("102", TONE_B) as second:
        for phone in (first, second):
            phone.wait_registered()
        run("f1", one_call_ends, site, server, first, second)
        run("f5", nobody_knows_the_office, site, server)
        run("f2", pause, server, first, second)
        run("f4", still_connected, server)
    # The last one, because all calls and all phones are lost with it.
    server.close()
    run("f3", stall, site)


def legs(server):
    return server.status()["legs"]


def one_call_ends(site, server, first, second):
    breaks = list(BREAKS_A_CALL.items()) * TIMES
    with site.sip("103", register=True) as third, site.sip("104", register=True) as fourth:
        phones = [(third, "104"), (fourth, "103")]
        # A phone signs in, and asks twice for each number that breaks. All of that can be over
        # within a second.
        requests = 1 + 2 * math.ceil(len(breaks) / len(phones))
        check(requests <= MOST_REQUESTS, f"{requests} requests from one phone are too many for "
                                         "the engine, so this test needs another phone")
        connect(first, second, "102")
        started = time.monotonic()
        try:
            check(legs(server) == 2, f"{legs(server)} legs, although there is one call")
            for (number, wanted), (phone, other) in zip(breaks, itertools.cycle(phones)):
                got = phone.invite(number, timeout=2)
                check(got.status == wanted, f"{number} should have got {wanted}: {got}")
                wait_until(lambda: legs(server) == 2, 5, f"the leg of {number} to be gone")
                got = phone.invite(other)
                check(got.answered, f"after {number}, its caller could not call {other}: {got}")
            talk(1, first, second)
        except Exception as why:
            # Or the next test would find the two in this call.
            try:
                end(first, second, started)
            except Exception as then:
                raise Failed(f"{reason(why)}\nand then the call did not end well: "
                             f"{reason(then)}") from why
            raise
        sides = end(first, second, started)
        no_legs(server)
    return f"{TIMES} times each, and during all of that\n{confirm(sides)}"


def end(first, second, started):
    return end_call(first, second, (TONE_A, TONE_B), time.monotonic() - started)


def no_legs(server):
    wait_until(lambda: legs(server) == 0, 5, "all legs to be gone")


def nobody_knows_the_office(site, server):
    """Whoever calls for help hears what they always hear. Only the record lacks the office."""
    with site.sip("103", register=True) as phone:
        got = phone.invite(BREAKS_AN_OFFICE)
        check(got.status == 404, f"nobody has {BREAKS_AN_OFFICE}, and whoever calls it gets {got}")
        for office in (None, 1):
            since = server.mark()
            got = phone.invite("000")  # there is no line, and nobody outside
            check(got.status == 503, f"a call for help without a line gets {got}")
            wait_until(lambda: helps(server, since), 5, "the engine to write down the call")
            entry, = helps(server, since)
            check(entry["office"] == office, f"the office should have been {office}: {entry}")
    no_legs(server)


def helps(server, since):
    """What the engine has written down about calls for help."""
    return [says["entry"]["Emergency"] for _, name, says in server.events[since:]
            if name == "Journal" and "Emergency" in says["entry"]]


def pause(server, first, second):
    connect(first, second, "102")
    before = phones_of(server.status())
    began = time.monotonic()
    print(f"host: pause {PAUSE}", flush=True)
    time.sleep(PAUSE + 2)
    silence = server.longest_silence(began)
    check(silence > PAUSE - 1, f"the engine was never silent for longer than {silence:.1f} s, "
                               "so nobody has paused it")
    talked = talk(3, first, second)
    sides = end_call(first, second, (TONE_A, TONE_B), talked)
    detail = confirm(sides)
    if server.closed_at:  # see f4
        with Server.when_it_lets_us_in() as another:
            after = phones_of(another.status())
    else:
        after = phones_of(server.status())
    check(after == before, f"signed in were {len(before)} phones, and now {len(after)}")
    return f"the engine did not say a word for {silence:.1f} s\n{detail}"


def still_connected(server):
    """What the server had said during the pause was there to be read."""
    check(not server.closed_at, "the engine has closed the connection, as if the server had been "
                                "silent")


def stall(site):
    with Server.when_it_lets_us_in() as server, site.sip("103", register=True) as phone:
        started = time.monotonic()
        # It gets a 100 and then nothing more, until the engine has gone.
        with phone.dialling(STALLS):
            ended = server.wait_closed(20) - started
            after = Server.when_it_lets_us_in(20)
            back = time.monotonic() - started
            # Phones that try again and again. A real one notices only when it signs in the next
            # time.
            with sign_in(site, "103") as caller, sign_in(site, "104"):
                signed_in = time.monotonic() - started
                got = caller.invite("104")
                called = time.monotonic() - started
    with after:
        check(after.hello["journal"] != server.hello["journal"], "it is still the same engine")
    check(got.answered, f"103 could not call 104: {got}")
    times = (f"the engine ended after {ended:.1f} s and was back after {back:.1f} s. "
             f"Two phones had signed in after {signed_in:.1f} s, and one had called the other "
             f"after {called:.1f} s")
    check(called <= BACK_WITHIN, f"not within {BACK_WITHIN} s: {times}")
    return times


def sign_in(site, number, timeout=20):
    deadline = time.monotonic() + timeout
    while True:
        try:
            phone = site.sip(number)
            if phone.register(timeout=0.5).answered:
                return phone
            phone.close()
        except OSError:  # while the container is away, its name means nothing
            pass
        if time.monotonic() > deadline:
            raise PhoneError(f"{number} could not sign in for {timeout} s")
        time.sleep(0.05)


def log_is_right(log):
    panics = re.findall(r"thread '(\w+)'.* panicked at", log)
    wanted = len(BREAKS_A_CALL) * TIMES + 1  # and once for the office
    check(len(panics) == wanted, f"{len(panics)} panics in the log, not {wanted}: {panics}")
    stalls = log.count("did not move on")
    check(stalls >= 1, "the log does not say that a thread did not move on")
    starts = log.count("ready for calls")
    check(starts == 2, f"it was ready for calls {starts} times, not twice")
    Ended().check(restarts=1)
    return f"{wanted} panics, and one thread that did not move on"

