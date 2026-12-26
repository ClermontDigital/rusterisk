"""The list of tests, and how their results are kept and shown."""

import itertools
import json
import os
import re
import threading
import time
import traceback
from datetime import datetime

WORK = "/work"
RESULTS = f"{WORK}/results.jsonl"
OURS = os.path.dirname(__file__)  # where the files of these tests are

# By the name of the run that they belong to. See suite.py.
CALLS = {
    "0": "The engine starts, runs through all of this without a fault, and stops when told",
    "0r": "With a site to read, it is ready for calls within half a second, and small",
    "2a": "101 calls 102 with sound both ways",
    "2b": "102 calls 101 with sound both ways",
    "2c": "The check of the sound catches a one-way call through the engine",
    "2e": "Either side hangs up, and the other hears of it within a second",
    "2f": "The caller gives up while it rings, and the phone stops within a second",
    "2g": "Declined, busy, unknown, not there and no answer each get the right reply",
    "2h": "Two of three phones answer at once, and exactly one has the call",
    "2i": "Nothing is left of a call: more calls than ports, hung up, given up and refused",
    "2j": "The first words of a caller are heard, however soon they come",
    "4": "Wrong passwords are refused, and do not reveal which devices exist",
    "5": "Callers without a valid login cannot place a call",
    "6": "Numbers that should not work get 404 and ring nobody",
    "10": "Signed out, gone without a word and no phone at all each get the right reply",
    "12a": "A call that has lasted as long as it may ends for both",
    "14": "A phone cannot forward its calls to anybody",
    "19": "The sound check plays its tone for ten seconds, and ends when the phone hangs up",
}
SERVER = {
    "0s": "The engine starts, runs through all of this without a fault, and stops when told",
    "s1": "The engine starts without a file, and gets its phones from the server",
    "s2": "A phone that is removed is out of its calls within 5 seconds, and all others talk on",
    "s3": "The server vanishes or falls silent, and calls go on",
    "s4": "A second server has to wait until the first one is gone, and then takes over",
    "s5": "A site with a mistake changes nothing, and neither does nonsense",
    "s6": "100 calls at once, and no more: sound is not late, and memory stays in its limit",
    "s7": "The engine is small, and ready for calls within half a second",
    "11": "The limit of a phone counts calls that it starts, and none that it receives",
    "9b": "At that limit a call for help is not one too many. It is on record as any other",
}
BOTH = {
    "0b": "All three run through this without a fault. Engine and front stop when told",
    "b1": "The engine lets the server in, and neither a second one nor another user",
    "b2": "A phone that is added in the server signs in and calls at once",
    "b3": "A phone that is removed in the server is out of its calls, and rings no more",
    "b4": "The server is killed or stopped, also during a change. Calls go on, and both agree again",
    "b5": "The engine is killed. Phones can call again, without the server too, and both agree again",
    "b6": "An older copy of the database: nobody changes anything before restored, and phones call",
    "b7": "Another database is refused, and calls go on with the phones that the engine has",
    "b8": "With RUSTERISK_START_EMPTY=yes, the engine takes the other database",
    "b9": "Another program holds the database for over a minute. The server says so and goes on",
    "b10": "The server's own database is stuck. It ends, Docker starts it again, and both agree",
    "b11": "The engine stands still. The server says so, and both agree once it goes on",
    "b12": "Several changes while the engine is away. It has them soon after it is back",
    "b13": "The engine fails with a change again and again. It gets it three times and no more",
    "b14": "Every place of the front is taken and nobody reads. Its memory stays small",
    "b15": "Without the engine, the front for desk phones is well, and lets phones go in 5 seconds",
    "b16": "The front is full, and 100 newcomers at once all get their page, 40 times",
    "b17": "Clients hang up in the middle, and the front gives each place to the next one at once",
    "b18": "The server is away. Whoever comes waits for it for 5 seconds, and then has the page",
    "b19": "Somebody does not read. They have no place any more after a minute, and nobody else waits",
    "b20": "A full front is killed, and as many people come to the next one. It has room for all",
    "b21": "On a slow machine, 100 newcomers at once all get their page from a full front, 20 times",
    "b22": "Everybody in a full front has their own address, and somebody else has a page in a second",
}
DISKS = {
    "0d": "All three run through this without a fault. Engine and front stop when told",
    "d1": "The engine is killed 3 times while people call, and each call is there once",
    "d2": "The database is held for 10 seconds while 300 entries come, and each is there once",
    "d3": "The engine sets a site aside. The server says so, and the next change ends it for good",
    "d4": "The server is killed 8 times while people call, and each call is there once",
    "d5": "The engine's disk is full and the server is away: calls wait, and those for help stay",
    "d6": "The engine's disk is an older copy, and each call is there once",
    "d7": "The engine's disk does not answer, and a change is in use all the same",
    "d8": "The engine's disk takes nothing. The server says so, and all is well once it does",
    "d9": "The journal goes on under another name before the server has seen the last one",
    "d10": "Files on the engine's disk are damaged or gone, and that costs only what was in them",
    "d11": "The engine is killed as soon as its only site is saved, and phones can call again at once",
    "d12": "The engine is killed before its first site is saved, and the server sends it again",
    "d13": "The engine fails four times with its first site. The server says so, and a change ends it",
}
FAULTS = {
    "0f": "The log says what broke and nothing else, and Docker had to start the engine once",
    "f1": "A fault in the exchange, SIP, the sound or the plan ends one call, and leaves nothing",
    "f2": "The container is paused for 8 seconds, and nothing is lost",
    "f3": "A part stalls. The engine is back within 10 seconds, and phones can call",
    "f4": "The pause does not cost the server its connection",
    "f5": "Nobody finds the office of a call for help, and the call goes on. The record says so",
}
# Faults of the engine or the server that are known and not repaired yet. These tests fail because of
# them. Once one passes, the run fails until its line is gone from here.
KNOWN_FAULTS = set()
HOSTILE = {
    "0h": "The engine starts, runs through all of this without a fault, and stops when told",
    "h1": "Our own message for each case of RFC 4475 gets the right reply or none",
    "h2": "Ten seconds of nonsense as fast as it goes, and nobody notices",
    "h3": "20,000 calls without a signature leave nothing behind",
}
STAND_INS = {
    "0t": "The engine starts, runs through all of this without a fault, and stops when told",
    "t1": "A phone made of rsipstack calls, holds, goes on, changes the codec and hangs up",
    "t2": "A phone made of rsipstack is called, the other side holds, and it changes the codec",
    "t3": "SIPp calls without an offer, and says in its ACK what it takes of ours",
    "t4": "SIPp never confirms our answer, and the call is over after 32 seconds",
    "t5": "SIPp calls in the oddest words that are allowed",
    "t6": "SIPp answers without a word before that",
    "t7": "SIPp says with the ringing what sound it wants, and not again with the answer",
    "t8": "Nothing is left of all these calls",
    "t9": "Two phones made of rsipstack. Each changes its codec alone, but longer packets need both",
}
LONG = {
    "0l": "The engine starts, runs through all of this without a fault, and stops when told",
    "l1": "100 calls at once, again and again for half an hour: sound stays quick, memory small",
}
SUITES = {"calls": CALLS, "server": SERVER, "both": BOTH, "disks": DISKS, "faults": FAULTS,
          "hostile": HOSTILE, "stand-ins": STAND_INS, "long": LONG}
assert not KNOWN_FAULTS & HOSTILE.keys(), "everyone could read about a known fault of these"
TESTS = CALLS | SERVER | BOTH | DISKS | FAULTS | HOSTILE | STAND_INS | LONG

# These need something that the engine cannot do yet. They are not run, and the summary says so.
LATER = {
    "1a": "Two new extensions, and both devices register",
    "1b": "An emergency number cannot become an extension",
    "2d": "Hold and resume",
    "3a": "Calls work both ways while the server is stopped",
    "3c": "Stopping the engine ends a call in progress cleanly",
    "3b": "Phones can be called after the engine restarts, without registering again",
    "8": "A deleted extension's device can no longer register or call",
    "9a": "Every emergency number gets 503 at once, and is recorded",
    "9c": "A call transferred to 000 loses its time limit",
    "12c": "A call that has reached its limit for changes goes on, and ends normally",
    "12d": "A phone behind NAT that changes nothing does not use up that limit",
    "13a": "Blind transfer",
    "13b": "Attended transfer",
    "13c": "A transfer to an unknown number comes back",
    "13d": "A transfer to a busy phone comes back",
    "15a": "A mobile calls a desk phone",
    "15b": "Desk and mobile ring together, and the mobile answers",
    "15c": "Desk and mobile ring together, and the desk phone answers",
    "16": "A revoked phone that the engine still knows can call 000, and nothing else",
    "18a": "A desk phone rings at once, and a mobile once it has registered again",
    "18b": "All mobiles of an extension get the same call ID, and each call a new one",
    "18c": "The server tells an app if its call still rings, and tells no other extension",
    "18d": "A mobile that appears after the caller hung up does not ring",
    "18e": "A call answered at the desk is not a missed call on the mobile",
    "18f": "A mobile that never registers again rings late, on its old registration",
    "18g": "A desk phone with a mobile still rings while the server is stopped",
    "18h": "An open app rings late when the network to the server has failed",
    "18i": "A mobile that declines does not end the call for the desk phone",
    "18j": "A mobile whose connection failed a check rings once it has connected again",
    "18k": "The server is told once when each call starts to ring, and once when it stops",
    "18l": "An open app rings at once when the engine knows that the server is stopped",
    "18m": "A call ends at once when its only phone declines",
    "18n": "A mobile that answers 503 and connects again can still take the call",
    "18o": "A mobile that failed a check rings once it has passed the next one",
    "17": "A server that lost its database stops, and calls still work",
}


class Failed(Exception):
    """A test found something wrong."""


def check(condition, message):
    if not condition:
        raise Failed(message)


class Ended:
    """What run.sh saw of the engine: whether it was running at the end, its exit code, how long it
    took to stop, and how often Docker had to start it again. Of the server, only the last. Of the
    front, what Docker thought of it at the end, and its exit code."""

    def __init__(self):
        was_running, code, seconds, restarts = os.environ["RUSTERISK_TEST_ENGINE"].split()
        self.was_running = was_running == "true"
        self.code, self.seconds, self.restarts = int(code), int(seconds), int(restarts)
        self.server_restarts = int(os.environ["RUSTERISK_TEST_SERVER_RESTARTS"])
        self.front = os.environ["RUSTERISK_TEST_FRONT"]

    def check(self, restarts=0, of_server=0):
        """of_server: the most that may be."""
        check(self.was_running, f"it was not running any more. It ended with code {self.code}")
        check(self.restarts == restarts,
              f"Docker has started it again {self.restarts} times, not {restarts}")
        check(self.server_restarts <= of_server,
              f"Docker has started the server again {self.server_restarts} times. "
              f"At most {of_server} would be right")
        check(self.front in ("", "healthy 0"), f"the front was {self.front}, and not healthy 0")
        check(self.code == 0, f"when it was told to stop, it ended with code {self.code}")
        check(self.seconds < 5, f"it took {self.seconds} s to stop")


LINES = 200  # of the log for each test that has failed
IMAGE_MB = 6  # everything that is in the image, which is the program. Measured: 5.7
READY = 0.5  # seconds from the start of the container until phones can call. Measured: 0.06 to 0.15


def small_and_quick():
    """run.sh has looked at the size and at the times, because the phones cannot."""
    size, started, ready = os.environ["RUSTERISK_TEST_PROGRAM"].split()
    megabytes = int(size) / 1_000_000
    seconds = (datetime.fromisoformat(ready) - datetime.fromisoformat(started)).total_seconds()
    detail = f"{megabytes:.1f} MB, and ready after {seconds * 1000:.0f} ms"
    check(megabytes <= IMAGE_MB, f"more than {IMAGE_MB} MB\n{detail}")
    check(0 <= seconds <= READY, f"not ready within {READY} s\n{detail}")
    return detail


def wait_until(condition, timeout, what):
    deadline = time.monotonic() + timeout
    while not condition():
        if time.monotonic() > deadline:
            raise Failed(f"waited {timeout} s for {what}")
        time.sleep(0.05)


_output = threading.Lock()


def masked(text):
    """Without the usernames of phones, because everyone can read the log of a run."""
    return re.sub(r"\bd[0-9a-f]{16}\b", "(a phone)", text)


def say(text):
    """In one piece, because two phases can run at the same time."""
    with _output:
        print(f"{masked(text)}\n", end="", flush=True)


def reason(error):
    """What a test says that has failed. An error that no test raises itself also says where it came
    from, because its words alone seldom do.
    """
    if isinstance(error, Failed):
        return str(error)
    ours = [s for s in traceback.extract_tb(error.__traceback__) if OURS in s.filename]
    steps = reversed(ours[-3:])
    came = ", from ".join(f"{os.path.basename(s.filename)}:{s.lineno} in {s.name}" for s in steps)
    return f"{type(error).__name__}: {error}\nat {came}"


def run(test, function, *args):
    """Run one test, print the result and save it for the summary."""
    started, began = time.monotonic(), time.time()
    try:
        ok, detail = True, function(*args) or ""
    except Exception as e:  # any error is a failed test, not a stopped run
        ok, detail = False, reason(e)
    result = {"test": test, "ok": ok, "detail": detail,
              "seconds": round(time.monotonic() - started, 1), "began": began, "ended": time.time()}
    with _output, open(RESULTS, "a") as f:
        f.write(json.dumps(result) + "\n")
    verdict = "PASS" if ok else "KNOWN" if test in KNOWN_FAULTS else "FAIL"
    lines = [f"{verdict:<5} {test:<3} {TESTS[test]} ({result['seconds']} s)"]
    say("\n".join(lines + [f"          {line}" for line in detail.splitlines()]))
    return ok


def said_during(log, result):
    """What the programs said while this test ran, in the order of time. Of lines that differ only
    in their numbers, only the last.
    """
    lines = []
    for line in log.splitlines():
        found = re.match(r"(\d{4}-\d\d-\d\dT\S+Z) ", line)
        if not found or "::door:" in line:  # a line for each request
            continue
        at = datetime.fromisoformat(found[1]).timestamp()
        if result["began"] - 1 < at < result["ended"] + 1:
            lines.append(masked(line))
    alike = itertools.groupby(sorted(lines), lambda line: re.sub(r"\d+", "", line))
    for _, them in alike:
        *others, last = them
        yield last + (f" (and {len(others)} before it)" if others else "")


def summary(suite, log):
    """Whether every test of this run has passed. The others belong to another run."""
    wanted = SUITES[suite]
    results = {}
    if os.path.exists(RESULTS):
        with open(RESULTS) as f:
            results = {r["test"]: r for r in map(json.loads, f)}
    print("\nResults")
    good = 0
    for test, name in wanted.items():
        is_known = test in KNOWN_FAULTS
        if test not in results:
            verdict = "did not run"
        elif results[test]["ok"]:
            verdict = "REPAIRED" if is_known else "passed"
        else:
            verdict = "known fault" if is_known else "FAILED"
        good += verdict in ("passed", "known fault")
        print(f"  {verdict:<12} {test:<3} {name}")
    unknown = sorted(set(results) - set(wanted))
    if unknown:
        print(f"  not in the list of tests: {', '.join(unknown)}")
    later = LATER if suite == "calls" else {}
    if later:
        print("\nNot run, because the engine cannot do this yet")
    for test, name in later.items():
        print(f"  {'later':<12} {test:<3} {name}")
    failed = [r for test, r in results.items() if not r["ok"] and test not in KNOWN_FAULTS]
    for result in failed[:3]:  # those after it often fail because of it
        print(f"\nWhat the programs said during {result['test']}")
        print("\n".join(list(said_during(log, result))[-LINES:]))
    known = len(KNOWN_FAULTS & set(wanted))
    print(f"\n{good} of {len(wanted)} are as expected" +
          (f", {known} of them a known fault" if known else "") +
          (f". {len(later)} more wait for a later stage" if later else ""))
    return 0 if good == len(wanted) and not unknown else 1
