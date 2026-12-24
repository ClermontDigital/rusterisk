"""Keeps a server busy, as strangers can: 256 connections that ask for something small again and
again, and two that have a wrong password checked again and again. Nobody pauses.

Use: busy.py <seconds>, in the folder of web.sock, as the user of the front, for a server with
RUSTERISK_URL=https://pbx.example. Says "busy" once everybody is at work, and at the end how much
the server has done.
"""

import asyncio
import json
import sys

CONNECTIONS = 256
CHECKS = 2


async def knock(address):
    reader, writer = await asyncio.open_unix_connection("web.sock")
    writer.write(f"1 {address} 50000 1.3\n".encode())
    return reader, writer


async def ask(reader, writer, request, body=""):
    """Returns the status and the body."""
    head = f"{request} HTTP/1.1\r\nHost: pbx.example\r\nOrigin: https://pbx.example\r\n"
    head += f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n"
    writer.write((head + body).encode())
    status, *headers = (await reader.readuntil(b"\r\n\r\n")).decode().lower().splitlines()
    lengths = [int(line.split(":")[1]) for line in headers if line.startswith("content-length:")]
    return int(status.split()[1]), await reader.readexactly(sum(lengths))


async def small(number, done):
    reader, writer = await knock(f"192.0.2.{number}")
    while True:
        status, _ = await ask(reader, writer, "GET /healthz")
        assert status == 200, status
        done["small"] += 1


async def password(number, done):
    """Each from another address and with another name, or the server would make it wait."""
    for attempt in range(number, 2**24, CHECKS):
        address = ".".join(str(part) for part in (10, *attempt.to_bytes(3, "big")))
        reader, writer = await knock(address)
        body = {"name": f"nobody-{attempt}", "password": "not the right one", "totp": "000000"}
        status, said = await ask(reader, writer, "POST /api/v1/session", json.dumps(body))
        assert status == 403 and b"sign_in_failed" in said, (status, said)
        writer.close()
        done["checks"] += 1


async def main(seconds):
    done = {"small": 0, "checks": 0}
    work = [asyncio.create_task(small(number, done)) for number in range(CONNECTIONS)]
    work += [asyncio.create_task(password(number, done)) for number in range(CHECKS)]
    while done["small"] < CONNECTIONS or done["checks"] < CHECKS:
        await asyncio.sleep(0.1)
    print("busy", flush=True)
    before = dict(done)
    # Whoever fails ends it.
    ended, _ = await asyncio.wait(work, timeout=seconds, return_when=asyncio.FIRST_COMPLETED)
    for task in ended:
        task.result()
    small_ones, checks = done["small"] - before["small"], done["checks"] - before["checks"]
    print(f"In {seconds} s: {small_ones} small answers and {checks} checks of a password")
    for task in work:
        task.cancel()


asyncio.run(main(int(sys.argv[1])))
