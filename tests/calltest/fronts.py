"""What only the containers of the fronts can show."""

import socket
import ssl
import time

from .certificates import AUTHORITY
from .host import host
from .results import check

PHONES_NAME = "phones.pbx.example"  # as run.sh has it
ENGINE_AWAY = 5  # seconds that a front waits for whoever is behind it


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
