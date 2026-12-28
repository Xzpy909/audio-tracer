"""Works out all tables of WMA Standard from what the program `ffmpeg` makes of test streams, and
writes them to a Rust file.

Usage: python3 make_tables.py OUTPUT.rs

This needs numpy and `ffmpeg` with its decoder `wmav2`. It takes about a minute."""

import os

os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")

import subprocess
import sys
from multiprocessing import Pool

import numpy as np

from bands import Bands, find_critical_bands, find_edges, seen_from_larger_block
from coefficients import find
from curve import SIZES, find_lines
from noise import find_gains
from scales import find_scales


def quiet_find(kind, is_difference):
    lines = []
    codes, dead = find(kind, is_difference, lines.append)
    if dead or sum(2.0 ** -len(code) for code in codes) != 1:
        raise ValueError("there are bits without a meaning")
    return codes, lines[-2:]


def packed(codes, value):
    """The codes from the lowest one on, as `length + 32 · value`. This is enough to know their
    bits, as each code is the next one that is possible."""
    return [len(code) + 32 * value(codes[code]) for code in sorted(codes)]


def coefficients(codes):
    """The codes, and how many runs of zeros each level has."""
    pairs = sorted((level, zeros) for level, zeros in
                   ((value[1], value[0]) for value in codes.values() if isinstance(value, tuple)))
    runs = [0] * pairs[-1][0]
    for level, zeros in pairs:
        # Each level has all runs up to its longest one, so their number is enough.
        if runs[level - 1] != zeros:
            raise ValueError("a run is missing")
        runs[level - 1] += 1
    places = {"direct": 0, "end": 1}
    places |= {(zeros, level): i + 2 for i, (level, zeros) in enumerate(pairs)}
    return packed(codes, places.get), runs


def text(numbers):
    return "[" + ", ".join(map(str, numbers)) + "]"


def main(output):
    out = []
    with Pool(4) as pool:
        jobs = [(kind, difference) for kind in range(3) for difference in (False, True)]
        books = dict(zip(jobs, pool.starmap(quiet_find, jobs)))
        for job in jobs:
            print("coefficients, kind {}, difference {}:".format(*job), *books[job][1], sep="\n")
        books = {job: codes for job, (codes, _) in books.items()}

        print("loudness of the bands:")
        scales = find_scales(books[2, False])
        same = next(code for code, step in scales.items() if step == 0)
        print("loudness of the noise:")
        gains = find_gains(books[0, False], same, 25)
        print("bands:")
        finder = Bands(books[2, False], scales)
        borders = find_critical_bands(finder, pool)
        if any(len(border) != 1 for border in borders):
            raise ValueError("a border is not certain")
        borders = [border[0] for border in borders]
        edges = find_edges(finder, pool)
        band = seen_from_larger_block(finder, 32000, 11)
        print(f"  32000 Hz, size 128: line 116 is in band {band[-1]}")
        print("filter:")
        lines = find_lines(books[2, False])

    for (rate, size), places in edges.items():
        # The coefficients end at 91 % of the block. An edge after them has no effect, also in the
        # case above. So this takes the first multiple of 4 that is far enough.
        end = (1864 * size // 2048) // 4 * 4 + 4
        for i, place in enumerate(places):
            if place is None:
                print(f"no effect, so it cannot be found: edge {i} at {rate} Hz, size {size}. "
                      f"{end} is used")
                places[i] = end

    out.append("""//! The tables of WMA Standard. They were worked out from what FFmpeg makes of test streams, by the
//! program in `tools/wma-standard-tables`, which also wrote this file. The codes are in the order
//! that [`Codes`](crate::codes::Codes) needs, as `length + 32 · value`.

use super::super::steps::Coefficients;

/// For each kind of stream, the table for most channels and the one for differences.
pub(crate) const COEFFICIENTS: [[Coefficients; 2]; 3] = [""")
    for kind in range(3):
        out.append("[")
        for difference in (False, True):
            codes, runs = coefficients(books[kind, difference])
            out.append(f"Coefficients {{ codes: &{text(codes)}, runs: &{text(runs)} }},")
        out.append("],")
    out.append("];")
    out.append("\n/// The step from the weight of a band to the next, plus 60.")
    codes = packed(scales, lambda step: step + 60)
    out.append(f"pub(crate) const SCALE_CODES: [u16; {len(codes)}] = {text(codes)};")
    out.append("\n/// The step from the gain of a noise band to the next, plus 18.")
    codes = packed(gains, lambda step: step + 18)
    out.append(f"pub(crate) const GAIN_CODES: [u16; {len(codes)}] = {text(codes)};")
    out.append("\n/// Where the critical bands of hearing end, in Hz.")
    out.append(f"pub(crate) const CRITICAL_BANDS: [u32; {len(borders)}] = {text(borders)};")
    out.append("""
/// Where bands start and end in blocks of 128, 256 and 512 samples. The first rows are for
/// 44100 Hz and above, then for 32000 Hz and for 22050 Hz.""")
    out.append("pub(crate) const EDGES: [[&[usize]; 3]; 3] = [")
    for rate in (44100, 32000, 31999):
        out.append("[" + ", ".join("&" + text(edges[rate, size]) for size in (128, 256, 512))
                   + "],")
    out.append("];")
    out.append("""
/// The coefficients in the middle of the parts of the filter, as `-2 · cos(angle)`.""")
    out.append(f"pub(crate) const LINES: [&[f32]; {len(SIZES)}] = [")
    out += ["&" + text(np.float32(round(value, 7)) for value in row) + "," for row in lines]
    out.append("];")
    with open(output, "w", encoding="utf-8") as file:
        file.write("\n".join(out) + "\n")
    subprocess.run(["rustfmt", "--edition", "2021", "--config", "use_small_heuristics=Max",
                    output], check=True)


if __name__ == "__main__":
    main(sys.argv[1])
