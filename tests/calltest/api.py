"""The few management API calls the tests need."""

import json
import urllib.error
import urllib.request

BASE = "http://server:8080"


class ApiError(Exception):
    """The API answered with something the test did not expect."""


def call(method, path, token=None, body=None, expect=200, timeout=5):
    """expect is the status that the test needs, or several in a tuple."""
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(BASE + path, data, headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            status, text = response.status, response.read()
    except urllib.error.HTTPError as e:
        status, text = e.code, e.read()
    if status not in (expect if isinstance(expect, tuple) else (expect,)):
        raise ApiError(f"{method} {path}: expected {expect}, got {status} {text[:200]!r}")
    return json.loads(text) if text else None


def is_up():
    try:
        return call("GET", "/healthz", timeout=2) == {"status": "ok"}
    except (OSError, ApiError, ValueError):
        return False
