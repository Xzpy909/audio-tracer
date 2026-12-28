//! Decodes small files and compares the sound.
//!
//! The random files are valid streams with random settings, so that they use every part of a format.

use audio_tracer::{ac3, dts, ogg, vorbis, wav, DecodeError, Frame, Speaker};

type Results = Vec<Result<Frame, DecodeError>>;
type Decode = fn(&[u8]) -> Results;

fn decode_ac3(file: &[u8]) -> Results {
    let mut decoder = ac3::Decoder::new();
    ac3::Ac3Reader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_dts(file: &[u8]) -> Results {
    let mut decoder = dts::Decoder::new();
    dts::DtsReader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_ogg(file: &[u8]) -> Results {
    vorbis::OggFile::new(file).map_or_else(|error| vec![Err(error)], Iterator::collect)
}

fn decode_wav(file: &[u8]) -> Results {
    let decode = || {
        let file = wav::WavFile::new(file)?;
        Ok(file.decoder()?.decode(file.data()))
    };
    vec![decode()]
}

macro_rules! data {
    ($name:literal) => {
        include_bytes!(concat!("data/", $name))
    };
}

/// The files for the tests with damage.
const FILES: [(Decode, &[u8]); 14] = [
    (decode_ac3, data!("random-stereo.ac3")),
    (decode_ac3, data!("random-surround.ac3")),
    (decode_ac3, data!("tones.ac3")),
    (decode_ac3, data!("random-mono.eac3")),
    (decode_ac3, data!("random-stereo.eac3")),
    (decode_ac3, data!("random-surround.eac3")),
    (decode_ac3, data!("random-7.1.eac3")),
    (decode_ac3, data!("tones.eac3")),
    (decode_dts, data!("random-stereo.dts")),
    (decode_dts, data!("random-surround.dts")),
    (decode_dts, data!("random-exact.dts")),
    (decode_dts, data!("tones.dts")),
    (decode_ogg, data!("stereo.ogg")),
    (decode_ogg, data!("tones.ogg")),
];

/// Compares with what FFmpeg made. The limit is for the loudest sample.
fn check(frames: Results, expected: &[u8], limit: f32) {
    let samples: Vec<f32> =
        frames.into_iter().flat_map(|frame| frame.unwrap().to_interleaved()).collect();
    let expected: Vec<f32> =
        expected.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    assert_eq!(samples.len(), expected.len());
    let loudest = expected.iter().fold(0.0f32, |loudest, sample| loudest.max(sample.abs()));
    for (i, (a, b)) in samples.iter().zip(&expected).enumerate() {
        assert!((a - b).abs() <= limit * loudest, "sample {i} is {a} and not {b}");
    }
}

#[test]
fn ac3() {
    check(decode_ac3(data!("random-stereo.ac3")), data!("random-stereo.ac3.f32"), 1e-5);
    check(decode_ac3(data!("random-surround.ac3")), data!("random-surround.ac3.f32"), 1e-5);
}

#[test]
fn eac3() {
    check(decode_ac3(data!("random-mono.eac3")), data!("random-mono.eac3.f32"), 1e-5);
    check(decode_ac3(data!("random-surround.eac3")), data!("random-surround.eac3.f32"), 1e-5);
    // FFmpeg rounds more in the parts that these two use.
    check(decode_ac3(data!("random-stereo.eac3")), data!("random-stereo.eac3.f32"), 5e-4);
    check(decode_ac3(data!("random-7.1.eac3")), data!("random-7.1.eac3.f32"), 2e-3);
}

#[test]
fn dts() {
    check(decode_dts(data!("random-stereo.dts")), data!("random-stereo.dts.f32"), 1e-4);
    check(decode_dts(data!("random-surround.dts")), data!("random-surround.dts.f32"), 1e-4);
    // The filter of FFmpeg is a bit different from the one in the standard.
    check(decode_dts(data!("random-exact.dts")), data!("random-exact.dts.f32"), 5e-4);
}

#[test]
fn vorbis() {
    check(decode_ogg(data!("stereo.ogg")), data!("stereo.ogg.f32"), 1e-6);
}

#[test]
fn wav() {
    let mut file = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    file.extend(44100u32.to_le_bytes());
    file.extend(176400u32.to_le_bytes());
    file.extend(b"\x04\0\x10\0data\x08\0\0\0");
    let samples = [0i16, 16384, -32768, 32767];
    file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    let frame = decode_wav(&file).remove(0).unwrap();
    assert_eq!(frame.sample_rate(), 44100);
    assert_eq!(frame.speakers(), [Speaker::FrontLeft, Speaker::FrontRight]);
    assert_eq!(frame.channels(), [[0.0, -1.0], [0.5, 32767.0 / 32768.0]]);
    assert_eq!(frame.to_i16(), samples);
}

#[test]
fn channels_go_to_their_speakers() {
    use Speaker::*;
    let speakers = [FrontLeft, FrontRight, FrontCenter, LowFrequency, SideLeft, SideRight];
    let back = [FrontLeft, FrontRight, FrontCenter, LowFrequency, BackLeft, BackRight];
    let tones = [300.0, 500.0, 700.0, 60.0, 1100.0, 1300.0];
    for (frames, speakers) in [
        (decode_ac3(data!("tones.ac3")), speakers),
        (decode_ac3(data!("tones.eac3")), speakers),
        (decode_dts(data!("tones.dts")), speakers),
        (decode_ogg(data!("tones.ogg")), back),
    ] {
        let mut channels = vec![Vec::new(); 6];
        for frame in frames.into_iter().map(Result::unwrap) {
            assert_eq!(frame.speakers(), speakers);
            channels.iter_mut().zip(frame.channels()).for_each(|(to, from)| to.extend(from));
        }
        for ((samples, tone), speaker) in channels.iter().zip(tones).zip(speakers) {
            // Without the silence that some formats have at the start
            let samples = &samples[1600..6400];
            let strength = |frequency: f32| {
                let step = 2.0 * std::f32::consts::PI * frequency / 48000.0;
                let part = |f: fn(f32) -> f32| -> f32 {
                    samples.iter().enumerate().map(|(i, s)| s * f(step * i as f32)).sum()
                };
                part(f32::cos).hypot(part(f32::sin)) / 2400.0
            };
            let loudness = tones.map(strength);
            for (other, loudness) in tones.iter().zip(loudness) {
                if *other == tone {
                    // The encoders for DTS and Vorbis change how loud the low tone is.
                    assert!((0.2..0.4).contains(&loudness), "{speaker:?} has {loudness}");
                } else {
                    assert!(loudness < 0.02, "{speaker:?} has {loudness} of {other} Hz");
                }
            }
        }
    }
}

#[test]
fn dts_can_be_packed_in_four_ways() {
    let file: &[u8] = data!("random-surround.dts");
    let expected = decode_dts(file);
    let swap = |file: &[u8]| file.chunks(2).flat_map(|pair| [pair[1], pair[0]]).collect::<Vec<_>>();
    let mut short = Vec::new();
    for packet in dts::DtsReader::new(file) {
        let bits: Vec<u8> = packet
            .unwrap()
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |i| byte >> i & 1))
            .collect();
        for bits in bits.chunks(14) {
            let word =
                (0..14).fold(0, |word: u16, i| word << 1 | u16::from(*bits.get(i).unwrap_or(&0)));
            // The two bits on top are the sign.
            let word = if word & 0x2000 > 0 { word | 0xc000 } else { word };
            short.extend(word.to_be_bytes());
        }
    }
    for packed in [swap(file), swap(&short), short] {
        let frames = decode_dts(&packed);
        assert_eq!(frames.len(), expected.len());
        for (a, b) in frames.iter().zip(&expected) {
            assert_eq!(a.as_ref().unwrap().channels(), b.as_ref().unwrap().channels());
        }
    }
}

/// Whether the last frames are the same, apart from noise that is random.
fn has_same_end(a: &Results, b: &Results) -> bool {
    let end = |frames: &Results| frames.last().unwrap().as_ref().unwrap().to_interleaved();
    let (a, b) = (end(a), end(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.005)
}

#[test]
fn dts_extensions_are_left_out() {
    let file: &[u8] = data!("tones.dts");
    let expected = decode_dts(file);
    let mut extended = Vec::new();
    for packet in dts::DtsReader::new(file) {
        extended.extend(packet.unwrap());
        extended.resize(extended.len().next_multiple_of(4), 0);
        // An extension with 200 bytes: 2 and 1 bits, then 8 bits, and 16 bits for the size
        let start = extended.len();
        extended.extend([0x64, 0x58, 0x20, 0x25, 0]);
        extended.extend((20u32 << 21 | 199 << 5).to_be_bytes());
        extended.resize(start + 200, 0x7f);
    }
    assert!(dts::DtsReader::new(&extended).all(|packet| packet.unwrap().len() > 200));
    let frames = decode_dts(&extended);
    assert_eq!(frames.len(), expected.len());
    for (a, b) in frames.iter().zip(&expected) {
        assert_eq!(a.as_ref().unwrap().channels(), b.as_ref().unwrap().channels());
    }
}

#[test]
fn readers_go_on_after_damage() {
    for (decode, file) in [FILES[2], FILES[7], FILES[11]] {
        let whole = decode(file);
        let middle = file.len() / 2;
        let mut damaged = file.to_vec();
        damaged[middle..middle + 40].fill(0x55);
        assert!(has_same_end(&decode(&damaged), &whole));

        // Bytes that do not belong there
        let mut damaged = file.to_vec();
        damaged.splice(middle..middle, [1, 2, 3, 4, 5]);
        let frames = decode(&damaged);
        assert!(frames.iter().any(Result::is_err));
        assert!(has_same_end(&frames, &whole));
    }
}

#[test]
fn vorbis_goes_on_after_a_lost_packet() {
    let packets: Vec<_> = ogg::OggReader::new(data!("stereo.ogg")).map(Result::unwrap).collect();
    let decode = |lost: usize| -> Results {
        let mut decoder = vorbis::Decoder::new(&packets[0].data, &packets[2].data).unwrap();
        let sound = packets.iter().enumerate().skip(3).filter(|(i, _)| *i != lost);
        sound.map(|(_, packet)| decoder.decode(&packet.data)).collect()
    };
    let whole = decode(0);
    let frames = decode(packets.len() / 2);
    assert_eq!(frames.len(), whole.len() - 1);
    assert!(has_same_end(&frames, &whole));
}

/// Numbers without a pattern.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }
}

/// How often to damage each file. It takes more with `AUDIO_TRACER_ROUNDS`.
fn rounds() -> usize {
    std::env::var("AUDIO_TRACER_ROUNDS").map_or(200, |rounds| rounds.parse().unwrap())
}

/// Where the random numbers start. It can be changed with `AUDIO_TRACER_SEED`.
fn seed() -> u64 {
    std::env::var("AUDIO_TRACER_SEED").map_or(1, |seed| seed.parse().unwrap())
}

#[test]
fn damaged_files_do_not_panic() {
    let mut random = Random(seed());
    for (decode, file) in FILES {
        for _ in 0..rounds() {
            let mut damaged = file.to_vec();
            for _ in 0..=random.below(30) {
                let position = random.below(damaged.len());
                damaged[position] ^= 1 << random.below(8);
            }
            damaged.truncate(damaged.len() - random.below(100));
            for frame in decode(&damaged).into_iter().flatten() {
                assert!(frame.channels().iter().flatten().all(|sample| sample.is_finite()));
            }
        }
    }
}

#[test]
fn random_packets_do_not_panic() {
    let mut random = Random(seed() + 1);
    let packets: Vec<_> = ogg::OggReader::new(data!("stereo.ogg")).map(Result::unwrap).collect();
    let (head, setup) = (packets[0].data.to_vec(), packets[2].data.to_vec());
    for _ in 0..rounds() {
        let mut packet: Vec<u8> = (0..2000).map(|_| random.below(256) as u8).collect();
        let mut head = head.clone();
        let mut setup = setup.clone();
        let position = random.below(head.len());
        head[position] ^= 1 << random.below(8);
        for _ in 0..random.below(3) {
            let position = random.below(setup.len());
            setup[position] = random.below(256) as u8;
        }
        if let Ok(mut decoder) = vorbis::Decoder::new(&head, &setup) {
            for _ in 0..4 {
                packet[0] &= 0xfe;
                let _ = decoder.decode(&packet);
                packet.rotate_left(7);
            }
        }
        let mut decoder = ac3::Decoder::new();
        for (start, version) in [(4, 8 << 3), (4, 16 << 3)] {
            packet[..start].copy_from_slice(&[0x0b, 0x77, 0x03, 0xe7]);
            packet[5] = version | packet[5] & 7;
            let _ = decoder.decode(&packet);
        }
        let mut decoder = dts::Decoder::new();
        for packing in [[0x7f, 0xfe, 0x80, 0x01], [0xfe, 0x7f, 0x01, 0x80]] {
            packet[..4].copy_from_slice(&packing);
            let _ = decoder.decode(&packet);
        }
        let mut file = b"RIFF\0\0\0\0WAVEfmt \x28\0\0\0".to_vec();
        file.extend(&packet[..random.below(100)]);
        let position = 20 + random.below(4);
        file.resize(file.len().max(24), 0);
        file[position] = 0;
        let _ = decode_wav(&file);
    }
}
