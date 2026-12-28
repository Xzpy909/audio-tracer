"""Finds the codes for the loudness of the bands."""

import random

import numpy as np

from ffmpeg import FLAG_SCALES, lines_of, number

GAIN = 30


class Tail:
    """Coefficients for all lines with known levels, so that it is certain that the bits in front
    of them were read as they should be."""

    def __init__(self, codes, count, source, loud=False):
        by_value = {value: code for code, value in codes.items()}
        self.levels = np.array([source.choice([-1, 1]) for _ in range(count)])
        if loud:
            self.levels *= np.array([source.choice([30, 31]) for _ in range(count)])
        # The bit 1 is for a value above 0. FFmpeg gives the sound with the other sign.
        self.bits = "".join(by_value[0, abs(int(level))] + "01"[int(level > 0)]
                            for level in self.levels)

    def loudness(self, lines, start=0):
        """How loud level 1 is in each line, or None if the levels do not fit."""
        lines = lines[start:start + len(self.levels)] / -self.levels
        if np.isnan(lines).any() or np.median(lines) <= 0:
            return None
        return lines


def split(loud, exact=1e-3):
    """Where the loudness changes, and the loudness of each part."""
    noise = 1e-6 * np.abs(loud).max()
    steps = np.abs(np.diff(loud)) > exact * np.abs(loud[1:]) + noise
    edges = [0, *(np.nonzero(steps)[0] + 1).tolist(), len(loud)]
    return edges, [float(np.median(loud[a:b])) for a, b in zip(edges, edges[1:])]


RATE, SPEED = 44100, int(1.3 * 44100 / 8)
START = "1" + number(GAIN - 1, 7)


def find_scales(codes, log=print):
    """Gives a dictionary from the bits of each code to the step."""
    tail = Tail(codes, 1864, random.Random(2))

    def try_all(packets):
        lines = lines_of([START + packet + tail.bits for packet in packets], 2, 1, RATE, SPEED,
                         FLAG_SCALES)[:, 0]
        return [tail.loudness(line) for line in lines]

    # First the code for no change, repeated for all bands. How many there are is not known yet.
    tries = [(number(i, size), bands) for size in range(1, 7) for i in range(1 << size)
             for bands in range(10, 33)]
    found = []
    for (code, bands), loud in zip(tries, try_all([code * bands for code, bands in tries])):
        if loud is not None and loud.max() < 1.0001 * loud.min():
            found.append((code, bands))
    log(f"  no change: {found} (code, bands)")
    (same, bands), = found

    # Then each code for a band that is not the first one. The bands after it stay as loud as it.
    def explore(before, starts):
        result, dead = {}, []
        after_count = bands - 1 - len(before)
        while starts:
            after = []
            for start, loud in zip(starts, try_all(["".join(before) + start + same * after_count
                                                    for start in starts])):
                parts = split(loud)[1] if loud is not None else []
                if start == same:
                    result[start] = 0
                elif len(parts) == len(before) + 1 and min(parts) > 0:
                    step = 16 * np.log10(parts[-1] / parts[-2])
                    if abs(step - round(step)) > 0.01:
                        raise ValueError(f"{start}: {step}")
                    result[start] = round(step)
                elif len(start) < 22:
                    after += [start + "0", start + "1"]
                else:
                    dead.append(start)
            starts = after
        # Two halves without a result are one start without a result.
        for size in range(22, 0, -1):
            for start in [start for start in dead if len(start) == size and start[-1] == "0"]:
                if start[:-1] + "1" in dead:
                    dead = [other for other in dead if other[:-1] != start[:-1]] + [start[:-1]]
        return result, dead

    result, dead = explore([same], [""])
    if dead:
        # FFmpeg refuses to go above some loudness, so this starts lower.
        log(f"  not found at first: {dead}")
        lower = min(result, key=lambda code: abs(result[code] + 20))
        more, dead = explore([same, lower], dead)
        log(f"  found from a lower start: {more}")
        result |= more
    steps = sorted(result.values())
    log(f"  {len(result)} codes, steps {steps[0]} to {steps[-1]}, "
        f"complete {sum(2.0 ** -len(code) for code in result)}, not found {dead}")
    return result
