# audio-tracer

Audio decoders in pure Rust, with no dependencies and no unsafe code.

This is the place for formats that do not have their own tracer. AAC, MP3, Opus and FLAC are in
aac-tracer, mp3-tracer, opus-tracer and flac-tracer.

## Status

In development. What works:

| Format | What is supported |
| --- | --- |
| WAV | Whole numbers with 8 to 32 bits, floating point, A-law and mu-law, also in RF64 files |
| PCM | The same without a file around it, with the lowest or the highest byte first |
| AC-3 | Up to 5.1 channels |
| E-AC-3 | Up to 7.1 channels. Dolby Atmos is played as its 5.1 or 7.1 channels |
| DTS | Up to 5.1 channels, in all four ways to pack it. DTS-HD is played as normal DTS |
| Vorbis | In Ogg files or packets from other containers |

The sound was compared with FFmpeg 6.1, in files from its encoders and in random streams that use
every part of AC-3, E-AC-3 and DTS:

- WAV and PCM are identical.
- Vorbis, AC-3 and DTS differ by less than one step of 16 bits, unless the sound is far too loud.
- E-AC-3 is the same apart from rounding. FFmpeg rounds more in some parts.
- Noise that AC-3 and E-AC-3 leave to the decoder is different, as it is random.

Damaged files give errors, and never a panic.

On one core of a server, a second of stereo sound takes about 1.5 milliseconds in Vorbis and DTS, and
1.2 milliseconds in AC-3 and E-AC-3.

### Not supported

- E-AC-3 with enhanced coupling, which gives an error. FFmpeg does not support it either.
- E-AC-3 leaves out the correction of noise before sudden sounds, and other programs in the same
  stream.
- The objects of Dolby Atmos.
- DTS-HD without a normal DTS frame, which gives an error. For all other DTS-HD, the extensions for
  lossless sound, more channels and higher sample rates are left out.

### Not compared yet

- Vorbis files from its first days can have an old kind of curve and of codes ("floor 0" and
  "residue 0"). FFmpeg cannot make such files.
- DTS-HD was only tested with made-up extensions, and Dolby Atmos not at all.

### Where FFmpeg is different

These are places where FFmpeg 6.1 does not follow the standard, and this decoder does:

- E-AC-3: one table for the transform over six blocks (code book 4) lacks its first entry. The gain
  of a channel can stay from the block before. Channel pairs that are only in the second part of a
  7.1 stream can go to the wrong speakers.
- DTS: on processors with AVX, the low frequency channel has each group of four samples backwards
  when it is stored with one sample for 64. In frames with 256 samples, it uses the wrong samples
  from the frame before.
- DTS: the filter for "perfect reconstruction" is a bit different from the table in the standard.
  The difference is 70 dB below the sound.

## Use

```rust
use audio_tracer::ac3::{Ac3Reader, Decoder};

let mut decoder = Decoder::new();
for packet in Ac3Reader::new(&file) {
    let frame = decoder.decode(packet?)?;
    for (speaker, samples) in frame.speakers().iter().zip(frame.channels()) {
        // The samples of a channel, as `f32` from -1 to 1
    }
}
```

DTS works the same way with `dts::DtsReader`. `vorbis::OggFile` gives the frames of an Ogg file, and
`wav::WavFile` those of a WAV file. For Matroska and MP4, a demuxer gives the packets.

AC-3 and E-AC-3 make loud parts more quiet if the stream asks for it, as most players do.
`set_compression(false)` turns that off.

The example `decode` turns all of these files into WAV files:

```
cargo run --release --example decode -- input.ac3 output.wav
```

## Origin

The decoders are new code. How the formats work was learned from their standards: ATSC A/52 for AC-3
and E-AC-3, ETSI TS 102 114 for DTS, and the Vorbis I specification.

The tables in `src/ac3` and `src/dts` were taken from the crates `oxideav-ac3` and `oxideav-dts`,
which have them from the standards.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

The tables in `src/ac3/tables.rs`, `src/ac3/codebooks.rs` and `src/dts` are an exception. They are
licensed under the [MIT license of OxideAV](LICENSE-OXIDEAV) only.
