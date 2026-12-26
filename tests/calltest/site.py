"""The phone system under test: its extensions, and phones that use them. The engine reads the
extensions from a file.
"""

import hashlib
import json
import os
import secrets
import socket

from .results import WORK, check
from .sip import AppPhone, SipPhone, answer, ring
from .softphone import MobilePhone, Softphone

STATE = f"{WORK}/state.json"
FOR_ENGINE = f"{WORK}/site/site.json"
REALM = "rusterisk"
# The addresses of the stand-ins for a provider in this run. See run.sh.
PROVIDERS = os.environ.get("RUSTERISK_TEST_PROVIDERS", "").split()
RING_FOR = 30  # seconds, as the server says it for each extension


def engine():
    """The engine's address on the network of the phones."""
    return socket.gethostbyname("engine")


def has_a_way_out():
    """Whether this network has a way to any other. Nothing is sent to find out."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 9))  # an address that belongs to nobody
        except OSError:
            return False
    return True


def check_lines(site, providers=PROVIDERS):
    """Nothing that a test calls may ring a real telephone. So a line leads to a stand-in for the
    provider that belongs to this very run, by its address, and is good only for those. Another
    address in here is not enough: it can be the machine that this runs on, or a phone of the tests,
    which is a stranger to a line. No suite has a stand-in yet, and so no line.
    """
    for line in site["trunks"]:
        check(line.get("domain") is None, "nobody looks at the domain of a line yet")
        check(line["server"] in providers,
              f"a line goes to {line['server']}, which is no stand-in of this run")
        others = set(line["networks"]) - {f"{address}/32" for address in providers}
        check(not others, f"a line is good for {sorted(others)} as well")


def sip_answers():
    try:
        with SipPhone(engine()) as phone:
            return bool(phone.options(timeout=1))
    except OSError:
        return False


class Site:
    def __init__(self):
        # number to {"desk": login, "desk2": login, "mobile": login}
        self.devices = {}
        self.database, self.revision = secrets.token_hex(16), 1

    def add(self, number, phones=1):
        """An extension with this many desk phones, or none. The engine has to start after that."""
        names = ["desk", *(f"desk{n}" for n in range(2, phones + 1))][:phones]
        self.devices[number] = {name: {
            "username": f"d{secrets.token_hex(8)}", "password": secrets.token_hex(16),
            "realm": REALM} for name in names}

    def write(self):
        """The file for the engine, and one for the phones."""
        site = self.for_engine()
        check_lines(site)
        os.makedirs(os.path.dirname(FOR_ENGINE), exist_ok=True)
        with open(FOR_ENGINE, "w") as f:
            json.dump(site, f)
        self.save()

    def for_engine(self):
        """See crates/link/src/site.rs."""
        def device(login):
            secret = f"{login['username']}:{REALM}:{login['password']}"
            return {"id": login["username"], "kind": "Desk",
                    "digest": hashlib.md5(secret.encode()).hexdigest(),
                    "connection_key": None, "can_wake": False, "office": None}
        return {
            "format": 1, "database": self.database, "revision": self.revision,
            "zone": "Australia/Brisbane",
            "extensions": [{
                "id": hashlib.md5(number.encode()).hexdigest(), "number": number,
                "name": f"Test {number}", "devices": [device(login) for login in logins.values()],
                "takes_messages": False, "shows": None, "minutes_a_day": None,
                "seconds": RING_FOR, "then": None, "away": False,
            } for number, logins in self.devices.items()],
            "trunks": [], "emergency": [],
            "offices": [{"id": 1, "name": "Office", "networks": [], "area_code": "07"}],
            "numbers": [], "allowed": [], "groups": [], "schedules": [], "origins": [],
        }

    def after(self, change):
        """The next version of the site for the engine. The phones of the tests stay as they are."""
        self.revision += 1
        site = self.for_engine()
        change(site)
        return site

    def save(self):
        with open(f"{STATE}.new", "w") as f:
            json.dump(self.devices, f)
        os.replace(f"{STATE}.new", STATE)  # another phase may be waiting for it

    @classmethod
    def load(cls):
        site = cls()
        with open(STATE) as f:
            site.devices = json.load(f)
        return site

    # -- phones ------------------------------------------------------------

    def username(self, number):
        return self.devices[number]["desk"]["username"]

    def phone(self, number, source, mobile=False, tag="", device=None, **options):
        """A softphone, for calls with audio. Use it in a with statement."""
        device = device or ("mobile" if mobile else "desk")
        login = self.devices[number][device]
        kind = MobilePhone if mobile else Softphone
        name = f"{number}{'' if device == 'desk' else '-' + device}{tag}"
        return kind(name, WORK, engine(), source, login["username"], login["password"],
                    **options)

    def sip(self, number, register=False, on_call=answer, kind=SipPhone, device="desk"):
        """A small SIP phone without audio. Only a registered one can be called."""
        login = self.devices[number][device]
        phone = kind(engine(), login["username"], login["password"], on_call)
        if register:
            result = phone.register()
            check(result.answered, f"{number} could not register: {result}")
        return phone

    def app(self, number, mobile="mobile", on_call=ring, answers_checks=True):
        """A mobile that connects, registers, and rings when it is called."""
        login = self.devices[number][mobile]
        phone = AppPhone(engine(), login["username"], login["password"], on_call,
                         answers_checks=answers_checks)
        result = phone.register()
        check(result.answered, f"a mobile of {number} could not register: {result}")
        return phone
