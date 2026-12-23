"""The phone system under test: its extensions, and phones that use them."""

import json
import socket
from concurrent.futures import ThreadPoolExecutor

from . import api
from .results import WORK, check, wait_until
from .sip import SipPhone, answer
from .softphone import MobilePhone, Softphone

STATE = f"{WORK}/state.json"


def asterisk():
    """Asterisk's address on the phones network."""
    return socket.gethostbyname("asterisk")


def sip_answers():
    try:
        with SipPhone(asterisk()) as phone:
            return bool(phone.options(timeout=1))
    except OSError:
        return False


class Site:
    def __init__(self):
        self.devices = {}  # number to {"desk": login, "mobile": login}

    # -- management --------------------------------------------------------

    def api(self, method, path, body=None, expect=200, timeout=5):
        with open(f"{WORK}/admin-token") as f:
            return api.call(method, path, f.read().strip(), body, expect, timeout)

    def wait_until_ready(self):
        wait_until(api.is_up, 60, "the server's health check")
        wait_until(sip_answers, 60, "Asterisk to answer SIP")
        wait_until(lambda: self.api("GET", "/api/v1/status")["asterisk"] == "connected",
                   30, "the server to connect to Asterisk")

    def create(self, number, mobile=False):
        made = self.api("POST", "/api/v1/extensions",
                        {"number": number, "name": f"Test {number}"}, 201)
        check(made.get("applied") is True, f"extension {number} was saved but not applied")
        logins = self.devices[number] = {"desk": made["device"]}
        if mobile:
            code = self.api("POST", f"/api/v1/extensions/{number}/pairing", expect=201)["code"]
            logins["mobile"] = api.call("POST", "/api/v1/pair", None, {
                "code": code, "device_name": "Test phone", "platform": "ios"}, 201)["sip"]
            address = logins["mobile"]["ws_url"]
            check(address.startswith("wss://"), f"the app was given the address {address!r}")
        for login in logins.values():
            check(login["realm"] == "rusterisk", f"the realm is {login['realm']}")

    def delete(self, what):
        gone = self.api("DELETE", f"/api/v1/{what}")
        check(gone["applied"] is True, f"{what} was deleted, but the change was not applied")

    def create_all(self, numbers):
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(self.create, numbers))

    def save(self):
        with open(STATE, "w") as f:
            json.dump(self.devices, f)

    @classmethod
    def load(cls):
        site = cls()
        with open(STATE) as f:
            site.devices = json.load(f)
        return site

    # -- phones ------------------------------------------------------------

    def username(self, number):
        return self.devices[number]["desk"]["username"]

    def phone(self, number, source, mobile=False, tag="", **options):
        """A softphone, for calls with audio. Use it in a with statement."""
        login = self.devices[number]["mobile" if mobile else "desk"]
        kind = MobilePhone if mobile else Softphone
        name = f"{number}{'-mobile' if mobile else ''}{tag}"
        return kind(name, WORK, asterisk(), source, login["username"], login["password"],
                    **options)

    def sip(self, number, register=False, on_call=answer):
        """A small SIP phone without audio. Only a registered one can be called."""
        login = self.devices[number]["desk"]
        phone = SipPhone(asterisk(), login["username"], login["password"], on_call)
        if register:
            result = phone.register()
            check(result.answered, f"{number} could not register: {result}")
        return phone
