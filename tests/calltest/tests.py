"""The tests that need the server and Asterisk. Each takes the site under test.

Numbers that start with 29 belong to devices that have a trunk for emergency
calls: see tests/test-trunk.conf. For everyone else there is none.
"""

import csv
import hashlib
import ipaddress
import json
import os
import secrets
import socket
import time
from concurrent.futures import ThreadPoolExecutor

from . import api
from .audio import TONE_A, TONE_B, measure
from .results import WORK, Failed, check, wait_until
from .sip import SipPhone, challenge, forward, reject, ring
from .site import asterisk
from .softphone import PhoneError, connect, end_call, place_call, talk, wait_for_audio

TALK_SECONDS = 3.0
# Set once for Asterisk and the tests together, in compose.test.yaml.
RING_SECONDS = float(os.environ["RUSTERISK_TEST_RING_SECONDS"])
CALL_SECONDS = float(os.environ["RUSTERISK_TEST_MAX_CALL_SECONDS"])
CALL_RECORDS = "/asterisk-spool/log/cdr-csv/Master.csv"
GENERATED = "/generated"
AT_ONCE = 1.0  # seconds

EMERGENCY = "000 0000 106 110 111 112 117 118 119 911 933 999".split()
TRUNK = "299"
NUMBERS = """
    103 104 105 121 122 131 132 133 141 142 143 144 151 152 154 155 156 157 158
    161 162 163 164 165 166 171 172 124 291 292 293 294 295 299
""".split()


def confirm(sides):
    detail = "\n".join(str(s) for s in sides)
    check(all(s.ok for s in sides), detail)
    return detail


# -- starting up -----------------------------------------------------------


def started_before_server(site):
    with open(f"{WORK}/before-server.json") as f:
        before = json.load(f)
    check(not before["server"], "the server was already up, so this test proves nothing")
    check(not before["sip"], "Asterisk took calls before it had its files")
    site.wait_until_ready()
    first, now = (os.environ[f"RUSTERISK_TEST_ASTERISK_{w}"] for w in ("FIRST", "NOW"))
    check(first and first == now,
          f"Asterisk was restarted while it waited: started {first}, then {now}")
    return "it waited, then started by itself once the files were there"


def two_extensions(site, phones):
    for number, tone in (("101", TONE_A), ("102", TONE_B)):
        site.create(number)
        phones.append(site.phone(number, tone))
    a, b = site.username("101"), site.username("102")
    check(a != b, "both extensions got the same device")
    for phone in phones:
        phone.start()
    for phone in phones:
        phone.wait_registered()
    return f"101 is {a}, 102 is {b}"


def emergency_numbers_banned(site):
    for number in EMERGENCY:
        error = site.api("POST", "/api/v1/extensions", {"number": number, "name": "Test"}, 400)
        check(error["error"]["code"], f"no error code for {number}")
    listed = {e["number"] for e in site.api("GET", "/api/v1/extensions")}
    check(not listed & set(EMERGENCY), f"the list has {listed & set(EMERGENCY)}")
    return f"refused: {' '.join(EMERGENCY)}"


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


def hold(holder, held):
    connect(holder, held, "102")
    talk(0.5, holder, held)
    holder.command("hold")
    talk(2.5, holder, held)
    holder.command("resume")
    talked = talk(2.5, holder, held)
    sides = end_call(holder, held, (TONE_A, TONE_B), talked)
    during = measure(held.wav, last=2.2, until=talked + 0.1)
    check(during.seconds[TONE_A] <= 0.2,
          f"while on hold, 102 still heard 101 for {during.seconds[TONE_A]:.1f} of 2.2 s")
    # The music may start softly. Silence means that the call was never put on
    # hold, or that a real caller would think it had been cut off.
    music = during.loud - sum(during.seconds.values())
    check(music >= 0.5, f"while on hold, 102 heard music for only {music:.1f} of 2.2 s")
    return f"on hold, 102 heard music and not 101. After that:\n{confirm(sides)}"


def mobile_calls_desk(mobile, desk):
    return two_way(mobile, desk, "124", (TONE_A, TONE_B))


def ring_together(caller, answers, other):
    """Both of 123's phones ring. One answers, and the other stops."""
    other.since = other.mark()
    sides = place_call(caller, answers, "123", (TONE_B, TONE_A), TALK_SECONDS, before_answer=(
        lambda: other.wait("CALL_INCOMING", since=other.since, timeout=3)))
    stopped = other.wait("CALL_CLOSED", since=other.since, timeout=1)
    check(not other.seen("CALL_ESTABLISHED", since=other.since), "both phones took the call")
    check(stopped["at"] < answers.wait("CALL_CLOSED", since=answers.since)["at"] - 1,
          f"{other.name} went on ringing during the call")
    return f"{other.name} rang too, and stopped\n{confirm(sides)}"


def transfer(site, attended):
    """132 calls 131, who passes the call to 133."""
    tag = "-attended" if attended else "-blind"
    with site.sip("131", register=True) as desk, \
         site.phone("132", TONE_A, tag=tag) as caller, \
         site.phone("133", TONE_B, tag=tag) as target:
        caller.wait_registered()
        target.wait_registered()
        caller.dial("131")
        caller.wait("CALL_ESTABLISHED")
        first = desk.wait_incoming().call
        if attended:
            second = desk.invite("133", keep=True)
            check(second.answered, f"131 could not call 133: {second}")
            result = first.transfer("133", replacing=second.call)
        else:
            result = first.transfer("133")
        check(result.answered, f"the transfer was refused: {result}")
        target.wait("CALL_ESTABLISHED", timeout=5)
        wait_until(lambda: any(" 200" in n for n in first.notices), 5,
                   f"the transfer to succeed, got {first.notices}")
        first.hangup()
        wait_for_audio(target)
        return confirm(end_call(caller, target, (TONE_A, TONE_B),
                                talk(TALK_SECONDS, caller, target)))


def transfer_comes_back(site, target):
    """158 calls 156, who passes the call to a number that cannot take it."""
    with site.sip("156", register=True) as desk, site.sip("158") as caller, \
         site.sip("157", register=True, on_call=reject("486 Busy Here")) as busy:
        call = caller.invite("156", keep=True)
        check(call.answered, f"158 could not call 156: {call}")
        first = desk.wait_incoming().call
        result = first.transfer(target)
        check(result.answered, f"the transfer was refused: {result}")
        first.hangup()  # as a phone does when its transfer is accepted
        try:
            back = desk.wait_incoming(2, timeout=5)
        except PhoneError:
            ended = "cut off" if call.call.ended.is_set() else "left waiting"
            raise Failed(f"156 was not rung again, and the caller was {ended}") from None
        wait_until(lambda: back.call, 2, "156 to answer")
        check(len(busy.incoming) == (target == "157"), "the wrong phone was tried")
        # The caller must be connected to 156 again: up now, and gone when 156 hangs up.
        check(not call.call.ended.wait(0.5), "156 was rung again, but the caller was cut off")
        back.call.hangup()
        check(call.call.ended.wait(3), "the caller was not connected to 156")
    return "156 was rung again and got the caller back"


# -- who may call, and what ------------------------------------------------


def rings_nobody(site, bystander, attempts):
    """Make attempts that must fail, then one that must work.

    The last call shows that the bystander could have been rung, so silence
    before it means something.
    """
    bystander.wait_registered()
    since = bystander.mark()
    detail = attempts(site)
    with site.sip("121") as phone:
        good = phone.invite("105")
    check(good.answered, f"a valid call to 105 should work, got: {good}")
    rung = {e["id"] for e in bystander.seen(
        "CALL_INCOMING", "CALL_REMOTE_SDP", "CALL_ESTABLISHED", since=since) if "id" in e}
    check(len(rung) == 1, f"105 was called {len(rung)} times, only the valid call should ring")
    return f"{detail}\n105 rang only for the valid call"


def strangers(site):
    known = site.username("121")
    callers = {
        "anonymous": ("anonymous", None),
        "an extension number": ("101", None),
        "a known device, no password": (known, None),
        "a known device, wrong password": (known, secrets.token_hex(16)),
        "an unknown device": (random_device(), secrets.token_hex(16)),
    }

    def attempt(who):
        with SipPhone(asterisk(), *callers[who]) as phone:
            return phone.invite("105")
    return all_get(callers, attempt, lambda a: a.refused)


def bad_numbers(site):
    victim = f"PJSIP/{site.username('105')}"
    numbers = [
        "199", "999999", "7", "1234567", "0101", "9" * 200,
        "105&PJSIP/x", f"105&{victim}", f"199&{victim}", f"199%26{victim}",
        victim, "105,30,g", f"199,1)&Dial({victim}", "$%7BEXTEN%3A0%3A0%7D105",
        "s", "h", "i", "t",
    ]
    # A second @ makes the whole packet malformed, and Asterisk may drop it.
    malformed = "Local/105@default"

    def attempt(number):
        with site.sip("121") as phone:
            return phone.invite(number, timeout=1.5 if number == malformed else 8)
    detail = all_get(numbers, attempt, lambda a: a.status == 404 and not a.progress)
    dropped = attempt(malformed)
    check(dropped.status is None or dropped.status >= 400, f"{malformed}: {dropped}")
    return f"{detail}\n{malformed}: {dropped}"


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


def wrong_passwords(site):
    with site.sip("121") as phone:
        right = phone.register()
        check(right.answered, f"the right password should register, got: {right}")
        phone.register(expires=0)

    users = {"known": site.username("121"), "unknown": random_device()}
    for method in ("register", "invite"):
        seen = {}
        for who, username in users.items():
            with SipPhone(asterisk(), username, secrets.token_hex(16)) as phone:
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


def ami_unreachable(site):
    here = asterisk()
    # Docker prints words such as "invalid IP" where there is no address.
    addresses = [a for a in os.environ["RUSTERISK_TEST_ADDRESSES"].split() if is_address(a)]
    check(here in addresses, f"asterisk is {here}, but Docker reports {addresses}")
    # Without these two, a stopped Asterisk or a dead AMI would pass.
    with site.sip("121") as phone:
        check(phone.options(), f"{here} should answer SIP")
    check(site.api("GET", "/api/v1/status")["asterisk"] == "connected",
          "AMI is not in use, so this test proves nothing")
    found = {i[4][0] for i in socket.getaddrinfo("asterisk", None)} | set(addresses)
    with ThreadPoolExecutor(8) as pool:
        reached = [a for a, ok in zip(found, pool.map(lambda a: connects(a, 5038), found)) if ok]
    check(not reached, f"AMI answers phones on {', '.join(reached)}")
    return f"no answer on {len(found)} addresses, while the server is connected to AMI"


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


def deleted_extension(site):
    with site.sip("122") as leaver:
        before = leaver.register()
        check(before.answered, f"122 should register before it is deleted, got: {before}")
        site.delete("extensions/122")
        started = time.monotonic()
        wait_until(lambda: leaver.register().refused, 5, "122 to be refused")
        took = time.monotonic() - started
        call = leaver.invite("105")
    check(call.refused, f"the deleted device could still call: {call}")
    with site.sip("121") as phone:
        to = phone.invite("122")
    check(to.status == 404, f"calling 122 after deletion: {to}")
    return f"refused {took:.1f} s after deletion. Calling 122 now gets 404"


# -- emergency calls -------------------------------------------------------


def emergency_numbers(site):
    def attempt(number):
        with site.sip("121") as phone:
            return phone.invite(number)
    # Some phones add a context to short numbers.
    dialled = [*EMERGENCY, "000;phone-context=+61"]
    detail = all_get(dialled, attempt, lambda a: a.status == 503 and not a.progress
                     and a.seconds < AT_ONCE)

    def unrecorded():
        recorded = set()
        if os.path.exists(CALL_RECORDS):
            with open(CALL_RECORDS, newline="") as f:
                # The mark in the first field keeps these records for longer.
                recorded = {row[2] for row in csv.reader(f)
                            if row[1] == "121" and row[0] == f"emergency-{row[2]}"}
        return " ".join(n for n in EMERGENCY if n not in recorded)
    try:
        wait_until(lambda: not unrecorded(), 3, "call records")
    except Failed:
        raise Failed(f"no call record marked as an emergency for {unrecorded()}") from None
    return detail


def calls_from(trunk, number):
    return [i for i in list(trunk.incoming) if f"sip:{number}@" in i.invite.get("from")]


def emergency_at_limit(site, trunk):
    with site.sip("292") as busy, site.sip("154", register=True):
        for _ in range(4):
            call = busy.invite("154", keep=True)
            check(call.answered, f"292 could not start its first 4 calls: {call}")
        extra = busy.invite("154")
        check(extra.status == 503, f"292 is not at its limit, a fifth call got: {extra}")
        emergency = busy.invite("000")
    check(emergency.answered and calls_from(trunk, "292"),
          f"000 did not reach the trunk: {emergency}")
    return "a fifth call got 503, and 000 reached the trunk"


def emergency_by_transfer(site, trunk):
    """Two calls start together. The one passed on to 000 must outlive the other."""
    with site.sip("293") as caller, site.sip("155", register=True) as desk:
        moved = caller.invite("155", keep=True)
        control = caller.invite("155", keep=True)
        check(moved.answered and control.answered, f"no call: {moved}, {control}")
        started = time.monotonic()
        result = desk.incoming[0].call.transfer("000")
        check(result.answered, f"the transfer was refused: {result}")
        wait_until(lambda: calls_from(trunk, "293"), 3, "000 to reach the trunk")
        check(control.call.ended.wait(CALL_SECONDS + 3), "the other call outlived the limit too")
        check(not moved.call.ended.wait(1.5) and not calls_from(trunk, "293")[0].call.ended.is_set(),
              "the emergency call was cut off")
        return (f"the other call ended after {control.call.ended_at - started:.1f} s, "
                f"and 000 was still up at {time.monotonic() - started:.1f} s")


# -- when the server is in trouble -----------------------------------------


def revoke_unheard(site):
    """Revoke 295 while the server cannot reach Asterisk to make it reload."""
    with site.sip("154", register=True), site.sip("295") as phone:
        call = phone.invite("154")
        check(call.answered, f"295 should be able to call before it is revoked: {call}")
    gone = site.api("DELETE", f"/api/v1/devices/{site.username('295')}", timeout=30)
    check(gone["applied"] is False, "Asterisk was told after all, so this test proves nothing")
    with open(f"{WORK}/revoked", "w") as f:
        f.write(site.username("295"))


def revoked_phone(site):
    check(os.path.exists(f"{WORK}/revoked"), "295 could not be revoked, see above")
    check(not api.is_up(), "the server is still up, so this test proves nothing")
    with site.sip(TRUNK, register=True) as trunk, site.sip("154", register=True) as other, \
         site.sip("295") as phone:
        for number in ("154", "199"):
            call = phone.invite(number)
            check(call.signed and call.refused, f"the revoked phone called {number}: {call}")
        check(not other.incoming, "the revoked phone rang 154")
        emergency = phone.invite("000", keep=True)
        check(emergency.answered and calls_from(trunk, "295"),
              f"000 did not reach the trunk: {emergency}")
        # Its one call must not become a way to connect other people.
        passed_on = emergency.call.transfer("154")
        leg = calls_from(trunk, "295")[0].call
        # Asterisk may refuse the phone, or accept and then hang up on the trunk.
        wait_until(lambda: passed_on.status == 403 or leg.ended.is_set() or other.incoming,
                   5, f"the transfer to be refused, got {passed_on}")
        check(not other.incoming, "the revoked phone transferred a call to 154")
        with site.sip("121") as good:
            control = good.invite("154")
            check(control.answered, f"a phone that is not revoked should reach 154: {control}")
            # Asterisk still lets it register, so only the directory keeps calls away.
            check(phone.register().answered, "Asterisk no longer knows the revoked phone")
            called = good.invite("295")
        check(called.refused and not phone.incoming, f"the revoked phone was called: {called}")
    return (f"a normal call got {call.responses[-1]}, 000 reached the trunk, a transfer "
            f"to 154 was refused, and a call to it got {called.responses[-1]}")


def fingerprint():
    """The generated files. A file that was replaced has another inode."""
    found = {}
    for name in sorted(os.listdir(GENERATED)):
        path = os.path.join(GENERATED, name)
        with open(path, "rb") as f:
            found[name] = [os.stat(path).st_ino, hashlib.sha256(f.read()).hexdigest()]
    return found


def lost_database(site, before):
    status, code = os.environ["RUSTERISK_TEST_SERVER_STATE"].split()
    check(status == "exited" and code != "0",
          f"the server should stop with an error, but it is {status} (exit code {code})")
    with open(f"{WORK}/server.log") as f:
        log = f.read()
    # Without this, any other failure to start would pass.
    check("RUSTERISK_START_EMPTY" in log, f"the server did not say why it stopped:\n{log[-500:]}")
    after = fingerprint()
    changed = [n for n in before.keys() | after.keys() if before.get(n) != after.get(n)]
    check(before and not changed, f"the server changed {', '.join(changed) or 'nothing'}")
    with site.phone("101", TONE_A, tag="-lost") as a, site.phone("102", TONE_B, tag="-lost") as b:
        a.wait_registered()
        b.wait_registered()
        sides = place_call(a, b, "102", (TONE_A, TONE_B), TALK_SECONDS)
    return f"it explained why, and left {len(after)} files alone\n{confirm(sides)}"


# -- results and limits ----------------------------------------------------


def results(site):
    site.delete(f"devices/{site.username('144')}")
    left = next(e for e in site.api("GET", "/api/v1/extensions") if e["number"] == "144")
    check(not left["devices"], "144 still has its device")
    cases = {"busy": ("141", 486), "no answer": ("142", 480),
             "offline": ("143", 480), "no devices": ("144", 480)}

    def attempt(case):
        with site.sip("121") as phone:
            return phone.invite(cases[case][0], timeout=RING_SECONDS + 5)
    with site.sip("141", register=True, on_call=reject("486 Busy Here")), \
         site.sip("142", register=True, on_call=ring) as ringing:
        with ThreadPoolExecutor(4) as pool:
            got = dict(zip(cases, pool.map(attempt, cases)))
        for case, (number, status) in cases.items():
            check(got[case].status == status, f"{case} should get {status}: {got[case]}")
            if case != "no answer":
                check(got[case].seconds < AT_ONCE, f"{case} took {got[case].seconds:.1f} s")
        took = got["no answer"].seconds
        check(abs(took - RING_SECONDS) < 1, f"142 rang for {took:.1f} s, not {RING_SECONDS} s")
        check(got["no answer"].progress, "the caller was not told that 142 was ringing")
        check(ringing.incoming[0].cancelled.wait(1), "142 went on ringing after that")
    return "\n".join(f"{case}: {a.responses[-1]} after {a.seconds:.1f} s" for case, a in got.items())


def device_limit(site):
    with site.sip("291", register=True) as limited, site.sip("151", register=True) as other, \
         site.sip("152", register=True) as third:
        calls = [limited.invite("151", keep=True) for _ in range(4)]
        check(all(c.answered for c in calls), f"4 calls should work: {[str(c) for c in calls]}")
        fifth = limited.invite("151")
        check(fifth.status == 503 and len(other.incoming) == 4, f"a fifth call got: {fifth}")
        to_limited = third.invite("291", keep=True)
        check(to_limited.answered, f"a device at its limit must still receive: {to_limited}")
        more = [third.invite("151", keep=True) for _ in range(2)]
        check(all(m.answered for m in more), f"151 should receive 6 calls: {more[-1]}")
        started = other.invite("152")
        check(started.answered, f"with 6 calls received, 151 could not start one: {started}")
        calls[0].call.hangup()
        wait_until(lambda: limited.invite("151").answered, 2, "a finished call to stop counting")
    return "4 started, the fifth got 503. 151 received 6, and could still start one"


def longest_call(site, side):
    """Join two calls through a third phone, so only one kind of limit is left.

    In a normal call, a limit on either side ends both. After an attended
    transfer the phone in the middle is gone, and what is left is two callers,
    or two phones that were called.
    """
    middle_number, ends = {"callers": ("161", ("164", "165")),
                           "called": ("166", ("162", "163"))}[side]
    with site.sip(middle_number, register=True) as middle, \
         site.sip(ends[0], register=True) as one, site.sip(ends[1], register=True) as two:
        started = time.monotonic()
        if side == "callers":
            left = [p.invite(middle_number, keep=True) for p in (one, two)]
            check(all(a.answered for a in left), f"no call: {left[0]}, {left[1]}")
            left = [a.call for a in left]
            legs = [i.call for i in middle.incoming]
        else:
            attempts = [middle.invite(n, keep=True) for n in ends]
            check(all(a.answered for a in attempts), f"no call: {attempts[0]}, {attempts[1]}")
            left = [p.incoming[0].call for p in (one, two)]
            legs = [a.call for a in attempts]
        result = legs[0].transfer(ends[1], replacing=legs[1])
        check(result.answered, f"the transfer was refused: {result}")
        wait_until(lambda: any(" 200" in n for n in legs[0].notices), 3, "the calls to be joined")
        for leg in legs:
            leg.hangup()
        for call in left:
            check(call.ended.wait(CALL_SECONDS + 3), f"still up {CALL_SECONDS + 3:.0f} s later")
        took = [c.ended_at - started for c in left]
        check(all(abs(t - CALL_SECONDS) < 1.5 for t in took),
              f"ended after {took[0]:.1f} s and {took[1]:.1f} s, not {CALL_SECONDS} s")
        return f"with the limit at {CALL_SECONDS:.0f} s, both ended after {took[0]:.1f} s"


def forwarding(site, trunk):
    server = asterisk()
    contacts = [f"<sip:{t}@{server}>" for t in
                ("172", "000", "Local%2F172%40extensions", "Local%2F000%40emergency",
                 f"PJSIP%2F{site.username('172')}")]
    lines = []
    with site.sip("171", register=True) as forwards, site.sip("172", register=True) as target, \
         site.sip("294") as caller:
        for contact in contacts:
            forwards.on_call = forward(contact)
            result = caller.invite("171", timeout=RING_SECONDS + 5)
            check(result.status and result.status >= 400, f"forward to {contact}: {result}")
            lines.append(f"{contact.split('@')[0][5:]}: {result.responses[-1]}")
        check(len(forwards.incoming) == len(contacts), "171 did not get every call")
        check(not target.incoming, "172 was rung by a forward")
        reached = calls_from(trunk, "294") + calls_from(trunk, "171")
        check(not reached, "a forward reached the emergency trunk")
        good = caller.invite("172")
        check(good.answered, f"a direct call to 172 should work: {good}")
    return "\n".join(lines) + "\nnobody was rung"
