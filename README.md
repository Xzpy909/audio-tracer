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
| DTS | Up to 6.1 channels, in all four ways to pack it |
| DTS-HD | Lossless (Master Audio), also with 96 and 192 kHz. DTS:X is played as its normal channels. Other kinds are played as normal DTS |
| TrueHD, MLP | Up to 7.1 channels and 192 kHz. Dolby Atmos is played as its 5.1 or 7.1 channels |
| ALAC | Up to 7.1 channels and 32 bits, in packets from other containers |
| MP2 | With one or two channels, also with the low sample rates of MPEG-2 |
| Vorbis | In Ogg files or packets from other containers |

The sound was compared with FFmpeg 6.1, in files from its encoders and in random streams that use
every part of a format. Vorbis, WAV and PCM were only compared in files from encoders.

- WAV, PCM and ALAC are identical. ALAC was also compared with the decoder of Apple.
- TrueHD, MLP and lossless DTS-HD are identical, also in 16 real files. Only the first packet of a
  DTS-HD file can differ, as FFmpeg does not play it without a loss.
- Vorbis, MP2, AC-3 and DTS differ by less than one step of 16 bits, unless the sound is far too loud.
- E-AC-3 is the same apart from rounding. FFmpeg rounds more in some parts.
- Noise that AC-3 and E-AC-3 leave to the decoder is different, as it is random.

Damaged files give errors, and never a panic.

On one core of a server, a second of stereo sound takes about 1.5 milliseconds in Vorbis and DTS, and
1.2 milliseconds in AC-3 and E-AC-3. It is 1 millisecond in MP2, 2 in ALAC and 3 in TrueHD. A second
of lossless DTS-HD with 7.1 channels takes about 14 milliseconds.

### Not supported

- E-AC-3 with enhanced coupling, which gives an error. FFmpeg does not support it either.
- E-AC-3 leaves out the correction of noise before sudden sounds, and other programs in the same
  stream.
- The objects of Dolby Atmos and DTS:X.
- DTS-HD that is not lossless: more channels, higher sample rates and higher bitrates are left out,
  and the normal DTS frame is played. The kind for low bitrates (DTS Express) has no such frame, and
  gives an error.
- Lossless DTS-HD with channels of different sample rates, or with only one low frequency sample for
  128 others. This gives the normal DTS frame.
- MP2 with more than two channels, and without a fixed bitrate.

### Not compared yet

- Vorbis files from its first days can have an old kind of curve and of codes ("floor 0" and
  "residue 0"). FFmpeg cannot make such files.
- E-AC-3 with Dolby Atmos.
- There were no real files for ALAC with more than two channels or with 32 bits, and for TrueHD with
  more than 48 kHz. They were tested with files from encoders and with random streams.

### Where FFmpeg is different

These are places where FFmpeg 6.1 does not follow the standard, and this decoder does:

- E-AC-3: one table for the transform over six blocks (code book 4) lacks its first entry. The gain
  of a channel can stay from the block before. Channel pairs that are only in the second part of a
  7.1 stream can go to the wrong speakers.
- DTS: on processors with AVX, the low frequency channel has each group of four samples backwards
  when it is stored with one sample for 64. In frames with 256 samples, it uses the wrong samples
  from the frame before.
- DTS: the filter for "perfect reconstruction" is a bit different from the table in the standard, but
  only in the decoder with floating point. The difference is 70 dB below the sound.
- TrueHD: if some settings change inside a packet, the new ones are used for the whole packet.

In lossless DTS-HD it is the other way around: the filter for low frequencies is not the one in the
standard. Only the one that FFmpeg has gives the sound without a loss, so this decoder has it too.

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

DTS, MP2 and TrueHD work the same way with `dts::DtsReader`, `mp2::Mp2Reader` and
`truehd::TrueHdReader`. ALAC comes in MP4 and CAF files, and needs the settings from there. `vorbis::OggFile` gives the frames of an Ogg file, and
`wav::WavFile` those of a WAV file. For Matroska and MP4, a demuxer gives the packets.

AC-3 and E-AC-3 make loud parts more quiet if the stream asks for it, as most players do.
`set_compression(false)` turns that off.

The example `decode` turns all of these files into WAV files, apart from ALAC:

```
cargo run --release --example decode -- input.ac3 output.wav
```

## Origin

The decoders are new code. How the formats work was learned from these places:

- AC-3 and E-AC-3: ATSC A/52
- DTS: ETSI TS 102 114
- Vorbis: the Vorbis I specification
- MP2: ISO/IEC 11172-3 and 13818-3
- ALAC: the description and the decoder that Apple published
- TrueHD and MLP: the crate `truehd`

The tables in `src/ac3`, `src/dts` and `src/mp2` were taken from the crates `oxideav-ac3`,
`oxideav-dts` and `oxideav-mp2`, which have them from the standards. The table of noise for TrueHD is
from the crate `truehd`.

The numbers that only lossless DTS-HD needs are not in these crates. They were worked out from the
sound that FFmpeg decodes: test streams were made for this, and the numbers were calculated from the
result. Those for joining two bands were then completed with the known values of the format.

Two of the small test files, `back-center.dts` and `back-center-lossless.dts`, are the start of
samples from the project dcadec, which are in the public domain. The others were made for this
project.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

Some tables are an exception:

- Those in `src/ac3/tables.rs`, `src/ac3/codebooks.rs`, `src/dts` and `src/mp2` are licensed under the
  [MIT license of OxideAV](LICENSE-OXIDEAV) only.
- The one for noise in `src/truehd/matrix.rs` is licensed under the
  [Apache License, Version 2.0](LICENSE-APACHE) only. See [NOTICE](NOTICE).
