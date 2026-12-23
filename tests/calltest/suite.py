"""The end-to-end tests. run.sh runs one phase at a time:

online     the server and Asterisk are both up
offline    the server has been stopped
restarted  Asterisk has been restarted while the server is still stopped
summary    print every result, and fail if any test failed or did not run
"""

import ipaddress
import json
import os
import secrets
import socket
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from . import api
from .audio import TONE_A, TONE_B
from .sip import SipClient, challenge
from .softphone import Softphone, place_call

WORK = "/work"
STATE = f"{WORK}/state.json"
RESULTS = f"{WORK}/results.jsonl"
TALK_SECONDS = 3.0

TESTS = {
    "1": "Two new extensions, and both devices register",
    "2a": "101 calls 102 with audio both ways",
    "2b": "102 calls 101 with audio both ways",
    "2c": "The audio check catches a one-way call through Asterisk",
    "3a": "Calls work both ways while the server is stopped",
    "3b": "Asterisk restarts and takes calls while the server is stopped",
    "4": "Wrong passwords are refused, and do not reveal which devices exist",
    "5": "Callers without a valid login cannot place a call",
    "6": "Numbers that should not work fail clearly and ring nobody",
    "7": "The AMI port cannot be reached from the phones network",
    "8": "A deleted extension's device can no longer register or call",
}


class Failed(Exception):
    """A test found something wrong."""


def check(condition, message):
    if not condition:
        raise Failed(message)


_output = threading.Lock()


def run(test, function, *args):
    """Run one test, print the result and save it for the summary."""
    started = time.monotonic()
    try:
        ok, detail = True, function(*args)
    except Exception as e:  # any error is a failed test, not a stopped run
        ok, detail = False, str(e) if isinstance(e, Failed) else f"{type(e).__name__}: {e}"
    result = {"test": test, "ok": ok, "detail": detail,
              "seconds": round(time.monotonic() - started, 1)}
    with _output:
        with open(RESULTS, "a") as f:
            f.write(json.dumps(result) + "\n")
        show(result)
    return ok


def show(result):
    print(f"{'PASS' if result['ok'] else 'FAIL'}  {result['test']:<3} "
          f"{TESTS[result['test']]} ({result['seconds']} s)")
    for line in result["detail"].splitlines():
        print(f"          {line}")


def wait_until(condition, timeout, what):
    deadline = time.monotonic() + timeout
    while not condition():
        if time.monotonic() > deadline:
            raise Failed(f"waited {timeout} s for {what}")
        time.sleep(0.1)


def asterisk():
    """Asterisk's address on the phones network."""
    return socket.gethostbyname("asterisk")


def wait_for_sip(timeout=60):
    def answers():
        try:
            with SipClient(asterisk()) as client:
                return client.options(timeout=1) is not None
        except OSError:
            return False
    wait_until(answers, timeout, "Asterisk to answer SIP")


def phone(name, device, source):
    return Softphone(name, WORK, asterisk(), source, device["username"], device["password"])


def confirm(sides):
    detail = "\n".join(str(s) for s in sides)
    check(all(s.ok for s in sides), detail)
    return detail


# -- online ----------------------------------------------------------------


class Online:
    def __init__(self):
        with open(f"{WORK}/admin-token") as f:
            self.token = f.read().strip()
        self.devices = {}

    def ready(self):
        wait_until(api.is_up, 60, "the server's health check")
        wait_for_sip()
        wait_until(lambda: self.api("GET", "/api/v1/status")["asterisk"] == "connected",
                   30, "the server to connect to Asterisk")

    def api(self, method, path, body=None, expect=200):
        return api.call(method, path, self.token, body, expect)

    def create(self, number, name):
        made = self.api("POST", "/api/v1/extensions", {"number": number, "name": name}, 201)
        check(made.get("applied") is True, f"extension {number} was saved but not applied")
        check(made["device"]["realm"] == "rusterisk", f"realm is {made['device']['realm']}")
        self.devices[number] = made["device"]

    def run(self):
        """Start with what the other tests need, then run those at the same time."""
        self.phones = {}
        try:
            if not run("1", self.two_extensions):
                return
            self.create("103", "One way caller")
            self.create("104", "One way callee")
            self.create("105", "Bystander")
            self.create("106", "Direct SIP")
            self.create("107", "Leaver")
            with open(STATE, "w") as f:
                json.dump(self.devices, f)
            self.start("103", TONE_A)
            self.start("104", "silence")
            self.start("105", TONE_B)
            with ThreadPoolExecutor(8) as pool:
                for job in (self.both_directions, self.one_way, self.refusals,
                            lambda: run("4", self.wrong_passwords),
                            lambda: run("7", self.ami_unreachable),
                            lambda: run("8", self.deleted_extension)):
                    pool.submit(job)
        finally:
            for p in self.phones.values():
                p.stop()

    def start(self, number, source):
        self.phones[number] = phone(number, self.devices[number], source)
        self.phones[number].start()

    def two_extensions(self):
        self.ready()
        self.create("101", "Reception")
        self.create("102", "Workshop")
        self.start("101", TONE_A)
        self.start("102", TONE_B)
        for number in ("101", "102"):
            self.phones[number].wait_registered()
        a, b = self.devices["101"]["username"], self.devices["102"]["username"]
        check(a != b, "both extensions got the same device")
        return f"101 is {a}, 102 is {b}"

    def both_directions(self):
        a, b = self.phones["101"], self.phones["102"]
        run("2a", lambda: confirm(place_call(a, b, "102", (TONE_A, TONE_B), TALK_SECONDS)))
        run("2b", lambda: confirm(place_call(b, a, "101", (TONE_B, TONE_A), TALK_SECONDS)))

    def one_way(self):
        def test():
            for number in ("103", "104"):
                self.phones[number].wait_registered()
            caller, callee = place_call(self.phones["103"], self.phones["104"], "104",
                                        (TONE_A, TONE_B), TALK_SECONDS)
            detail = f"{caller}\n{callee}"
            check(callee.ok and not caller.ok,
                  "expected only the caller to hear nothing\n" + detail)
            return "104 is muted on purpose\n" + detail
        run("2c", test)

    # Tests 5 and 6 share the bystander, so one follows the other.
    def refusals(self):
        run("5", lambda: self.rings_nobody(self.strangers))
        run("6", lambda: self.rings_nobody(self.bad_numbers))

    def rings_nobody(self, attempts):
        """Make attempts that must fail, then one that must work.

        The last call shows that the bystander could have been rung, so silence
        before it means something.
        """
        bystander = self.phones["105"]
        bystander.wait_registered()
        since = bystander.mark()
        detail = attempts()
        with self.client("106") as client:
            good = client.invite("105")
        check(good.answered, f"a valid call to 105 should work, got: {good}")
        rung = {e["id"] for e in bystander.seen(
            "CALL_INCOMING", "CALL_REMOTE_SDP", "CALL_ESTABLISHED", since=since) if "id" in e}
        check(len(rung) == 1, f"105 was called {len(rung)} times, only the valid call should ring")
        return f"{detail}\n105 rang only for the valid call: {good}"

    def client(self, number):
        device = self.devices[number]
        return SipClient(asterisk(), device["username"], device["password"])

    def strangers(self):
        known = self.devices["106"]["username"]
        callers = {
            "anonymous": ("anonymous", None),
            "an extension number": ("101", None),
            "a known device, no password": (known, None),
            "a known device, wrong password": (known, secrets.token_hex(16)),
            "an unknown device": (random_device(), secrets.token_hex(16)),
        }

        def attempt(who):
            username, password = callers[who]
            with SipClient(asterisk(), username, password) as client:
                return client.invite("105")
        return self.all_fail(callers, attempt, lambda a: a.refused)

    def bad_numbers(self):
        victim = f"PJSIP/{self.devices['105']['username']}"
        numbers = [
            "199", "999999", "000", "9" * 200,
            "105&PJSIP/x", f"105&{victim}", f"199&{victim}", f"199%26{victim}",
            victim, "105,30,g", f"199,1)&Dial({victim}", "Local/105@default",
            "${EXTEN:0:0}105", "s", "h", "i", "t",
        ]

        def attempt(number):
            with self.client("106") as client:
                return client.invite(number)

        def failed(a):
            # A 401 here means the login failed and the number was never tried.
            # An announcement (183) before the refusal is fine. Ringing is not.
            return (a.signed is not None and a.final is not None
                    and a.final.status >= 400 and a.final.status not in (401, 407)
                    and not any(r.status == 180 for r in a.responses))
        return self.all_fail(numbers, attempt, failed)

    @staticmethod
    def all_fail(cases, attempt, failed):
        with ThreadPoolExecutor(6) as pool:
            results = dict(zip(cases, pool.map(attempt, cases)))
        bad = [f"{case}: {a}" for case, a in results.items() if not failed(a)]
        check(not bad, "not refused clearly:\n" + "\n".join(bad))
        groups = {}
        for case, a in results.items():
            short = case if len(case) < 40 else case[:12] + "..."
            groups.setdefault(str(a.final), []).append(short)
        return "\n".join(f"{status}: {'  '.join(c)}" for status, c in groups.items())

    def wrong_passwords(self):
        known = self.devices["106"]
        with self.client("106") as client:
            right = client.register()
            check(right.answered, f"the right password should register, got: {right}")
            client.register(expires=0)

        users = {"known": known["username"], "unknown": random_device()}
        for method in ("register", "invite"):
            seen = {}
            for who, username in users.items():
                with SipClient(asterisk(), username, secrets.token_hex(16)) as client:
                    attempt = client.register() if method == "register" else client.invite("105")
                check(attempt.refused, f"{method} by {who} device: {attempt}")
                seen[who] = [shape(r) for r in attempt.first + (attempt.signed or [])]
            check(len(seen["known"]) == len(seen["unknown"]),
                  f"{method} takes a different number of steps for an unknown device")
            for known_part, unknown_part in zip(sum(seen["known"], ()), sum(seen["unknown"], ())):
                check(known_part == unknown_part, f"{method} shows which devices exist\n"
                      f"known:   {known_part}\nunknown: {unknown_part}")
        return f"both get: {attempt}"

    def ami_unreachable(self):
        here = asterisk()
        # Docker prints words such as "invalid IP" where there is no address.
        addresses = [a for a in os.environ["RUSTERISK_TEST_ADDRESSES"].split() if is_address(a)]
        check(here in addresses, f"asterisk is {here}, but Docker reports {addresses}")
        # Without these two, a stopped Asterisk or a dead AMI would pass.
        check(connects(here, 8088), f"{here}:8088 should be open to phones")
        check(self.api("GET", "/api/v1/status")["asterisk"] == "connected",
              "AMI is not in use, so this test proves nothing")
        found = {i[4][0] for i in socket.getaddrinfo("asterisk", None)} | set(addresses)
        with ThreadPoolExecutor(8) as pool:
            reached = [a for a, ok in zip(found, pool.map(lambda a: connects(a, 5038), found))
                       if ok]
        check(not reached, f"AMI answers phones on {', '.join(reached)}")
        return f"no answer on {len(found)} addresses, while the server is connected to AMI"

    def deleted_extension(self):
        with self.client("107") as leaver:
            before = leaver.register()
            check(before.answered, f"107 should register before it is deleted, got: {before}")
            self.api("DELETE", "/api/v1/extensions/107", expect=204)
            started = time.monotonic()
            wait_until(lambda: leaver.register().refused, 5, "107 to be refused")
            took = time.monotonic() - started
            call = leaver.invite("105")
        check(call.refused, f"the deleted device could still call: {call}")
        with self.client("106") as client:
            to = client.invite("107")
        check(to.final and to.final.status >= 400, f"calling 107 after deletion: {to}")
        return f"refused {took:.1f} s after deletion. Calling 107 now gives {to.final}"


def random_device():
    return "d" + secrets.token_hex(8)


def shape(response):
    """What a response reveals, without the parts that are meant to vary."""
    return (response.status, response.reason, sorted(n for n, _ in response.headers),
            [{k: v if k in ("realm", "algorithm", "qop", "stale") else "" for k, v in c.items()}
             for c in challenge(response)])


def is_address(text):
    try:
        return bool(ipaddress.ip_address(text))
    except ValueError:
        return False


def connects(address, port):
    try:
        socket.create_connection((address, port), 2).close()
        return True
    except OSError:
        return False


# -- without the server ----------------------------------------------------


def calls_without_server(directions):
    check(not api.is_up(), "the server is still up, so this test proves nothing")
    wait_for_sip()
    with open(STATE) as f:
        devices = json.load(f)
    with phone("101-offline", devices["101"], TONE_A) as a, \
         phone("102-offline", devices["102"], TONE_B) as b:
        a.wait_registered()
        b.wait_registered()
        sides = place_call(a, b, "102", (TONE_A, TONE_B), TALK_SECONDS)
        if directions == 2:
            sides += place_call(b, a, "101", (TONE_B, TONE_A), TALK_SECONDS)
        return confirm(sides)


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
    passed = sum(r["ok"] for r in results.values())
    print(f"\n{passed} of {len(TESTS)} passed")
    return 0 if passed == len(TESTS) else 1


def main():
    phase = sys.argv[1]
    if phase == "online":
        Online().run()
        return 0 if os.path.exists(STATE) else 1  # the other phases need it
    elif phase == "offline":
        run("3a", calls_without_server, 2)
    elif phase == "restarted":
        run("3b", calls_without_server, 1)
    elif phase == "summary":
        return summary()
    else:
        sys.exit(f"unknown phase {phase}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
