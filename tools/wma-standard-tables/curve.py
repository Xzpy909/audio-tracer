"""Finds the numbers of the filter that gives the loudness of all lines in streams without bands.

The filter is one of linear prediction with ten coefficients, stored as line spectral pairs: ten
angles where its two halves are 0, five for each half. Each angle is one of 8 or 16 values. The loudness of a line is
`1 / |A(angle of the line)|`, to the power of 1/2, and compared to the loudest line. So the loudness
gives |A|, and that gives the angles."""

import random

import numpy as np
from numpy.polynomial import chebyshev

from ffmpeg import lines_of, number
from scales import RATE, SPEED, START, Tail

SIZES = [3, 4, 4, 4, 4, 4, 4, 4, 3, 3]
FRAME, LINES = 2048, 1864
ANGLES = np.pi * np.arange(LINES) / FRAME


def measure(codes, choices):
    """|A| squared for each choice of ten numbers, times a factor that is not known."""
    tail = Tail(codes, LINES, random.Random(7), loud=True)
    packets = [START + "".join(map(number, choice, SIZES)) + tail.bits for choice in choices]
    lines = lines_of(packets, 2, 1, RATE, SPEED, 0, FRAME, 4800)[:, 0].astype("f8")
    out = []
    for line in lines:
        loud = tail.loudness(line)
        if loud is None or loud.min() <= 0:
            raise ValueError("the lines do not fit")
        out.append(loud ** -4.0)
    return np.array(out)


def model(lines):
    """|A| squared from the ten numbers `-2 · cos(angle)`."""
    place = 2 * np.cos(ANGLES)
    even, odd = 2 + place, 2 - place
    for i in range(0, 10, 2):
        even = even * (place + lines[i]) ** 2
        odd = odd * (place + lines[i + 1]) ** 2
    return (even + odd) / 4


def cosines(power):
    """|A| squared as a polynomial (a sum of cosines) of the cosine of the angle."""
    basis = np.cos(np.outer(ANGLES, np.arange(11)))
    weight = 1 / power
    return np.linalg.lstsq(basis * weight[:, None], power * weight, rcond=None)[0]


def common(one, other):
    """What is the same in two filters if only one of the ten numbers changed. Then the difference
    has only the half of the filter with this number, so that the four other numbers of this half
    are double roots, and there is a single root at one of the two ends."""
    best = None
    for end in (1, -1):
        # The two filters have factors that are not known, but at this end they have to be equal.
        factor = chebyshev.chebval(end, one) / chebyshev.chebval(end, other)
        roots = -2 * chebyshev.chebroots(one - factor * other)
        roots = roots[np.argsort(np.abs(roots + 2 * end))[1:]]
        roots = roots[np.argsort(roots.real)]
        for single in range(0, 9, 2):
            twice = np.delete(roots, single).reshape(4, 2)
            gap = np.abs(twice[:, 0] - twice[:, 1]).max()
            if best is None or gap < best[0]:
                best = gap, end, twice.real.mean(1)
    return best


def find_lines(codes, log=print, count=900):
    """Gives the values of each of the ten numbers, and how exact they are."""
    # First one filter, and ten others where one of the numbers is changed.
    base = [4, 8, 8, 8, 8, 8, 8, 8, 4, 4]
    changed = [[0 if i == j else place for j, place in enumerate(base)] for i in range(10)]
    powers = measure(codes, [base, *changed])
    first, *others = map(cosines, powers)
    same = [common(first, other) for other in others]
    log(f"  the halves with each number: {['+' if end < 0 else '-' for _, end, _ in same]}, "
        f"double roots are equal up to {max(gap for gap, _, _ in same):.4f}")
    start = np.zeros(10)
    for i in range(10):
        # The number that is among the double roots only if another number is changed
        partner = same[(i + 2) % 10][2]
        start[i] = max(partner, key=lambda value: np.abs(value - same[i][2]).min())
    values = np.zeros((10, 16))
    values[np.arange(10), base] = start
    values, _ = refine(values, np.array([base]), powers[:1])
    start = values[np.arange(10), base]
    log(f"  the first filter: {np.round(start, 3).tolist()}")

    # Then all values of each number, with the other nine as in the first filter.
    places = [(i, place) for i, size in enumerate(SIZES) for place in range(1 << size)]
    choices = [[place if i == j else other for j, other in enumerate(base)] for i, place in places]
    for (i, place), power in zip(places, measure(codes, choices)):
        def off(value):
            return np.log(power / model(np.where(np.arange(10) == i, value, start))).std()
        step = 0.01
        value = min(np.arange(-1.9999, 2, step), key=off)
        while step > 1e-5:
            step /= 4
            value = min(value + step * np.arange(-4, 5), key=off)
        values[i, place] = value

    # Then all together, from random filters. FFmpeg calculates the power -1/4 with a small error
    # that depends only on the digits of the number, so this error can be measured and left out.
    source = random.Random(8)
    choices = np.array([[source.randrange(1 << size) for size in SIZES] for _ in range(count)])
    power = measure(codes, choices)
    halves = np.array_split(np.arange(count), 2)
    results = []
    for part in [np.arange(count), *halves]:
        now, spread = refine(values.copy(), choices[part], power[part])
        results.append(now)
    difference = np.abs(results[1] - results[2]).max()
    log(f"  the rest that does not fit: {spread:.1e} of the loudness")
    log(f"  the two halves of the measurements differ by up to {difference:.1e}")
    return [results[0][i, :1 << size].tolist() for i, size in enumerate(SIZES)]


def refine(values, choices, power):
    """Changes the values so that they fit best to all measured filters."""
    index = np.cumsum([0] + [1 << size for size in SIZES])[:-1] + choices
    unknown = int(sum(1 << size for size in SIZES))
    bins = 1 << 13
    place = 2 * np.cos(ANGLES)
    error = np.zeros(bins)
    is_many = len(choices) > 100
    for _ in range(8):
        square, right = np.zeros((unknown, unknown)), np.zeros(unknown)
        digits, rests = [], []
        for choice, where, measured in zip(choices, index, power):
            lines = values[np.arange(10), choice]
            whole = model(lines)
            digit = (np.log2(whole) % 1 * bins).astype(int)
            rest = np.log(measured / whole) - error[digit]
            # How the model changes with each number
            even, odd = 2 + place, 2 - place
            for i in range(0, 10, 2):
                even = even * (place + lines[i]) ** 2
                odd = odd * (place + lines[i + 1]) ** 2
            slopes = np.stack([(odd if i % 2 else even) / 2 / (place + lines[i]) / whole
                               for i in range(10)])
            slopes -= slopes.mean(1, keepdims=True)
            rest -= rest.mean()
            np.add.at(square, (where[:, None], where[None, :]), slopes @ slopes.T)
            np.add.at(right, where, slopes @ rest)
            digits.append(digit)
            rests.append(rest)
        step = np.linalg.lstsq(square, right, rcond=None)[0]
        start = 0
        for i, size in enumerate(SIZES):
            values[i, :1 << size] += step[start:start + (1 << size)]
            start += 1 << size
        digits, rests = np.concatenate(digits), np.concatenate(rests)
        if is_many and np.abs(step).max() < 1e-4:
            seen = np.maximum(np.bincount(digits, minlength=bins), 1)
            error += np.bincount(digits, rests, bins) / seen
            error -= error.mean()
    return values, float(rests.std())
