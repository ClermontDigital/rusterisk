"""The end-to-end tests of the engine alone. run.sh runs one phase at a time:

prepare    write the extensions, before the engine starts
calls      place calls, while the engine runs
summary    look at how the engine ended, print every result, and fail if any test
           failed or did not run. Its log comes in on standard input
"""

import os
import re
import sys
from concurrent.futures import ThreadPoolExecutor

from . import calls, tests
from .audio import TONE_A, TONE_B
from .results import check, run, summary, wait_until
from .site import Site, sip_answers


def prepare():
    site = Site()
    for number, phones in calls.NUMBERS.items():
        site.add(number, phones)
    site.write()


def place_calls():
    """Tests in one group share phones, so they take turns. Groups run together."""
    site = Site.load()
    wait_until(sip_answers, 10, "the engine to answer SIP")
    with site.phone("101", TONE_A) as first, site.phone("102", TONE_B) as second, \
         ThreadPoolExecutor(20) as pool:

        def group(*members):
            pool.submit(lambda: [run(*m) for m in members])

        for phone in (first, second):
            phone.wait_registered()
        group(("2a", tests.two_way, first, second, "102", (TONE_A, TONE_B)),
              ("2b", tests.two_way, second, first, "101", (TONE_B, TONE_A)))
        group(("2c", tests.one_way_is_caught, site))
        group(("2e", calls.hangs_up, site))
        group(("2f", calls.gives_up, site))
        group(("2g", calls.turned_down, site))
        group(("2h", calls.one_of_three, site))
        group(("2i", calls.nothing_left, site))


def ran_without_fault(log):
    """What run.sh saw: whether it was running at the end, its exit code, and its log."""
    was_running, code, seconds = os.environ["RUSTERISK_TEST_ENGINE"].split()
    faults = [line for line in log.splitlines() if re.search(r"panicked|thread failed", line)]
    check(not faults, "its log has faults:\n" + "\n".join(faults[:5]))
    check("ready for calls" in log, "its log does not say that it was ready")
    check(was_running == "true", f"it was not running any more. It ended with code {code}")
    check(code == "0", f"when it was told to stop, it ended with code {code}")
    check(int(seconds) < 5, f"it took {seconds} s to stop")
    return "it stopped when it was told to, and its log has no faults"


def main():
    phase = sys.argv[1]
    if phase == "prepare":
        prepare()
    elif phase == "calls":
        place_calls()
    elif phase == "summary":
        run("0", ran_without_fault, sys.stdin.read())
        return summary()
    else:
        sys.exit(f"unknown phase {phase}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
