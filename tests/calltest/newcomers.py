"""Some of the newcomers that come to a front at the same moment, again and again.

    python3 -m calltest.newcomers <front> <how many come from here> <my number> <how many we are>

The test says when. Then each comes on a connection of its own and asks for the page. For each, this
writes down how many seconds that took, or what it got instead. See test b16.
"""

import asyncio
import json
import re
import sys
import time

from .crowd import BURST
from .office import NAME, as_a_browser
from .results import WORK
from .site import has_a_way_out

PATIENCE = 10  # seconds
REQUEST = f"GET / HTTP/1.1\r\nHost: {NAME}\r\n\r\n".encode()


async def come(front):
    started = time.monotonic()
    try:
        async with asyncio.timeout(PATIENCE):
            reader, writer = await asyncio.open_connection(front, 8443, ssl=as_a_browser(),
                                                           server_hostname=NAME)
            writer.write(REQUEST)
            head = (await reader.readuntil(b"\r\n\r\n")).decode().lower()
            await reader.readexactly(int(re.search(r"content-length: (\d+)", head)[1]))
            writer.close()
    except Exception as e:  # also when it takes too long. Whatever it is, the test says so
        return repr(e)
    status = head.split()[1]
    return time.monotonic() - started if status == "200" else status


async def main():
    assert not has_a_way_out(), "this network has a way to others"
    front, number, me, _ = sys.argv[1], *map(int, sys.argv[2:])
    done = None
    with open(f"{WORK}/newcomers-{me}", "w", buffering=1) as f:
        while True:
            await asyncio.sleep(0.01)
            try:
                with open(BURST) as burst:
                    turn, at = json.load(burst)
            except FileNotFoundError:
                continue
            if turn != done:
                done = turn
                await asyncio.sleep(at - time.time())
                got = await asyncio.gather(*[come(front) for _ in range(number)])
                f.write(json.dumps({"turn": turn, "got": got}) + "\n")


if __name__ == "__main__":
    asyncio.run(main())
