"""The phone system under test: its extensions, and phones that use them.

Site is the engine alone, which reads its extensions from a file. ServedSite is
for tests that need the server as well. They return when the two are connected.
"""

import hashlib
import json
import os
import re
import secrets
import socket
from concurrent.futures import ThreadPoolExecutor

from . import api
from .results import GENERATED, WORK, check, wait_until
from .sip import AppPhone, SipPhone, answer, ring
from .softphone import MobilePhone, Softphone

STATE = f"{WORK}/state.json"
FOR_ENGINE = f"{WORK}/site/site.json"
REALM = "rusterisk"


def engine():
    """The engine's address on the network of the phones."""
    return socket.gethostbyname("engine")


def sip_answers():
    try:
        with SipPhone(engine()) as phone:
            return bool(phone.options(timeout=1))
    except OSError:
        return False


def says_wake(username):
    """Whether the dialplan is told that a push can wake this device."""
    with open(f"{GENERATED}/directory.conf") as f:
        section = re.search(rf"^\[{username}\]\n([^\[]*)", f.read(), re.M)
    return bool(section) and "wake=yes" in section[1].splitlines()


class Site:
    def __init__(self):
        # number to {"desk": login, "desk2": login, "mobile": login}
        self.devices = {}
        self.database, self.revision = secrets.token_hex(16), 1

    def add(self, number, phones=1):
        """An extension with this many desk phones. The engine has to start after that."""
        names = ["desk"] + [f"desk{n}" for n in range(2, phones + 1)]
        self.devices[number] = {name: {
            "username": f"d{secrets.token_hex(8)}", "password": secrets.token_hex(16),
            "realm": REALM} for name in names}

    def write(self):
        """The file for the engine, and one for the phones."""
        os.makedirs(os.path.dirname(FOR_ENGINE), exist_ok=True)
        with open(FOR_ENGINE, "w") as f:
            json.dump(self.for_engine(), f)
        self.save()

    def for_engine(self):
        """See crates/link/src/site.rs."""
        def device(login):
            secret = f"{login['username']}:{REALM}:{login['password']}"
            return {"id": login["username"], "kind": "Desk",
                    "digest": hashlib.md5(secret.encode()).hexdigest(),
                    "connection_key": None, "can_wake": False, "may_listen": False}
        return {
            "format": 1, "database": self.database, "revision": self.revision,
            "zone": "Australia/Brisbane",
            "extensions": [{"number": number, "name": f"Test {number}", "mailbox": None,
                            "devices": [device(login) for login in logins.values()]}
                           for number, logins in self.devices.items()],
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


class ServedSite(Site):

    def api(self, method, path, body=None, expect=200, timeout=5):
        with open(f"{WORK}/admin-token") as f:
            return api.call(method, path, f.read().strip(), body, expect, timeout)

    def wait_until_ready(self):
        wait_until(api.is_up, 60, "the server's health check")
        wait_until(sip_answers, 60, "Asterisk to answer SIP")
        wait_until(lambda: self.api("GET", "/api/v1/status")["asterisk"] == "connected",
                   30, "the server to connect to Asterisk")

    def create(self, number, mobiles=(), can_wake=False, voicemail=False):
        """Without voicemail, a caller hears how a call ended, and most tests are about that."""
        made = self.api("POST", "/api/v1/extensions",
                        {"number": number, "name": f"Test {number}"}, 201)
        check(made.get("applied") is True, f"extension {number} was saved but not applied")
        if not voicemail:  # it is on for new extensions
            changed = self.api("PATCH", f"/api/v1/extensions/{number}/voicemail", {"on": False})
            check(changed["applied"] is True, f"voicemail of {number} was not switched off")
        logins = self.devices[number] = {"desk": made["device"]}
        for mobile in mobiles:
            logins[mobile] = self.pair(number)
        for login in logins.values():
            check(login["realm"] == "rusterisk", f"the realm is {login['realm']}")
        if can_wake:
            for mobile in mobiles:
                self.allow_push(logins[mobile])

    def allow_push(self, login):
        """Send a push token, as the app does, so that the server can wake this phone.

        The server really tries. In the tests, the names of Apple and Google lead
        nowhere: see compose.test.yaml. Tests that depend on it call needs_wake.
        """
        api.call("PUT", "/api/v1/device/push", login["token"], {
            "provider": "apns", "token": secrets.token_hex(32),
            "environment": "production"}, 204)

    def needs_wake(self, number, mobile="mobile"):
        """Fail unless Asterisk waits for this mobile to register again.

        Without wake=yes it rings the mobile at once, on any registration.
        """
        username = self.devices[number][mobile]["username"]
        wait_until(lambda: says_wake(username), 5,
                   f"the server to write wake=yes for the {mobile} of {number} in directory.conf")

    def pair(self, number):
        code = self.api("POST", f"/api/v1/extensions/{number}/pairing", expect=201)["code"]
        paired = api.call("POST", "/api/v1/pair", None, {
            "code": code, "device_name": "Test phone", "platform": "ios"}, 201)
        check(paired.get("applied") is True, f"a phone of {number} was paired but not applied")
        address = paired["sip"]["ws_url"]
        check(address.startswith("wss://"), f"the app was given the address {address!r}")
        return paired["sip"] | {"token": paired["device_token"]}

    def delete(self, what):
        gone = self.api("DELETE", f"/api/v1/{what}")
        check(gone["applied"] is True, f"{what} was deleted, but the change was not applied")

    def create_all(self, numbers):
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(self.create, numbers))
