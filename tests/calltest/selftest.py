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
from .results import Failed
from .site import check_lines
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
STAND_IN, NETWORK = "198.51.100.7", "198.51.100.0/24"
LINES = [
    # where it goes, the networks that it is good for, whether a test may have it
    ("a stand-in", STAND_IN, [NETWORK], True),
    ("a public address", "203.0.113.10", [NETWORK], False),
    ("a name", "sip.example.com", [NETWORK], False),
    ("another address in here", HERE, [NETWORK], False),
    ("a stand-in, but others may use it too", STAND_IN, [NETWORK, "203.0.113.0/24"], False),
]


def allows(server, networks):
    try:
        check_lines({"trunks": [{"server": server, "networks": networks}]}, {STAND_IN}, NETWORK)
        return True
    except Failed:
        return False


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
    for where, server, networks, is_allowed in LINES:
        ok = allows(server, networks) == is_allowed
        failed += not ok
        verdict = "passes" if is_allowed else "is caught"
        print(f"{'PASS' if ok else 'FAIL'}  a line to {where} {verdict}")
    count = len(CASES) + len(LINES)
    print(f"\nself-test: {count - failed} of {count} cases behaved as expected")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
