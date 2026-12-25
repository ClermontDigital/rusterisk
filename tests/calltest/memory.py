"""Watches how much memory the kernel counts against each of some containers, several times a second.

    python3 -m calltest.memory front=<the container's ID> server=<the container's ID>

It needs the groups of the whole machine, which "docker run --cgroupns host" gives it to read.
"""

import glob
import itertools
import json
import sys
import time

from .results import WORK

SEEN = f"{WORK}/memory"


def folder_of(container):
    """Docker names it in one of two ways. Others may have the ID in their names as well."""
    names = {container, f"docker-{container}.scope"}
    found = [folder for folder in glob.glob("/sys/fs/cgroup/**/", recursive=True)
             if folder.rstrip("/").rpartition("/")[2] in names]
    if len(found) != 1:
        sys.exit(f"{len(found)} groups are those of {container}: {found}")
    return found[0]


def words(text):
    return {name: int(number) for name, number in map(str.split, text.splitlines())}


def look(folder):
    def read(name):
        with open(f"{folder}memory.{name}") as f:
            return f.read()
    return {"now": int(read("current")), "peak": int(read("peak")), "swap": read("swap.max").strip(),
            "killed": words(read("events"))["oom_kill"], "parts": words(read("stat"))}


def main():
    folders = {name: folder_of(container)
               for name, _, container in (each.partition("=") for each in sys.argv[1:])}
    with open(SEEN, "w", buffering=1) as f:
        for n in itertools.count():
            seen = {name: look(folder) for name, folder in folders.items()}
            f.write(json.dumps({"at": time.time()} | seen) + "\n")
            if n == 0:
                print("watches")
            time.sleep(0.2)


if __name__ == "__main__":
    main()
