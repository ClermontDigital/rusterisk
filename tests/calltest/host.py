"""Asks run.sh for what the phones cannot do themselves, such as to kill the engine. It reads what
the phones print, does what stands after "host:", and answers on standard input.
"""

import sys
import threading

from .results import Failed, say

_one_at_a_time = threading.Lock()


def host(*order):
    """Returns the answer once it is done. See carry_out in run.sh."""
    order = " ".join(order)
    with _one_at_a_time:
        say(f"host: {order}")
        done, _, answer = sys.stdin.readline().rstrip("\n").partition(" ")
    if done != "done":
        raise Failed(f"the host could not do {order!r}: {done} {answer}")
    return answer


def kill(who):
    """As a power cut or a fault does it: without a word, and nothing is finished."""
    host("kill", who)


def stop(who):
    """As Docker does it for an update: it may finish what it is doing."""
    host("stop", who)


def start(who):
    host("start", who)
