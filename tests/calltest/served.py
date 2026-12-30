"""The engine with a server that brings its phones, goes, comes back and makes
mistakes. link.py plays the server.
"""

import bisect
import os
import socket
import struct
import threading
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from datetime import datetime

from .audio import TONE_A, TONE_B
from .faults import helps
from .link import ALIVE_EVERY, SILENT_AFTER, Server, phones_of
from .results import check, run, wait_until
from .sip import SipPhone, ring
from .site import Site
from .softphone import connect, end_call, talk
from .tests import AT_ONCE, confirm

NUMBERS = {"101": 1, "102": 1, "103": 1, "104": 1, "105": 1, "107": 1, "108": 1,
           "121": 1, "122": 1, "123": 1, "124": 1, "125": 1}
REMOVED = ["104", "107"]
REMOVED_WITHIN = 5  # seconds
MOST_CALLS = 4  # that a phone can have started

LEGS = 200
# What 100 calls may cost. Each limit leaves room for a machine of GitHub that is busy with other
# things. An engine that gets a little slower passes, and one that gets ten times slower does not.
# Only the limit for 999 of 1,000 packets is looser, because that number swings the most. Raise one
# only on purpose, and say why in the commit.
MIDDLE = 0.0002  # seconds that half of all packets may take through the engine. Measured: 0.00005
LATEST = 0.005  # and 999 of 1,000. Measured: 0.0009 at most, but this one swings the most
ALL_AT_ONCE = 1  # seconds for 200 phones to sign in, and for 100 calls to begin. Measured: 0.2
MEMORY_KB = 5120  # of its own, with all calls. Measured: 4,104 to 4,220, eleven times
KEPT_KB = 2048  # more than before, once all calls are over. Measured: 1,796 to 1,904, eleven times
TIMES = 3  # that all calls are placed in a round. With fewer, a small leak does not show
# More after a second round of 300 calls. Measured eleven times on two days: from 52 less to 260
# more. Ten of them were between 52 less and 108 more, 42 more on average, which fits the rise of
# the first forty rounds that `long` shows. In the eleventh the engine had 140 KB less after the
# first round than in any other, and why is not known. So this limit is a stopgap. It sees a
# call that leaves 1.4 KB, where the 150 before it saw one that leaves 0.9 and failed for nothing.
# What is smaller shows in the half hour of `long`, which sees 20 bytes a call. All six readings
# are said, so that the three pairs can be compared one day.
LEAK_KB = 300
FORGOTTEN = 35  # seconds after a call until nothing of it is kept. SIP itself asks for 32
TALK = 10  # seconds
WORK_MS = 5_000  # of the processor in that time. Measured: 725 to 2,161, 21 times
CROWD = [str(1000 + n) for n in range(LEGS)]


def everything():
    site = Site()
    for number, phones in NUMBERS.items():
        site.add(number, phones)
    server = Server()
    if not run("s1", phones_from_the_server, site, server):
        return  # the others cannot work either
    with site.phone("101", TONE_A) as first, site.phone("102", TONE_B) as second:
        for phone in (first, second):
            phone.wait_registered()
        talkers = Talkers(first, second)
        run("s2", removed, site, server, talkers)
        run("11", limit_of_a_phone, site, server)
        run("9b", help_at_that_limit, site, server)
        run("s3", server_vanishes, site, server, talkers)
        run("s4", second_server, talkers)
        run("s5", mistakes, site, talkers)
    run("s6", crowd, site)


class Talkers:
    """Two phones that talk to each other while something else happens. It must not disturb them."""

    def __init__(self, first, second):
        self.first, self.second = first, second

    def __enter__(self):
        connect(self.first, self.second, "102")
        self.started = time.monotonic()
        return self

    def __exit__(self, failed, *_):
        if failed:
            self.first.hangup()
            time.sleep(1)  # or the next call of these two would see the end of this one
            return
        talk(2, self.first, self.second)  # too short a call says nothing about its sound
        talked = time.monotonic() - self.started
        self.heard = confirm(end_call(self.first, self.second, (TONE_A, TONE_B), talked))


def phones_from_the_server(site, server):
    hello = server.greet()
    check(hello["database"] is None and hello["revision"] == 0, f"it knows a site already: {hello}")
    status = server.status()
    check(any("no site" in warning for warning in status["warnings"]),
          f"it does not warn that it has no site: {status}")
    with site.sip("101") as phone:
        knows_no_phone(phone)
    seconds = server.use(site.for_engine())
    with site.sip("101", register=True) as phone, site.sip("102", register=True):
        got = phone.invite("102")
        check(got.answered, f"101 could not call 102: {got}")
        status = server.status()
    both = {site.username(number) for number in ("101", "102")}
    check(phones_of(status) == both and status["revision"] == 1, f"{status}")
    for it in status["phones"]:
        since = time.time() - datetime.fromisoformat(it["since"]).timestamp()
        check(it["address"] == phone.ip and it["model"] == phone.model and not it["encrypted"]
              and 0 <= since < 5, f"{since:.1f} s: {it}")
    return f"the site was in use after {seconds * 1000:.0f} ms"


def knows_no_phone(phone):
    """The engine has no list of phones. After a refusal some of them wait for 20 minutes, so a
    sign-in gets no reply, and the phone tries again soon.
    """
    got = phone.register(timeout=1)
    check(got.signed == [], f"without a list of phones, a sign-in gets {got}")
    got = phone.invite("101")
    check(got.signed and got.status == 503, f"without a list of phones, a call gets {got}")


def removed(site, server, talkers):
    """One is talking, and the other one rings."""
    with talkers, site.sip("103", register=True) as anna, site.sip("104", register=True) as ben, \
         site.sip("105", register=True) as carl, \
         site.sip("107", register=True, on_call=ring) as dora:
        call = anna.invite("104", keep=True).call
        check(call, "103 could not call 104")
        with carl.dialling("107") as waiting:
            ringing = dora.wait_incoming()

            def without_them(new):
                new["extensions"] = [e for e in new["extensions"] if e["number"] not in REMOVED]
            started = time.monotonic()
            server.use(site.after(without_them))
            check(call.ended.wait(REMOVED_WITHIN), "103 still has its call with 104")
            check(ringing.cancelled.wait(REMOVED_WITHIN), "107 goes on ringing")
            took = time.monotonic() - started
            got = waiting.wait(REMOVED_WITHIN)
            check(got.status and got.status >= 400, f"105 calls 107 and hears {got}")
        check(took < REMOVED_WITHIN, f"it took {took:.1f} s")
        check(ben.incoming[0].call.ended.wait(1), "104 was not told that its call is over")
        for phone, number in ((ben, "104"), (dora, "107")):
            for got in (phone.register(), phone.invite("101")):
                check(got.status and got.status >= 400, f"{number} is removed, and hears {got}")
            got = anna.invite(number)
            check(got.status == 404, f"{number} is removed, and who calls it hears {got}")
        status = server.status()
        gone = {site.username(number) for number in REMOVED}
        check(not gone & phones_of(status), "the engine says that they are signed in")
    return f"both were out of their calls after {took * 1000:.0f} ms. Meanwhile\n{talkers.heard}"


def start(phone, number):
    got = phone.invite(number, keep=True)
    check(got.answered, f"a call to {number} should work: {got}")
    return got.call


def one_too_many(phone, number, server):
    """Only the record tells this 503 from others."""
    since = server.mark()
    got = phone.invite(number)
    check(got.status == 503 and not got.progress and got.seconds < AT_ONCE,
          f"call {MOST_CALLS + 1} gets {got} after {got.seconds:.1f} s")
    wait_until(lambda: ends(server, since), 5, "the engine to write down the call")
    check(ends(server, since) == ["DeviceFull"], f"it has ended with {ends(server, since)}")


def ends(server, since):
    """Why each ordinary call has ended."""
    return [says["entry"]["Ended"]["why"] for _, name, says in server.events[since:]
            if name == "Journal" and "Ended" in says["entry"]]


def limit_of_a_phone(site, server):
    """11."""
    with site.sip("121", register=True) as full, site.sip("122", register=True) as other, \
         site.sip("123", register=True) as third:
        calls = [start(full, "122") for _ in range(MOST_CALLS)]
        one_too_many(full, "122", server)
        check(len(other.incoming) == MOST_CALLS, "122 rang for a call that was one too many")
        start(third, "121")
        start(other, "123")  # it has received as many as it could start
        calls[0].hangup()
        start(full, "122")
        check(not any(call.ended.is_set() for call in calls[1:]), "one of the others is over")
    return f"{MOST_CALLS} started, and the next one got 503. Both could still be called and call"


def help_at_that_limit(site, server):
    """9b. There is no line, and nobody outside. So this one gets 503 too, for another reason."""
    with site.sip("124", register=True) as full, site.sip("125", register=True):
        calls = [start(full, "125") for _ in range(MOST_CALLS)]
        one_too_many(full, "125", server)
        since = server.mark()
        got = full.invite("000")
        check(got.status == 503 and not got.progress and got.seconds < AT_ONCE,
              f"a call for help without a line gets {got} after {got.seconds:.1f} s")
        wait_until(lambda: helps(server, since), 5, "the engine to write down the call for help")
        entry, = helps(server, since)
        check(entry["by"] == {"Device": site.username("124")} and entry["dialled"] == "000",
              f"it is on record as {entry}")
        check(not ends(server, since), f"an ordinary call has ended: {ends(server, since)}")
        check(not any(call.ended.is_set() for call in calls), "one of the other calls is over")
        one_too_many(full, "125", server)
    return f"with {MOST_CALLS} calls up, one for help is on record, and another one is too many"


def server_vanishes(site, server, talkers):
    before = server.status()
    with talkers, site.sip("103", register=True) as anna, site.sip("105", register=True):
        def calls_work(when):
            got = anna.invite("105")
            check(got.answered, f"{when}, 103 could not call 105: {got}")
        server.close()
        time.sleep(1)
        calls_work("without a server")
        with Server.when_it_lets_us_in() as back:
            check(back.hello["journal"] == server.hello["journal"], "it is another engine")
            check(back.hello["revision"] == before["revision"], f"another site: {back.hello}")
            calls_work("with a new server")
            back.is_silent = True
            started = time.monotonic()
            silent = back.wait_closed(SILENT_AFTER + 2) - started
            check(silent > SILENT_AFTER - ALIVE_EVERY - 0.5,
                  f"the engine gave the server up after {silent:.1f} s already")
            calls_work("with a server that has fallen silent")
    return f"it gave up a silent server after {silent:.1f} s. Meanwhile\n{talkers.heard}"


def second_server(talkers):
    with talkers, Server.when_it_lets_us_in() as first:
        for _ in range(3):
            with Server() as second:
                second.wait_closed(1)
                check(not second.events, f"it has told the second one {second.events}")
        first.status()  # and has not forgotten the first one
        first.is_silent = True
        started = time.monotonic()
        with Server.when_it_lets_us_in(SILENT_AFTER + 2) as second:
            took = time.monotonic() - started
            first.wait_closed(1)
            check(second.hello["journal"] == first.hello["journal"], "it is another engine")
            second.status()
    return f"the first one hung, and {took:.1f} s later the second one was in. Meanwhile\n" \
           f"{talkers.heard}"


def mistakes(site, talkers):
    def twice(new):
        new["extensions"].append(new["extensions"][0])

    def nobody(new):
        new["extensions"] = []

    def other_database(new):
        new["database"] = "0" * 32

    def unknown_field(new):
        new["colour"] = "red"

    with talkers, Server.when_it_lets_us_in() as server:
        before = server.status()
        for change in (twice, nobody, other_database, unknown_field):
            name, answer, _ = server.apply(site.after(change))
            check(name == "Rejected" and answer["why"], f"{change.__name__}: {name} {answer}")
        for body in (b"null", b"{}", b"\xff", b'"Dial"', b'{"Dial": {"from": "101", "to": "102"}}',
                     b"[" * 100_000):
            server.send_bytes(body)
        after = server.status()
        check(after["revision"] == before["revision"] and phones_of(after) == phones_of(before),
              f"it was {before}, and is {after}")
        # A length that nobody may send. The next connection is as good as the first.
        server.send_raw((1 << 31).to_bytes(4))
        server.wait_closed(1)
        with Server.when_it_lets_us_in(1) as server:
            server.status()
    return f"4 sites were refused, and it is still at revision {after['revision']}. Meanwhile\n" \
           f"{talkers.heard}"


# -- 100 calls -------------------------------------------------------------


class Member(SipPhone):
    """One of many phones that share one socket for their sound."""

    sound_port = 0

    def _sdp(self):
        return (f"v=0\r\no=- 1 1 IN IP4 {self.ip}\r\ns=-\r\nc=IN IP4 {self.ip}\r\n"
                f"t=0 0\r\nm=audio {self.sound_port} RTP/AVP 8\r\na=sendrecv\r\n")


class Sound:
    """Everyone in every call speaks. The engine has a port for each leg, so a packet says by where
    it comes from who hears it, and in it stands who has said it, and when."""

    EVERY = 0.020

    def __init__(self, ip):
        # The next port is for reports. Nobody reads them here.
        self.sock, self.reports = self._two_ports(ip)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
        self.sock.setsockopt(socket.SOL_SOCKET, 35, 1)  # SO_TIMESTAMPNS: the kernel says when
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
        self.times, self.strays = [], 0  # seconds on the way, and packets in the wrong call

    @staticmethod
    def _two_ports(ip):
        for port in range(30000, 31000, 2):
            pair = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2)]
            try:
                for offset, sock in enumerate(pair):
                    sock.bind((ip, port + offset))
                return pair
            except OSError:
                for sock in pair:
                    sock.close()
        raise OSError("no two ports are free")

    def close(self):
        self.sock.close()
        self.reports.close()

    def lost_here(self):
        """Packets that came and that this process was too slow to fetch."""
        with open("/proc/net/udp") as f:
            lines = [line.split() for line in f][1:]
        return sum(int(line[-1]) for line in lines if line[1].endswith(f":{self.port:04X}"))

    def talk(self, server, pairs, seconds):
        """pairs has the engine's ports for the two sides of each call. Returns how many packets
        were sent."""
        speakers = [port for pair in pairs for port in pair]
        partner = {a: b for pair in pairs for a, b in (pair, pair[::-1])}
        self.is_over = False
        ears = threading.Thread(target=self._hear, args=(partner,))
        ears.start()
        start = time.monotonic()
        ticks = round(seconds / self.EVERY)
        for tick in range(ticks):
            for place, port in enumerate(speakers):
                due = start + self.EVERY * (tick + place / len(speakers))
                if (left := due - time.monotonic()) > 0.0002:
                    time.sleep(left)
                head = struct.pack(">BBHIIQH", 0x80, 8, tick, tick * 160, port, time.time_ns(),
                                   port)
                self.sock.sendto(head.ljust(172, b"\xd5"), (server, port))
        time.sleep(0.3)
        self.is_over = True
        ears.join()
        return ticks * len(speakers)

    def _hear(self, partner):
        while not self.is_over:
            try:
                packet, extra, _, (_, port) = self.sock.recvmsg(2048, 64)
            except TimeoutError:
                continue
            said, by = struct.unpack_from(">QH", packet, 12)
            seconds, rest = struct.unpack("=qq", extra[0][2])
            self.times.append((seconds * 1_000_000_000 + rest - said) / 1e9)
            self.strays += partner.get(port) != by


def port_of(message):
    line = next(line for line in message.body.splitlines() if line.startswith("m=audio "))
    return int(line.split(" ")[1])


class Crowd:
    """200 phones that have signed in, with one socket for the sound of them all."""

    def __init__(self, server, pool, late, before):
        self.server, self.pool, self.late, self.before = server, pool, late, before
        self.sound = Sound(late.ip)
        Member.sound_port = self.sound.port
        self.phones = []

    def sign_in(self, site):
        self.phones = list(self.pool.map(lambda n: site.sip(n, register=True, kind=Member), CROWD))

    def sign_in_again(self):
        for got in self.pool.map(SipPhone.register, self.phones):
            check(got.answered, f"a phone could not sign in again: {got}")

    def all_call(self):
        """The engine's ports for the two sides of each call."""
        def call(caller, number, other):
            got = caller.invite(number, keep=True)
            check(got.answered, f"a call in the crowd: {got}")
            return port_of(got.responses[-1]), port_of(other.incoming[-1].invite)

        return list(self.pool.map(call, self.phones[::2], CROWD[1::2], self.phones[1::2]))

    def all_hang_up(self):
        """How much memory the engine has then."""
        list(self.pool.map(lambda phone: [c.hangup() for c in phone.calls.values()], self.phones))
        wait_until(lambda: self.server.status()["legs"] == 0, 5, "all legs to be gone")
        return self.server.status()["memory_kb"]

    def close(self):
        list(self.pool.map(SipPhone.close, self.phones))
        self.sound.close()


@contextmanager
def crowd_of(site):
    """All of them, and how long they took to sign in. The engine has to know 101 and 102."""
    for number in CROWD:
        site.add(number)
    with Server.when_it_lets_us_in() as server, ThreadPoolExecutor(20) as pool, \
         site.sip("101", register=True) as late, site.sip("102", register=True):
        started = time.monotonic()
        server.use(site.after(lambda new: None))
        everyone = Crowd(server, pool, late, server.status()["memory_kb"])
        try:
            everyone.sign_in(site)
            yield everyone, time.monotonic() - started
        finally:
            everyone.close()


def crowd(site):
    """The most calls that there can be, and one more. Then all of them again: what the engine has
    kept of the first round can be of use to the second one, so little but a leak makes it
    grow."""
    with crowd_of(site) as (everyone, signed_in):
        server, sound = everyone.server, everyone.sound
        late, before = everyone.late, everyone.before

        def rest_of_round(used):
            """What the engine has after each time that all calls of a round have ended. Both
            rounds are measured at the same age, because the engine keeps an ended call for a
            while."""
            for _ in range(TIMES - 1):
                everyone.all_call()
                used.append(everyone.all_hang_up())
            return used
        started = time.monotonic()
        pairs = everyone.all_call()
        connected = time.monotonic() - started
        check(server.status()["legs"] == LEGS, f"{server.status()['legs']} legs, not {LEGS}")
        got = late.invite("102")
        check(got.status == 503, f"one more call gets {got}, not 503")
        work = server.status()["processor_ms"]
        sent = sound.talk(late.server, pairs, TALK)
        status = server.status()
        work = status["processor_ms"] - work
        after = everyone.all_hang_up()
        got = late.invite("102")
        check(got.answered, f"after all of them have hung up, 101 could not call 102: {got}")
        first = rest_of_round([after])
        time.sleep(FORGOTTEN)
        everyone.sign_in_again()
        sent += sound.talk(late.server, everyone.all_call(), 2)
        second, lost_here = rest_of_round([everyone.all_hang_up()]), sound.lost_here()
    times = sorted(sound.times)
    check(times, "nobody heard anything")
    middle, most, worst = (times[int((len(times) - 1) * part)] for part in (0.5, 0.999, 1))
    detail = (f"{LEGS} phones signed in within {signed_in:.1f} s, and {len(pairs)} calls began "
              f"within {connected:.1f} s\n"
              f"{sent} packets sent, {len(times)} heard, {lost_here} lost by the test itself\n"
              f"{middle * 1000:.2f} ms on their way in the middle, 999 of 1000 less than "
              f"{most * 1000:.2f} ms, the last one {worst * 1000:.2f} ms\n"
              f"{work} ms of the processor in {TALK} s of sound\n"
              f"memory: {before} KB before, {status['memory_kb']} KB with all calls, {after} KB "
              f"afterwards, {first[-1]} KB after {TIMES} times as many, and {second[-1]} KB after "
              "a second round of that\n"
              f"after each time that all had hung up: {', '.join(map(str, first))} KB in the first "
              f"round and {', '.join(map(str, second))} KB in the second")
    check(not sound.strays, f"{sound.strays} packets went to someone else\n{detail}")
    check(len(times) + lost_here > 0.999 * sent, f"too many packets were lost\n{detail}")
    # One in a thousand may be later. The machine of the tests is not alone on its computer.
    check(most < LATEST, f"sound is more than {LATEST * 1000:.0f} ms late\n{detail}")
    check(middle < MIDDLE, f"half of the sound takes more than {MIDDLE * 1000:.1f} ms\n{detail}")
    check(max(signed_in, connected) < ALL_AT_ONCE, f"more than {ALL_AT_ONCE} s\n{detail}")
    check(work < WORK_MS, f"more than {WORK_MS} ms of the processor\n{detail}")
    check(status["memory_kb"] <= MEMORY_KB, f"more than {MEMORY_KB} KB\n{detail}")
    check(after <= before + KEPT_KB, f"it keeps more than {KEPT_KB} KB\n{detail}")
    check(second[-1] <= first[-1] + LEAK_KB,
          f"a second round costs more than {LEAK_KB} KB\n{detail}")
    return detail


# -- a long time -----------------------------------------------------------

# Minutes of calls. The limits for sound and for the processor are those of the short test above.
LONG_MINUTES = float(os.environ.get("RUSTERISK_TEST_LONG_MINUTES") or 30)
COMPARED = 5  # rounds in the middle and at the end whose memory is compared
FEWEST = 15  # rounds, so that the ones that are compared do not begin before the engine has settled
SIGN_IN_EVERY = 3  # rounds, because a sign-in lasts a minute
# With all calls, and with the ended ones that the engine still keeps: three rounds of them.
LONG_MEMORY_KB = 8192  # Measured: 5,872, 5,884 and 5,904 in three runs of half an hour
# More between the calls at the end than in the middle of the time. Measured: 23 and 51, and single
# rounds were up to 72 above their neighbours
GROWTH_KB = 150
# Memory settles first: it rose for 40 rounds, which are seven minutes, and far less after that. So
# a shorter time than this says nothing about growth. Run once for 90 minutes, it went on rising by
# 0.5 to 0.7 KB a round and ended 155 above the middle, which is over this limit. Why is not
# known. This is what the kernel counts for the whole program. crates/office/leaks counts what
# signalling, the exchange and sound hold, and calls and sign-ins between desk phones leave nothing
# there. The rest of the engine has no such test.
GROWTH_AFTER = 15  # minutes


def long():
    run("l1", for_a_long_time, Site())


def for_a_long_time(site):
    """All calls that there can be, with sound, and then again, for half an hour. Sound stays as
    quick as in the first seconds, every call is written down, and memory does not grow."""
    for number in ("101", "102"):
        site.add(number)
    with Server.when_it_lets_us_in() as server:
        server.use(site.for_engine())
    with crowd_of(site) as (everyone, _):
        server, sound = everyone.server, everyone.sound
        since, started = server.mark(), time.monotonic()
        work = server.status()["processor_ms"]
        # Of each round: packets sent, heard and late, the seconds of the one in the middle, and
        # the memory with all calls and without them.
        rounds = []
        end = started + LONG_MINUTES * 60
        while time.monotonic() < end or len(rounds) < FEWEST:
            now = len(rounds) + 1
            if len(rounds) % SIGN_IN_EVERY == 0:
                everyone.sign_in_again()
            sent = sound.talk(everyone.late.server, everyone.all_call(), TALK)
            status = server.status()
            check(status["legs"] == LEGS, f"{status['legs']} legs in round {now}, not {LEGS}")
            times, sound.times = sorted(sound.times), []
            check(times, f"nobody heard anything in round {now}")
            late = len(times) - bisect.bisect_left(times, LATEST)
            rounds.append((sent, len(times), late, times[len(times) // 2], status["memory_kb"],
                           everyone.all_hang_up()))
        seconds = time.monotonic() - started
        work = server.status()["processor_ms"] - work
        calls = len(rounds) * LEGS // 2
        try:
            wait_until(lambda: len(ends(server, since)) >= calls, 10, "every call to be written")
        except Exception:
            pass  # the count below says how many are missing
        written, lost_here = ends(server, since), sound.lost_here()
    sent, heard, late = (sum(each[n] for each in rounds) for n in range(3))
    middles = sorted(each[3] for each in rounds)
    with_calls, kept = max(each[4] for each in rounds), [each[5] for each in rounds]
    half = len(kept) // 2 - COMPARED // 2
    middle = round(sum(kept[half:half + COMPARED]) / COMPARED)
    last = round(sum(kept[-COMPARED:]) / COMPARED)
    too_short = LONG_MINUTES < GROWTH_AFTER
    note = ", and the time is too short to say whether it grows" if too_short else ""
    why = ", ".join(f"{n} {reason}" for reason, n in sorted(Counter(written).items()))
    detail = (f"{calls} calls in {len(rounds)} rounds and {seconds / 60:.1f} minutes, and "
              f"{len(written)} written down ({why})\n"
              f"{sent} packets sent, {heard} heard, {lost_here} lost by the test itself, "
              f"{late} later than {LATEST * 1000:.0f} ms\n"
              f"half of a round's sound took {middles[len(middles) // 2] * 1000:.2f} ms in the "
              f"middle round, and {middles[-1] * 1000:.2f} ms in the slowest\n"
              f"{work / seconds / 10:.1f} % of one processor\n"
              f"memory: {everyone.before} KB before, at most {with_calls} KB with all calls, "
              f"{middle} KB between them in the {COMPARED} rounds in the middle, {last} KB in the "
              f"last {COMPARED}{note}\n"
              f"between them in every tenth round: {', '.join(map(str, kept[::10]))} KB")
    check(not sound.strays, f"{sound.strays} packets went to someone else\n{detail}")
    check(heard + lost_here > 0.999 * sent, f"too many packets were lost\n{detail}")
    check(late * 1000 <= heard, f"more than 1 packet in 1000 was late\n{detail}")
    check(middles[len(middles) // 2] < MIDDLE,
          f"half of the sound takes more than {MIDDLE * 1000:.1f} ms\n{detail}")
    check(work * TALK < WORK_MS * seconds, f"too much of the processor\n{detail}")
    check(with_calls <= LONG_MEMORY_KB, f"more than {LONG_MEMORY_KB} KB\n{detail}")
    check(len(written) == calls, f"not every call was written down once\n{detail}")
    check(too_short or last <= middle + GROWTH_KB,
          f"memory grew by more than {GROWTH_KB} KB\n{detail}")
    return detail
