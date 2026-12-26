"""What only the containers of the fronts can show: how much memory the kernel counts against each of
them, and against the server, when every place is taken and nobody reads. That many newcomers at once
all get an answer then, and that whoever hangs up gives the place back. That clients wait for a server
that is away, and that a new front has room for as many as the one before it had. And that the front
for desk phones is well while there is nobody behind it.
"""

import collections
import contextlib
import json
import os
import re
import socket
import ssl
import statistics
import time
from concurrent.futures import ThreadPoolExecutor

from .certificates import AUTHORITY
from .crowd import BURST, NEXT, PLACES, UNFINISHED, Browser, is_open
from .host import host, kill, start, stop
from .memory import SEEN
from .office import NAME, Office
from .results import WORK, Failed, check, wait_until

# As many clients, each with an address of its own. The front takes as many places from each.
CROWD = 4
SHARE = [PLACES // CROWD, UNFINISHED // CROWD]
FULL_FOR = 2  # seconds
# Then the server lets go of whoever reads nothing, and it is not full any more.
FULL_WITHIN = 30  # seconds
LOOKED_WITHIN = 3  # seconds. The one who watches the memory looks several times in each
# Of the 128 MB that it may have. The first run had 44.
FRONT_MB = 64
# The kernel holds 64 KB for each client that does not read, which is 17 MB for all of them. If it had
# only what they have sent, that would be 5 at most. The first run had 20.
WAITS_MB = 15
NEWCOMER_WAITS = 1  # seconds
# After 5 it would count as sick. In the first run, the server needed less than 0.04.
HEALTHY_WITHIN = 1  # second
SETTLED = 10  # seconds from its start until a front says that it is well
LET_GO = 1  # seconds. A front that does not notice who hangs up holds on for 5 or more
BURSTS = 20
PHONES_NAME = "phones.pbx.example"  # as run.sh has it
AWAY = 5  # seconds that a front waits for whoever is behind it
A_VISITOR_EACH = 0.25  # seconds
# Seconds that a client has to take more of an answer, and those after which the front ends every
# connection on which no byte has passed.
A_PAUSE, A_MINUTE = 30, 60
MORE = 100_000  # bytes. There is not so much room on the way to the server
# From the end of a full front until the next one is full: one until the server has its places back,
# one until somebody counts as stuck, and the rest to come. Those are 64 from each address at once.
FULL_AGAIN = 4  # seconds
# What the kernel counts for a container, in this order: the memory of its program, files that were
# read, what waits in connections over TCP, and what else it holds. What waits in a Unix socket is in
# the last one, and counts for whoever has sent it.
PARTS = {"anon": "of its own", "file": "files", "sock": "TCP", "kernel": "kernel"}


def every_place_is_taken(office, again):
    """Nobody of the crowd reads, so everything on the way back is full as well."""
    # In a new container, because the kernel remembers the most since a container has started.
    host("server")
    office.agree(again)
    asset, size = the_largest(office)
    office.hang_up()  # or it would have one of the places
    began = states()
    try:
        host("watch")
        host("clients", "crowd", str(CROWD), "front", asset, str(UNFINISHED))
        wait_until_every_place_is_taken()
        took = somebody_else("front", asset)
        front, server = healthcheck("front"), healthcheck("server")
        ended, ended_at = states(), time.time()
    finally:
        host("clients-go")
    # The kernel counts anew for a program that was started again, so only Docker knows of that.
    check(ended == began, f"first Docker says {began}, and then {ended}")
    seconds, since, until = taken()
    detail = memory(since, until, ended_at)
    office.agree(again)
    return (f"all {PLACES} and {UNFINISHED} were taken for {seconds:.1f} s, by clients that ask for "
            f"{size} bytes again and again\nsomebody else had a page after {took * 1000:.0f} ms. To "
            f"Docker, the front said after {front * 1000:.0f} ms that it is well, and the server after "
            f"{server * 1000:.0f}\n{detail}")


def somebody_else(front, path):
    """Asks on a connection of its own. Returns how long that took."""
    newcomer, started = Office(front), time.monotonic()
    status, _ = newcomer.ask("GET", path)
    took = time.monotonic() - started
    newcomer.hang_up()
    check(status == 200, f"somebody else gets {status}")
    check(took < NEWCOMER_WAITS, f"somebody else waits {took:.1f} s for a page")
    return took


def healthcheck(who):
    """Returns how long it took, together with what Docker needs to start the program that asks."""
    started = time.monotonic()
    host("healthcheck", who)
    took = time.monotonic() - started
    check(took < HEALTHY_WITHIN, f"the {who} says only after {took:.1f} s that it is well")
    return took


def states():
    """Whether each of them runs and since when, how often Docker had to start it again, and whether
    it was killed for want of memory.
    """
    return {who: host("state", who) for who in ("front", "server")}


def wait_until_every_place_is_taken(after=0):
    try:
        wait_until(lambda: taken(after)[0] >= FULL_FOR, FULL_WITHIN, "every place to be taken")
    except Failed as e:
        last = [them[-1]["holds"] for them in crowd() if them]
        raise Failed(f"{e}. Each should hold {SHARE}, and they hold {last}") from e


def the_largest(office):
    """The largest file that the page needs."""
    _, page = office.ask("GET", "/")
    sizes = {path: len(office.ask("GET", path)[1])
             for path in set(re.findall(r'"(/assets/[^"]+\.(?:js|css))"', page))}
    check(sizes, "the page needs no file")
    return max(sizes.items(), key=lambda each: each[1])


def lines(path):
    """Whoever writes it may be in the middle of the last one. So all of it is read before it is
    cut into lines: read line by line, the rest of that one could arrive in time to look like a
    line of its own.
    """
    try:
        with open(path) as f:
            whole = f.read()
    except FileNotFoundError:
        return []
    return [json.loads(line) for line in whole.split("\n")[:-1]]


def crowd():
    """What each of them has said."""
    return [lines(f"{WORK}/crowd-{n + 1}") for n in range(CROWD)]


def taken(after=0):
    """For how long all places were taken at the same time, from when, and until when."""
    said = sorted((each["at"], n, each["holds"] == SHARE)
                  for n, them in enumerate(crowd()) for each in them if each["at"] > after)
    had, since, longest = [0] * CROWD, None, (0, 0, 0)
    for at, n, has_all in said:
        had[n] = at if has_all else 0
        if min(had) < at - 1:  # they say it several times a second
            since = None
            continue
        since = since or at
        longest = max(longest, (at - since, since, at))
    return longest


def memory(since, until, ended_at):
    seen = lines(SEEN)
    ago = ended_at - seen[-1]["at"] if seen else float("inf")
    check(ago < LOOKED_WITHIN, f"nobody has looked at the memory for the last {ago:.1f} s")
    full = [each for each in seen if since <= each["at"] <= until]
    check(len(full) > 3, f"the kernel was asked only {len(full)} times while all were there")
    text = []
    for name in ("front", "server"):
        first, last = seen[0][name], seen[-1][name]
        most = max((each[name] for each in full), key=lambda each: each["now"])
        text.append(f"{name}: {in_mb(first)} before, {in_mb(most)} with all of them, and "
                    f"{last['peak'] / 1e6:.1f} MB at most")
        check(last["killed"] == 0, f"the kernel has killed the {name} for want of memory")
    # Or the kernel could write keys to a disk.
    check(seen[-1]["front"]["swap"] == "0", "the front may use the swap")
    text = "\n".join(text)
    check(seen[-1]["front"]["peak"] < FRONT_MB * 1e6, f"the front had more than {FRONT_MB} MB\n{text}")
    # Or it is small only because little was asked of it.
    waits = max(each["front"]["parts"]["sock"] for each in full) / 1e6
    check(waits > WAITS_MB, f"only {waits:.1f} MB wait for clients that do not read\n{text}")
    return text


def in_mb(look):
    parts = ", ".join(f"{words} {look['parts'][name] / 1e6:.1f}" for name, words in PARTS.items())
    return f"{look['now'] / 1e6:.1f} MB ({parts})"


@contextlib.contextmanager
def a_full_front(office, again, *more):
    """One more front, with a crowd that takes every place behind the handshake. Gives the path that
    the crowd asks for. Whoever has an account could sign in there.
    """
    host("server", f"RUSTERISK_URL=https://{NAME}")
    office.agree(again)
    asset, _ = the_largest(office)
    host("front", "web", "busy-front", "web", *more)
    try:
        host("clients", "crowd", str(CROWD), "busy-front", asset, "0")
        yield asset
    finally:
        host("clients-go")
        host("server")
    office.agree(again)


def newcomers_at_once(office, again):
    """There are as many places before the end of a handshake as newcomers. So nobody else may be
    there: none of the crowd, and not Docker, which asks a front now and then how it is.
    """
    with a_full_front(office, again, "unasked"):
        host("clients", "newcomers", str(CROWD), "busy-front", str(UNFINISHED // CROWD))
        alone = [burst(turn) for turn in range(BURSTS)]
        host("passwords")
        first = passwords_checked()
        beside = [burst(BURSTS + turn) for turn in range(BURSTS)]
        checked = passwords_checked() - first
    check(checked >= BURSTS, f"only {checked} passwords were checked meanwhile")
    return (f"{UNFINISHED} came {BURSTS} times, and the last of them had its page after "
            f"{median_and_most(alone)}\nwhile {checked} passwords were checked, after "
            f"{median_and_most(beside)}")


def newcomers_on_a_slow_machine(office, again):
    """The front gives each of them 5 seconds for the handshake, and the server a second for a place.
    So whoever is not served in time gets no page, and then b21 fails.
    """
    with a_full_front(office, again, "unasked"):
        share = {who: host("slow", who) for who in ("busy-front", "server")}
        host("clients", "newcomers", str(CROWD), "busy-front", str(UNFINISHED // CROWD))
        # No other test has these numbers, and the files of b16 may still be there.
        took = [burst(turn) for turn in range(2 * BURSTS, 3 * BURSTS)]
    return (f"the front had {share['busy-front']}, and the server {share['server']}\n{UNFINISHED} came "
            f"{BURSTS} times, and the last of them had its page after {median_and_most(took)}")


def an_address_for_everybody(office, again):
    """Everybody in the crowd has an address of their own. Docker does not ask this front, because it
    would do so every second and take a place each time.
    """
    asset, _ = the_largest(office)
    office.hang_up()
    host("front", "web", "busy-front", "web", "unasked")
    settled = time.time() + SETTLED
    try:
        host("many", "busy-front", asset, str(UNFINISHED))
        wait_until_every_place_is_taken(settled)
        took = [somebody_else("busy-front", asset)]
        front, server = healthcheck("busy-front"), healthcheck("server")
        for _ in range(BURSTS):  # each time, one of the crowd goes, and comes back
            wait_until_the_crowd_has_every_place()
            took.append(somebody_else("busy-front", asset))
            # Or this has tried nothing.
            wait_until_the_crowd_has(lambda has: sum(has) < PLACES, 5, "one place fewer")
    finally:
        host("clients-go")
    office.agree(again)
    return (f"somebody else had a page {len(took)} times, after {median_and_most(took)}\nthe front "
            f"said after {front * 1000:.0f} ms that it is well, and the server after "
            f"{server * 1000:.0f}")


def median_and_most(seconds):
    return f"{statistics.median(seconds) * 1000:.0f} ms, once {max(seconds) * 1000:.0f} ms"


def passwords_checked():
    return int(host("last-word", "passwords").split()[-1])


def burst(turn):
    """All of them come once. Returns the seconds until the last one had its page."""
    wait_until_the_crowd_has_every_place()
    tell(BURST, json.dumps([turn, time.time() + 0.2]))
    try:
        wait_until(lambda: len(answers(turn)) == UNFINISHED, 20, "all newcomers to be done")
        got = answers(turn)
        bad = collections.Counter(each for each in got if isinstance(each, str))
        check(not bad, f"in turn {turn}, {bad.total()} of {UNFINISHED} got no page: {bad}")
        # Or this has tried nothing. It does not show that somebody had to go for each of them: the
        # server ends a connection on which nothing was read for 30 seconds, and the front 10 later.
        # So those of the crowd that came together go together, and may leave places free just then.
        wait_until_the_crowd_has(lambda has: sum(has) < PLACES, 5, "fewer places than before")
    finally:
        os.remove(BURST)
    return max(got)


def answers(turn):
    each = [line for n in range(CROWD) for line in lines(f"{WORK}/newcomers-{n + 1}")]
    return [got for line in each if line["turn"] == turn for got in line["got"]]


def wait_until_the_crowd_has_every_place():
    wait_until_the_crowd_has(lambda has: has == [PLACES // CROWD] * CROWD, 30, "every place")


def wait_until_the_crowd_has(is_right, timeout, what):
    """Going by what each of them says after this moment."""
    since = time.time()

    def has():
        last = [them[-1] for them in crowd() if them]
        if len(last) < CROWD or min(each["at"] for each in last) < since:
            return False
        return is_right([each["holds"][0] for each in last])
    wait_until(has, timeout, f"the crowd to have {what}")


def clients_hang_up(office, again):
    """In the middle of a handshake, of a request and of an answer. The crowd wants every place behind
    the handshake all the time. So if one of them is not given back, it never has all of them again.
    """
    with a_full_front(office, again) as asset:
        wait_until_the_crowd_has_every_place()
        host("clients", "leavers", str(CROWD), "busy-front", asset)
        host("healthy", "busy-front")  # it asks itself, and has to get in for that
        until, waited = time.monotonic() + 90, []
        while sum(each["where"] == "a password" for each in left()) < CROWD:
            check(time.monotonic() < until, f"after {len(left())} times they are still not done")
            waited.append(somebody_else("busy-front", asset))
            time.sleep(0.2)
        host("healthcheck", "server")
        wait_until_the_crowd_has_every_place()
    held = [each["got"] for each in left() if each["got"]]
    return (f"{len(left())} times, and the front let go after {median_and_most(held)}\n"
            f"somebody else had a page {len(waited)} times, after {median_and_most(waited)}")


def left():
    """Where each of them has hung up, and for how long the front has held on to it."""
    each = [line for n in range(CROWD) for line in lines(f"{WORK}/leavers-{n + 1}")]
    bad = collections.Counter(f"{line['where']}: {line['got']}" for line in each
                              if isinstance(line["got"], str) or (line["got"] or 0) > LET_GO)
    check(not bad, f"{bad.total()} of {len(each)} times it went wrong: {bad.most_common(5)}")
    return each


def server_is_away(office, again):
    """People go on coming, and the front holds them until the server is back, but not for ever."""
    office.hang_up()
    told = []
    # Killed, for longer than anybody waits. Then stopped, and made anew.
    for goes, comes_back, away in ((kill, start, AWAY + 1.5), (stop, host, 1)):
        goes("server")
        gone = time.monotonic()
        visitors = int((away + 2) / A_VISITOR_EACH)
        with ThreadPoolExecutor(visitors) as pool:
            visits = pool.map(visit, [n * A_VISITOR_EACH for n in range(visitors)])
            time.sleep(away)
            comes_back("server")
        office.agree(again)
        told.append(who_waited(list(visits), gone, away))
    return "\n".join(told)


def visit(after):
    """Somebody comes after so many seconds, and wants the page. Returns when that was, how long it
    took, and what came.
    """
    time.sleep(after)
    visitor, came = Office(), time.monotonic()
    visitor.patience = 2 * AWAY
    try:
        got, _ = visitor.ask("GET", "/")
    except Exception as e:  # whatever it is, the test says so
        got = repr(e)
    took = time.monotonic() - came
    visitor.hang_up()
    return came, took, got


def who_waited(visits, gone, away):
    """Whether each had the page as soon as there was one, or was let go before that."""
    pages = [came + took for came, took, got in visits if got == 200]
    check(pages, f"nobody has had a page: {visits}")
    back = min(pages)
    let_go, waited = [], []
    for came, took, got in visits:
        if got != 200:
            let_go.append(took)
            # The front looks for the server ten times in a second.
            right = AWAY - 1 < took < AWAY + 1 and came + took < back + 0.5
        elif came < back:
            right = took < AWAY + 1
        else:
            right = took < NEWCOMER_WAITS
        # Before that moment nobody had told the server to come back.
        if got == 200 and came < gone + away:
            waited.append(took)
        check(right, f"the first page came {back - gone:.1f} s after the server had gone. Somebody "
                     f"who came after {came - gone:.1f} s got {got}, and that took {took:.1f} s")
    check(waited, "nobody who came while the server was away has had the page")
    if away > AWAY:
        check(let_go, "nobody was let go, and the server was away for so long")
        check(max(waited) > AWAY - 2, f"nobody has waited for longer than {max(waited):.1f} s")
    others = f", and {len(let_go)} were let go, the first after {min(let_go):.1f} s" if let_go else ""
    return (f"the first page came {back - gone:.1f} s after the server had gone\n"
            f"{len(waited)} waited for it, for {max(waited):.1f} s at most{others}")


def nobody_reads(office):
    """One of the crowd, all alone. It has a place at each of them for a minute at most, and nobody
    waits because of it. That the server has its place back at once when the front lets go, the next
    test shows for a whole crowd.

    After 30 seconds the server asks the kernel whether there is room for more. The kernel has some if
    the front has emptied one of its pieces since. Then the server waits for as long again, and the
    front may be the first to let go.
    """
    asset, _ = the_largest(office)
    browser = Browser("", "front", asset)
    wait_until(browser.ask, 10, "nothing to go any more")
    stuck_at, enough = browser.went_at, browser.sent + MORE
    others, heard = [], []

    def is_let_go():
        others.append(somebody_else("front", asset))
        time.sleep(A_VISITOR_EACH)
        # Once the server has let go, what it says has nobody to go to, and the front takes it all.
        with contextlib.suppress(OSError):
            while browser.sent < enough:
                browser.send()
                heard.append(browser.went_at)
        return not is_open(browser.connection)

    wait_until(is_let_go, A_MINUTE + 5, "the front to let go of it")
    took = time.monotonic() - stuck_at
    browser.connection.close()
    check(took >= A_PAUSE, f"it was let go after {took:.1f} s, and has {A_PAUSE} to go on reading")
    check(took < A_MINUTE + 2, f"the front let go of it only after {took:.1f} s")
    alone = browser.sent >= enough
    return ((f"the server let go of it after {heard[0] - stuck_at:.1f} s, and " if alone else "") +
            f"the front let go of it after {took:.1f} s\nmeanwhile, somebody else had a page "
            f"{len(others)} times, after {median_and_most(others)}")


def full_front_is_killed(office, again):
    """As many people as it had come to the next one at once, and the server must have room for them.
    If it held the places of the first ones for a second more, it would say so, and 0b would see that.
    """
    asset, _ = the_largest(office)
    office.hang_up()
    host("front", "web", "busy-front", "web")
    try:
        host("clients", "crowd", str(CROWD), "busy-front", asset, "0")
        wait_until_the_crowd_has_every_place()
        tell(NEXT, "front")
        wait_until_the_crowd_has(lambda has: has == [0] * CROWD, 5, "nobody at the next front yet")
        kill("busy-front")
        killed = time.monotonic()
        took = somebody_else("front", asset)
        wait_until_the_crowd_has_every_place()
        full_again = time.monotonic() - killed
    finally:
        host("clients-go")
        with contextlib.suppress(FileNotFoundError):
            os.remove(NEXT)
    check(full_again < FULL_AGAIN, f"the next front was full only after {full_again:.1f} s")
    office.agree(again)
    return (f"the next front had all {PLACES} after {full_again:.1f} s, and somebody else had a page "
            f"after {took * 1000:.0f} ms")


def tell(path, text):
    """In one piece, because the others look all the time."""
    with open(f"{path}.new", "w") as f:
        f.write(text)
    os.replace(f"{path}.new", path)


def phones_without_engine():
    """The program is there, and what it passes phones on to is not."""
    host("front", "phones", "phones-front", "desks")
    host("healthy", "phones-front")
    browser = ssl.create_default_context(cafile=AUTHORITY)
    browser.maximum_version = ssl.TLSVersion.TLSv1_2  # as an old phone
    with socket.create_connection(("phones-front", 5061), timeout=2 * AWAY) as plain, \
         browser.wrap_socket(plain, server_hostname=PHONES_NAME) as phone:
        started = time.monotonic()
        try:
            got = phone.recv(1)
        except TimeoutError:
            raise
        except OSError:  # it does not say goodbye
            got = b""
        took = time.monotonic() - started
    check(not got, f"somebody has answered {got}")
    check(AWAY - 1 < took < AWAY + 2, f"it was let go after {took:.1f} s")
    host("says", "phones-front", "engine_away")
    return f"a phone with TLS 1.2 was let go after {took:.1f} s"
