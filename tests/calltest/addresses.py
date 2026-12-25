"""Gives more addresses to the container whose network this is in, so that it can be many clients.

    python3 -m calltest.addresses <first address> <how many>

Nothing else of the tests may change a network. So this runs in a container of its own, which ends at
once. See start_many in run.sh.
"""

import fcntl
import ipaddress
import socket
import struct
import sys

SET_ADDRESS = 0x8916  # SIOCSIFADDR, see netdevice(7)


def addresses(first, count):
    return [str(ipaddress.ip_address(first) + n) for n in range(int(count))]


def main():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as any_one:
        for n, address in enumerate(addresses(*sys.argv[1:])):
            # A name for each, and an address without a port. The kernel takes 24 bits as its network.
            request = struct.pack("=16sHxx4s16x", f"eth0:{n}".encode(), socket.AF_INET,
                                  socket.inet_aton(address))
            fcntl.ioctl(any_one, SET_ADDRESS, request)


if __name__ == "__main__":
    main()
