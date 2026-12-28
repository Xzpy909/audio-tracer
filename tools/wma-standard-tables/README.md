# The tables of WMA Standard

These programs work out all tables in `src/wma/standard/tables.rs`. They make streams of WMA Standard,
let the program `ffmpeg` decode them, and calculate the numbers from the sound. They do not read the
tables that were in this project before, or the source code of a decoder.

```
python3 make_tables.py ../../src/wma/standard/tables.rs
```

This needs Python with numpy, `rustfmt`, and `ffmpeg`. [results.txt](results.txt) is what it said with
FFmpeg 6.1.1.

What comes in front of the numbers in a stream, such as the settings and the order of the parts, was
known from the decoder in this project.

- `ffmpeg.py` makes the files, and turns the sound back into the lines of the spectrum. This is exact, as
  the transform of WMA can be undone.
- `coefficients.py` finds the codes of the lines. It puts the start of a code in front of random bits. If
  the first line is then always the same, the code is complete. If not, it tries both next bits.
- `scales.py` and `noise.py` find the codes for the loudness of bands. Known lines come after them, and
  only fit if the code was complete. How loud these are gives the meaning.
- `bands.py` gives each band another loudness, to see where it starts. In most blocks this follows from
  borders in Hz, and with many sample rates only one whole number fits each of them. These are the
  critical bands of hearing.
- `curve.py` finds the numbers of the filter. If only one of them changes, the difference shows the
  numbers that share a half with it. Then all are fitted to 900 random filters.

All codes were found, and no bits are left without a meaning. Three numbers cannot be found: where the
last band starts at 32000 to 44099 Hz, in blocks of 128, 256 and 512 samples. This is above all lines that
can have a value, so it has no effect, and the next possible multiple of 4 is used. The numbers of the
filter are exact to about 0.0000002.
