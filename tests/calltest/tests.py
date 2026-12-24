"""Tests with softphones that more than one suite can use. Each takes the site under test."""

import os
import secrets
from concurrent.futures import ThreadPoolExecutor

from .audio import TONE_A, TONE_B
from .results import check
from .sip import SipPhone, challenge
from .site import engine
from .softphone import place_call

TALK_SECONDS = 3.0
# Set once for the engine and the tests together.
RING_SECONDS = float(os.environ["RUSTERISK_TEST_RING_SECONDS"])
AT_ONCE = 1.0  # seconds


def confirm(sides):
    detail = "\n".join(str(s) for s in sides)
    check(all(s.ok for s in sides), detail)
    return detail


# -- calls with audio ------------------------------------------------------


def two_way(caller, callee, number, tones):
    return confirm(place_call(caller, callee, number, tones, TALK_SECONDS))


def one_way_is_caught(site):
    with site.phone("103", TONE_A) as talker, site.phone("104", "silence") as muted:
        talker.wait_registered()
        muted.wait_registered()
        caller, callee = place_call(talker, muted, "104", (TONE_A, TONE_B), TALK_SECONDS)
    detail = f"{caller}\n{callee}"
    check(callee.ok and not caller.ok, "expected only the caller to hear nothing\n" + detail)
    return "104 is muted on purpose\n" + detail


# -- who may call, and what ------------------------------------------------


def rings_nobody(site, bystander, attempts, caller="121", called="105"):
    """Make attempts that must fail, then one that must work.

    The last call shows that the bystander could have been rung, so silence
    before it means something.
    """
    bystander.wait_registered()
    since = bystander.mark()
    detail = attempts(site)
    with site.sip(caller) as phone:
        good = phone.invite(called)
    check(good.answered, f"a valid call to {called} should work, got: {good}")
    rung = {e["id"] for e in bystander.seen(
        "CALL_INCOMING", "CALL_REMOTE_SDP", "CALL_ESTABLISHED", since=since) if "id" in e}
    check(len(rung) == 1,
          f"{called} was called {len(rung)} times, only the valid call should ring")
    return f"{detail}\n{called} rang only for the valid call"


def strangers(site, number="121", called="105"):
    known = site.username(number)
    callers = {
        "anonymous": ("anonymous", None),
        "an extension number": ("101", None),
        "a known device, no password": (known, None),
        "a known device, wrong password": (known, secrets.token_hex(16)),
        "an unknown device": (random_device(), secrets.token_hex(16)),
    }

    def attempt(who):
        with SipPhone(engine(), *callers[who]) as phone:
            return phone.invite(called)
    return all_get(callers, attempt, lambda a: a.refused)


def all_get(cases, attempt, wanted):
    """Try every case, several at a time, and list any with the wrong outcome."""
    with ThreadPoolExecutor(6) as pool:
        results = dict(zip(cases, pool.map(attempt, cases)))
    bad = [f"{case}: {a}" for case, a in results.items() if not wanted(a)]
    check(not bad, "wrong reply:\n" + "\n".join(bad))
    groups = {}
    for case, a in results.items():
        short = case if len(case) < 40 else case[:12] + "..."
        groups.setdefault(str(a.responses[-1]), []).append(short)
    return "\n".join(f"{status}: {'  '.join(c)}" for status, c in groups.items())


def wrong_passwords(site, number="121"):
    with site.sip(number) as phone:
        right = phone.register()
        check(right.answered, f"the right password should register, got: {right}")
        phone.register(expires=0)

    users = {"known": site.username(number), "unknown": random_device()}
    for method in ("register", "invite"):
        seen = {}
        for who, username in users.items():
            with SipPhone(engine(), username, secrets.token_hex(16)) as phone:
                attempt = phone.register() if method == "register" else phone.invite("105")
            check(attempt.refused, f"{method} by {who} device: {attempt}")
            seen[who] = [shape(r) for r in attempt.first + (attempt.signed or [])]
        check(len(seen["known"]) == len(seen["unknown"]),
              f"{method} takes a different number of steps for an unknown device")
        for known_part, unknown_part in zip(sum(seen["known"], ()), sum(seen["unknown"], ())):
            check(known_part == unknown_part, f"{method} shows which devices exist\n"
                  f"known:   {known_part}\nunknown: {unknown_part}")
    return f"both get: {attempt}"


def shape(response):
    """What a response reveals, without the parts that are meant to vary."""
    return (response.status, response.reason, sorted(n for n, _ in response.headers),
            [{k: v if k in ("realm", "algorithm", "qop", "stale") else "" for k, v in c.items()}
             for c in challenge(response)])


def random_device():
    return "d" + secrets.token_hex(8)
