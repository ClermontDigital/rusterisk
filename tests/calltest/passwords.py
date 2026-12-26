"""Two strangers who have a wrong password checked again and again. Nobody pauses. See test b16.

    python3 -m calltest.passwords

They go around the front, to the socket of the server and as the user of the front, because there
each can say that it comes from another address. From the few that the tests have, the server would
soon make them wait. Says how many passwords were checked, and ends when something else happens.
"""

import asyncio
import itertools
import json

from .office import NAME

SOCKET = "/run/web/web.sock"
AT_ONCE = 2
# Nobody has them (RFC 5737).
ADDRESSES = [f"{network}.{n}" for network in ("192.0.2", "198.51.100", "203.0.113")
             for n in range(1, 255)]


def wrong(name, *headers):
    """The request of somebody who has a wrong password."""
    body = json.dumps({"name": name, "password": "not the right one", "totp": "000000"})
    return "\r\n".join(["POST /api/v1/session HTTP/1.1", f"Host: {NAME}",
                        f"Origin: https://{NAME}", "Content-Type: application/json",
                        f"Content-Length: {len(body)}", *headers, "", body]).encode()


async def check(number, address):
    """Each with a name of its own, for the same reason."""
    reader, writer = await asyncio.open_unix_connection(SOCKET)
    writer.write(f"1 {address} 50000 1.3\n".encode() +
                 wrong(f"nobody-{number}", "Connection: close"))
    answer = await reader.read()
    writer.close()
    assert b" 403 " in answer[:20] and b"sign_in_failed" in answer, answer


async def main():
    each = zip(itertools.count(1), itertools.cycle(ADDRESSES))

    async def again_and_again():
        for number, address in each:
            await check(number, address)
            print("checked", number)

    async with asyncio.TaskGroup() as both:
        for _ in range(AT_ONCE):
            both.create_task(again_and_again())


if __name__ == "__main__":
    asyncio.run(main())
