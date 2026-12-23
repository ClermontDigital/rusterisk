"""Make tones, and measure which tone a recording contains.

The recording is cut into 100 ms windows. A window counts as "heard the tone"
only when it is loud enough and most of its energy sits at that frequency.
Both test tones complete a whole number of cycles in a window, so they do not
leak into each other.
"""

import array
import math
import os
import sys
import wave
from dataclasses import dataclass

# Neither tone is part of a dial, ringback, busy or information tone, and
# neither is a multiple of the other. 440 Hz, for example, is half of the US
# ringback tone, so a phone that only heard ringing could pass for a good call.
TONE_A = 700
TONE_B = 1200

WINDOW_SECONDS = 0.1
MIN_LEVEL = 0.02  # RMS, as a share of full scale. The phones send at about 0.35.
MIN_PURITY = 0.7  # Share of the window's energy found at the tone.


@dataclass
class Heard:
    """How many seconds of a recording held each tone."""

    recorded: float
    seconds: dict
    loud: float


def _purity(samples, energy, freq, rate):
    step = 2 * math.pi * freq / rate
    re = im = 0.0
    for i, s in enumerate(samples):
        re += s * math.cos(step * i)
        im += s * math.sin(step * i)
    return 2 * (re * re + im * im) / (len(samples) * energy)


def measure(path, last=None, until=0, freqs=(TONE_A, TONE_B)):
    """Measure a 16 bit mono WAV file. A missing or empty file is silence.

    last measures only that many seconds, ending the given time before the end.
    """
    seconds = {f: 0.0 for f in freqs}
    if not os.path.exists(path) or os.path.getsize(path) <= 44:
        return Heard(0.0, seconds, 0.0)

    with wave.open(path, "rb") as wav:
        if wav.getsampwidth() != 2 or wav.getnchannels() != 1:
            raise ValueError(f"{path}: expected 16 bit mono")
        rate = wav.getframerate()
        samples = array.array("h", wav.readframes(wav.getnframes()))
    if sys.byteorder == "big":
        samples.byteswap()
    recorded = len(samples) / rate
    if last is not None:
        end = max(len(samples) - int(until * rate), 0)
        samples = samples[max(end - round(last * rate), 0):end]

    size = int(rate * WINDOW_SECONDS)
    loud = 0.0
    for start in range(0, len(samples) - size + 1, size):
        window = samples[start:start + size]
        energy = sum(s * s for s in window)
        if math.sqrt(energy / size) / 32768 < MIN_LEVEL:
            continue
        loud += WINDOW_SECONDS
        for f in freqs:
            if _purity(window, energy, f, rate) >= MIN_PURITY:
                seconds[f] += WINDOW_SECONDS
    return Heard(recorded, seconds, loud)


def write_tone(path, freq, tone_seconds, total_seconds, rate=8000):
    """Write a WAV file: a tone, then silence. A freq of None is all silence."""
    count = int(rate * total_seconds)
    tone = int(rate * tone_seconds) if freq else 0
    step = 2 * math.pi * (freq or 0) / rate
    samples = array.array("h", (int(16000 * math.sin(step * i)) for i in range(tone)))
    samples.extend([0] * (count - tone))
    if sys.byteorder == "big":
        samples.byteswap()
    with wave.open(path, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(rate)
        wav.writeframes(samples.tobytes())
