"""The end-to-end tests of the engine. run.sh runs one phase of one suite at a time:

prepare    look at the network, and write the extensions, before the engine starts
run        place calls, while the engine runs
summary    look at how the engine ended, print every result, and fail if any test
           failed or did not run. Its log comes in on standard input

The suite "calls" has the engine alone, "server" has it with one that the
tests play, "both" and "disks" have the real server, "hostile" sends messages that
nobody should send, "faults" has an engine that breaks when someone dials *990 to *995,
"stand-ins" has phones that others have written, and "long" has all calls that there can be,
again and again.
"""

import re
import sys
from concurrent.futures import ThreadPoolExecutor

from . import both, calls, disks, faults, hostile, served, stand_ins, tests
from .audio import TONE_A, TONE_B
from .results import Ended, check, run, small_and_quick, summary, wait_until
from .site import Site, has_a_way_out, sip_answers


def prepare(numbers):
    site = Site()
    for number, phones in numbers.items():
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
        group(("2j", calls.first_words, site))
        group(("4", tests.wrong_passwords, site, "171"))
        group(("5", calls.needs_a_password, site))
        group(("6", calls.wrong_numbers, site))
        group(("10", calls.nobody_there, site))
        group(("12a", calls.longest_call, site))
        group(("14", calls.forwards_nothing, site))
        group(("19", calls.sound_check, site))


SIGNS_OF_A_FAULT = "|".join([
    "panicked(?!=false)", "thread failed", "a fault of ours",
    # The server says so of the front. It has more places than the front ever takes.
    "has all of its places already",
    # The front says with one word how each connection has ended, and counts them once they are many.
    r" connection \S+ \S+ [\d.]+ fault$", r" more lines about connections: .*\d fault\b",
])


def ran_without_fault(log, restarts_of_server=0):
    faults = re.findall(rf"^.*(?:{SIGNS_OF_A_FAULT}).*$", log, re.M)
    check(not faults, "its log has faults:\n" + "\n".join(faults[:5]))
    Ended().check(of_server=restarts_of_server)
    return "it stopped when it was told to, and its log has no faults"


# What run.sh calls each suite, who places its calls, and what judges the log.
SUITES = {
    "calls": (lambda: prepare(calls.NUMBERS), place_calls, "0", ran_without_fault),
    "server": (lambda: None, served.everything, "0s", ran_without_fault),
    # Docker has to start the server again twice in b6 and once in b10. Both of them count that.
    "both": (lambda: None, both.everything, "0b", lambda log: ran_without_fault(log, 3)),
    "disks": (lambda: None, disks.everything, "0d", ran_without_fault),
    "hostile": (lambda: prepare(hostile.NUMBERS), hostile.everything, "0h", ran_without_fault),
    "faults": (lambda: prepare(faults.NUMBERS), faults.everything, "0f", faults.log_is_right),
    "stand-ins": (lambda: prepare(stand_ins.NUMBERS), stand_ins.everything, "0t",
                  ran_without_fault),
    "long": (lambda: None, served.long, "0l", ran_without_fault),
}
# Once with a site that the engine reads from a file, and once without any.
SMALL_AND_QUICK = {"calls": "0r", "server": "s7"}


def main():
    suite, phase = sys.argv[1:]
    before, during, test, judge = SUITES[suite]
    if phase == "prepare":
        if has_a_way_out():
            sys.exit("The network of the tests has a way out, and must not have one.")
        before()
    elif phase == "run":
        during()
    elif phase == "summary":
        log = sys.stdin.read()
        run(test, judge, log)
        if suite in SMALL_AND_QUICK:
            run(SMALL_AND_QUICK[suite], small_and_quick)
        return summary(suite, log)
    else:
        sys.exit(f"unknown phase {phase}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
