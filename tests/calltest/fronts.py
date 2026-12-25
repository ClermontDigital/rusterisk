"""What only the containers of the fronts can show: how much memory the kernel counts against each of
them, and against the server, when every place is taken and nobody reads. And that the front for desk
phones is well while there is nobody behind it.
"""

import json
import re
import socket
import ssl
import time

from .certificates import AUTHORITY
from .crowd import PLACES, UNFINISHED
from .host import host
from .memory import SEEN
from .office import Office
from .results import WORK, Failed, check, wait_until

# As many clients, each with an address of its own. The front takes as many places from each.
CROWD = 4
SHARE = [PLACES // CROWD, UNFINISHED // CROWD]
FULL_FOR = 2  # seconds
# Of the 128 MB that it may have. Outside a container it was 43, with what the kernel holds for it.
FRONT_MB = 64
NEWCOMER_WAITS = 1  # seconds
PHONES_NAME = "phones.pbx.example"  # as run.sh has it
ENGINE_AWAY = 5  # seconds that a front waits for whoever is behind it
# What the kernel counts for a container, in this order: the memory of its program, files that were
# read, what waits in connections over TCP, and what else it holds, also what waits in Unix sockets.
PARTS = {"anon": "of its own", "file": "files", "sock": "TCP", "kernel": "kernel"}


def every_place_is_taken(office, again):
    """Nobody of the crowd reads, so everything on the way back is full as well."""
    # In a new container, because the kernel remembers the most since a container has started.
    host("server")
    office.agree(again)
    asset, size = the_largest(office)
    office.hang_up()  # or it would have one of the places
    host("watch")
    host("crowd", str(CROWD), asset)
    try:
        wait_until(lambda: taken()[0] >= FULL_FOR, 40, "every place to be taken")
    except Failed as e:
        last = [them[-1]["holds"] for them in crowd() if them]
        raise Failed(f"{e}. Each should hold {SHARE}, and they hold {last}") from e
    else:
        newcomer, started = Office(), time.monotonic()
        status, _ = newcomer.ask("GET", asset)
        took = time.monotonic() - started
        check(status == 200, f"somebody else gets {status}")
        check(took < NEWCOMER_WAITS, f"somebody else waits {took:.1f} s for a page")
        host("healthcheck", "server")
    finally:
        host("crowd-goes")
    seconds, since, until = taken()
    detail = memory(since, until)
    office.agree(again)
    return (f"all {PLACES} and {UNFINISHED} were taken for {seconds:.1f} s, by clients that ask for "
            f"{size} bytes again and again\nsomebody else had a page after {took * 1000:.0f} ms\n"
            f"{detail}")


def the_largest(office):
    """The largest file that the page needs."""
    _, page = office.ask("GET", "/")
    sizes = {path: len(office.ask("GET", path)[1])
             for path in set(re.findall(r'"(/assets/[^"]+\.(?:js|css))"', page))}
    check(sizes, "the page needs no file")
    return max(sizes.items(), key=lambda each: each[1])


def lines(path):
    """Whoever writes it may be in the middle of the last one."""
    try:
        with open(path) as f:
            return [json.loads(line) for line in f if line.endswith("\n")]
    except FileNotFoundError:
        return []


def crowd():
    """What each of them has said."""
    return [lines(f"{WORK}/crowd-{n + 1}") for n in range(CROWD)]


def taken():
    """For how long all places were taken at the same time, from when, and until when."""
    said = sorted((each["at"], n, each["holds"] == SHARE)
                  for n, them in enumerate(crowd()) for each in them)
    had, since, longest = [0] * CROWD, None, (0, 0, 0)
    for at, n, has_all in said:
        had[n] = at if has_all else 0
        if min(had) < at - 1:  # they say it several times a second
            since = None
            continue
        since = since or at
        longest = max(longest, (at - since, since, at))
    return longest


def memory(since, until):
    seen = lines(SEEN)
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
    return text


def in_mb(look):
    parts = ", ".join(f"{words} {look['parts'][name] / 1e6:.1f}" for name, words in PARTS.items())
    return f"{look['now'] / 1e6:.1f} MB ({parts})"


def phones_without_engine():
    """The program is there, and what it passes phones on to is not."""
    host("phones-front")
    host("healthy", "phones-front")
    browser = ssl.create_default_context(cafile=AUTHORITY)
    browser.maximum_version = ssl.TLSVersion.TLSv1_2  # as an old phone
    with socket.create_connection(("phones-front", 5061), timeout=2 * ENGINE_AWAY) as plain, \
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
    check(ENGINE_AWAY - 1 < took < ENGINE_AWAY + 2, f"it was let go after {took:.1f} s")
    host("says", "phones-front", "engine_away")
    return f"a phone with TLS 1.2 was let go after {took:.1f} s"
