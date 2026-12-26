"""The real engine and the real server, and what each of them keeps on its disk: the site, and what
the engine has written down about calls. The disks are full, take nothing, are too slow or are older
copies, and either side is killed at any moment.
"""

import sqlite3
import time

from .audio import TONE_A, TONE_B
from .both import AGAIN, calls_work, is_pending, let_in_again, refuses
from .host import host, kill, start, stop
from .journal import DATABASE, Callers, Ledger, entries
from .office import Changes, Office, is_well
from .results import Failed, check, run, say, wait_until
from .served import Talkers, knows_no_phone
from .site import sip_answers

GOOD_AFTER = 60  # seconds. A site with which the engine has run for so long is good.
CALLERS = ["130", "131", "132", "133", "134", "135"]
# The engine tries its disk again every 10 seconds, and the server asks as often how it is.
SAVED_WITHIN = 25
CURRENT = "/var/lib/engine/sites/1/current.json"  # the newest site that the engine has
STARTS = "/var/lib/engine/starts.json"  # what one start of the engine tells the next one
NO_OTHER_SITE = ('The engine has failed with its site and has no other one, so there are no '
                 'phones. To have them back, change something or use "Try again".')
# After an entry could not be saved, the server takes none for a minute.
JOURNAL_AGAIN = 60


def everything():
    office, ledger = Office(), Ledger()
    office.agree()
    for number in ["101", "102", "103", "104", "105", *CALLERS]:
        office.add(number)
    # Whoever kills the engine three times in a minute makes it forget its phones. So this is first,
    # and all others leave it a minute in between.
    attempt("d1", engine_is_killed, office, ledger)
    in_use_since = time.monotonic()
    with office.phone("101", TONE_A) as first, office.phone("102", TONE_B) as second:
        for phone in (first, second):
            phone.wait_registered()
        if not attempt("d2", held_database, office, ledger, Talkers(first, second)):
            in_use_since = time.monotonic()
        attempt("d3", site_set_aside, office, ledger, in_use_since)
    attempt("d4", server_is_killed, office, ledger)
    attempt("d5", full_disk, office, ledger)
    attempt("d6", older_disk, office, ledger)
    attempt("d7", slow_disk, office)
    attempt("d8", closed_disk, office, ledger)
    attempt("d9", two_names, office, ledger)
    attempt("d10", damaged_files, office, ledger)
    attempt("d11", killed_with_a_saved_site, office)
    attempt("d12", killed_with_its_first_site, office)
    attempt("d13", fails_with_its_first_site, office)


def attempt(test, function, office, *others):
    """Whether it has passed. The next one must not fail because this one has. It can have stopped a
    program, or killed the engine so often that it leaves out its site for a minute.
    """
    if run(test, function, office, *others):
        return True
    for name in ("server", "engine"):
        stop(name)
    host("disk", "damage", "starts.json")  # how often the engine has failed
    for name in ("engine", "server"):
        start(name)
    try:
        office.agree(AGAIN)
    except Failed as e:
        say(f"after {test}, both programs were started again and do not agree: {e}")
    return False


def answers_again():
    wait_until(sip_answers, 5, "the engine to answer SIP")


def engine_is_killed(office, ledger):
    """What the phones have heard before that is there, and nothing twice."""
    killed = []
    with Callers(office, CALLERS) as callers:
        for seconds in (0.5, 1, 1.5):
            time.sleep(seconds)
            asked = time.monotonic()
            kill("engine")
            start("engine")
            answers_again()
            killed.append((asked, time.monotonic()))
        office.agree(AGAIN)
        callers.pause()
        callers.call(10)
    ledger.add(callers, killed)
    return f"{ledger.balance()}\n{len(ledger.lost)} calls ended in the moment before"


def held_database(office, ledger, talkers):
    """Another program holds the database for 10 seconds, while 300 entries come."""
    with talkers, Callers(office, CALLERS) as callers:
        other = sqlite3.connect(DATABASE, isolation_level=None)
        other.execute("BEGIN IMMEDIATE")
        started = time.monotonic()
        callers.call(150)
        gone = []

        def look(says):
            if says["engine_trouble"] or says["engine"] != "connected":
                gone.append((round(time.monotonic() - started, 1), says["engine_trouble"]))
            return says["journal"] == "failing"
        office.until(look, 10, "the server to say that it saves nothing")
        while time.monotonic() - started < 10:
            look(office.status())
            time.sleep(0.05)
        other.execute("ROLLBACK")
        other.close()
        held = time.monotonic() - started
        check(not gone, f"the two have lost each other: {gone}")
        ledger.add(callers)
    detail = ledger.balance(JOURNAL_AGAIN + 10)
    office.agree(AGAIN)
    return f"held for {held:.0f} s. All was there {time.monotonic() - started:.0f} s after its " \
           f"beginning\n{detail}\n{talkers.heard}"


def site_set_aside(office, ledger, in_use_since):
    """The engine fails with a site again and again, and begins with the one before it. Whoever was
    removed stays out, and all other desk phones work. The next change ends that.
    """
    time.sleep(max(in_use_since + GOOD_AFTER + 2 - time.monotonic(), 0))
    check(office.remove("104"), "the engine still uses 104")
    kills = 0
    while not office.until(lambda says: is_well(says) or says["set_aside"], AGAIN,
                           "the server to say which site is in use")["set_aside"]:
        check(kills < 6, "the engine does not go back to the site before, however often it fails")
        kill("engine")
        start("engine")
        answers_again()
        kills += 1
    with office.sip("104") as removed, office.sip("105", register=True), \
         office.sip("103", register=True) as other:
        refuses(removed, "104")
        calls_work(other, "with the site before")
        says = office.until(lambda says: says["engine_status"], 12, "it to say how the engine is")
        check(says["removed_phones"] == [], f"removed, and signed in: {says['removed_phones']}")
        # A known fault in the words of the server: what is left of the site before has more than
        # the calls to emergency services. This changes once the server can tell the two apart.
        check(says["set_aside"]["in_use"] == "emergency_only" and
              not says["set_aside"]["again_at"], f"{says['set_aside']}")
        check(says["pending"]["state"] == "not_applied", f"{says['pending']}")
        check(not says["engine_trouble"], f"{says['engine_trouble']}")
        check(office.add("109"), "the engine does not use the next change")
        in_use_since = time.monotonic()
        check(is_well(office.status()), f"{office.status()}")
        refuses(removed, "104")
        calls_work(other, "with the next change")
        # Once this site is good, the engine has something else to say about itself. That needs
        # another connection, and nobody may lose anything by that, or be warned for long.
        away = []
        with Callers(office, CALLERS[:2]) as callers:
            while time.monotonic() - in_use_since < GOOD_AFTER + 5:
                if not is_well(says := office.status()):
                    away.append((time.monotonic(), says["engine_trouble"]))
                time.sleep(0.05)
        ledger.add(callers)
        check(is_well(office.status()), f"a minute later, the status says {office.status()}")
        took = away[-1][0] - away[0][0] if away else 0
        check(took < 5, f"there was a warning for {took:.1f} s")
    kinds = sorted({trouble["kind"] for _, trouble in away if trouble})
    return (f"after {kills} failures. A minute after the next change, the two were apart for "
            f"{took:.1f} s: {kinds or 'nobody saw it'}\n{ledger.balance()}")


def server_is_killed(office, ledger):
    """What it had saved and not confirmed comes again, and must not be there twice."""
    with Callers(office, CALLERS) as callers:
        for tenths in range(2, 10):  # not at random, because everyone can read along
            time.sleep(tenths / 10)
            kill("server")
            start("server")
        office.agree(AGAIN)
    ledger.add(callers)
    return ledger.balance()


def full_disk(office, ledger):
    """The server is away, and something else has filled the disk of the engine. More entries wait
    than can be on their way at once. Those of ordinary calls wait in memory then, so they are lost
    if the engine is killed. What it has written down about a call for help is not.
    """
    with Callers(office, CALLERS) as callers, office.sip("103") as help_needed:
        before = helps()

        def all_is_there(number_of_helps, killed=()):
            start("server")
            took = office.agree(AGAIN)
            ledger.add(callers, killed)
            detail = ledger.balance()
            got = helps() - before
            check(got == number_of_helps, f"{got} calls for help are there, not {number_of_helps}")
            return f"they agreed after {took:.1f} s\n{detail}"
        stop("server")
        host("disk", "full")
        try:
            callers.call(150)
            calls_for_help(help_needed)
            first = all_is_there(1)
            office.until_warned("The disk is full")
            stop("server")
            began = time.monotonic()
            callers.call(20)
            calls_for_help(help_needed)
            kill("engine")
            start("engine")
            answers_again()
            back = time.monotonic()
            callers.call(10)
            second = all_is_there(2, [(began, back)])
        finally:
            host("disk", "free")
    return f"{first}\nafter the engine was killed, {second}"


def calls_for_help(phone):
    got = phone.invite("000")  # there is no line, and nobody outside
    check(got.status == 503, f"a call for help without a line gets {got}")


def helps():
    """How many calls for help the server knows of."""
    return sum(store == "emergency" for store, _, _ in entries())


def helps_on_the_disk():
    """The same for the disk of the engine, where they stay for a day."""
    return int(host("disk", "helps"))


def older_disk(office, ledger):
    """The disk of the engine is an older copy. So the engine gives numbers again that the server
    has already seen, and they mean something else.
    """
    with Callers(office, CALLERS) as callers:
        stop("engine")
        host("disk", "keep")
        for _ in range(2):  # each start takes the next 1,000 numbers
            start("engine")
            answers_again()
            callers.call(20)
            office.agree(AGAIN)
            ledger.balance()
            stop("engine")
        ledger.add(callers)
        ledger.balance()
        host("disk", "back")
        start("engine")
        answers_again()
        callers.call(20)
        took = office.agree(AGAIN)
        ledger.add(callers)
    return f"they agreed after {took:.1f} s\n{ledger.balance()}"


def slow_disk(office):
    """The disk of the engine does not answer for a while. A change does not wait for it, and also
    comes to its end when the server is killed meanwhile.
    """
    host("hold", "engine", "disk")
    try:
        started = time.monotonic()
        was_applied = office.add("107")
        answered = time.monotonic() - started
        first = office.status()["pending"]
        office.until(lambda says: not is_pending("not_applied")(says), 5, "the change to be in use")
        used = time.monotonic() - started
        office.until(is_pending("not_saved"), 15, "the server to say that it is not saved")
        office.until_warned("The disk does not answer")
        with office.sip("107", register=True) as phone:
            finds_nobody(phone)
            office.troubles.clear()
            with Changes(office, ["108"]) as somebody:
                time.sleep(1)
                kill("server")
            start("server")
            office.until(is_pending("not_saved"), AGAIN, "the engine to use the change")
            check("108" in office.listed(), "the server was killed before it had the change")
            somebody.check(phone, least=0)  # each change takes longer than that
    finally:
        host("release")
    office.agree(SAVED_WITHIN)
    return (f"after {answered:.1f} s, the server has answered that the change is "
            f"{'in use' if was_applied else 'not in use yet'}, with the status "
            f"{first and first['state']}. It was in use after {used:.1f} s\n"
            f"after the server was killed, it has said {sorted(office.troubles) or 'nothing'}")


def finds_nobody(phone):
    got = phone.invite("199")
    check(got.status == 404, f"a phone that was added calls a number that nobody has: {got}")


def closed_disk(office, ledger):
    """The disk of the engine takes nothing any more."""
    check(office.add("139"), "the engine does not use 139")
    office.agree(SAVED_WITHIN)
    with Callers(office, CALLERS) as callers, office.sip("105", register=True) as other:
        host("disk", "closed")
        try:
            check(office.add("138"), "the engine does not use 138")
            check(office.remove("139"), "the engine still uses 139")
            office.until(is_pending("not_saved"), 1, "the server to say that it is not saved")
            office.until_warned("cannot write to its disk")
            callers.call(20)
            ledger.add(callers)
            ledger.balance()
            # It comes back with the site from before, and gets the new one again, but not for ever.
            for kills in range(1, 5):
                kill("engine")
                start("engine")
                answers_again()
                says = office.until(lambda says: says["set_aside"] or (
                    is_pending("not_saved")(says) and says["engine"] == "connected"), AGAIN,
                    "the server to say which site is in use")
                if says["set_aside"]:
                    break
            check(says["set_aside"] and says["set_aside"]["again_at"],
                  f"after {kills} failures, the engine gets the site again: {says}")
            with let_in_again(office, "139") as removed:
                check(office.api("POST", "/engine/try-again")["applied"],
                      "the engine did not take it")
                refuses(removed, "139")
            # The journal of this run has a name of its own, because it cannot reserve any numbers.
            callers.call(20)
            finds_nobody(other)
            ledger.add(callers)
            ledger.balance()
            stop("server")
            callers.call(20)
        finally:
            host("disk", "open")
        time.sleep(11)
        callers.call(20)
        start("server")
        took = office.agree(SAVED_WITHIN)
        ledger.add(callers)
        detail = ledger.balance()
        # Only the disk can say now what has changed.
        stop("server")
        kill("engine")
        start("engine")
        answers_again()
        with office.sip("139") as removed, office.sip("138") as added:
            refuses(removed, "139")
            check(added.register().answered, "the disk does not have the last site")
        start("server")
        office.agree(AGAIN)
    return (f"it got the site {kills} times, and then nobody sent it again by itself\n"
            f"with the disk back, they agreed after {took:.1f} s\n{detail}")


def two_names(office, ledger):
    """While the server is away, the engine starts again with a disk that takes nothing. So what it
    has not sent yet is under one name, and what it writes down from then on is under the next one.
    """
    with Callers(office, CALLERS) as callers:
        before = {journal for _, journal, _ in entries()}
        stop("server")
        callers.call(20)
        # Not killed: d5 and d8 have done that three times, and after once more within a minute the
        # engine would set its site aside.
        stop("engine")
        host("disk", "closed")
        try:
            start("engine")
            answers_again()
            callers.call(20)
            start("server")
            ledger.add(callers)
            detail = ledger.balance()
            names = {journal for _, journal, _ in entries()} - before
            check(len(names) == 1, f"the calls came under {len(names)} new names, and not one")
        finally:
            host("disk", "open")
        took = office.agree(SAVED_WITHIN)
    return f"with the disk back, they agreed after {took:.1f} s\n{detail}"


def damaged_files(office, ledger):
    """Files on the disk of the engine are damaged or gone. It begins with what is left, and the
    server brings the rest.
    """
    check(office.add("137"), "the engine does not use 137")
    office.agree(SAVED_WITHIN)
    with office.sip("101") as anna, office.sip("102", register=True) as ben, \
         Callers(office, CALLERS) as callers:
        callers.pause()

        def begins_with(*damage):
            """The engine alone, after that has happened to its disk."""
            stop("server")
            stop("engine")
            host("disk", *damage)
            start("engine")
            answers_again()

        def hears(number, status):
            got = anna.invite(number)
            check(got.status == status, f"after {number} was called: {got}")

        # Where the phones are, and how often the engine has failed.
        begins_with("damage", "registrations.json", "starts.json")
        hears("102", 480)
        check(ben.register().answered, "102 cannot sign in again")
        hears("102", 200)
        begins_with("damage", "sites/*/current.json")
        hears("137", 404)  # the site before does not have it
        start("server")
        office.agree(AGAIN)
        hears("137", 480)
        begins_with("damage", "sites/*/*.json")
        knows_no_phone(ben)
        start("server")
        office.agree(AGAIN)
        hears("137", 480)

        # Of these, one entry is damaged, and the others come.
        stop("server")
        callers.call(20)
        begins_with("damage-entry")
        callers.call(20)
        start("server")
        office.agree(AGAIN)
        ledger.add(callers)
        ledger.balance(missing=1)

        # Nobody knows any more which of these the server has. So they stay where they are, and so
        # does a call for help.
        known, there = helps(), helps_on_the_disk()
        stop("server")
        began = time.monotonic()
        callers.call(20)
        calls_for_help(anna)
        lost = [(began, time.monotonic())]
        begins_with("damage", "journal-id")
        callers.call(20)
        start("server")
        office.agree(AGAIN)
        office.until_warned("entries of the journal that the server does not have")
        ledger.add(callers, lost)
        ledger.balance()
        check(helps() == known, "the server has a call for help from before")
        check((got := helps_on_the_disk()) == there + 1,
              f"{got} calls for help are on the disk, and not {there + 1}")

        # With nothing at all, it waits for the server. What only the disk had is lost.
        stop("server")
        began = time.monotonic()
        callers.call(20)
        calls_for_help(anna)
        lost.append((began, time.monotonic()))
        begins_with("empty")
        knows_no_phone(ben)
        start("server")
        office.agree(AGAIN)
        hears("137", 480)
        callers.call(20)
        ledger.add(callers, lost)
        detail = ledger.balance()
        check(helps() == known and helps_on_the_disk() == 0, "a call for help was not lost")
    return detail


def loses_everything():
    """Both programs stop, and nothing is left on the disk of the engine."""
    for each in ("server", "engine"):
        stop(each)
    host("disk", "empty")


def dies_with_a_new_site(gets_it, has_saved):
    """The engine gets a site, and is killed while it begins to use that one. Its disk has the note
    about it, and also the site if it `has_saved` it. From then on the server stands still, so that
    it cannot help. Returns when that was.
    """
    host("hold", "engine", "disk", CURRENT if has_saved else STARTS)
    try:
        gets_it()
        host("caught")
        host("freeze", "server")
        killed = time.monotonic()
        kill("engine")
    finally:
        host("release")
    there = host("disk", "sites").split()
    check(there == (["begins", "current.json"] if has_saved else ["begins"]),
          f"the engine was killed at another moment. Its disk has {there}")
    start("engine")
    answers_again()
    return killed


def killed_with_a_saved_site(office):
    """The site is saved, and the note is still there. No site has worked for a minute, and there is
    no line. So there is neither a site before this one, nor anything left for 000.
    """
    loses_everything()
    for each in ("engine", "server"):
        start(each)
    office.agree(AGAIN)
    with office.sip("101", register=True) as anna, office.sip("105", register=True):
        time.sleep(5.5)  # every 5 seconds, it writes down where the phones are
        calls_work(anna, "before that")
        killed = dies_with_a_new_site(
            lambda: check(office.add("148"), "the engine does not use 148"), has_saved=True)
        calls_work(anna, "right after the start")
        took = time.monotonic() - killed
        got = anna.invite("148")
        check(got.status == 480, f"148 came with that site, and who calls it hears {got}")
    host("thaw", "server")
    office.agree(AGAIN)  # so it names no site that was set aside
    return f"101 could call 105 again after {took:.1f} s, without the server"


def dies_with_its_first_site(times):
    """So many times in a row, before the site is saved. Returns when the last time was."""
    loses_everything()
    start("server")
    host("freeze", "server")
    start("engine")
    answers_again()
    for _ in range(times):
        killed = dies_with_a_new_site(lambda: host("thaw", "server"), has_saved=False)
    host("thaw", "server")
    return killed


def killed_with_its_first_site(office):
    """Only the note is there. The engine names no site, so the server sends it again at once."""
    killed = dies_with_its_first_site(1)
    office.agree(AGAIN)
    with office.sip("101", register=True) as anna, office.sip("105", register=True):
        calls_work(anna, "once both have signed in again")
    return f"101 could call 105 again after {time.monotonic() - killed:.1f} s"


def fails_with_its_first_site(office):
    """The fourth time in a row, it is the fault of the site as far as anybody can know. The engine
    names it, and the server says so and does not send it again. A change ends that.
    """
    killed = dies_with_its_first_site(4)
    says = office.until(lambda says: says["set_aside"], AGAIN,
                        "the server to say that the site was set aside")
    check(says["set_aside"]["in_use"] == "emergency_only" and
          not says["set_aside"]["again_at"], f"{says['set_aside']}")
    check(is_pending("not_applied")(says), f"{says['pending']}")
    office.until_warned(NO_OTHER_SITE)
    with office.sip("101") as anna, office.sip("105") as other:
        time.sleep(max(killed + 5 - time.monotonic(), 0))
        check(office.status()["set_aside"], "the engine has the site that was set aside")
        knows_no_phone(anna)
        changed = time.monotonic()
        check(office.add("149"), "the engine does not use the next change")
        office.agree(AGAIN)
        check(other.register().answered, "105 cannot sign in again")
        calls_work(anna, "with the next change")
        now = time.monotonic()
    return (f"nobody could call for {changed - killed:.1f} s, and nobody was sent the site again\n"
            f"after the next change, 101 could call 105 within {now - changed:.1f} s")
