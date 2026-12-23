"""The list of tests, and how their results are kept and shown."""

import json
import os
import threading
import time

WORK = "/work"
RESULTS = f"{WORK}/results.jsonl"

TESTS = {
    "0": "Asterisk waits for a server that starts later, on empty storage",
    "1a": "Two new extensions, and both devices register",
    "1b": "An emergency number cannot become an extension",
    "2a": "101 calls 102 with audio both ways",
    "2b": "102 calls 101 with audio both ways",
    "2c": "The audio check catches a one-way call through Asterisk",
    "2d": "Hold and resume",
    "3a": "Calls work both ways while the server is stopped",
    "3c": "Stopping Asterisk ends a call in progress cleanly",
    "3b": "Phones can be called after Asterisk restarts, without registering again",
    "4": "Wrong passwords are refused, and do not reveal which devices exist",
    "5": "Callers without a valid login cannot place a call",
    "6": "Numbers that should not work get 404 and ring nobody",
    "7": "The AMI port cannot be reached from the phones network",
    "8": "A deleted extension's device can no longer register or call",
    "9a": "Every emergency number gets 503 at once, and is recorded",
    "9b": "000 gets through from a device at its call limit",
    "9c": "A call transferred to 000 loses its time limit",
    "10": "Busy, no answer, offline and no devices each get the right reply",
    "11": "The limit per device counts calls it starts, not calls it receives",
    "12a": "The longest-call limit holds for callers",
    "12b": "The longest-call limit holds for the people they called",
    "13a": "Blind transfer",
    "13b": "Attended transfer",
    "13c": "A transfer to an unknown number comes back",
    "13d": "A transfer to a busy phone comes back",
    "14": "A phone cannot forward its calls to numbers or channels",
    "15a": "A mobile calls a desk phone",
    "15b": "Desk and mobile ring together, and the mobile answers",
    "15c": "Desk and mobile ring together, and the desk phone answers",
    "16": "A revoked phone that Asterisk still knows can call 000, and nothing else",
    "17": "A server that lost its database stops, and calls still work",
}


class Failed(Exception):
    """A test found something wrong."""


def check(condition, message):
    if not condition:
        raise Failed(message)


def wait_until(condition, timeout, what):
    deadline = time.monotonic() + timeout
    while not condition():
        if time.monotonic() > deadline:
            raise Failed(f"waited {timeout} s for {what}")
        time.sleep(0.05)


_output = threading.Lock()


def run(test, function, *args):
    """Run one test, print the result and save it for the summary."""
    started = time.monotonic()
    try:
        ok, detail = True, function(*args) or ""
    except Exception as e:  # any error is a failed test, not a stopped run
        ok, detail = False, str(e) if isinstance(e, Failed) else f"{type(e).__name__}: {e}"
    result = {"test": test, "ok": ok, "detail": detail,
              "seconds": round(time.monotonic() - started, 1)}
    with _output:
        with open(RESULTS, "a") as f:
            f.write(json.dumps(result) + "\n")
        print(f"{'PASS' if ok else 'FAIL'}  {test:<3} {TESTS[test]} ({result['seconds']} s)")
        for line in detail.splitlines():
            print(f"          {line}")
    return ok


def summary():
    results = {}
    if os.path.exists(RESULTS):
        with open(RESULTS) as f:
            results = {r["test"]: r for r in map(json.loads, f)}
    print("\nResults")
    for test, name in TESTS.items():
        verdict = "did not run" if test not in results else \
            "passed" if results[test]["ok"] else "FAILED"
        print(f"  {verdict:<12} {test:<3} {name}")
    unknown = sorted(set(results) - set(TESTS))
    if unknown:
        print(f"  not in the list of tests: {', '.join(unknown)}")
    passed = sum(test in results and results[test]["ok"] for test in TESTS)
    print(f"\n{passed} of {len(TESTS)} passed")
    return 0 if passed == len(TESTS) and not unknown else 1
