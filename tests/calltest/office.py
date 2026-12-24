"""An office with the real server: phones come and go through its API, as an admin does it."""

import http.client
import itertools
import json
import threading
import time

from .results import Failed, check
from .sip import SipPhone
from .site import RING_FOR, Site, engine

NAME = "pbx.example"  # as run.sh has it
TOKEN = "/data/admin-token"  # the disk of the server belongs to the same user as the tests
# The longest that a call can go on when nobody takes it: `RINGS_WITHIN` of limits.rs, and then what
# the site says.
NOBODY_AFTER = 15 + RING_FOR


class Office(Site):
    def __init__(self, front="front", token=None):
        super().__init__()
        self.front, self.token = front, token
        self.patience = 5  # seconds for an answer of the server
        self.troubles = set()  # what the server has said about the engine, while somebody waited

    # -- the API -----------------------------------------------------------

    def api(self, method, path, body=None, status=200):
        if not (token := self.token):
            with open(TOKEN) as f:
                token = f.read().strip()
        connection = http.client.HTTPConnection(self.front, 8080, timeout=self.patience)
        try:
            connection.request(method, f"/api/v1{path}", body and json.dumps(body), {
                "Host": NAME, "Authorization": f"Bearer {token}",
                "Content-Type": "application/json"})
            answer = connection.getresponse()
            text = answer.read().decode()
        finally:
            connection.close()
        check(answer.status == status, f"{method} {path} gets {answer.status}, not {status}")
        return json.loads(text) if text else None

    def status(self):
        return self.api("GET", "/status")

    def add(self, number):
        """An extension with a desk phone. Returns whether the engine uses it."""
        body = {"number": number, "name": f"Test {number}"}
        made = self.api("POST", "/extensions", body, 201)
        self.devices[number] = {"desk": made["device"]}
        return made["applied"]

    def add_phone(self, number, name):
        made = self.api("POST", f"/extensions/{number}/devices", status=201)
        self.devices[number][name] = made["device"]
        return made["applied"]

    def remove(self, number):
        return self.api("DELETE", f"/extensions/{number}")["applied"]

    def remove_phone(self, number, name):
        username = self.devices[number][name]["username"]
        return self.api("DELETE", f"/devices/{username}")["applied"]

    def listed(self):
        """What the server has in its database: each number with the names of its phones."""
        return {extension["number"]: {phone["username"] for phone in extension["devices"]}
                for extension in self.api("GET", "/extensions")}

    # -- what the server says about the engine -----------------------------

    def until(self, is_right, within, what):
        """Waits until the status is as it should be, and returns it."""
        deadline = time.monotonic() + within
        while True:
            try:
                says = self.status()
                if trouble := says["engine_trouble"]:
                    self.troubles.add(trouble["kind"])
                if is_right(says):
                    return says
            except (OSError, http.client.HTTPException) as e:
                says = {"nothing": repr(e)}
            if time.monotonic() > deadline:
                raise Failed(f"waited {within} s for {what}. The server says {json.dumps(says)}")
            time.sleep(0.05)

    def until_warned(self, text):
        """Waits until the engine warns of this. The server asks it every 10 seconds how it is."""
        self.until(lambda says: any(text in warning for warning in self.warnings(says)), 12,
                   f"the engine to say {text!r}")

    @staticmethod
    def warnings(status):
        return (status["engine_status"] or {"warnings": []})["warnings"]

    def agree(self, within=10):
        """Waits until the server says that the engine has everything. Returns the seconds."""
        started = time.monotonic()
        self.until(is_well, within, "the engine and the server to agree")
        return time.monotonic() - started


def is_well(status):
    """Nothing is wrong between the two, and nothing is waiting."""
    nothing = ("engine_trouble", "pending", "set_aside")
    return (status["engine"] == "connected" and not any(status[name] for name in nothing)
            and not status["pending_changes"] and status["removed_phones"] == []
            and status["problems"] == [] and status["journal"] == "ready")


class Changes(threading.Thread):
    """Somebody adds and removes extensions as fast as the server lets them, until either side is
    killed. Afterwards, what the server has said must be true, and the engine must do the same.
    """

    def __init__(self, office, numbers):
        super().__init__(daemon=True)
        self.office, self.numbers = office, numbers
        self.logins = {}  # by username
        self.said = {}  # username to whether the server has said that it is there
        self.count = 0
        self.failed = None
        self.is_over = threading.Event()

    def __enter__(self):
        self.start()
        return self

    def __exit__(self, *_):
        self.is_over.set()
        self.join()

    def run(self):
        try:
            for number in itertools.cycle(self.numbers):
                # With more than one change that the engine does not get, this would be test b12.
                if self.is_over.is_set() or not self.change(number):
                    return
        except (OSError, http.client.HTTPException):
            pass  # the server is gone, and the last change may be there or not
        except Failed as e:
            self.failed = e

    def change(self, number):
        office = self.office
        login = office.devices.get(number, {}).get("desk")
        if login and self.said.get(login["username"]):
            del self.said[login["username"]]
            is_in_use = office.remove(number)
            self.said[login["username"]] = False
        else:
            is_in_use = office.add(number)
            login = office.devices[number]["desk"]
            self.logins[login["username"]] = login
            self.said[login["username"]] = True
        self.count += 1
        return is_in_use

    def check(self, anna, least=1):
        """Call this once the two agree again. Removes what is left. anna calls all the numbers.
        At least so many changes were made before the end. Otherwise something else was in the way.
        """
        if self.failed:
            raise self.failed
        check(self.count >= least, f"there were {self.count} changes, and not even {least}")
        listed = self.office.listed()
        there = set().union(*listed.values())
        for username, was_said in self.said.items():
            check((username in there) == was_said, "the server does not know any more what it has "
                  f"said about a phone. It said {was_said}")
        # The last ones are enough. Many were removed long before.
        for username, login in list(self.logins.items())[-10:]:
            with SipPhone(engine(), username, login["password"]) as phone:
                got = phone.register()
                if got.answered:  # or whoever calls it would wait for it to ring
                    check(phone.register(expires=0).answered, "a phone cannot sign out")
            check(got.answered == (username in there), "the engine and the server do not agree "
                  f"about a phone. For the server it is {username in there}, and it hears {got}")
        for number in self.numbers:
            # Nobody has heard the password of the last one, so only calls show whether it is there.
            got = anna.invite(number, timeout=NOBODY_AFTER + 2)
            check(got.status == (480 if number in listed else 404), f"the server has {number}: "
                  f"{number in listed}. Whoever calls it hears {got}")
            if number in listed:
                self.office.remove(number)
        return self.count
