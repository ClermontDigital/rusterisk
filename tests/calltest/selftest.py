"""Prove that the audio check fails when it should.

Pairs of phones call each other directly, with no Asterisk between them. One
pair is healthy. Every other pair has a fault, and the check must blame exactly
the side that cannot hear.
"""

import socket
import sys
from concurrent.futures import ThreadPoolExecutor

from .audio import TONE_A, TONE_B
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


def run_case(index, case):
    name, caller_sends, callee_sends, expected = case
    here = socket.gethostbyname(socket.gethostname())
    with Softphone(f"caller{index}", "/work", here, caller_sends) as caller, \
         Softphone(f"callee{index}", "/work", here, callee_sends) as callee:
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
    print(f"\nself-test: {len(CASES) - failed} of {len(CASES)} cases behaved as expected")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
