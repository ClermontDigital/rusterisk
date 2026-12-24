"""The real engine and the real server together. Each of them stops, is killed and comes back, and
the database of the server goes, too. Nobody repairs anything by hand.

served.py has the same engine with link.py in the place of the server, which can also say what the
real one never says.
"""

import os
import shutil
import sqlite3
import time

from .audio import TONE_A, TONE_B
from .host import host, kill, start, stop
from .link import Server
from .office import Changes, Office, is_well
from .results import Failed, check, run, wait_until
from .served import REMOVED_WITHIN, Talkers
from .sip import ring
from .site import engine, sip_answers

DATABASE = "/data/rusterisk.db"
KEPT = f"{DATABASE}.kept"
# Seconds for the two to agree again. After each attempt that fails, the server waits twice as long,
# and it was alone for a few seconds at most.
AGAIN = 10
# The server ends when a change has not come to its end for a minute. It looks every 10 seconds, and
# then finishes what it can within another 10.
STUCK, LOOKS_EVERY, ENDS_WITHIN = 60, 10, 10


def everything():
    office = Office()
    if not run("b1", first_contact, office) or not run("b2", phones_come, office):
        return  # the others cannot work either
    with office.phone("101", TONE_A) as first, office.phone("102", TONE_B) as second:
        for phone in (first, second):
            phone.wait_registered()
        talkers = Talkers(first, second)
        run("b3", phones_go, office, talkers)
        run("b4", server_goes, office, talkers)
        run("b5", engine_goes, office)
        run("b6", older_database, office, talkers)
        run("b7", other_database, office, talkers)
    run("b8", start_empty, office)
    run("b9", held_database, office)
    run("b10", stuck_database, office)


def is_pending(state):
    return lambda status: status["pending"] and status["pending"]["state"] == state


def refuses(phone, number):
    """The engine does not know this phone any more, or not yet."""
    for got in (phone.register(), phone.invite("101")):
        check(got.status and got.status >= 400, f"the engine lets the phone of {number} in: {got}")


def first_contact(office):
    """Neither has seen the other one before, and there is no phone."""
    took = office.agree()
    status = office.until(lambda says: says["emergency"], 2, "it to say how the engine is")
    check(status["emergency"] == [{"office": 1, "state": "no_route"}], f"{status['emergency']}")
    for _ in range(3):
        with Server() as second:  # of the same user, but not the server
            second.wait_closed(1)
            check(not second.events, f"the engine has told the second one {second.events}")
    for user, kind in (("10001", "another_server"), ("10003", "wrong_user")):
        guest = Office("guest", host("guest", user))
        guest.until(lambda says: (says["engine_trouble"] or {}).get("kind") == kind, 5,
                    f"a real server of the user {user} to say {kind}")
        guest.until(is_pending("not_applied"), 1, "it to say that the engine has nothing of it")
        check(is_well(office.status()), "that disturbs the first one")
        kill("guest")
    return f"they agreed after {took:.1f} s, and two more servers were kept out"


def phones_come(office):
    for number in ("101", "102", "103", "104", "105", "108", "107"):
        check(office.add(number), f"the engine does not use {number} yet")
        status = office.status()
        check(is_well(status), f"{number} is in use, and the status says {status}")
        with office.sip(number, register=True) as phone:
            got = phone.invite("199")
            check(got.status == 404, f"{number} has signed in, and hears {got}")


def phones_go(office, talkers):
    """One of them is talking, and the others ring."""
    with talkers, office.sip("103", register=True) as anna, \
         office.sip("104", register=True) as ben, office.sip("105", register=True) as carl, \
         office.sip("107", register=True, on_call=ring) as dora:
        call = anna.invite("104", keep=True).call
        check(call, "103 could not call 104")
        with carl.dialling("107") as waiting:
            ringing = dora.wait_incoming()
            started = time.monotonic()
            for number in ("104", "107"):
                check(office.remove(number), f"the engine still uses {number}")
            check(is_well(office.status()), "both are removed, and the status says something else")
            check(call.ended.wait(REMOVED_WITHIN), "103 still has its call with 104")
            check(ringing.cancelled.wait(REMOVED_WITHIN), "107 goes on ringing")
            took = time.monotonic() - started
            got = waiting.wait(REMOVED_WITHIN)
            check(got.status and got.status >= 400, f"105 calls 107 and hears {got}")
        check(took < REMOVED_WITHIN, f"it took {took:.1f} s")
        for phone, number in ((ben, "104"), (dora, "107")):
            refuses(phone, number)
            got = anna.invite(number)
            check(got.status == 404, f"{number} is removed, and who calls it hears {got}")
        rings_no_more(office, anna)
    return f"both were out of their calls after {took * 1000:.0f} ms. Meanwhile\n{talkers.heard}"


def rings_no_more(office, anna):
    """Of two phones of one extension, one is lost."""
    check(office.add_phone("108", "lost"), "the engine does not use the second phone of 108")
    with office.sip("108", register=True, on_call=ring) as own, \
         office.sip("108", register=True, on_call=ring, device="lost") as lost:
        with anna.dialling("108"):
            own.wait_incoming()
            ringing = lost.wait_incoming()
            check(office.remove_phone("108", "lost"), "the engine still uses the lost phone")
            check(ringing.cancelled.wait(REMOVED_WITHIN), "the lost phone goes on ringing")
            check(not own.incoming[0].cancelled.is_set(), "the other one has stopped as well")
        with anna.dialling("108"):
            own.wait_incoming(2)
            time.sleep(0.5)
        check(len(lost.incoming) == 1, "the lost phone has rung again")
        refuses(lost, "108")


def calls_work(anna, when):
    got = anna.invite("105")
    check(got.answered, f"{when}, 103 could not call 105: {got}")


def server_goes(office, talkers):
    """Killed, stopped, and killed in the middle of a change."""
    took, changes = [], 0
    office.troubles.clear()
    with talkers, office.sip("103", register=True) as anna, office.sip("105", register=True):
        for end in (kill, stop):
            end("server")
            calls_work(anna, "without the server")
            start("server")
            took.append(office.agree(AGAIN))
            calls_work(anna, "with the server back")
        for wait in (0.1, 0.4, 0.7):
            with Changes(office, ["141", "142", "143"]) as somebody:
                time.sleep(wait)
                kill("server")
            start("server")
            took.append(office.agree(AGAIN))
            changes += somebody.check()
        calls_work(anna, "after all that")
    return (f"they agreed again after {', '.join(f'{t:.1f}' for t in took)} s, with {changes} "
            f"changes\nmeanwhile, the server has said {sorted(office.troubles) or 'nothing'}\n"
            f"{talkers.heard}")


def engine_goes(office):
    """Its calls end with it. All others begin without anybody signing in again."""
    took = []
    with office.sip("103", register=True) as anna, office.sip("105", register=True):
        time.sleep(5.5)  # every 5 seconds, it writes down where the phones are
        with Changes(office, ["141", "142", "143"]) as somebody:
            time.sleep(0.3)
            kill("engine")
            office.until(is_pending("not_applied"), 5, "the server to say that nobody gets it")
            check(not office.add("144"), "nobody uses 144, and the server says that it is in use")
            status = office.status()
            check(status["engine"] == "unreachable" and
                  status["engine_trouble"]["kind"] == "unreachable", f"{status}")
        start("engine")
        took.append(office.agree(AGAIN))
        changes = somebody.check()
        with office.sip("144", register=True):
            calls_work(anna, "after the engine was killed")
        check(office.remove("144"), "the engine still uses 144")

        # Now without the server, so all that it has is what was on its disk.
        address = engine()
        for each in ("server", "engine"):
            kill(each)
        started = time.monotonic()
        start("engine")
        wait_until(sip_answers, 5, "the engine to answer SIP")
        check(engine() == address, "Docker has given the engine another address")
        calls_work(anna, "with what the engine had on its disk")
        alone = time.monotonic() - started
        start("server")
        took.append(office.agree(AGAIN))
    return (f"they agreed again after {', '.join(f'{t:.1f}' for t in took)} s, with {changes} "
            f"changes\nwithout the server, there was a call {alone:.1f} s after the start")


def put_back(path):
    """A copy of the database takes its place, as after a restore."""
    stop("server")
    shutil.copyfile(path, DATABASE)
    start("server")


def older_database(office, talkers):
    """What was removed since then is back. The two agree on that, and somebody has to know."""
    with talkers:
        stop("server")
        shutil.copyfile(DATABASE, KEPT)
        start("server")
        office.agree(AGAIN)
        check(office.remove("108"), "the engine still uses 108")
        check(not office.status()["older_copy"], "this is no older copy")
        put_back(KEPT)
        took = office.agree(AGAIN)
        check(office.status()["older_copy"], "the server does not say that this is an older copy")
        with office.sip("108", register=True) as phone:
            calls_work(phone, "with the older database")
            check(office.remove("108"), "the engine still uses 108")
            refuses(phone, "108")
        office.api("POST", "/older-copy/checked", status=204)
        check(not office.status()["older_copy"], "it still says so after somebody has looked")
    return f"they agreed after {took:.1f} s. Meanwhile\n{talkers.heard}"


def lose_database():
    """The server begins with a new one, whose phones the engine must not take."""
    stop("server")
    os.replace(DATABASE, KEPT)


def other_database(office, talkers):
    """The calls go on with the phones that the engine has, until the right database is back."""
    with talkers, office.sip("103", register=True) as anna, office.sip("105", register=True):
        lose_database()
        start("server")
        status = office.until(is_pending("not_applied"), AGAIN, "the server to say what is wrong")
        check(status["engine_trouble"]["kind"] == "other_database", f"{status['engine_trouble']}")
        check("RUSTERISK_START_EMPTY" in status["pending"]["reason"], f"{status['pending']}")
        calls_work(anna, "with another database")
        check(not office.add("145"), "the engine has another database, and is said to use 145")
        with office.sip("145") as phone:
            refuses(phone, "145")
        put_back(KEPT)
        took = office.agree(AGAIN)
        calls_work(anna, "with the right database")
    return f"with the right one back, they agreed after {took:.1f} s. Meanwhile\n{talkers.heard}"


def start_empty(office):
    """Somebody says that the phones of the engine may go."""
    lose_database()
    with office.sip("103", register=True) as anna:
        host("server", "RUSTERISK_START_EMPTY=yes")
        took = office.agree(AGAIN)
        refuses(anna, "103")
    host("server")
    office.agree(AGAIN)
    for number in ("101", "105"):
        check(office.add(number), f"the engine does not use {number} yet")
    with office.sip("101", register=True) as one, office.sip("105", register=True):
        calls_work(one, "with the new database")
    return f"they agreed after {took:.1f} s"


def restarts(who):
    """How often Docker had to start it again by itself."""
    return int(host("state", who).split()[2])


def refuses_changes(office):
    """The database cannot be changed now, and whoever asks for a change has to hear that."""
    try:
        office.add("146")
    except Failed as e:
        return str(e)
    except OSError as e:
        return repr(e)
    raise Failed("146 was added, and the database could not be changed")


def held_database(office):
    """Another program has the file of the database for longer than a minute. That does not end the
    server, because a new start would not help, and it is connected all the time.
    """
    before = restarts("server")
    with office.sip("101", register=True) as anna, office.sip("105", register=True):
        other = sqlite3.connect(DATABASE, isolation_level=None)
        other.execute("BEGIN IMMEDIATE")
        started = time.monotonic()
        answer = refuses_changes(office)
        while time.monotonic() - started < STUCK + LOOKS_EVERY + 2:
            check(is_well(says := office.status()), f"the server says {says}")
            time.sleep(1)
        calls_work(anna, "with a database that cannot be changed")
        other.execute("ROLLBACK")
        other.close()
        check(restarts("server") == before, "Docker had to start the server again")
        check(office.add("146"), "the engine does not use 146")
    return f"meanwhile, a change was refused: {answer}"


def stuck_database(office):
    """The connection of the server itself is stuck, as with a disk that hangs. Then the server ends
    and Docker starts it again. Calls do not need it.
    """
    with office.sip("101", register=True) as anna, office.sip("105", register=True):
        host("hold", "server", "sqlx-sqlite")
        started = time.monotonic()
        try:
            office.status()
            raise Failed("the server can still read its database, so this test proves nothing")
        except OSError:
            pass  # no answer in time
        most = STUCK + LOOKS_EVERY + ENDS_WITHIN + 5
        while restarts("server") == 0:
            took = time.monotonic() - started
            check(took < most, f"it goes on after {took:.0f} s, and nobody can change anything")
            time.sleep(1)
        took = time.monotonic() - started
        calls_work(anna, "while the server was stuck")
        office.agree(AGAIN)
        check(restarts("server") == 1, "Docker had to start it more than once")
        check(office.remove("146"), "the engine still uses 146")
    return f"it ended after {took:.0f} s"
