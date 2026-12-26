"""The real engine and the real server together. Each of them stops, is killed and comes back, and
the database of the server goes, too. Nobody repairs anything by hand.

served.py has the same engine with link.py in the place of the server, which can also say what the
real one never says.
"""

import http.client
import json
import os
import shutil
import sqlite3
import threading
import time
from contextlib import closing, contextmanager

from .audio import TONE_A, TONE_B
from .fronts import (an_address_for_everybody, clients_hang_up, every_place_is_taken,
                     full_front_is_killed, newcomers_at_once, newcomers_on_a_slow_machine,
                     nobody_reads, phones_without_engine, server_is_away)
from .host import host, kill, start, stop
from .link import Server
from .office import Changes, Office, is_well
from .results import Failed, check, run, say, wait_until
from .served import REMOVED_WITHIN, Talkers
from .sip import ring
from .site import engine, sip_answers
from .softphone import local_address_towards

DATABASE = "/data/rusterisk.db"
KEPT, RIGHT = f"{DATABASE}.kept", f"{DATABASE}.right"
# What the engine says in every one of these tests, because run.sh sets them.
FOR_TESTS = ("Settings are used that are only for tests, with ports for 40 legs in all, "
             "and an office must not have them: "
             "RUSTERISK_TEST_SOUND_PORTS, RUSTERISK_TEST_RING_SECONDS")
# Seconds for the two to agree again. After each attempt that fails, the server waits twice as long,
# and it was alone for a few seconds at most.
AGAIN = 10
# The server ends when a change has not come to its end for a minute. It looks every 10 seconds, and
# each look can take 30. Then it finishes what it can within another 10.
STUCK, NOTICED_WITHIN, ENDS_WITHIN = 60, 40, 10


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
        run_and_put_back("b6", older_database, office, talkers)
        run_and_put_back("b7", other_database, office, talkers)
    run_and_put_back("b8", start_empty, office)
    run("b9", held_database, office)
    # Now one site has worked for a minute. So the engine has that one, whatever it is doing when it
    # is killed. d11 has the case that it has none. And b9 must not come after a site that was set
    # aside, because the engine connects anew when the next one has worked for a minute.
    run("b5", engine_goes, office)
    run("b10", stuck_database, office)
    run("b11", engine_hangs, office)
    run("b12", several_changes, office)
    run("b13", fails_with_a_change, office)
    run("b14", every_place_is_taken, office, AGAIN)
    run("b15", phones_without_engine)
    run("b16", newcomers_at_once, office, AGAIN)
    run("b17", clients_hang_up, office, AGAIN)
    run("b18", server_is_away, office, AGAIN)
    run("b19", nobody_reads, office)
    run("b20", full_front_is_killed, office, AGAIN)
    run("b21", newcomers_on_a_slow_machine, office, AGAIN)
    run("b22", an_address_for_everybody, office, AGAIN)


def run_and_put_back(test, function, office, *others):
    """These put another database in the place of the right one. If one of them stops half way, the
    next ones get the right one back, and a server whose pages are not shut.
    """
    devices = dict(office.devices)
    with closing(sqlite3.connect(DATABASE)) as right, closing(sqlite3.connect(RIGHT)) as copy:
        right.backup(copy)
    if run(test, function, office, *others):
        return
    office.devices = devices
    try:
        stop("server")
        shutil.copyfile(RIGHT, DATABASE)
        with closing(sqlite3.connect(DATABASE, isolation_level=None)) as right:
            # Higher than what the engine can know by now, or this would be an older copy as well.
            right.execute("UPDATE site SET revision = revision + 1000000, content = NULL")
        host("server", "RUSTERISK_START_EMPTY=yes")  # the engine may have another one by now
        office.agree(AGAIN)
        host("server")
        office.agree(AGAIN)
    except (Failed, OSError, sqlite3.Error) as e:
        say(f"after {test}, the right database is not back in use: {e}")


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
    # No line yet, so no call from the only office goes anywhere, and nothing is ready for one.
    nowhere = [{"office": 1, "name": "Office", "state": "no_route", "ready": False}]
    check(status["emergency"] == nowhere, f"{status['emergency']}")
    # Every other warning would be one that somebody has to look at.
    office.until(lambda says: office.warnings(says) == [FOR_TESTS], 12,
                 "the engine to warn of its settings for tests, and of nothing else. If it names "
                 "net.core.wmem_max, that is not set as tests/README.md says")
    for _ in range(3):
        with Server() as second:  # of the same user, but not the server
            second.wait_closed(1)
            check(not second.events, f"the engine has told the second one {second.events}")
    is_kept_out("10001", "another_server")
    check(is_well(office.status()), "that disturbs the first one")
    # The place is free, so only the user is wrong.
    stop("server")
    is_kept_out("10003", "wrong_user")
    start("server")
    office.agree()
    return f"they agreed after {took:.1f} s, and two more servers were kept out"


def is_kept_out(user, kind):
    """A real server with a database of its own that runs as this user."""
    guest = Office("guest-front", host("guest", user))
    for _ in range(20):  # it tries again and again
        says = guest.until(lambda says: says["engine_trouble"], 5, "it to say what is wrong")
        check(says["engine_trouble"]["kind"] == kind and is_pending("not_applied")(says),
              f"a server of the user {user} does not say {kind}: {says}")
        time.sleep(0.05)
    kill("guest")


def phones_come(office):
    for number in ("101", "102", "103", "104", "105", "108", "107"):
        check(office.add(number), f"the engine does not use {number} yet")
        status = office.status()
        check(is_well(status), f"{number} is in use, and the status says {status}")
        with office.sip(number, register=True) as phone:
            got = phone.invite("199")
            check(got.status == 404, f"{number} has signed in, and hears {got}")
    # The front says who the client is, and the server counts by that.
    last = office.api("GET", "/audit?limit=1")["entries"][0]
    here, _ = local_address_towards("front")
    check(last["address"] == here, f"{here} has made the last change, and the server says {last}")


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
    check(got.answered, f"{when}, 105 could not be called: {got}")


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
            changes += somebody.check(anna, least=int(wait > 0.1))
        calls_work(anna, "after all that")
    return (f"they agreed again after {', '.join(f'{t:.1f}' for t in took)} s, with {changes} "
            f"changes\nmeanwhile, the server has said {sorted(office.troubles) or 'nothing'}\n"
            f"{talkers.heard}")


def engine_goes(office):
    """Its calls end with it. All others begin without anybody signing in again."""
    took = []
    with office.sip("101", register=True) as anna, office.sip("105", register=True):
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
        changes = somebody.check(anna)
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


def health(office):
    """What the server says to anybody. Nothing while it starts anew."""
    try:
        return json.loads(office.ask("GET", "/healthz")[1])["status"]
    except (OSError, http.client.HTTPException):
        return None


def can_sign_in(office, number):
    with office.sip(number) as phone:
        return phone.register().answered


def older_database(office, talkers):
    """What was removed since then is back. So nobody can change anything until somebody has looked
    at it, and the desk phones can call meanwhile.
    """
    with talkers:
        stop("server")
        shutil.copyfile(DATABASE, KEPT)
        start("server")
        office.agree(AGAIN)
        check(office.remove("108"), "the engine still uses 108")
        check(not office.status()["older_copy"], "this is no older copy")
        put_back(KEPT)
        started = time.monotonic()
        wait_until(lambda: health(office) == "waits", AGAIN, "the server to notice the older copy")
        took = time.monotonic() - started
        wait_until(lambda: can_sign_in(office, "108"), AGAIN, "the engine to use 108 again")
        with office.sip("108", register=True) as phone, office.sip("105", register=True):
            calls_work(phone, "with the older database")
            refused = office.api("DELETE", "/extensions/108", status=503)
            check(refused["error"]["code"] == "data_waits", f"it says {refused}")
            check(restarts("server") == 1, "Docker had to start it more than once for that")
            said = host("restored")
            what = f"the server to wait no longer, after restored said: {said}"
            wait_until(lambda: health(office) == "ok", AGAIN, what)
            office.agree(AGAIN)
            check(restarts("server") == 2, "Docker had to start it more than once after restored")
            calls_work(phone, "after restored")
            check(office.remove("108"), "the engine still uses 108")
            refuses(phone, "108")
    return f"it was noticed after {took:.1f} s. Meanwhile\n{talkers.heard}"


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
    # A site without phones can be an accident, and here somebody wants it.
    check(office.add("101") and office.remove("101"), "the last phone cannot be removed")
    check(is_well(office.status()), f"without any phone, the status says {office.status()}")
    for number in ("101", "105"):
        check(office.add(number), f"the engine does not use {number} yet")
    with office.sip("101", register=True) as one, office.sip("105", register=True):
        calls_work(one, "with the new database")
    return f"they agreed after {took:.1f} s"


def restarts(who):
    """How often Docker had to start it again by itself."""
    return int(host("state", who).split()[2])


def refuses_changes(office):
    """The database cannot be changed now, and whoever asks for a change must not hear that it is
    done.
    """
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
        office.patience, usual = 10, office.patience  # the server waits 5 seconds for the other one
        try:
            answer = office.api("POST", "/extensions", {"number": "146", "name": "Test 146"}, 503)
            answer = answer["error"]
            check(answer["code"] == "database_held", f"whoever changes something hears {answer}")
            while time.monotonic() - started < STUCK + 12:
                check(is_well(says := office.status()), f"the server says {says}")
                time.sleep(1)
            calls_work(anna, "with a database that cannot be changed")
        finally:
            office.patience = usual
            other.execute("ROLLBACK")
            other.close()
        check(restarts("server") == before, "Docker had to start the server again")
        if "146" in office.listed():  # the server may have gone on after the end of the request
            office.remove("146")
        check(office.add("146") and office.remove("146"), "the engine does not get a change")
    return f"meanwhile, who changed something heard: {answer['message']}"


def stuck_database(office):
    """A change does not come to its end, and nobody else can use the database. Then the server ends
    and Docker starts it again. Calls do not need it.

    The test holds a thread of the server for this. With a real disk that hangs, Linux may not be
    able to end the process, and then Docker cannot start it again.
    """
    before = restarts("server")
    with office.sip("101", register=True) as anna, office.sip("105", register=True):
        other = sqlite3.connect(DATABASE, isolation_level=None)
        other.execute("BEGIN IMMEDIATE")
        # The change waits for the other program, and is held while it does.
        change = threading.Thread(target=refuses_changes, args=(office,))
        change.start()
        time.sleep(0.5)
        host("hold", "server", "sqlx-sqlite")
        started = time.monotonic()
        other.execute("ROLLBACK")
        other.close()
        change.join()
        calls_work(anna, "while the server is stuck")
        check(restarts("server") == before, "the server has ended before anybody could call")
        while restarts("server") == before:
            took = time.monotonic() - started
            check(took < STUCK + NOTICED_WITHIN + ENDS_WITHIN + 5,
                  f"it goes on after {took:.0f} s, and nobody can change anything")
            time.sleep(1)
        took = time.monotonic() - started
        check(took > STUCK - 1, f"it has waited only {took:.0f} s for the change")
        office.agree(AGAIN)
        check(restarts("server") == before + 1, "Docker had to start it more than once")
        if "146" in office.listed():
            office.remove("146")
        check(office.add("147") and office.remove("147"), "the engine does not get a change")
    return f"it ended after {took:.0f} s"


def engine_hangs(office):
    """It stands still for longer than the server waits for a word, and goes on where it was."""
    before = restarts("engine")
    with office.sip("101", register=True) as anna, office.sip("105", register=True):
        pause = threading.Thread(target=host, args=("pause", "10"))
        pause.start()
        try:
            says = office.until(lambda says: says["engine_trouble"], 8, "the server to miss it")
            check(says["engine_trouble"]["kind"] == "silent" and says["engine"] == "unreachable",
                  f"{says['engine_trouble']}")
            check(not office.remove("105"), "nobody has told the engine that 105 is removed")
        finally:
            pause.join()
        took = office.agree(AGAIN)
        got = anna.invite("105")
        check(got.status == 404, f"105 is removed, and who calls it hears {got}")
        check(restarts("engine") == before, "the engine has ended")
    return f"they agreed after {took:.1f} s"


@contextmanager
def let_in_again(office, number):
    """A removed phone that the engine lets in, because it has an older site and its disk took
    nothing of the change, not even that there was one. The server names the phone. ARCHITECTURE.md
    accepts this. If the disk works, such a phone stays out, see d3.
    """
    username = office.devices[number]["desk"]["username"]
    with office.sip(number, register=True) as phone:
        # The server asks every 10 seconds who is signed in.
        says = office.until(lambda says: says["removed_phones"], 15, "it to name the phone")
        named = [phone["username"] for phone in says["removed_phones"]]
        check(named == [username], f"{len(named)} phones are named, and not the one of {number}")
        yield phone


def fails_with_a_change(office):
    """The engine is killed each time before it has said that it uses a change, and could not write
    down which one that is. So the server has to notice, and must not try that for ever.
    """
    host("hold", "engine", "disk")
    try:
        change = threading.Thread(target=office.remove, args=("101",))
        change.start()
        sent, says = fails_until_it_is_kept(office)
        change.join()
    finally:
        host("release")
    check(says["set_aside"]["in_use"] == "previous" and says["set_aside"]["again_at"],
          f"{says['set_aside']}")
    with let_in_again(office, "101") as removed:
        check(office.api("POST", "/engine/try-again")["applied"], "the engine did not take it")
        refuses(removed, "101")
    check(is_well(office.status()), f"{office.status()}")
    check(sent == 3, f"the engine got it {sent} times")
    return "it got the change three times, and the fourth time somebody had to ask for it"


def fails_until_it_is_kept(office):
    """Returns how often the engine got the change, and the status after that."""
    for sent in range(1, 7):
        # An engine that waits for its disk with a change says nothing else meanwhile.
        office.until(lambda says: says["set_aside"] or says["engine"] == "connected" and
                     (sent == 1 or not says["engine_status"]), AGAIN,
                     "the engine to have the change, or the server to keep it")
        time.sleep(0.5)
        if (says := office.status())["set_aside"]:
            return sent - 1, says
        check(is_pending("not_applied")(says), f"the engine is too fast for this test: {says}")
        host("freeze", "server")
        try:
            kill("engine")
            start("engine")
            wait_until(sip_answers, 5, "the engine to answer SIP")
            host("hold", "engine", "disk")
        finally:
            host("thaw", "server")
    raise Failed(f"the engine has got the same change {sent} times: {says}")


def several_changes(office):
    """Somebody changes several things while the engine is away, as during an update."""
    stop("engine")
    try:
        for number in ("151", "152", "153", "154", "155", "156"):
            check(not office.add(number), f"nobody uses {number}, and the server says otherwise")
    finally:
        start("engine")
    try:
        took = office.agree(AGAIN)
    except Failed:
        office.agree(60)
        raise
    return f"they agreed after {took:.1f} s"
