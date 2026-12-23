"""The end-to-end tests. run.sh runs one phase at a time:

before     Asterisk is up on empty storage, and the server is not
online     the server and Asterisk are both up
revoke     the server cannot reach Asterisk, and a phone is revoked
offline    the server has been stopped
losing     note the generated files, before the server loses its database
lost       the server was started without its database
restarted  phones register and talk, Asterisk is restarted, and they call again
summary    print every result, and fail if any test failed or did not run
"""

import json
import os
import sys
import time
from concurrent.futures import ThreadPoolExecutor

from . import api, tests
from .audio import TONE_A, TONE_B
from .results import WORK, check, run, summary, wait_until
from .site import STATE, Site, sip_answers
from .softphone import connect, place_call, talk

IN_CALL = f"{WORK}/in-call"
RESTARTED = f"{WORK}/restarted"
FILES = f"{WORK}/files.json"


def before():
    """Note what is up before the server starts. Test 0 looks at it later."""
    with open(f"{WORK}/before-server.json", "w") as f:
        json.dump({"server": api.is_up(), "sip": sip_answers()}, f)


def online():
    site = Site()
    if not run("0", tests.started_before_server, site):
        return
    phones = []
    try:
        if not run("1a", tests.two_extensions, site, phones):
            return
        first, second = phones
        site.create_all(tests.NUMBERS)
        site.create("123", mobile=True)
        site.save()
        everything_else(site, first, second)
    finally:
        for phone in phones:
            phone.stop()


def everything_else(site, first, second):
    """Tests in one group share phones, so they take turns. Groups run together."""
    with site.sip(tests.TRUNK, register=True) as trunk, \
         site.phone("105", TONE_B) as bystander, \
         ThreadPoolExecutor(16) as pool:

        def group(*members):
            pool.submit(lambda: [run(*m) for m in members])

        group(("2a", tests.two_way, first, second, "102", (TONE_A, TONE_B)),
              ("2b", tests.two_way, second, first, "101", (TONE_B, TONE_A)),
              ("2d", tests.hold, first, second))
        group(("5", tests.rings_nobody, site, bystander, tests.strangers),
              ("6", tests.rings_nobody, site, bystander, tests.bad_numbers))
        group(("13a", tests.transfer, site, False), ("13b", tests.transfer, site, True))
        group(("13c", tests.transfer_comes_back, site, "199"),
              ("13d", tests.transfer_comes_back, site, "157"))
        group(("1b", tests.emergency_numbers_banned, site), ("8", tests.deleted_extension, site))
        group(("2c", tests.one_way_is_caught, site))
        group(("4", tests.wrong_passwords, site))
        group(("7", tests.ami_unreachable, site))
        group(("9a", tests.emergency_numbers, site))
        group(("9b", tests.emergency_at_limit, site, trunk))
        group(("9c", tests.emergency_by_transfer, site, trunk))
        group(("10", tests.results, site))
        group(("11", tests.device_limit, site))
        group(("12a", tests.longest_call, site, "callers"))
        group(("12b", tests.longest_call, site, "called"))
        group(("14", tests.forwarding, site, trunk))
        pool.submit(mobile, site)


def mobile(site):
    with site.phone("123", TONE_A, mobile=True, manual=True) as app, \
         site.phone("123", TONE_A, manual=True) as desk, \
         site.phone("124", TONE_B) as other:
        for phone in (app, desk, other):
            phone.wait_registered()
        run("15a", tests.mobile_calls_desk, app, other)
        run("15b", tests.ring_together, other, app, desk)
        run("15c", tests.ring_together, other, desk, app)


def offline():
    """The server is stopped. It could not tell Asterisk about its last change."""
    with ThreadPoolExecutor(2) as pool:
        pool.submit(run, "3a", calls_without_server)
        pool.submit(run, "16", tests.revoked_phone, Site.load())


def losing():
    with open(FILES, "w") as f:
        json.dump(tests.fingerprint(), f)


def lost():
    with open(FILES) as f:
        run("17", tests.lost_database, Site.load(), json.load(f))


def calls_without_server():
    check(not api.is_up(), "the server is still up, so this test proves nothing")
    site = Site.load()
    with site.phone("101", TONE_A, tag="-offline") as a, \
         site.phone("102", TONE_B, tag="-offline") as b:
        a.wait_registered()
        b.wait_registered()
        return tests.confirm(
            place_call(a, b, "102", (TONE_A, TONE_B), tests.TALK_SECONDS)
            + place_call(b, a, "101", (TONE_B, TONE_A), tests.TALK_SECONDS))


def restarted():
    """The phones register for an hour, so they do not renew during the test."""
    site = Site.load()
    with site.phone("101", TONE_A, tag="-restart", register=3600) as a, \
         site.phone("102", TONE_B, tag="-restart", register=3600) as b:
        a.wait_registered()
        b.wait_registered()
        run("3c", call_during_stop, a, b)
        run("3b", calls_after_restart, a, b)


def call_during_stop(a, b):
    connect(a, b, "102")
    talk(0.5, a, b)
    open(IN_CALL, "w").close()
    stopping = time.monotonic()
    reasons = [p.wait("CALL_CLOSED", since=p.since, timeout=30).get("param") for p in (a, b)]
    # The limit on every call in these tests would end it after 15 seconds anyway.
    seconds = time.monotonic() - stopping
    check(seconds < 8, f"the call went on for {seconds:.1f} s, so Asterisk did not end it")
    check(all("reset by peer" in str(r) for r in reasons), f"the phones were not told: {reasons}")
    wait_until(lambda: os.path.exists(RESTARTED), 60, "run.sh to restart Asterisk")
    with open(RESTARTED) as f:
        code = f.read().strip()
    check(code == "0", f"Asterisk stopped with exit code {code}")
    return "both phones were told that the call was over, and Asterisk stopped by itself"


def calls_after_restart(a, b):
    wait_until(lambda: os.path.exists(RESTARTED), 60, "run.sh to restart Asterisk")
    check(not api.is_up(), "the server is up, so this test proves nothing")
    wait_until(sip_answers, 60, "Asterisk to answer SIP again")
    sides = (place_call(a, b, "102", (TONE_A, TONE_B), tests.TALK_SECONDS)
             + place_call(b, a, "101", (TONE_B, TONE_A), tests.TALK_SECONDS))
    for phone in (a, b):
        check(len(phone.seen("REGISTERING")) == 1, f"{phone.name} registered again")
    return tests.confirm(sides)


def main():
    phase = sys.argv[1]
    if phase == "before":
        before()
    elif phase == "online":
        online()
        return 0 if os.path.exists(STATE) else 1  # the other phases need it
    elif phase == "revoke":
        tests.revoke_unheard(Site.load())
    elif phase == "offline":
        offline()
    elif phase == "losing":
        losing()
    elif phase == "lost":
        lost()
    elif phase == "restarted":
        restarted()
    elif phase == "summary":
        return summary()
    else:
        sys.exit(f"unknown phase {phase}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
