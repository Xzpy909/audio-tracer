"""Finds where the bands start and end, in version 1 and 2 and for all sizes of blocks."""

import random

import numpy as np

from ffmpeg import (FLAG_RESERVOIR, FLAG_SCALES, FLAG_SIZES, decode, lines_of, number, spectrum)
from scales import START, Tail

MOST = 26


def frame_size(version, rate):
    if rate <= 16000:
        return 512
    if rate <= 22050 or (rate <= 32000 and version == 1):
        return 1024
    return 2048


class Bands:
    def __init__(self, codes, steps):
        """`codes` are the coefficients with many bits for each sample, `steps` the ones for the
        loudness of the bands."""
        self.codes = codes
        self.steps = {step: code for code, step in steps.items()}
        # Each band has a loudness of its own.
        order = list(range(MOST))
        random.Random(4).shuffle(order)
        # Version 1 has only 5 bits for the first one. Here they are 11011, which cannot be taken
        # for other parts of the block.
        order.sort(key=lambda i: i != 13)
        self.scales = np.array([11 + 2 * i for i in order])

    def loudness_bits(self, version, count):
        scales = self.scales[:count].tolist()
        if version == 1:
            first, last = number(scales[0] - 10, 5), scales[0]
            scales = scales[1:]
        else:
            first, last = "", 36
        bits = [first]
        for scale in scales:
            bits.append(self.steps[scale - last])
            last = scale
        return "".join(bits)

    def which(self, tail, lines, start, count):
        """The band of each line, or None if the lines do not fit."""
        loud = tail.loudness(lines, start)
        if loud is None or loud.min() <= 0:
            return None
        scales = self.scales[:count]
        place = 16 * np.log10(loud)
        # What all lines have in common is not known, as the loudest band can be empty.
        for loudest in sorted(set(scales.tolist()), reverse=True):
            off = place - place.max() + loudest
            band = np.abs(off[:, None] - scales).argmin(1)
            if (np.abs(off - scales[band]) < 0.2).all() and (np.diff(band) >= 0).all():
                return band
        return None

    def find(self, version, rate, size, bits=1.3):
        """Gives the number of bands and, for each line, its band. Lines at the start of version 1
        and at the end have no coefficients, so they have the band -1."""
        frame = frame_size(version, rate)
        speed = int(np.ceil(bits * rate / 8))
        start = 3 * size // frame if version == 1 else 0
        count = (frame - frame * 9 // 100) * size // frame - start
        tail = Tail(self.codes, count, random.Random(5), loud=True)
        # Neither how many bands there are is known, nor how many of them can be noise.
        tries = [(bands, noise) for bands in range(4, MOST + 1) for noise in range(MOST)]
        bodies = ["{}" + "0" * noise + "{}" + self.loudness_bits(version, bands) + tail.bits
                  for bands, noise in tries]
        if size == frame:
            packets = [body.format(START, "") for body in bodies]
            every = lines_of(packets, version, 1, rate, speed, FLAG_SCALES, size, 4800)[:, 0]
        else:
            every = self.short_blocks([body.format(START, "1") for body in bodies], version, rate,
                                      speed, frame, size)
        found = {}
        for (bands, noise), lines in zip(tries, every):
            band = self.which(tail, lines, start, bands)
            if band is not None:
                all_bands = np.full(size, -1)
                all_bands[start:start + count] = band
                found[bands, noise] = all_bands
        if len(found) != 1:
            raise ValueError(f"version {version}, {rate} Hz, size {size}: {list(found)}")
        ((bands, noise), band), = found.items()
        return bands, noise, band

    def short_blocks(self, bodies, version, rate, speed, frame, size):
        """Puts each block in the middle of a frame with blocks of the same size, and gives its
        lines. This needs packets with frames that go on in the next packet."""
        most = frame // 128
        flags = FLAG_SCALES | FLAG_RESERVOIR | FLAG_SIZES | 1 << 3
        size_bits = (most.bit_length() - 1).bit_length()
        place = number((frame // size).bit_length() - 1, size_bits)
        blocks = frame // size
        carried = int(np.ceil(frame * speed * 8 // rate / 8)).bit_length() - 1 + 5
        # Each packet has a silent frame, and one that goes on in the next packet. FFmpeg needs a
        # complete frame in the first packet. The sizes of the first blocks are said once.
        silent = place * 2 + (place + "0") * blocks
        middle = blocks // 2
        frames = [(place + "0") * middle + place + body + (place + "0") * (blocks - middle - 1)
                  for body in bodies]
        # A frame with an error takes the start of the next one with it, so each second one is silent.
        nothing = (place + "0") * blocks
        frames = [nothing] * 4 + [part for one in frames for part in (one, nothing)] + [nothing]
        packets = [number(i % 16, 4) + number(2, 4) + "0" * carried + silent + content
                   for i, content in enumerate(frames)]
        sound, pieces = decode(packets, version, 1, rate, speed, flags, 4800)
        out = np.full((len(bodies), size), np.nan)
        begin = 0
        for number_of_packet, samples in pieces:
            i, is_silent = divmod(number_of_packet - 5, 2)
            if not is_silent and samples == 2 * frame and 0 <= i < len(bodies):
                first = begin + frame // 2 - size // 2 + middle * size
                part = np.ascontiguousarray(sound[0][first:first + 2 * size])
                out[i] = spectrum(part, size)[0]
            begin += samples
        return out


def seen_from_larger_block(finder, rate, bands):
    """The coefficients of a block with 128 samples end before line 116, but a block with 512
    samples that takes over the loudness uses line 116 too. This gives how loud the lines of such a
    block are, as the band for each line."""
    speed = int(1.3 * rate / 8)
    frame, count = 2048, 466
    tail = Tail(finder.codes, count, random.Random(5), loud=True)
    # The numbers for the sizes 128 and 512, each said one block before.
    small, large = number(4, 3), number(2, 3)
    end = next(code for code, value in finder.codes.items() if value == "end")
    body = (small * 2 + small + START + "1" + finder.loudness_bits(2, bands) + end
            + small + "0" + small + "0" + large + "0"
            + large + "0" + large + START + "0" + tail.bits + large + "0")
    silent = large * 2 + (large + "0") * 4
    frame_bytes = int(np.ceil(frame * speed * 8 // rate / 8))
    start = "0" * (frame_bytes.bit_length() - 1 + 5)
    packets = [number(i % 16, 4) + number(2, 4) + start + (body if i == 5 else silent)
               + (large + "0") * 4 for i in range(10)]
    sound, pieces = decode(packets, 2, 1, rate, speed, 0xF, 4800)
    begin = sum(samples for packet, samples in pieces if packet < 5) + frame
    begin += frame // 2 - 512 // 2 + 1024
    lines = spectrum(np.ascontiguousarray(sound[0][begin:begin + 1024]), 512)[0]
    return finder.which(tail, lines, 0, bands)


def edges(bands, band):
    """The first line of each band after the first one, as far as it can be seen."""
    return [int(np.argmax(band >= i)) if (band >= i).any() else None for i in range(1, bands)]


def find_critical_bands(finder, pool, log=print):
    """The borders in Hz that all bands of version 1 follow from. In a block, a border is at the
    line `round(2 * size * border / rate)`. Each rate of samples leaves some values for a border,
    and only one value fits all of them."""
    source = random.Random(6)
    rates = [44100, 48000, 40000, 32000] + [source.randrange(8000, 48000) for _ in range(90)]
    jobs = [(1, rate, frame_size(1, rate)) for rate in rates]
    results = pool.starmap(finder.find, jobs)
    possible = np.arange(30000)
    borders = []
    for i in range(24):
        fits = np.ones(len(possible), bool)
        seen = 0
        for (_, rate, size), (bands, noise, band) in zip(jobs, results):
            places = edges(bands, band)
            if i < len(places) and places[i] is not None:
                # In streams without noise, FFmpeg applies the loudness three lines too late.
                late = 0 if noise else 3
                fits &= (possible * 2 * size + rate // 2) // rate + late == places[i]
                seen += 1
        borders.append(possible[fits].tolist())
        if len(borders[-1]) != 1:
            log(f"  border {i}: {borders[-1]} fit, seen {seen} times")
    # The last border is above the coefficients, but it decides from which rate on there is one more
    # band after it.
    low, high = 48000, 49150
    while high - low > 1:
        middle = (low + high) // 2
        if finder.find(1, middle, 2048)[0] > 25:
            high = middle
        else:
            low = middle
    last = [f for f in possible.tolist() if (f * 4096 + low // 2) // low >= 2048
            and (f * 4096 + high // 2) // high < 2048]
    borders.append(last)
    log(f"  from {high} Hz on there is a band after border 24: {last} fit")
    return borders


def find_edges(finder, pool, log=print):
    """The bands of version 2 for the rates and sizes that do not follow from the borders above.
    Edges are None if they are above the coefficients, where they have no effect."""
    # These sizes have other bands, which change at 22050, 32000 and 44100 Hz. This was found by
    # trying more rates. For 22050 to 31999 Hz, the bands are the same as at 31999 Hz.
    jobs = [(2, rate, size) for rate in (44100, 32000, 31999) for size in (128, 256, 512)]
    result = {}
    for (_, rate, size), (bands, _, band) in zip(jobs, pool.starmap(finder.find, jobs)):
        result[rate, size] = [0, *edges(bands, band), size]
        log(f"  {rate} Hz, size {size}: {result[rate, size]}")
    return result
