"""Holds a thread of another program for as long as this one runs, as a disk does that does not
answer. The thread goes on until it asks the system for something, such as to open a file.

    python3 -m calltest.hold <how its name begins> [<file>]

With a file, it goes on until there is another one with this name, and is held right after that.
The disk has to be at the same place here as in the other program. Says "caught" each time that a
thread is held from then on.

Runs among the processes of a container, whose program is the first of them. See hold in run.sh.
"""

import ctypes
import os
import platform
import sys

SYSCALL, SEIZE, INTERRUPT, SYSCALL_INFO = 24, 0x4206, 0x4207, 0x420e
THREADS_TOO = 0x40000000
# These do not count. While a thread asks for memory, it can have something that others wait for.
HARMLESS = {  # futex, restart_syscall, mmap, mprotect, munmap, brk, mremap, madvise
    "x86_64": (202, 219, 9, 10, 11, 12, 25, 28),
    "aarch64": (98, 128, 222, 226, 215, 214, 216, 233),
}[platform.machine()]
IS_ENTRY = 1
MARK_CALLS = 1  # or the system does not say at which call a thread has stopped


def ptrace(what, thread, address=None, data=None):
    libc = ctypes.CDLL(None, use_errno=True)
    libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
    libc.ptrace.restype = ctypes.c_long
    if libc.ptrace(what, thread, address, data) == -1:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))


def threads(begins):
    for thread in os.listdir("/proc/1/task"):
        with open(f"/proc/1/task/{thread}/comm") as f:
            if f.read().startswith(begins):
                yield int(thread)


def which(file):
    """Another number once another file has this name. None: there is none."""
    try:
        return os.stat(file).st_ino
    except FileNotFoundError:
        return None


def asks(thread):
    """Whether it has stopped because it asks the system for something that counts."""
    info = ctypes.create_string_buffer(88)
    ptrace(SYSCALL_INFO, thread, len(info), ctypes.addressof(info))
    number = int.from_bytes(info.raw[24:32], sys.byteorder)
    return info.raw[0] == IS_ENTRY and number not in HARMLESS


def main():
    found = list(threads(sys.argv[1]))
    if not found:
        sys.exit(f"there is no thread {sys.argv[1]}")
    file = sys.argv[2] if len(sys.argv) > 2 else None
    before = file and which(file)
    for thread in found:
        ptrace(SEIZE, thread, None, MARK_CALLS)
        ptrace(INTERRUPT, thread)
    print("held", flush=True)
    while True:  # those that have asked stay where they are, and all go on when this ends
        thread, status = os.waitpid(-1, THREADS_TOO)
        if not os.WIFSTOPPED(status):
            continue
        if asks(thread) and (not file or which(file) != before):
            print("caught", flush=True)
        else:
            ptrace(SYSCALL, thread)


if __name__ == "__main__":
    main()
