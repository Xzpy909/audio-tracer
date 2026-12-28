//! Plays small MP3 files, whole and in part, and compares them with the signals they were made from.
//! The comparison with FFmpeg and the tests with random damage are in `decode.rs`.

use audio_tracer::mp3::{Decoder, Mp3File};
use audio_tracer::{DecodeError, Frame, Speaker};

struct Sample {
    name: &'static str,
    data: &'static [u8],
    sample_rate: u32,
    /// The original signal of each channel at a time in seconds.
    signals: &'static [fn(f64) -> f64],
}

macro_rules! sample {
    ($name:literal, $rate:literal, $signals:expr) => {
        Sample {
            name: $name,
            data: include_bytes!(concat!("data/", $name, ".mp3")),
            sample_rate: $rate,
            signals: $signals,
        }
    };
}

/// Half a second each, encoded with LAME.
const SAMPLES: [Sample; 5] = [
    sample!("stereo_44100", 44100, &[pulses, high_tone]),
    sample!("joint_48000", 48000, &[tone, |t| tone(t) + high_tone(t) / 4.0]),
    sample!("stereo_22050", 22050, &[pulses, high_tone]),
    sample!("mono_32000", 32000, &[pulses]),
    sample!("mono_8000", 8000, &[pulses]),
];

const STEREO: &[u8] = SAMPLES[0].data;
const MONO: &[u8] = SAMPLES[3].data;

/// The size of each frame in `MONO`, which has 32 kHz and 64 kbit/s. The first one has no sound.
const MONO_FRAME: usize = 288;

/// The samples that the encoder and the decoder add at the start.
const MONO_SKIP: usize = 1105;

fn tone(time: f64) -> f64 {
    0.4 * (std::f64::consts::TAU * 440.0 * time).sin()
}

fn high_tone(time: f64) -> f64 {
    0.2 * (std::f64::consts::TAU * 1000.0 * time).sin()
}

/// The sudden starts and ends make the encoder use short blocks.
fn pulses(time: f64) -> f64 {
    if (time * 20.0) as u32 % 2 == 1 {
        tone(time)
    } else {
        0.0
    }
}

/// The samples of a file and its errors.
fn play(frames: impl Iterator<Item = Result<Frame, DecodeError>>) -> (Vec<f32>, Vec<DecodeError>) {
    let (mut samples, mut errors) = (Vec::new(), Vec::new());
    for frame in frames {
        match frame {
            Ok(frame) => samples.extend(frame.to_interleaved()),
            Err(error) => errors.push(error),
        }
    }
    (samples, errors)
}

/// The samples of a file without damage.
fn decode(file: &[u8]) -> Vec<f32> {
    let (samples, errors) = play(Mp3File::new(file).unwrap().frames());
    assert_eq!(errors, []);
    samples
}

/// Where the first frame of a sample file starts, after the ID3 tag.
fn first_frame(file: &[u8]) -> usize {
    file.windows(2).position(|bytes| bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0).unwrap()
}

#[test]
fn sound_is_close_to_the_original() {
    for sample in &SAMPLES {
        let file = Mp3File::new(sample.data).unwrap();
        let channels = sample.signals.len();
        assert_eq!(file.sample_rate(), sample.sample_rate);
        assert_eq!(file.speakers().len(), channels);
        // The samples that the encoder added are gone.
        assert_eq!(file.len(), u64::from(sample.sample_rate / 2));
        let samples = decode(sample.data);
        assert_eq!(samples.len() as u64, file.len() * channels as u64);

        for (channel, signal) in sample.signals.iter().enumerate() {
            let (mut power, mut noise) = (0.0, 0.0);
            for (i, &decoded) in samples.iter().skip(channel).step_by(channels).enumerate() {
                let original = signal(i as f64 / f64::from(sample.sample_rate));
                power += original.powi(2);
                noise += (f64::from(decoded) - original).powi(2);
            }
            let decibels = 10.0 * (power / noise).log10();
            assert!(decibels > 20.0, "{} {channel}: {decibels}", sample.name);
        }
    }
    assert_eq!(Mp3File::new(MONO).unwrap().bit_rate(), 64000);
}

#[test]
fn other_data_around_the_sound_is_left_out() {
    let expected = decode(STEREO);
    // A tag whose picture has something like a header in it
    let mut tagged = b"ID3\x04\0\0\0\0\x01\x00".to_vec();
    tagged.extend([0xff, 0xfb, 0x92, 0x64].repeat(32));
    tagged.extend(STEREO);
    tagged.extend(b"TAG");
    tagged.extend([b' '; 125]);
    assert_eq!(decode(&tagged), expected);

    let mut other = vec![0; 1000];
    other.extend([0xff; 5]);
    other.extend(STEREO);
    other.extend([0; 1000]);
    assert_eq!(decode(&other), expected);
}

#[test]
fn free_format_gives_the_same_sound() {
    let mut free = MONO[first_frame(MONO)..].to_vec();
    for frame in free.chunks_exact_mut(MONO_FRAME) {
        assert_eq!(frame[..2], [0xff, 0xfb]);
        frame[2] &= 0x0f;
    }
    assert_eq!(decode(&free), decode(MONO));
}

#[test]
fn other_files_are_an_error() {
    let text = b"Whiplash, Moonforge and Calypso".repeat(100);
    let tag = b"ID3\x04\0\0\x7f\x7f\x7f\x7f";
    for data in [&[][..], &[0xff], &[0xff; 5000], &[0; 5000], &text, tag] {
        assert!(matches!(Mp3File::new(data), Err(DecodeError::Invalid(_))));
    }
}

#[test]
fn sound_is_the_same_from_any_place() {
    for sample in &SAMPLES {
        let expected = decode(sample.data);
        let channels = sample.signals.len();
        let file = Mp3File::new(sample.data).unwrap();
        for start in (0..file.len()).step_by(97) {
            let frame = file.frames_from(start).next().unwrap().unwrap();
            let expected = &expected[start as usize * channels..][..frame.len() * channels];
            assert!(frame.to_interleaved() == expected, "{} at {start}", sample.name);
        }
        let (rest, errors) = play(file.frames_from(3000));
        assert!(rest == expected[3000 * channels..] && errors.is_empty());
        for end in [file.len(), u64::MAX] {
            assert!(file.frames_from(end).next().is_none());
        }
    }
}

#[test]
fn packets_give_the_same_as_the_file() {
    let expected = decode(MONO);
    let mut decoder = Decoder::new();
    let packets = MONO[first_frame(MONO)..].chunks_exact(MONO_FRAME).skip(1);
    let (samples, errors) = play(packets.map(|packet| decoder.decode(packet)));
    assert_eq!(errors, []);
    assert!(samples[MONO_SKIP..][..expected.len()] == expected);
}

#[test]
fn packets_can_change_their_channels() {
    let mono = &MONO[first_frame(MONO)..][5 * MONO_FRAME..][..MONO_FRAME];
    let stereo = &STEREO[first_frame(STEREO)..];
    let mut decoder = Decoder::new();
    assert_eq!(decoder.decode(mono).unwrap().speakers(), [Speaker::FrontCenter]);
    let frame = decoder.decode(stereo).unwrap();
    assert_eq!((frame.speakers().len(), frame.len()), (2, 1152));
    assert_eq!(decoder.decode(mono).unwrap().speakers().len(), 1);
}

#[test]
fn packets_that_are_damaged_give_an_error() {
    let packet = &MONO[first_frame(MONO)..][5 * MONO_FRAME..][..MONO_FRAME];
    let mut decoder = Decoder::new();
    assert!(decoder.decode(&packet[..100]).is_err());
    assert!(decoder.decode(&[]).is_err());
    // MP2
    assert!(decoder.decode(&[0xff, 0xfd, 0x92, 0x64]).is_err());
    // The number of lines, which is after 9 + 5 + 4 + 12 bits, is too large.
    let mut damaged = packet.to_vec();
    damaged[4 + 3] |= 3;
    damaged[4 + 4] |= 0xfe;
    decoder.reset();
    assert!(decoder.decode(&damaged).is_err());
    assert!(decoder.decode(packet).is_ok());
}

#[test]
fn a_damaged_frame_keeps_the_rest() {
    let expected = decode(MONO);
    let missing = 5;
    let mut damaged = MONO.to_vec();
    damaged[first_frame(MONO) + MONO_FRAME * (1 + missing)] = 0;
    let (samples, errors) = play(Mp3File::new(&damaged).unwrap().frames());
    assert_eq!(errors.len(), 1);

    let before = 1152 * missing - MONO_SKIP;
    assert!(samples[..before] == expected[..before]);
    // The next frames can miss a part of their data.
    let after = before + 1152 * 3;
    let end = expected.len() - 1152;
    assert!(end > after + 1152);
    assert!(samples[before..after].iter().all(|sample| sample.abs() < 0.5));
    assert!(samples[after..end] == expected[after + 1152..]);
}

#[test]
fn damage_inside_a_frame_keeps_the_length() {
    let mut damaged = MONO.to_vec();
    let side_info = first_frame(MONO) + 6 * MONO_FRAME + 4;
    damaged[side_info + 3] |= 3;
    damaged[side_info + 4] |= 0xfe;
    let file = Mp3File::new(&damaged).unwrap();
    let (samples, errors) = play(file.frames());
    assert_eq!(errors.len(), 1);
    assert_eq!(samples.len() as u64, file.len());
    assert_eq!(file.len(), Mp3File::new(MONO).unwrap().len());
}

#[test]
fn a_file_that_is_cut_off_plays_up_to_there() {
    let expected = decode(STEREO);
    let (samples, errors) = play(Mp3File::new(&STEREO[..STEREO.len() / 2]).unwrap().frames());
    assert!(samples.len() > expected.len() / 4);
    assert!(samples == expected[..samples.len()]);
    assert_eq!(errors.len(), 1);
}

#[test]
fn a_missing_start_is_silent() {
    // Without the first frames, the next ones can miss a part of their data, but the length stays.
    let file = SAMPLES[2].data;
    let file = Mp3File::new(&file[first_frame(file) + 1000..]).unwrap();
    let (samples, errors) = play(file.frames());
    assert_eq!(errors, []);
    assert_eq!(samples.len() as u64, file.len() * 2);
    assert!(samples.iter().all(|sample| sample.abs() < 1.0));
}
