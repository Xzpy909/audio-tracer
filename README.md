<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/audio-tracer-logo-dark.svg">
    <img src="assets/audio-tracer-logo-light.svg" alt="audio-tracer" width="480">
  </picture>
</p>

# audio-tracer

Audio decoders in pure Rust, with no dependencies and no unsafe code.

This is the place for formats that do not have their own tracer. AAC, Opus and FLAC are in
aac-tracer, opus-tracer and flac-tracer. MP3 was in mp3-tracer before, and is here now.

## Status

These formats work:

| Format | What is supported |
| --- | --- |
| WAV | Whole numbers with 8 to 32 bits, floating point, A-law and mu-law, also in RF64, BW64 and W64 files |
| AIFF, AU | The same kinds of samples, also in AIFF-C files |
| CAF | The same kinds of samples, ADPCM and ALAC. For other formats, it gives the packets |
| ADPCM | The one of Microsoft with one or two channels, and the one of the IMA with any number: in WAV and W64 files with 3 or 4 bits, the kind for the Xbox, and the kind of Apple in AIFF and CAF files |
| Older ADPCM | The kinds of Yamaha, OKI (Dialogic), Creative and Duck (DK3 and DK4) in WAV files, of OKI in `.vox` files, of Yamaha in SMAF files (`.mmf`), and of Flash videos in packets |
| VOC | Files of the Sound Blaster, with plain samples, A-law, mu-law, and the ADPCM of Creative with 2, 2.6 and 4 bits |
| 8SVX | Files of the Amiga with 8 or 16 bits, also with Fibonacci or exponential deltas |
| PlayStation | Its ADPCM, in `.vag` files with one channel or packets from other containers |
| GameCube, Wii, 3DS, Wii U | Their ADPCM and plain samples in `.brstm`, `.bcstm` and `.bfstm` files, and packets from other containers. AST files, and DTK (`.adp`) |
| CD-ROM XA | The sound on CDs of the PlayStation and other consoles with 4 or 8 bits, in files with whole sectors (`.str`, `.xa`), with a choice of its tracks |
| Files of games | Westwood `.aud`, Sierra `.sol`, Maxis `.xa`, Argonaut `.asf`, Cryo `.apc`, Funcom `.iss`, `.apm` (with `vs12` in the head), High Voltage `.tun`, KVAG, RSD with ADPCM of the IMA, Interplay `.acm`, and banks of Cunning Developments |
| Electronic Arts | The sound of their files and videos with many endings (`.dct`, `.mad`, `.mpc`, `.tgq`, `.tgv`, `.vp6`, `.wve` and others): five kinds of their ADPCM, the ADPCM of the IMA, mu-law and plain samples, and `.cdata` files |
| Videos of games | The sound of RoQ, Interplay MVE, 4X Movie, Westwood VQA, SMJPEG, THP, VMD of Sierra and Coktel Vision, GDV of Gremlin, BMV of Discworld II, PAF of Amazing Studio, RL2, SIFF, newer Smush videos of LucasArts (VIMA), and of Wing Commander III and the AVI videos after it, with a choice of the tracks where a file can have more |
| 3DO | SDX2 and CBD2, in AIFF-C files |
| MACE | The format of old Macintosh computers, 3:1 and 6:1, in AIFF-C files or packets from other containers |
| DFPWM | Its newer kind (1a) with one channel, in `.dfpwm` and WAV files or packets from other containers |
| G.722 | With 48 to 64 kbit/s, in `.g722`, WAV and AIFF files |
| G.726 | With 16 to 40 kbit/s and one channel, also as G.721 and G.723 in AU files, and in WAV and AIFF files |
| GSM | Full Rate (06.10), in `.gsm` and AIFF files, and both kinds of Microsoft in WAV and W64 files |
| G.723.1 | Packets with 5.3 and 6.3 kbit/s, and the pauses of Annex A, in WAV files or from other containers |
| G.728 | With 16 kbit/s, in WAV files or packets from other containers |
| G.729 | Packets with 8 kbit/s, also those of Annex A, and the pauses of Annex B, in `.g729` and WAV files or from other containers |
| iLBC | Packets with 20 and 30 milliseconds, in `.lbc` files or from other containers |
| AMR | The sound of calls on mobile phones, with all eight bitrates, in `.amr` files or packets from other containers |
| AMR-WB | The same with wider sound, also known as G.722.2, with all nine bitrates, in `.awb` files or packets from other containers |
| Speex | All modes with 8, 16 and 32 kHz and one or two channels, in Ogg files (`.spx`) or packets from other containers |
| SBC | The sound of Bluetooth headphones, with one or two channels, and its kind for calls (mSBC) |
| LC3 | The sound of Bluetooth LE Audio, with 8 to 48 kHz. Also LC3plus: its shorter packets, and the high resolution with 48 and 96 kHz. In `.lc3` files of liblc3 or packets from other containers |
| LDAC | The format of Sony for Bluetooth headphones, with one or two channels and 44.1 to 96 kHz, as packets that follow each other |
| ADX | The older format of CRI for games, in `.adx` files and packets from `.sfd` videos |
| AHX | The format of CRI for speech in games, in `.ahx` and `.adx` files |
| HCA | The newer format of CRI for games, in `.hca` files with up to 16 channels, also encrypted |
| ATRAC9 | The format of Sony for games, with up to 7.1 channels, in `.at9` files or packets from other containers |
| Bink | The sound of these videos in games, all tracks in `.bik` and `.bk2` files |
| Smacker | The sound of these videos in games, all tracks in `.smk` files |
| RealAudio | In `.ra`, `.rm` and `.rmvb` files: Cook, also known as G2, with up to 5.1 channels, and AC-3. For other formats, it gives the packets |
| PCM | The same without a file around it, with the lowest or the highest byte first |
| LPCM | The samples without compression in packets of DVDs with video and Blu-ray discs, with 16, 20 or 24 bits and up to 7.1 channels |
| DV | The sound of these tapes and videos, with 25 and 50 megabits, 32 to 48 kHz and 12 or 16 bits, and with both sounds if there are two |
| SMPTE 302M | The samples without compression in packets of television studios, with 2 to 8 channels and 16, 20 or 24 bits |
| DVD-Audio | Its `.aob` files, with MLP or samples without compression, up to 5.1 channels and 192 kHz |
| AC-3 | Up to 5.1 channels |
| E-AC-3 | Up to 7.1 channels. Dolby Atmos as its 5.1 or 7.1 channels, or as objects with their places |
| AC-4 | The newer format of Dolby for television and streaming, with up to 9.1.4 channels and all its frame rates, in `.ac4` and MP4 files or packets from other containers |
| DTS | Up to 6.1 channels, in all four ways to pack it, and with 96 kHz (DTS 96/24) |
| DTS-HD | Lossless (Master Audio), also with 96 and 192 kHz. DTS:X as its normal 7.1 channels, or with its four height channels. The kinds with a loss (High Resolution) also have up to 7.1 channels, 96 kHz and high bitrates |
| TrueHD, MLP | Up to 7.1 channels and 192 kHz. Dolby Atmos as its 5.1 or 7.1 channels, or as objects with their places |
| Spatial audio | Turns objects into channels for the speakers there are, with or without some above |
| ALAC | Up to 7.1 channels and 32 bits, in packets from other containers |
| MPEG-4 ALS | With 8 to 32 bits or floating point, and up to 1024 channels, in `.mp4` files, files that start with `ALS`, or packets from other containers |
| WavPack | Files from before version 4, and all that version 4 and 5 can store: 8 to 32 bits, floating point, any number of channels, files with a loss and their correction files (`.wvc`), and DSD, which is turned into normal samples |
| Monkey's Audio | Files from version 3.80 to today, with 8 to 32 bits and up to 32 channels |
| TTA | Up to 24 bits and any number of channels, also with a password |
| Shorten | Files of version 1 to 3 (`.shn`) with 8 or 16 bits and any number of channels |
| DSD | DSF and DFF files, also compressed as DST. The bits can be read as they are, or as normal samples |
| MP1 | With one or two channels, also with the low sample rates of MPEG-2 and with "free" bitrates |
| MP2 | With one or two channels, also with the low sample rates of MPEG-2 and with "free" bitrates |
| MP3 | With one or two channels, from 8 to 48 kHz (MPEG-1, MPEG-2 and MPEG-2.5), with constant, variable or "free" bitrates. Files play without gaps, and from any sample on |
| Musepack | Files of version 4 to 8 (`.mpc`, `.mp+`) |
| WMA Standard | Version 1 and 2, with one or two channels, in `.wma` and `.wmv` files or packets from other containers |
| WMA Professional | Up to 7.1 channels and 24 bits, in the same files |
| WMA Lossless | Up to 7.1 channels and 24 bits, in the same files |
| HCOM | Files of old Macintosh computers |
| XMA | XMA1 and XMA2 of the Xbox 360, in `.xma` files. Also WMA in `.xwma` files of games |
| Vorbis | In Ogg files or packets from other containers |

The sound was compared with FFmpeg 6.1, in files from its encoders and in random streams that use
every part of a format. Vorbis, WAV and PCM were only compared in files from encoders.

- AIFF, AU, CAF and W64 are identical, in about 70 real files and 300 random ones.
- ADPCM: the one of Microsoft and the one in the files of Apple are identical to FFmpeg, in 9 real
  files and about 190 others, most of them random. The one of the IMA in WAV files is identical to
  libsndfile 1.2.2, in 8 real files and 50 others. FFmpeg rounds it in another way. With that way, this
  decoder gives the same as FFmpeg, also for 3 bits and the Xbox.
- The kinds of Yamaha, Creative, Duck, Flash and the 3DO are identical, in random files, and in 1 to 2 real ones for
  the first three. OKI, the Sound Blaster, 8SVX, the PlayStation and the GameCube are also identical, apart from the
  places below.
- MACE has the same upper 8 bits in each sample, in 4 real files and 36 random ones. FFmpeg and QuickTime do not give the
  lower ones. For 3:1, FFmpeg gives the same as QuickTime in another real file, and for 6:1 apart from a few last bits.
- DV is identical, in two real files, in files from the encoder of FFmpeg, and in random frames with all sample rates.
- DFPWM is identical, in 4 files. SMPTE 302M is identical in files from the encoder of FFmpeg with all numbers of channels
  and sizes of samples.
- G.722 is identical, in 3 real files and a random one.
- G.726 is identical to the crate `oxideav-adpcm`, which follows the standard, in 1200 random streams with
  all four bitrates. FFmpeg and libsndfile are different, see below.
- GSM is identical to the library libgsm, in 6 real files and random ones. FFmpeg gives the same unless the
  sound is far too loud. The kind of MSN Messenger is identical to FFmpeg, in one real file and one made of
  tones.
- AMR and AMR-WB are identical to the crates `amr-nb` and `amr-wb`, which are ports of the decoders in
  Android: in 13 real files with one and 10 with the other, and in about 430 made-up ones with pauses, lost
  packets and noise. FFmpeg calculates with floating point and is 20 to 35 dB away, see below.
- Speex differs by far less than one step of 16 bits from libspeex 1.2.1, in 3 real files and 540 made-up ones
  with all modes, pauses and lost packets. Only some lost packets differ a bit more. The decoder of FFmpeg is
  different, see below.
- G.723.1 differs by at most a few steps of 16 bits, in a real file and about 30,000 random packets with both
  bitrates. The noise in pauses and most lost packets are the same too, apart from rounding. Without the filter that
  makes speech clearer, random packets are identical, or nearly so if they are very loud.
- G.728 differs by far less than one step of 16 bits from the crate `oxideav-g728`, in 200 streams, half of them
  from its encoder, and half with lost packets. FFmpeg 6.1 does not know this format.
- G.729 is identical to the crate `sipnab-g729` in 600 random streams with lost packets, pauses and very loud
  sound. That crate gives the right output for all test files of the ITU. FFmpeg differs, see below.
- iLBC is 20 to 35 dB away from FFmpeg, which calculates with 16 bits, in about 150 random streams with both
  sizes of packets and all kinds of copies. What makes speech clearer after that is not in FFmpeg, and is
  the same as in the crate `oxideav-ilbc`.
- LC3 differs by far less than one step of 16 bits from liblc3 1.1.3, in 165 files from its encoder with all
  sample rates and lengths, some of them damaged, and in 10,000 random packets, where both find the same
  errors. They also make up lost packets in the same way.
- LDAC could not be compared with another decoder, because none is public. Sound from the encoder of Sony, at all its
  sample rates, bitrates and kinds of channels, comes out like it went in. At the highest bitrate, a tone stays 88 to 100 dB
  above the difference.
- SBC differs by up to 5 steps of 16 bits, and by one on average, in files from the encoder of FFmpeg and in
  64 random streams with all settings. FFmpeg calculates with 16 bits there, and this decoder more exactly.
- ADX is identical, in the sound of 3 real videos and in files from the encoder of FFmpeg.
- AHX is MP2 in another wrapping. It was compared with the MP2 of FFmpeg, whose frames were put in an AHX file, and with the
  test file of the crate `ahx-rs`, which has two frames. They differ by about one step of 16 bits.
- HCA was compared with the crate `cridecoder`, in files from its encoder and in random ones with all kinds
  of channels and settings. They differ by far less than one step of 16 bits. FFmpeg is different, see below.
- ATRAC9 was compared with the crate `atrac9`, which is a port of LibAtrac9, in a real file and about 150
  random streams with all sample rates and up to 5.1 channels. They differ by far less than one step of 16
  bits, and find the same errors in about 280,000 damaged packets. FFmpeg is different, see below.
- Cook was compared with FFmpeg in 10 real files with one, two and 5.1 channels, and in about 4,000 random packets with
  all lengths and ways to join two channels. All that is stored is the same. The noise for the rest is random.
- AC-3 in RealAudio files has the same sound as in FFmpeg, in 4 real files, three of them with a half or a
  quarter of the usual sample rates. Only the random noise is different.
- Bink differs by far less than one step of 16 bits, in 14 real videos and about 40 random files of all kinds.
- Smacker is identical, in 2 real videos and 14 random files.
- DSD: the bits are right in 80 random DSF files and 80 DFF files. DST gives the right bits in 520
  random streams. In two real files with DST, stereo and 5.0, it is identical to FFmpeg. As in WavPack,
  the filter for normal samples is an own one.
- WAV, PCM and ALAC are identical. ALAC was also compared with the decoder of Apple.
- LPCM is identical, in one real file from a camera with the packets of Blu-ray, 6 real files from
  DVDs, and about 190 random ones, apart from the places below. All real files have two channels.
- DVD-Audio: FFmpeg 6.1 does not know its LPCM. The samples of 3 real files are the same as in a simple program that was
  written for this check. MLP is identical to FFmpeg, in 3 real files with 5.1 channels.
- TTA is identical, in 3 real files and 240 random ones.
- MPEG-4 ALS has the right checksum in all 10 real files: with 16 bits, floating point, and 512 channels. In about 650 random
  streams with all its tools it is identical to FFmpeg, apart from the places below.
- Shorten is identical, in 2 real files and 54 random ones.
- WavPack before version 4 is identical to the library of WavPack 4.80, in about 1,800 random files with all kinds of
  settings, some with a correction. FFmpeg does not play these files.
- WavPack was compared with its own programs, in about 500 random files with all kinds of settings, and
  with FFmpeg in 26 real files. It is identical, apart from rounding of floating point samples in one
  file by FFmpeg. The checksums of 61 files with DSD are right. The filter for DSD is an own one, so
  that sound is not identical, but as loud as in FFmpeg.
- Monkey's Audio has the right checksum in all complete packets of 18 real files, from version 3.80 to
  13.26, and of 23 small files with made-up sound from the original encoder. In about 500 random
  streams it is the same as in FFmpeg, apart from the places below and from some with 24 bits that are
  too loud. These streams came from a generator, as the original encoder was not run for this.
- The files and videos of games, and CD-ROM XA, are identical in about 90 real files and 120 random ones, apart from the
  end of some files and the places below. THP: in 2 real files, the samples that each packet has from
  the one before are always the same as those that were decoded.
- DTS-HD with a loss and DTS 96/24 were compared with the output of the decoder dcadec, in 7 short real files with up
  to 7.1 channels. They differ by far less than one step of 16 bits.
- TrueHD, MLP and lossless DTS-HD are identical, also in 16 real files. Only the first packet of a
  DTS-HD file can differ, as FFmpeg does not play it without a loss.
- MP1 differs by less than one step of 16 bits, in 3 real files and 300 random ones.
- MP3 differs by less than one step of 16 bits in 510 random streams, apart from the places below. In
  the test files that come with minimp3, it gives their reference sound, except for rounding, unless
  they are damaged on purpose or change from one channel to two.
- Vorbis, MP2, AC-3 and DTS differ by less than one step of 16 bits, unless the sound is far too loud.
- AC-4: FFmpeg 6.1 does not know this format. Three of the real files that are for testing newer versions come with the
  output of another decoder: two with two channels, and one with 5.1.4. What is different is 30 to 45 dB below the
  sound in each channel, and about one step of 16 bits in the quiet parts. A short fourth one has the same sound, but it is 7 dB
  louder here, as the loudness is not changed. In about 17 more real files with up to 5.1.4 channels, nearly all packets
  are read exactly up to their end, and the sound is as expected.
- E-AC-3 is the same apart from rounding. FFmpeg rounds more in some parts.
- Musepack differs by about one step of 16 bits, in 34 real files and 300 random ones of version 7 and 8. Version 4 to 6
  was compared with libmpcdec 1.2.2, as FFmpeg does not play them. The difference is far less than one step, in 60 random files.
- WMA Lossless is identical, in 6 real files and 341 random ones.
- WMA Professional differs by far less than one step of 16 bits, in 31 real files and 279 random ones.
- XMA differs by far less than one step of 16 bits, in 5 real files and 157 of 160 random ones. In the other 3, and at
  the end of files with more than one stream, FFmpeg loses some frames or gives some twice. The one public `.xwma` file differs by about one step.
- WMA Standard differs by less than one step of 16 bits in 84 files from the encoder of FFmpeg. In 45
  real files, it is also different in the places below.
- Dolby Atmos was compared with made-up sounds at known places, which the encoder of Dolby turned into
  TrueHD and E-AC-3. In TrueHD, all checks of the stream for its samples are right, and the objects are
  the same as before the encoder. In E-AC-3, they have the right loudness and phase. This
  format only stores a mix and how to take it apart: what is wrong is 25 to 50 dB below an object that
  sounds alone, but only 5 to 12 dB below each of six objects with noise at once. Places follow the
  original ones 6 to 12 milliseconds late. Two real files, one for each format, are right too.
- The renderer plays objects as loud in each speaker as the 5.1 channels that the encoder of Dolby made
  of them.
- Noise that AC-3 and E-AC-3 leave to the decoder is different, as it is random.

Damaged files give errors, and never a panic.

On one core of a server, a second of stereo sound takes about 1.5 milliseconds in Vorbis and DTS,
and 1.2 milliseconds in AC-3 and E-AC-3. In AC-4 it is about 7, and with 5.1.4 channels about 40. It is less than 1 millisecond in LPCM, 1 in MP2, 2 in MP1,
ALAC and Shorten, 2 to 8 in MPEG-4 ALS, about 2 in MP3, and 3 in TrueHD and TTA. A second of lossless DTS-HD with 7.1 channels takes
about 14 milliseconds. Dolby Atmos with 15 objects and the renderer takes about 20 in E-AC-3 and 30 in TrueHD.
For WavPack, it is 4 to 12 milliseconds, and 45 with DSD. ADPCM, ADX, AMR and the other formats of telephones take 1 millisecond or less, AMR-WB 3, Speex 1 to 3, iLBC 1, G.729 1, G.728 3, LC3 5, ATRAC9 4, LDAC 2, and SBC, HCA, Cook, Bink and Smacker 1 to 2. For Monkey's Audio, it is 5
to 10, and 30 at the level "insane". It is 8 for DSD, and about 80 for DST. Musepack and WMA Standard
take about 1 millisecond, WMA Professional and XMA 2, or 3 with 5.1 channels, and WMA Lossless 5 to 8.

### Not supported

- E-AC-3 with enhanced coupling, which gives an error. FFmpeg does not support it either.
- E-AC-3 leaves out the correction of noise before sudden sounds, and other programs in the same
  stream.
- DTS:X with objects: some streams have one to five of them, and there is no public description of
  that. They are played as their normal 7.1 channels, which have all sounds. So is DTS:X without a
  lossless part.
- MPEG-H.
- AC-4 with objects, as in Atmos, with the mode for speech (SSF), with the joint coding of channels at low bitrates
  (A-JCC), and with 22.2 channels. These give an error. Parts for 96 and 192 kHz are left out.
- What a stream of AC-4 says about its loudness, the compression of loud parts, a louder dialogue and the mix for fewer
  speakers is not used. Without a choice of the presentation, it plays the first one.
- Sound for headphones: the renderer is for speakers. Programs can make it from the objects.
- DTS Express, the DTS-HD for low bitrates, which gives an error. Its tables are not in any source that can be used
  here.
- DTS-HD with a loss that has more than one set of additional channels.
- Lossless DTS-HD with channels of different sample rates, or with only one low frequency sample for
  128 others. This gives the normal DTS frame.
- Monkey's Audio before version 3.80, and with floating point samples.
- Shorten with A-law or mu-law, and its version 0.
- MPEG-4 ALS with the filters of RLS-LMS, and floating point samples with a factor for all of them. FFmpeg does not
  support the first either. There was no file with the second, and FFmpeg does not seem to play it right.
- WavPack before version 4 without the start of a WAV file, and version 1 with one channel. TTA with floating point samples.
- ADPCM in WAV files with the highest byte first. Microsoft ADPCM with more than two channels. G.726 with
  more than one.
- DVCPRO HD, and DV with 20 bits.
- VAG files with more than one channel, and VOC files with parts that repeat, which are played once. The notes in
  SMAF files. BRSTM, BCSTM and BFSTM files have the place where the music starts again, but are played once too.
- AMR-WB+, AMR files with more than one channel, and the packets for pauses in which AMR has the noise of
  other formats.
- LC3plus with error protection, and with lower sample rates than the sound was stored with.
- SMPTE 302M with compressed data in place of samples, such as Dolby E, which gives an error. DFPWM with more than one
  channel.
- The older ATRAC formats: ATRAC1, ATRAC3 and ATRAC3+.
- 4X movies with a second kind of ADPCM, which has 2 bits for a sample. RSD files with other sound than ADPCM of the IMA.
- Files of Electronic Arts with MP3 or with the ADPCM of the PlayStation.
- AUD files with the older kind of sound and two channels. Interplay videos with packed samples of 8 bits.
- ADX and AHX that are encrypted.
- The older Smush videos of LucasArts, which play several sounds at once.
- `.acb` and `.awb` files, which hold many HCA files, and HCA packets with different sizes.
- Bink in `.binka` files. Those of newer games have a second kind of Bink sound, which has no public
  description.
- RealAudio with the other formats: 14.4, 28.8, Sipr, ATRAC3 and the one without a loss. AAC is in aac-tracer.
- MP2 with more than two channels, which plays as its normal two channels.
- The checksums and tags of MP3 files are not read.
- LPCM of DVD-Audio with different sample rates for the front and the other channels.
- In LPCM of DVDs: the loudness that a disc can suggest for each packet, muting, and the correction for
  sound that was stored with more treble (emphasis). FFmpeg leaves them out too.
- Musepack before version 4, and older files with a constant bitrate or with intensity stereo. libmpcdec does not
  play them either.
- WMA Voice, and WMA files with copy protection.
- WMA Professional with a mix of more than six channels at once that has no numbers in the stream. WMA
  Lossless with a second kind of codes and of filters. FFmpeg does not support them either.

### Not compared yet

- Vorbis files from its first days can have an old kind of curve and of codes ("floor 0" and
  "residue 0"). FFmpeg cannot make such files.
- The height channels of DTS:X. The only public file has two packets. Its checksums are right, and the
  sound goes on from one packet to the next without a break, but there was nothing to compare it with.
- In Dolby Atmos: objects with a size, with limits for the speakers, or that snap to one, as the encoder
  does not store these. The renderer with speakers above the listener.
- ADPCM of the IMA with more than two channels in WAV files. FFmpeg and libsndfile do not support it.
- There were no real files for ALAC with more than two channels or with 32 bits, and for TrueHD with
  more than 48 kHz. They were tested with files from encoders and with random streams.
- For Monkey's Audio, there were no real files from version 3.95 to 3.98. For 32 bits and more than two
  channels, there were only the small files from the original encoder.
- LPCM of DVD-Audio with more than two channels, or with 20 bits: there were no real files.
- LPCM with more than two channels was only tested with random packets. The packets of a DVD do not say
  which speakers they are for, so this decoder uses the usual ones for their number.
- There were no real files for Musepack 4 to 6 and for WavPack before version 4.
- AC-4: for 5.1 channels, there were real files but no sound to compare with. 7.1 channels, 9.1.4, frame rates above 30
  and some of the ways to make several channels from fewer were only tested with made-up packets. Packets that are split
  into halves give the same as whole ones.
- There were no real files for G.728, G.729 and DFPWM, and none with samples for SMPTE 302M.
- There were no real files for the ADPCM of the Sound Blaster, the PlayStation, the GameCube, the 3DO and Flash.
- Electronic Arts: `.cdata` files with four channels, and others with more than two. There were no real files.
- There were no real files with two channels for Funcom and VQA, and none for AST with plain samples.
- There were no real files for CD-ROM XA with 8 bits, and no other program that plays it.
- There were no real files for iLBC. How lost packets are made up was not compared with another program.
- There were no real files for LC3, only those from the encoder of liblc3.
- There were no packets of a real device for LDAC, and the encoder of Sony does not use two of the four ways to share the
  bits between the bands. Packets with more settings are not supported, as the encoder can not make them.
- There was only one real file for ATRAC9, with two channels. 7.1 was
  not tested, and the order of its speakers is a guess.
- There were no real files for HCOM and for ACM of Interplay. For VIMA there was one.
- There were no real files for AHX, SBC and HCA. All HCA files came from a generator and from the encoder of
  `cridecoder`, which is not the one of CRI.
- XMA with more than three channels: there were no real files. For WMA Professional in `.xwma` files, there was only a
  real `.wma` file whose packets were put in one.
- There were no real files with sound for the oldest version of Bink (`BIKb`). It was compared with FFmpeg in
  random ones.
- RealMedia files with more than one bitrate for the same sound: there was no such file that is small enough.
- There were no real DSF files, and no real DFF files without DST.
- For WMA Lossless, there were only real files with two channels. Files can also have numbers for the
  start of its filters, but no real file does. FFmpeg reads negative ones as positive, which is
  probably wrong, so this decoder does not.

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
- MPEG-4 ALS with floating point: samples that are left out are 0 here, but FFmpeg can use numbers from a frame before. In
  a real file, only 0 gives the right checksum. For filters whose numbers are stored without a code, FFmpeg reads those
  after the second in a way that is not possible. With more than two channels that are not in pairs, it reads the split
  into blocks only for some of them. A packet that ends right after the arithmetic code loses some bits there.
- TrueHD: if some settings change inside a packet, the new ones are used for the whole packet.
- Monkey's Audio before version 3.90: at the level "fast", three samples are left as they are at the
  start of a packet and not two. At "extra high", a filter does not cut its samples to 16 bits.
- Monkey's Audio from version 3.95 on: up to 3.97, "insane" uses the filter of older versions. Four of
  the real files with 24 bits are decoded wrongly. This decoder does what the original source code does.
- ADPCM of the IMA in WAV files: a step is the sum of up to four parts, and each part is rounded.
  FFmpeg rounds only the sum. The packets for the Xbox have 64 samples, but FFmpeg gives 65.
- ADPCM of OKI: the same is true for its steps.
- ADPCM of the Sound Blaster: FFmpeg plays it only half as loud as plain samples, and starts from silence and not
  from the first byte, which is a whole sample.
- ADPCM of the PlayStation: if the sound gets too loud, FFmpeg goes on from a sample that is not limited.
- ADPCM of the GameCube: FFmpeg always rounds down, and the consoles to the nearest sample.
- 8SVX with deltas: FFmpeg takes the lower half of each byte first. The description of the format and its example have
  the upper half first, and a real file has five times less noise that way.
- THP: the same is true there. FFmpeg also does not play files with one channel that leave out the size of its part.
- CD-ROM XA: FFmpeg plays sound with 8 bits as if it had 4. With numbers that the format does not allow, this decoder
  does what the consoles do.
- ADPCM of the IMA in files of Westwood, Cryo, Funcom and Radical: FFmpeg rounds only the sum here too. In the real files,
  the sound then slowly moves away from the middle, and with the right rounding it does not. The packets of Radical say
  which sample they start from, and it is always the last one that was decoded here.
- Electronic Arts: the videos that start with `SEAD` are only an eighth as loud in FFmpeg, and the ADPCM of the IMA rounds
  in another way, as above. The oldest kind of their own ADPCM rounds down, but FFmpeg to the nearest sample. Each packet says
  which samples it starts from, and these are always the last ones that were decoded here. In the newer kinds, FFmpeg leaves
  out some samples at the end, so that there are fewer than the file says.
- Funcom: FFmpeg leaves out the first sample of each packet. With it, the file has as many as it says.
- BRSTM with plain samples: FFmpeg loses some samples at the end.
- G.726: FFmpeg rounds the size of the steps in another way. With 40 kbit/s, it also forgets twice as fast
  as the standard says. Both make sounds a bit different. libsndfile leaves out a rounding on purpose.
- G.721 in WAV files has the first sample in the lowest bits, as libsndfile writes and reads it. FFmpeg
  expects it in the highest, which makes noise of the only real file.
- AMR: FFmpeg leaves out the packets without sound that a pause has, so that its output is shorter. This
  decoder makes the quiet noise that belongs there. In damaged or lost packets, it repeats the sound before
  as the standard describes.
- Speex: the decoder that is part of FFmpeg does not do what libspeex does to make speech clearer and to take
  away the lowest sounds. It also keeps the samples at the start and the end that do not belong to the sound.
- G.723.1: in a packet with an impossible number for the places of the pulses, FFmpeg leaves the pulses out. Here
  this is an error.
- G.729: speech is made clearer in the simpler way of Annex A, and in FFmpeg in the one of the main standard. Packets
  are the same for both. FFmpeg does not know the packets for pauses.
- iLBC: FFmpeg does not make speech clearer, as the standard recommends. Its output is far too loud for filters
  with a factor above about 2.5, and at the start of a file.
- HCA: in the upper lines that two channels share, FFmpeg turns the second channel upside down, so that
  sounds in the middle are at both sides. It makes the whole sound upside down too, which can not be heard.
  It does not know version 3.
- ATRAC9: FFmpeg gives the same sound upside down, which can not be heard. It also keeps the samples at the
  start that do not belong to the sound, and loses some packets of files.
- Bink: each packet says how long its sound is, and FFmpeg does not cut it. This only matters at the end.
- MP2 with a "free" bitrate: FFmpeg does not play such files. mpg123 reads them in another way if they have 32 or
  44.1 kHz, where the standard has more bands.
- MP3 with intensity stereo, which is rare: with the low sample rates of MPEG-2, FFmpeg and mpg123 give
  other sound, and also differ from each other. The standard does not say what the highest band does if
  the one below it has two channels. This decoder does what the test files of minimp3 expect.
- MP3 with 8 kHz and both long and short blocks at once: FFmpeg does not support it.
- LPCM of DVDs with 20 or 24 bits and more than two channels: the lower bits come after the upper ones
  of two samples of all channels. FFmpeg expects them after every four samples, which is only the same
  with one or two channels. There was no real file to confirm this.
- LPCM of DVDs with three channels: the third one is the center here, and the one for low frequencies in
  FFmpeg.
- LPCM of Blu-ray discs with 20 bits: FFmpeg does not support it. It was compared as 24 bits, which has
  the same bytes.
- CAF and AIFF: FFmpeg writes 7.1 files with the side and the back speakers the wrong way around. This
  decoder goes by what the file says.
- WMA Standard: FFmpeg stops at some valid packets. In version 1, it uses the loudness of a band three
  lines too early. It does not know the setting that fits the curve of loudness to short blocks, and
  can use an old curve for a channel without sound of its own. The noise in place of quiet parts is
  random there, and here it is the one of Windows. The places in version 1 and for the curve were found
  by comparing the loudness of the bands in real files, as there is no standard.
- GDV: FFmpeg plays packed sound with one channel as if every second sample was for another one. SIFF: it plays samples
  with 16 bits as if they had 8. There were no real files for either.
- DST: a table of chances with only one entry has no numbers in the stream, but FFmpeg reads some. It
  also does not support more than one filter in a channel, and gives other sound for packets that are
  not compressed.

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

AC-4, AMR, DTS, DV, LDAC, MP1, MP2, SBC, TrueHD and WavPack work the same way with `ac4::Ac4Reader`, `amr::AmrReader`, `dts::DtsReader`, `dv::DvReader`, `ldac::LdacReader`, `mp1::Mp1Reader`,
`mp2::Mp2Reader`, `sbc::SbcReader`, `truehd::TrueHdReader` and `wavpack::WavPackReader`.

`ac4::Ac4File`, `vorbis::OggFile`, `mp3::Mp3File`, `ape::ApeFile`, `als::AlsFile`, `shorten::ShortenFile`, `tta::TtaFile`, `dsd::DsdFile`, `caf::CafFile`, `real::RealFile`,
`aiff::AiffFile`, `aob::AobFile`, `au::AuFile`, `wav::WavFile`, `dfpwm::DfpwmFile`, `g722::G722File`, `g729::G729File`, `gsm::GsmFile`, `ilbc::IlbcFile`, `lc3::Lc3File`, `adx::AdxFile`, `ahx::AhxFile`, `hcom::HcomFile`, `voc::VocFile`,
`vag::VagFile`, `svx::SvxFile`, `smaf::SmafFile`, `vox::VoxFile`, `brstm::BrstmFile`,
`games::GameFile`, `hca::HcaFile`, `wavpack::OldWavPackFile`, `bink::BinkFile`, `smacker::SmackerFile`, `speex::SpeexFile`, `musepack::MpcFile`, `wma::WmaFile` and `wma::XmaFile` are for whole files. They all work like this:

```rust
use audio_tracer::wav::WavFile;

let wav = WavFile::new(&file)?;
println!("{} Hz, {:?}", wav.sample_rate(), wav.speakers());
for frame in wav.frames() {
    let samples = frame?.to_interleaved();
}
```

`speakers()` has the same order as the channels of the frames. Files that also give what is stored have
`stored_speakers()` for the order in there.

`mp3::Mp3File` can also start at any sample with `frames_from`. The sound is exactly the same as without
the jump. `mp3::Decoder` is for MP3 packets from other containers.

For Dolby Atmos, `set_objects(true)` gives frames with objects. A program can place them on its own, or
use the renderer for the speakers there are:

```rust
use audio_tracer::objects::Renderer;
use audio_tracer::truehd::{Decoder, TrueHdReader};
use audio_tracer::Speaker::*;

let mut decoder = Decoder::new();
decoder.set_objects(true);
let mut renderer = Renderer::new(&[FrontLeft, FrontRight, TopFrontLeft, TopFrontRight]);
for packet in TrueHdReader::new(&file) {
    let frame = decoder.decode(packet?)?;
    for object in frame.objects() {
        // Its samples, and when it goes to which place
    }
    let frame = renderer.render(&frame);
}
```

For DTS:X, `set_heights(true)` gives the four height channels on their own.

`wma::Decoder` is for WMA and XMA packets from other containers, and `als::Decoder` for those of MPEG-4 ALS, where a packet can have
many frames.
`adpcm::Decoder`, `adx::Decoder`, `atrac9::Decoder`, `bink::Decoder`, `cook::Decoder`, `dfpwm::Decoder`, `g722::Decoder`, `g7231::Decoder`, `g728::Decoder`, `g729::Decoder`, `gsm::Decoder`, `ilbc::Decoder`, `lc3::Decoder`, `mace::Decoder`, `hca::Decoder` and `speex::Decoder` are for such packets from other containers.
`lpcm::DvdDecoder`, `lpcm::DvdAudioDecoder` and `lpcm::decode_blu_ray` are for the packets of discs, and `s302m::decode` for
those of SMPTE 302M.
ALAC in MP4 files needs the settings from there. For Matroska and MP4, a demuxer gives the packets.

A `f32` has room for all of a sample with up to 24 bits. Samples with 32 bits are rounded.

AC-3 and E-AC-3 make loud parts more quiet if the stream asks for it, as most players do.
`set_compression(false)` turns that off.

The example `decode` turns all of these files into WAV files:

```
cargo run --release --example decode -- input.ac3 output.wav
```

With `--room` after it, Atmos and DTS:X are played for 7.1 speakers and four above.

## Origin

The decoders are new code. How the formats work was learned from these places:

- AC-3 and E-AC-3: ATSC A/52
- AC-4: ETSI TS 103 190-1 and TS 103 190-2, which ETSI gives away. The code was written from their text, and the tables
  in `src/ac4/tables.rs` are from the files that come with them. In a few places the text has more than one meaning,
  such as the order of the noise. There, what fits to the sound of the other decoder was used. The crate `oxideav-ac4` was only
  looked at in the beginning. Products with AC-4 may need a license from Dolby
- DTS: ETSI TS 102 114
- Vorbis: the Vorbis I specification
- MP1, MP2 and MP3: ISO/IEC 11172-3 and 13818-3
- LPCM: public descriptions of the packets of DVDs, the patent US 6112170 for the order of their bytes,
  and packets from the encoder of FFmpeg for Blu-ray discs. For DVD-Audio, public descriptions and real files
- ALAC: the description and the decoder that Apple published
- TrueHD and MLP: the crate `truehd`
- Dolby Atmos: ETSI TS 103 420 and TS 103 448, by way of the crate `oamd` and the projects OpenJOC and
  SpatialAudioBridge. That E-AC-3 can have surround channels with another phase, and how to undo it, was
  found with files from the encoder of Dolby
- DTS:X: there is no public description. How the height channels are stored was worked out from the bytes
  of a public file. That each one is also in the channel below it is described in the project LibDTSX
- WavPack: the source code of WavPack
- Monkey's Audio: the source code of the Monkey's Audio SDK, and the crates `oxideav-ape` and
  `ape-decoder`. This decoder is built on the ideas of Monkey's Audio
- TTA: the crate `oxideav-tta`
- MPEG-4 ALS: ISO/IEC 14496-3, whose text was not at hand. How it works was known from there and from the decoder of
  FFmpeg, and was checked with the checksums of real files and the output of FFmpeg. The code is new, and the source code
  of FFmpeg was not opened for this. The tables of the arithmetic code were worked out from its output for made-up files
- Shorten: the crate `oxideav-shorten` and public descriptions, compared with FFmpeg
- Musepack: the crates `oxideav-musepack` and `musepack-rs`. Version 4 to 6: the source code of libmpcdec
- WMA Standard: the crate `oxideav-wma`, compared with FFmpeg. The tables of numbers are not from there,
  see below
- WMA Professional and Lossless: there is no public description. What is known about them comes mostly
  from the decoders of FFmpeg. This is new code, and the source code of FFmpeg was not looked at for it
- XMA: public descriptions of its packets and files. What is different in the frames was found by comparing with FFmpeg
- ADPCM: the descriptions of Microsoft and the IMA, compared with FFmpeg and libsndfile
- ADPCM of Yamaha and OKI: the crate `oxideav-adpcm`. 8SVX: the description of Electronic Arts, by way of the crate
  `oxideav-iff`. ADPCM of the GameCube: the crate `gc_adpcm`. The other kinds for old computers and consoles, and the
  files VOC, VAG, SMAF and BRSTM: public descriptions. All were compared with FFmpeg
- HCOM: public descriptions. FFmpeg leaves out the first sample and adds some after the end, the rest is the same
- CD-ROM XA: the crate `cdrom-xa`. The other files of games: public descriptions. The changes that the codes of Interplay
  and Sierra stand for were worked out from the output of FFmpeg for made-up packets, and how 4X Movie, Argonaut, Cunning
  Developments, Electronic Arts, Funcom and others store their sound from the output for real files.
  For ACM, VIMA and the videos VMD, GDV, BMV, PAF, RL2, SIFF and those of Origin, there is hardly any public description. How they work
  was mostly known from FFmpeg and then checked with its output for real and made-up files. The code is new, the source
  code of FFmpeg was not opened for this, and the tables of VMD, GDV and VIMA were worked out from its output
- MACE: there is no public description. How it calculates, with a few fixed numbers, was known from the decoder of FFmpeg
  and then checked with its output. The code is new, and its source code was not opened for this. The two tables were
  worked out from the output of FFmpeg for made-up files
- DV: public descriptions, compared with FFmpeg
- DFPWM: its public description. SMPTE 302M: public descriptions. Both were compared with FFmpeg
- G.722: ITU-T G.722, by way of the crate `oxideav-g722`
- G.726: ITU-T G.726, compared with the crate `oxideav-adpcm`
- GSM: ETSI GSM 06.10. How MSN Messenger packs it was worked out from the output of FFmpeg for a real file
- AMR and AMR-WB: 3GPP TS 26.073 and TS 26.173, by way of the crates `amr-nb` and `amr-wb`
- Speex: the source code of libspeex
- G.723.1: the crate `oxideav-g7231`, compared with FFmpeg. How it rounds was worked out from the output of FFmpeg
- G.728: the crate `oxideav-g728`
- G.729: the crates `sipnab-g729` and `oxideav-g729`
- iLBC: RFC 3951, by way of the crate `oxideav-ilbc`, compared with FFmpeg
- LC3: the source code of liblc3
- LDAC: the source code of libldac, the encoder of Sony. The decoder is new and does the opposite. Sony says that its
  [certification](https://www.sony.net/Products/LDAC/aosp/) is needed to use LDAC in products
- SBC: the A2DP specification of Bluetooth, by way of the crate `mini_sbc`
- ADX: public descriptions, compared with FFmpeg
- AHX: public descriptions. The crate `ahx-rs` was only used for its test file
- HCA: the crate `cridecoder`. There is no description by CRI
- ATRAC9: LibAtrac9, by way of the crate `atrac9`
- Cook: the crate `oxideav-cook`. It has no codes for the loudness of the bands and for where the sound is between two
  channels. These and the rest were worked out from the output of FFmpeg for made-up packets
- RealAudio files: public descriptions and real files
- Bink: the description in the crate `mercs2_bink`, compared with FFmpeg
- Smacker: public descriptions, compared with FFmpeg
- DST: the crate `dst-decoder`, which follows the reference decoder of ISO/IEC 14496-3
- The lists of speakers in CAF and AIFF files: Core Audio, compared with FFmpeg

The tables in `src/ac3`, `src/dts` and `src/mp2` were taken from the crates `oxideav-ac3`,
`oxideav-dts` and `oxideav-mp2`, which have them from the standards. Those for Musepack are
from the crate `oxideav-musepack`, except for `src/musepack/old_tables.rs`, which is from libmpcdec, and those in `src/cook/tables.rs`, `src/g722.rs`, `src/g7231/tables.rs`, `src/g728/tables.rs`, `src/g729/tables.rs` and `src/ilbc/tables.rs`
from `oxideav-cook`, `oxideav-g722`, `oxideav-g7231`, `oxideav-g728`, `oxideav-g729` and `oxideav-ilbc`. Those in `src/hca/tables.rs` are from
the crate `cridecoder`. The table of noise for TrueHD is from the crate `truehd`, and
those in `src/amr` are from the crates `amr-nb` and `amr-wb`. Those in `src/speex/tables.rs` are from
libspeex, those in `src/lc3` from liblc3, those in `src/ldac.rs` from libldac, and those in `src/atrac9/tables.rs` from the crate `atrac9`. The two tables in `src/ape/bits.rs` come from Monkey's Audio, and are also in the crate `oxideav-ape`.

MP3 comes from mp3-tracer, which has the same license. The values of its codes were taken from minimp3,
which is available under CC0. The table of its last filter is the one of MP2.

The numbers that only lossless DTS-HD needs are not in these crates. They were worked out from the
sound that FFmpeg decodes: test streams were made for this, and the numbers were calculated from the
result. Those for joining two bands were then completed with the known values of the format. The codes of
WMA Professional were found in the same way.

The tables of WMA Standard were worked out like this too, by the programs in
[tools/wma-standard-tables](tools/wma-standard-tables), which can be run again. Versions of this
project before that had tables from the crate `oxideav-wma`, which says that it extracted them from
Microsoft's own decoder. They were only compared with the new ones at the end. The numbers that files
use are the same, as the format needs them, but those of the filter have more digits now. Three numbers
have no effect on the sound, so they could not be found and were chosen.

Some of the small test files, `back-center.dts`, `back-center-lossless.dts`, `wide.dts`, `wide-7.1.dts` and
`detail-7.1.dts`, are the start of samples from the project dcadec, which are in the public domain. `random-5.1.ape` and
`random-32-bit.ape` are from the crate `oxideav-ape`, and were made with the original encoder. The
files with `objects` in their name were made for this project with the encoder of Dolby, and all others
without it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

If you pass on audio-tracer or a program that contains it, please give credit: keep the copyright line
and the text of the license that you chose. With the Apache License, [NOTICE](NOTICE) belongs to it too.

Some parts and test files are an exception:

- Those in `src/ac3/tables.rs`, `src/ac3/codebooks.rs`, `src/dts`, `src/mp2`, `src/musepack`,
  `src/cook/tables.rs`, `src/g722.rs`, `src/g7231/tables.rs`, `src/g728/tables.rs`, `src/g729/tables.rs` and `src/ilbc/tables.rs`, and the two in `src/ape/bits.rs`, are licensed under the [MIT license of OxideAV](LICENSE-OXIDEAV) only. So
  are the two test files from `oxideav-ape`.
- `src/wavpack/old.rs` is based on the source code of WavPack, and is licensed under its
  [BSD license](LICENSE-WAVPACK) only.
- `src/musepack/old.rs` and `src/musepack/old_tables.rs` are based on libmpcdec, and are licensed under its
  [BSD license](LICENSE-MUSEPACK) only.
- Those in `src/hca/tables.rs` are licensed under the [MIT license of cridecoder](LICENSE-CRIDECODER) only.
- Everything in `src/atrac9` is based on LibAtrac9 and the crate `atrac9`, and is licensed under their
  [MIT license](LICENSE-ATRAC9) only.
- Everything in `src/speex` is based on libspeex, and is licensed under the
  [BSD license of Speex](LICENSE-SPEEX) only.
- The one for noise in `src/truehd/matrix.rs` is licensed under the
  [Apache License, Version 2.0](LICENSE-APACHE) only. So are `src/objects/metadata.rs`,
  `src/objects/renderer.rs`, `src/ac3/objects.rs`, `src/ac3/filter_bank.rs` and
  `src/ac3/object_tables.rs`, and everything in `src/amr`, in `src/lc3`, in `src/ldac.rs` and, apart from the tables, in `src/g729`. See [NOTICE](NOTICE).
