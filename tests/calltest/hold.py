"""Holds a thread of another program for as long as this one runs, as if a disk did not answer.

    python3 -m calltest.hold <how its name begins>

Runs among the processes of a container, whose program is the first of them. See hold in run.sh.
"""

import ctypes
import os
import signal
import sys

SEIZE, INTERRUPT = 0x4206, 0x4207
THREADS_TOO = 0x40000000


def ptrace(what, thread):
    libc = ctypes.CDLL(None, use_errno=True)
    libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
    libc.ptrace.restype = ctypes.c_long
    if libc.ptrace(what, thread, None, None) == -1:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))


def threads(begins):
    for thread in os.listdir("/proc/1/task"):
        with open(f"/proc/1/task/{thread}/comm") as f:
            if f.read().startswith(begins):
                yield int(thread)


def main():
    found = list(threads(sys.argv[1]))
    if not found:
        sys.exit(f"there is no thread {sys.argv[1]}")
    for thread in found:
        ptrace(SEIZE, thread)
        ptrace(INTERRUPT, thread)
        os.waitpid(thread, THREADS_TOO)
    print("held", flush=True)
    signal.pause()  # the threads go on when this ends


if __name__ == "__main__":
    main()
