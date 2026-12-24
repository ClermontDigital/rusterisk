"""What the engine writes down about calls, and what of it gets into the database of the server."""

import itertools
import json
import sqlite3
import threading
import time
from collections import Counter

from .results import Failed, check

DATABASE = "/data/rusterisk.db"
# Numbers that nobody has. Each is called once, so an entry says by itself which call it is about.
FIRST = 70001


def entries():
    """Everything that the server has saved: the store, the name of the journal, what happened."""
    database = sqlite3.connect(DATABASE, timeout=5)
    try:
        rows = database.execute("SELECT store, journal, entry FROM journal ORDER BY store, place")
        return [(store, journal, json.loads(entry)) for store, journal, entry in rows]
    finally:
        database.close()


class Callers:
    """Phones that call one number after the other. The engine refuses each call, and writes down
    that it began and that it ended.
    """

    numbers = itertools.count(FIRST)

    def __init__(self, office, extensions):
        self.phones = [office.sip(extension) for extension in extensions]
        self.refused = {}  # number to when its phone has heard it
        self.is_over = threading.Event()
        self.threads = []

    def __enter__(self):
        self.go_on()
        return self

    def __exit__(self, *_):
        self.pause()
        for phone in self.phones:
            phone.close()

    def go_on(self):
        self.is_over.clear()
        self.threads = [threading.Thread(target=self._call, args=(phone,), daemon=True)
                        for phone in self.phones]
        for thread in self.threads:
            thread.start()

    def pause(self):
        self.is_over.set()
        for thread in self.threads:
            thread.join()

    def _call(self, phone):
        while not self.is_over.is_set():
            number = str(next(self.numbers))
            if phone.invite(number, timeout=1).status == 404:
                self.refused[number] = time.monotonic()
            time.sleep(0.12)  # a phone can ask 20 times a second, and this is two questions

    def call(self, count):
        """Goes on until so many more calls were refused."""
        wanted = len(self.refused) + count
        self.go_on()
        deadline = time.monotonic() + 10 + count / 10
        while len(self.refused) < wanted and time.monotonic() < deadline:
            time.sleep(0.02)
        self.pause()
        got = len(self.refused)
        check(got >= wanted, f"only {got} of {wanted} calls were refused")


class Ledger:
    """Compares the calls that the phones have made with those that the server has saved."""

    def __init__(self):
        self.refused = {}  # number to when, of all calls that must be there
        self.lost = {}  # those of the moment before the engine was killed

    def add(self, callers, killed=()):
        """killed: when somebody has asked for the end of the engine. What a phone has heard after
        that may have been lost with it.
        """
        for number, at in callers.refused.items():
            if number in self.lost:
                continue
            is_safe = all(not (asked < at < back) for asked, back in killed)
            (self.refused if is_safe else self.lost)[number] = at

    def balance(self, within=10, missing=0):
        """Waits until every call is there but this many, and says how many there are. None may be
        there twice.
        """
        deadline = time.monotonic() + within
        while len(gone := self.refused.keys() - (found := self._found())[0]) > missing:
            if time.monotonic() > deadline:
                self._forget(gone)
                raise Failed(f"{len(gone)} calls have not come within {within} s, such as "
                             f"{sorted(gone)[:3]}")
            time.sleep(0.2)
        self._forget(gone)
        check(len(gone) == missing, f"{len(gone)} calls are missing, and not {missing}")
        numbers, twice, journals = found
        check(not twice, f"these are in the database more than once: {twice}")
        return f"{len(numbers)} calls are saved, each once. The journal had {len(journals)} names"

    def _forget(self, numbers):
        """To blame one test for them is enough."""
        for number in numbers:
            self.lost[number] = self.refused.pop(number)

    def _found(self):
        """The numbers of the calls that have begun and ended, the entries that are there twice,
        and the names of the journals.
        """
        began, ended, times = {}, set(), Counter()
        journals = set()
        for store, journal, entry in entries():
            journals.add(journal)
            if entry == "Started":
                continue
            kind, says = next(iter(entry.items()))
            times[store, kind, says["record"]] += 1
            if kind == "Began":
                began[says["record"]] = says["dialled"]
                times["the number", says["dialled"]] += says["dialled"] >= str(FIRST)
            elif kind == "Ended":
                ended.add(says["record"])
        complete = {number for record, number in began.items() if record in ended}
        return complete, [what for what, count in times.items() if count > 1], journals
