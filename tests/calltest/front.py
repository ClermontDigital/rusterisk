"""Stands in for the front, which does not exist yet. Takes connections at port 8080, and passes
each of them on to web.sock of the server, after the line that says whose it is.

    python3 -m calltest.front

It runs as the user of the front, because the server lets in nobody else. The tests cannot do that,
since the token and the database belong to the user of the server.
"""

import asyncio

WEB_SOCKET = "/run/web/web.sock"
PORT = 8080


def first_line(address, port):
    """See "The proxy" in ARCHITECTURE.md. There is no TLS here, and the line has to name one."""
    return f"1 {address} {port} 1.3\n".encode()


async def copy(reader, writer):
    while data := await reader.read(65536):
        writer.write(data)
        await writer.drain()


async def pass_on(from_client, to_client):
    writers = [to_client]
    try:
        from_server, to_server = await asyncio.open_unix_connection(WEB_SOCKET)
        writers.append(to_server)
        to_server.write(first_line(*to_client.get_extra_info("peername")))
        both = [asyncio.create_task(copy(from_client, to_server)),
                asyncio.create_task(copy(from_server, to_client))]
        # Once one side has nothing more to say, it is over for both.
        await asyncio.wait(both, return_when=asyncio.FIRST_COMPLETED)
        for each in both:
            each.cancel()
        await asyncio.gather(*both, return_exceptions=True)
    except OSError:
        pass  # the server is away, so the client is let go
    finally:
        for writer in writers:
            writer.close()


async def main():
    # With IPv4 alone, because the line can say nothing else.
    async with await asyncio.start_server(pass_on, "0.0.0.0", PORT) as server:
        await server.serve_forever()


if __name__ == "__main__":
    asyncio.run(main())
