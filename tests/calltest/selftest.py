"""Prove that the checks of the sound and of the lines fail when they should.

Pairs of phones call each other directly, with no engine between them. One
pair is healthy. Every other pair has a fault, and the check must blame exactly
the side that cannot hear.

The sites with a line are made up, and only the check gets them, never an engine.
"""

import socket
import sys
from concurrent.futures import ThreadPoolExecutor

from .audio import TONE_A, TONE_B
from .link import Server
from .results import Failed
from .site import Site, check_lines
from .softphone import Softphone, place_call

CASES = [
    # name, what the caller sends, what the callee sends, (caller, callee) hears well
    ("healthy call", TONE_A, TONE_B, (True, True)),
    ("callee sends silence", TONE_A, "silence", (False, True)),
    ("caller sends silence", "silence", TONE_B, (True, False)),
    ("callee sends no packets", TONE_A, "none", (False, True)),
    ("neither sends anything", "none", "none", (False, False)),
    ("caller hears its own tone", TONE_A, TONE_A, (False, True)),
    ("callee's audio stops early", TONE_A, ("tone-stops", TONE_B, 1), (False, True)),
]


HERE = socket.gethostbyname(socket.gethostname())
PROVIDERS = ["198.51.100.7", "198.51.100.8"]
ONLY_THOSE = [f"{address}/32" for address in PROVIDERS]
LINES = [
    # where it goes, the networks that it is good for, whether a test may have it
    ("a stand-in", PROVIDERS[0], ONLY_THOSE[:1], True),
    ("one of two stand-ins", PROVIDERS[1], ONLY_THOSE, True),
    ("a public address", "203.0.113.10", ONLY_THOSE, False),
    ("a name", "sip.example.com", ONLY_THOSE, False),
    ("another address in here", HERE, ONLY_THOSE, False),
    ("a stand-in, but others may use it too", PROVIDERS[0], [*ONLY_THOSE, f"{HERE}/32"], False),
    ("a stand-in, and all of its network", PROVIDERS[0], ["198.51.100.0/24"], False),
]


def allows(check, *args):
    try:
        check(*args)
        return True
    except Failed:
        return False


def line_cases():
    for where, server, networks, is_allowed in LINES:
        site = {"trunks": [{"server": server, "networks": networks}]}
        yield f"a line to {where}", allows(check_lines, site, PROVIDERS), is_allowed
    line = {"server": PROVIDERS[0], "networks": ONLY_THOSE, "domain": "sip.invalid"}
    yield "a line with a domain", allows(check_lines, {"trunks": [line]}, PROVIDERS), False
    # Both ways to an engine ask the check first. Without a stand-in, any line is too much.
    bad = Site()
    bad.for_engine = lambda: site
    yield "a file with a line", allows(bad.write), False
    yield "a message with a line", allows(Server.send, None, {"Apply": {"site": site}}), False


def run_case(index, case):
    name, caller_sends, callee_sends, expected = case
    with Softphone(f"caller{index}", "/work", HERE, caller_sends) as caller, \
         Softphone(f"callee{index}", "/work", HERE, callee_sends) as callee:
        sides = place_call(caller, callee, callee.username, (TONE_A, TONE_B),
                           port=callee.sip_port)
    return tuple(s.ok for s in sides) == expected, sides


def main():
    with ThreadPoolExecutor(len(CASES)) as pool:
        futures = [pool.submit(run_case, i, c) for i, c in enumerate(CASES)]
    failed = 0
    for (name, _, _, expected), future in zip(CASES, futures):
        try:
            ok, sides = future.result()
            detail = "\n      ".join(str(s) for s in sides)
        except Exception as e:  # a crash is a failed case, not a stopped run
            ok, detail = False, f"{type(e).__name__}: {e}"
        failed += not ok
        verdict = "passes" if all(expected) else "is caught"
        print(f"{'PASS' if ok else 'FAIL'}  {name} {verdict}\n      {detail}")
    count = len(CASES)
    for name, got, wanted in line_cases():
        count, failed = count + 1, failed + (got != wanted)
        verdict = "passes" if wanted else "is caught"
        print(f"{'PASS' if got == wanted else 'FAIL'}  {name} {verdict}")
    print(f"\nself-test: {count - failed} of {count} cases behaved as expected")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
