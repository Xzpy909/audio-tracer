"""Finds the codes of the coefficients: which bits mean which run of zeros and which level.

The codes are followed bit by bit from nothing. The start of a code is put in front of random bits,
and FFmpeg decodes this. If the first line in the spectrum is always at the same place and equally
loud, and the next bit is always its sign, the bits are a complete code. If not, they are the start
of at least two others."""

import random

import numpy as np

from ffmpeg import lines_of, number

RATE = 44100
GAIN = 30
LEVEL_BITS = 12  # For this gain
PLACE_BITS = 11
TRIES = 16
# Bits for each sample. This decides about the codes, and there is no noise with these.
CLASSES = [0.66, 0.9, 1.3]


class Setup:
    """A kind of stream, and what comes before the coefficients of its blocks."""

    def __init__(self, kind, is_difference):
        self.channels = 1 + is_difference
        bits = CLASSES[kind] / (1.6 if is_difference else 1)
        self.speed = int(bits * RATE * self.channels / 8)
        # Two channels as sum and difference, only the second one has anything. Then the gain and
        # the curve of loudness as a filter, with only zeros.
        self.start = ("101" if is_difference else "1") + number(GAIN - 1, 7) + "0" * 37

    def lines(self, packets):
        packets = [self.start + packet for packet in packets]
        lines = lines_of(packets, 2, self.channels, RATE, self.speed, 0)
        if self.channels == 1:
            return lines[:, 0]
        return (lines[:, 0] - lines[:, 1]) / 2


def first_lines(lines):
    """For each packet: the first line that is not 0, its value, and how exact this is. The place
    is -1 if there is no line, and -2 if the packet has an error."""
    peak = np.abs(lines).max(1)
    # The end of a block is in the same samples as the start of the next one that has no error.
    is_good = ~np.isnan(peak)
    good = np.pad(peak[is_good], 1)
    near = np.zeros_like(peak)
    near[is_good] = np.maximum(good[1:-1], np.maximum(good[2:], good[:-2]))
    is_line = np.abs(lines) > 3e-6 * near[:, None] + 1e-8
    place = np.where(is_line.any(1), is_line.argmax(1), -1)
    value = lines[np.arange(len(lines)), place]
    place[~is_good] = -2
    return place, value, 1e-6 * near


def random_bits(source, count):
    return number(source.getrandbits(count), count)


def explore(setup, source, log=print):
    """Gives the complete codes with their first line and its loudness, the code for the end, the
    one in front of plain numbers, and the starts that only gave errors."""
    codes, end, direct, dead = {}, [], [], []
    starts = [""]
    while starts:
        packets = []
        # The code for the end makes sure that there are not too many lines.
        fill = end[0] * 40 if end else ""
        for start in starts:
            for i in range(TRIES):
                packets.append(start + number(i, 4) + random_bits(source, 60) + fill)
            # Plain numbers: a level and then the place.
            for place in (0, 5, 700, 1300):
                packets.append(start + number(100, LEVEL_BITS) + number(place, PLACE_BITS) + "1"
                               + fill)
        each = TRIES + 4
        place, value, error = first_lines(setup.lines(packets))
        after = []
        for i, start in enumerate(starts):
            part = slice(i * each, i * each + TRIES)
            p, v, e = place[part], value[part], error[part]
            is_good = p != -2
            if list(place[part.stop:part.stop + 4]) == [0, 5, 700, 1300]:
                direct.append(start)
            elif not is_good.any():
                dead.append(start)
            elif (p[is_good] == -1).all():
                end.append(start)
            elif is_code(p, v, e):
                exact = np.argmin(np.where(is_good, e, np.inf))
                codes[start] = (int(p[exact]), float(abs(v[exact])))
            else:
                after += [start + "0", start + "1"]
        log(f"  {len(starts[0])} bits: {len(starts)} starts, {len(codes)} codes so far")
        starts = after
        if starts and len(starts[0]) > 26:
            raise ValueError(f"no end: {starts[:5]}")
    return codes, end, direct, dead


def is_code(place, value, error):
    is_good = place != -2
    first_bit = np.arange(TRIES) >= TRIES // 2
    # Both signs have to be there.
    if not is_good[first_bit].any() or not is_good[~first_bit].any():
        return False
    if len(set(place[is_good])) != 1:
        return False
    if len(set(np.sign(value[is_good]) * np.where(first_bit, 1, -1)[is_good])) != 1:
        return False
    loud = np.abs(value[is_good])
    middle = np.median(loud)
    return bool((np.abs(loud - middle) < 1e-4 * middle + error[is_good]).all())


def loudness_of_level(setup, direct, end):
    """How loud level 1 is in each line, from plain numbers."""
    level = 4000
    packets = [direct + number(level, LEVEL_BITS) + number(place, PLACE_BITS) + "1" + end
               for place in range(1864)]
    lines = setup.lines(packets)
    return np.abs(lines[np.arange(1864), np.arange(1864)]) / level


def find(kind, is_difference, log=print):
    """Gives a dictionary from the bits of each code to (zeros, level), "end" or "direct"."""
    setup = Setup(kind, is_difference)
    codes, end, direct, dead = explore(setup, random.Random(1), log)
    log(f"  end {end}, direct {direct}, only errors {dead}")
    one = loudness_of_level(setup, direct[0], end[0])
    result = {code: "end" for code in end} | {code: "direct" for code in direct}
    worst = 0
    for code, (zeros, loud) in codes.items():
        level = loud / one[zeros]
        worst = max(worst, abs(level - round(level)))
        result[code] = (zeros, round(level))
    log(f"  {len(result)} codes, levels are whole numbers up to {worst:.5f}")
    return result, dead


if __name__ == "__main__":
    for kind in range(3):
        for is_difference in (False, True):
            print("kind", kind, "difference", is_difference)
            find(kind, is_difference)
