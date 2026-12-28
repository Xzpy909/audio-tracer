"""Makes streams of WMA Standard, lets the program `ffmpeg` decode them, and gets the lines of the
spectrum back out of the sound."""

import struct
import subprocess
import tempfile

import numpy as np

FLAG_SCALES, FLAG_RESERVOIR, FLAG_SIZES = 1, 2, 4


def number(value, size):
    """A number as a text of bits."""
    return format(value, f"0{size}b") if size else ""


def wav(packets, version, channels, rate, bytes_per_second, flags, block):
    """Packets (as texts of bits) in a WAV file. All are filled up with zeros to `block` bytes."""
    size = block * 8
    data = b"".join(int(p.ljust(size, "0"), 2).to_bytes(block, "big") for p in packets)
    extra = struct.pack("<HH", 0, flags) if version == 1 else struct.pack("<IHI", 0, flags, 0)
    head = struct.pack("<HHIIHHH", 0x15F + version, channels, rate, bytes_per_second, block, 16,
                       len(extra)) + extra
    return (b"RIFF" + struct.pack("<I", 20 + len(head) + len(data)) + b"WAVEfmt "
            + struct.pack("<I", len(head)) + head + b"data" + struct.pack("<I", len(data)) + data)


def decode(packets, version, channels, rate, bytes_per_second, flags, block=2600):
    """Decodes packets. The result has a row of samples for each channel, and for each piece that
    came out the number of its packet and its samples. FFmpeg leaves out packets with an error."""
    file = wav(packets, version, channels, rate, bytes_per_second, flags, block)
    with tempfile.NamedTemporaryFile() as times:
        command = ["ffmpeg", "-v", "quiet", "-y", "-cpuflags", "0", "-i", "-",
                   "-f", "framecrc", times.name, "-f", "f32le", "-c:a", "pcm_f32le", "-"]
        result = subprocess.run(command, input=file, capture_output=True, check=False)
        lines = [line for line in times.read().decode().splitlines() if line[:1] != "#"]
    sound = np.frombuffer(result.stdout, "<f4").reshape(-1, channels).T
    # The time of a packet follows from its place in the file.
    length = block * rate / bytes_per_second
    rows = [line.split(",") for line in lines]
    return sound, [(round(int(row[2]) / length), int(row[3])) for row in rows]


_BASES = {}


def spectrum(sound, size):
    """The lines of each block of `size` samples: the transform that the decoder has undone. Blocks
    next to each other do not disturb each other, as the transform is orthogonal."""
    if size not in _BASES:
        n, k = np.arange(2 * size) + 0.5, np.arange(size) + 0.5
        window = np.sin(np.pi / (2 * size) * n)
        basis = window[:, None] * np.cos(np.pi / size * np.outer(n + size / 2, k))
        _BASES[size] = basis.astype("f4")
    blocks = len(sound) // size - 1
    parts = np.lib.stride_tricks.sliding_window_view(sound, 2 * size)[::size][:blocks]
    out = np.empty((blocks, size), "f4")
    for i in range(0, blocks, 4096):
        out[i:i + 4096] = parts[i:i + 4096] @ _BASES[size]
    return out


def lines_of(packets, version, channels, rate, bytes_per_second, flags, size=2048, block=2600):
    """Decodes packets with one frame of one block each. The result has the lines for each packet and channel,
    and NaN for packets with an error."""
    out = np.full((len(packets), channels, size), np.nan, "f4")
    part = 8000
    for start in range(0, len(packets), part):
        # FFmpeg does not give out the first two frames.
        some = ["0", "0"] + packets[start:start + part] + ["0"]
        sound, places = decode(some, version, channels, rate, bytes_per_second, flags, block)
        # The last two frames are the silent packet and the end of its block.
        places = [place for place, _ in places[:-2]]
        for channel in range(channels):
            lines = spectrum(sound[channel], size)[:-1]
            if len(lines) != len(places):
                raise ValueError(f"{len(lines)} blocks for {len(places)} packets")
            out[start - 2 + np.array(places, int), channel] = lines
    return out
