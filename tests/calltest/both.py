"""The real engine and the real server together. Each of them stops, is killed and comes back, and
the database of the server goes, too. Nobody repairs anything by hand.

served.py has the same engine with link.py in the place of the server, which can also say what the
real one never says.
"""

import os
import shutil
import sqlite3
import threading
import time
from contextlib import contextmanager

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
CURRENT = "/var/lib/engine/sites/1/current.json"  # the newest site that the engine has
# What the engine says in every one of these tests, because run.sh sets them.
FOR_TESTS = ("Settings are used that are only for tests, and an office must not have them: "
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
    run("b14", killed_with_its_first_site, office)
    with office.phone("101", TONE_A) as first, office.phone("102", TONE_B) as second:
        for phone in (first, second):
            phone.wait_registered()
        talkers = Talkers(first, second)
        run("b3", phones_go, office, talkers)
        run("b4", server_goes, office, talkers)
        run("b6", older_database, office, talkers)
        run("b7", other_database, office, talkers)
    run("b8", start_empty, office)
    run("b9", held_database, office)
    # Now one site has worked for a minute. So the engine has that one, whatever it is doing when it
    # is killed. b14 has the case that it has none.
    run("b5", engine_goes, office)
    run("b10", stuck_database, office)
    run("b11", engine_hangs, office)
    run("b12", several_changes, office)
    run("b13", fails_with_a_change, office)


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
    # Every other warning would be one that somebody has to look at.
    office.until(lambda says: office.warnings(says) == [FOR_TESTS], 12,
                 "the engine to warn of its settings for tests, and of nothing else")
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
    guest = Office("guest", host("guest", user))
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


def killed_with_its_first_site(office):
    """The engine is killed when its disk has a new site, and still the note that the engine begins
    to use it. ARCHITECTURE.md, "What the engine keeps on its disk": "If the engine fails while it
    begins to use a new site, that one is set aside at once." And "A site that was set aside": "it
    goes on with the one before, or with what is left for 000." No site has worked for a minute yet
    and there is no line, so it has neither. Then no phone can sign in until the next change, and
    all have to do it again.
    """
    with office.sip("101", register=True) as anna, office.sip("105", register=True) as other:
        time.sleep(5.5)  # every 5 seconds, it writes down where the phones are
        calls_work(anna, "before that")
        host("hold", "engine", "disk", CURRENT)
        try:
            check(office.add("148"), "the engine does not use 148")
            kill("engine")
        finally:
            host("release")
        start("engine")
        says = office.until(lambda says: says["set_aside"], AGAIN,
                            "the server to say that the site was set aside")
        check(says["set_aside"]["in_use"] == "emergency_only" and
              not says["set_aside"]["again_at"], f"{says['set_aside']}")
        check(is_pending("not_applied")(says), f"{says['pending']}")
        time.sleep(3)  # nobody sends it again
        check(office.status()["set_aside"], "the engine has the site that was set aside")
        refuses(anna, "101")
        check(office.add("149"), "the engine does not use the next change")
        office.agree(AGAIN)
        got = anna.invite("105")
        check(got.status == 480, f"the engine knows where 105 is, although it had no site: {got}")
        check(other.register().answered, "105 cannot sign in again")
        calls_work(anna, "once 105 has signed in again")
        for number in ("148", "149"):
            check(office.remove(number), f"the engine still uses {number}")
    return "without a site, the engine lets no phone in until the next change"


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
            changes += somebody.check(anna)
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
        with office.sip("108", register=True) as phone, office.sip("105", register=True):
            calls_work(phone, "with the older database")
            check(office.remove("108"), "the engine still uses 108")
            refuses(phone, "108")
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
