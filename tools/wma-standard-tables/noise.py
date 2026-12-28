"""Finds the codes for the loudness of the bands that are only noise."""

import random

import numpy as np

from ffmpeg import FLAG_SCALES, lines_of, number
from scales import START, Tail

RATE = 44100
SPEED = int(0.5 * RATE / 8)  # Low enough for noise
LINES = 1864
TRIES = 48


def find_gains(codes, same, bands, log=print):
    """Gives a dictionary from the bits of each code to the step. `codes` are the coefficients of
    this kind of stream, and `same` is the code for bands that are as loud as the one before."""
    tail = Tail(codes, LINES, random.Random(3), loud=True)

    def lines(packets):
        packets = [START + packet + same * bands + tail.bits for packet in packets]
        return lines_of(packets, 2, 1, RATE, SPEED, FLAG_SCALES,
                        block=4800)[:, 0, :LINES]

    def fits(line, levels):
        loud = -line / levels
        middle = np.median(loud)
        return bool(middle > 0 and (np.abs(loud - middle) < 0.01 * middle).all())

    # How many bands can be noise: each has a bit, and here all are 0.
    counts = [count for count, line in enumerate(lines(["0" * count for count in range(30)]))
              if fits(line, tail.levels)]
    log(f"  bands that can be noise: {counts}")
    count, = counts

    # Where the last two of them are: the coefficients leave them out.
    def place(line):
        start = next(i for i in range(8, LINES) if not fits(line[:i], tail.levels[:i]))
        for size in range(1, LINES - start + 1):
            for first in range(max(start - 12, 0), start + 1):
                if (fits(line[:first], tail.levels[:first])
                        and fits(line[first + size:], tail.levels[first:LINES - size])):
                    return first, first + size
        raise ValueError("the bands of noise do not fit")

    first, last = count - 4, count - 3
    flags = "".join("01"[band in (first, last)] for band in range(count))
    one = "".join("01"[band == first] for band in range(count))
    begin, middle = place(lines([one + number(40, 7)])[0])
    one = "".join("01"[band == last] for band in range(count))
    also, end = place(lines([one + number(40, 7)])[0])
    log(f"  two of these bands: lines {begin} to {middle} and {also} to {end}")

    size = end - begin
    levels = np.concatenate([tail.levels[:begin], np.zeros(size), tail.levels[begin:LINES - size]])
    known = levels != 0
    found, starts = [], [""]
    while starts:
        after = []
        for start, line in zip(starts, lines([flags + number(60, 7) + start for start in starts])):
            if fits(line[known], levels[known]):
                found.append(start)
            elif len(start) < 16:
                after += [start + "0", start + "1"]
        starts = after

    # The noise is random, so its loudness is measured in many packets.
    result, worst = {}, 0
    for start in found:
        part = lines([flags + number(60, 7) + start] * TRIES)
        loud = [np.sqrt((part[:, a:b].astype("f8") ** 2).mean())
                for a, b in ((begin, middle), (also, end))]
        step = 20 * np.log10(loud[1] / loud[0])
        worst = max(worst, abs(step - round(step)))
        result[start] = round(step)
    steps = sorted(result.values())
    log(f"  {len(result)} codes, steps {steps[0]} to {steps[-1]}, whole numbers up to {worst:.3f}, "
        f"complete {sum(2.0 ** -len(code) for code in result)}")
    return result
