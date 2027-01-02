//! G.723.1, a format for calls with 5.3 or 6.3 kbit/s.
//!
//! A packet has 24 or 20 bytes for 240 samples. In pauses, it has 4 bytes or only one.
//! [`WavFile`](crate::wav::WavFile) also takes WAV files with this format.
//!
//! ```
//! let mut decoder = audio_tracer::g7231::Decoder::new();
//! let frame = decoder.decode(&[0; 24])?;
//! assert_eq!(frame.len(), 240);
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```

mod lines;
mod noise;
mod post;
mod tables;

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::low_bits::BitReader;
use crate::pcm::BlockDecoder;
use tables::{LONG_GAINS, MEAN, PULSE_GAINS, PULSE_REPEATS, SHORT_GAINS};

const ORDER: usize = 10;
const PART: usize = 60;
const FRAME: usize = 4 * PART;
/// The longest distance after which the sound repeats itself.
const LONGEST: usize = 142;
/// How much of the sound before is needed.
const PAST: usize = LONGEST + 3;
/// The pitch from which on the pulses do not repeat and more factors exist.
const LONG: usize = PART - 2;

/// Decodes G.723.1 packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    /// The spectrum of the packet before.
    lines: [i16; ORDER],
    /// What was put into the filter before.
    past: [i16; PAST],
    filter: [i16; ORDER],
    post: post::PostFilter,
    noise: noise::Noise,
    loss: Loss,
    /// If the packet before was a pause.
    is_noise: bool,
    /// The spectrum of pauses.
    noise_lines: [i16; ORDER],
    /// The size of the packets in files, which are all as large.
    block: usize,
}

/// What is known for packets that are missing.
#[derive(Clone, Debug)]
struct Loss {
    /// How many packets were lost one after the other.
    lost: usize,
    /// After how many samples the sound repeats itself. 0 for noise.
    pitch: usize,
    gain: i32,
    random: u16,
}

/// The numbers of a packet with sound.
struct Codes {
    is_high: bool,
    lines: u32,
    pitches: [usize; 4],
    gains: [usize; 4],
    is_odd: [bool; 4],
    places: [u32; 4],
    signs: [u32; 4],
}

impl Codes {
    fn read(packet: &[u8]) -> Result<Self> {
        let mut bits = BitReader::new(packet);
        let is_high = bits.bits(2)? == 0;
        let lines = bits.bits(24)?;
        let mut pitches = [0; 4];
        for (i, pitch) in pitches.iter_mut().enumerate() {
            *pitch = bits.bits(if i % 2 == 0 { 7 } else { 2 })? as usize;
        }
        if pitches[0] > 123 || pitches[2] > 123 {
            return Err(DecodeError::Invalid("a wrong pitch in G.723.1"));
        }
        for i in [0, 2] {
            pitches[i] += 18;
            pitches[i + 1] += pitches[i] - 1;
        }
        let mut gains = [0; 4];
        for gain in &mut gains {
            *gain = bits.bits(12)? as usize;
        }
        let mut is_odd = [false; 4];
        for is_odd in &mut is_odd {
            *is_odd = bits.bits(1)? == 1;
        }
        let mut places = [0; 4];
        let mut signs = [0; 4];
        if is_high {
            let mut upper = bits.bits(14)? >> 1;
            for i in [3, 2, 1, 0] {
                let count = 10 - i as u32 % 2;
                places[i] = upper % count;
                upper /= count;
            }
            if upper > 0 {
                return Err(DecodeError::Invalid("wrong places of pulses in G.723.1"));
            }
            for (i, place) in places.iter_mut().enumerate() {
                let size = 16 - 2 * (i as u32 % 2);
                *place = *place << size | bits.bits(size)?;
            }
        } else {
            for place in &mut places {
                *place = bits.bits(12)?;
            }
        }
        for (i, sign) in signs.iter_mut().enumerate() {
            *sign = bits.bits(if is_high { 6 - i as u32 % 2 } else { 4 })?;
        }
        Ok(Codes { is_high, lines, pitches, gains, is_odd, places, signs })
    }

    /// What is put into the filter for a part.
    fn excitation(&self, i: usize, past: &[i16; PAST]) -> Result<[i16; PART]> {
        let first_pitch = self.pitches[i & 2];
        let is_short = self.is_high && first_pitch < LONG;
        let code = self.gains[i] & if is_short { 0x7ff } else { 0xfff };
        let (row, gain) = (code / 24, PULSE_GAINS[code % 24]);
        let factors = if is_short { SHORT_GAINS.get(row) } else { LONG_GAINS.get(row) };
        let factors = factors.ok_or(DecodeError::Invalid("a wrong strength in G.723.1"))?;

        let mut pulses = [0i32; PART];
        let gain = i32::from(gain);
        let odd = usize::from(self.is_odd[i]);
        if self.is_high {
            let count = 6 - i % 2;
            let step = if is_short && self.gains[i] & 0x800 != 0 { first_pitch } else { PART };
            let places = places(self.places[i], count)?;
            for (k, &place) in places[..count].iter().enumerate() {
                let is_negative = self.signs[i] >> (count - 1 - k) & 1 == 1;
                for pulse in pulses.iter_mut().skip(2 * place + odd).step_by(step) {
                    *pulse += if is_negative { -gain } else { gain };
                }
            }
        } else {
            for k in 0..4 {
                let place = (self.places[i] >> (3 * k) & 7) as usize;
                if let Some(pulse) = pulses.get_mut(8 * place + 2 * k + odd) {
                    *pulse = if self.signs[i] >> k & 1 == 1 { gain } else { -gain };
                }
            }
            let (longer, factor) = PULSE_REPEATS[row];
            let distance = self.pitches[i].saturating_add_signed(longer.into());
            if distance < LONG {
                for k in distance..PART {
                    pulses[k] += (pulses[k - distance] * i32::from(factor)) >> 15;
                }
            }
        }
        let repeated = repeated(past, self.pitches[i], factors);
        Ok(std::array::from_fn(|k| limited(2 * pulses[k] + i32::from(repeated[k]))))
    }
}

impl Loss {
    /// Finds out what the sound of a packet was like.
    fn learn(&mut self, codes: &Codes, input: &[i16; PAST + FRAME]) {
        self.lost = 0;
        let gain = |i: usize| i32::from(PULSE_GAINS[codes.gains[i] % 24]);
        self.gain = gain(2) + gain(3);
        let last = &input[PAST + FRAME / 2..];
        let product = |distance: usize| -> i64 {
            let before = &input[PAST + FRAME / 2 - distance..];
            last.iter().zip(before).map(|(&a, &b)| i64::from(a) * i64::from(b)).sum()
        };
        let center = codes.pitches[2];
        let pitch = (center - 3..=center + 3).max_by_key(|&pitch| product(pitch)).unwrap();
        let before = &input[PAST + FRAME / 2 - pitch..][..FRAME / 2];
        let energy = |x: &[i16]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        let similar = product(pitch).max(0) as f64;
        let is_similar = similar * similar * 8.0 > energy(last) * energy(before);
        self.pitch = if is_similar { pitch } else { 0 };
    }

    /// Makes up the sound of a packet, which gets quieter and is silent after three.
    fn run(&mut self, input: &mut [i16; PAST + FRAME]) {
        self.lost += 1;
        if self.lost > 3 {
            return;
        }
        if self.pitch > 0 {
            let pattern: Vec<i16> = input[PAST - self.pitch..PAST].to_vec();
            for (sample, &pattern) in input[PAST..].iter_mut().zip(pattern.iter().cycle()) {
                *sample = ((i32::from(pattern) * 3) >> 2) as i16;
            }
        } else {
            self.gain = (self.gain * 3) >> 2;
            for sample in &mut input[PAST..] {
                self.random = self.random.wrapping_mul(521).wrapping_add(259);
                *sample = ((self.gain * i32::from(self.random as i16)) >> 15) as i16;
            }
        }
    }
}

/// Where the pulses are, which are stored as the number of the combination.
fn places(mut code: u32, count: usize) -> Result<[usize; 6]> {
    /// In how many ways this many pulses fit into this many places.
    fn ways(places: usize, pulses: usize) -> u32 {
        (0..pulses).fold(1, |ways, i| ways * (places - i.min(places)) as u32 / (i as u32 + 1))
    }
    let mut result = [0; 6];
    let mut place = 0;
    for (i, result) in result[..count].iter_mut().enumerate() {
        loop {
            if place == 30 {
                return Err(DecodeError::Invalid("wrong places of pulses in G.723.1"));
            }
            let ways = ways(29 - place, count - 1 - i);
            place += 1;
            if code < ways {
                break;
            }
            code -= ways;
        }
        *result = place - 1;
    }
    Ok(result)
}

/// The sound before repeated with five factors.
fn repeated(past: &[i16; PAST], pitch: usize, factors: &[i16; 5]) -> [i16; PART] {
    let start = PAST - pitch;
    let mut source = [0; PART + 4];
    source[..2].copy_from_slice(&past[start - 2..start]);
    for (i, value) in source[2..].iter_mut().enumerate() {
        *value = past[start + i % pitch];
    }
    std::array::from_fn(|i| {
        let sum = source[i..].iter().zip(factors).map(|(&a, &b)| i32::from(a) * i32::from(b));
        let sum = sum.fold(0i32, |sum, x| sum.saturating_add(2 * x));
        rounded(sum.saturating_mul(2))
    })
}

fn limited(value: i32) -> i16 {
    value.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

/// Takes the upper 16 bits.
fn rounded(value: i32) -> i16 {
    (value.saturating_add(0x8000) >> 16) as i16
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder {
            lines: MEAN,
            past: [0; PAST],
            filter: [0; ORDER],
            post: post::PostFilter::new(),
            noise: noise::Noise::new(),
            loss: Loss { lost: 0, pitch: 0, gain: 0, random: 12345 },
            is_noise: true,
            noise_lines: MEAN,
            block: 24,
        }
    }

    /// For a file with packets of 24 or 20 bytes.
    pub(crate) fn with_block(block: usize) -> Self {
        Decoder { block, ..Self::new() }
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        8000
    }

    /// There is one channel.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// Forgets the packets before. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        *self = Self::with_block(self.block);
    }

    /// The size of the part with 240 samples that starts with this byte.
    fn size(first: u8) -> usize {
        [24, 20, 4, 1][usize::from(first & 3)]
    }

    /// Decodes a packet, which can have more than one part with 240 samples.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let mut samples = Vec::new();
        let mut rest = packet;
        while let Some(&first) = rest.first() {
            let part = rest
                .split_at_checked(Self::size(first))
                .ok_or(DecodeError::Invalid("a G.723.1 packet is too short"))?;
            rest = part.1;
            self.decode_part(part.0, &mut samples)?;
        }
        let samples = samples.into_iter().map(|x| f32::from(x) / 32768.0).collect();
        Ok(Frame::new(8000, self.speakers(), vec![samples]))
    }

    /// Makes up the 240 samples of a lost packet.
    pub fn conceal(&mut self) -> Frame {
        let mut samples = Vec::new();
        let _ = self.decode_part(&[], &mut samples);
        let samples = samples.into_iter().map(|x| f32::from(x) / 32768.0).collect();
        Frame::new(8000, self.speakers(), vec![samples])
    }

    fn decode_part(&mut self, packet: &[u8], samples: &mut Vec<i16>) -> Result<()> {
        let mut input = [0; PAST + FRAME];
        input[..PAST].copy_from_slice(&self.past);
        let mut codes = None;
        let lines;
        if packet.len() > 4 {
            let new = Codes::read(packet)?;
            let mut past = self.past;
            for i in 0..4 {
                let part = new.excitation(i, &past)?;
                let start = PAST + i * PART;
                input[start..start + PART].copy_from_slice(&part);
                past.copy_from_slice(&input[(i + 1) * PART..][..PAST]);
            }
            lines = lines::decode(new.lines, &self.lines);
            self.loss.learn(&new, &input);
            codes = Some(new);
            self.noise.restart();
            self.is_noise = false;
        } else if packet.is_empty() && !self.is_noise {
            self.loss.run(&mut input);
            lines = lines::guessed(&self.lines);
        } else {
            if let Some(packet) = packet.first_chunk::<4>() {
                let code = u32::from_le_bytes(*packet) >> 2;
                self.noise.set(code >> 24);
                self.noise_lines = lines::decode(code & 0xff_ffff, &self.lines);
            } else if !self.is_noise {
                self.noise.mute();
            }
            lines = self.noise_lines;
            self.noise.run(&mut input, !self.is_noise);
            self.is_noise = true;
        }
        self.past.copy_from_slice(&input[FRAME..]);
        for i in 0..4 {
            let filter = lines::filter(&lines::between(&self.lines, &lines, i));
            let mut part = *input[PAST + i * PART..].first_chunk::<PART>().unwrap();
            if let Some(codes) = codes.as_ref() {
                part = post::clearer(&input, i, codes.pitches[i & 2], codes.is_high);
            }
            for sample in &mut part {
                let sum = self.filter.iter().zip(&filter);
                let sum = sum.fold(i32::from(*sample) << 13, |sum, (&a, &b)| {
                    sum.saturating_add(2 * i32::from(a) * i32::from(b))
                });
                *sample = rounded(sum.saturating_mul(4));
                self.filter.copy_within(..ORDER - 1, 1);
                self.filter[0] = *sample;
            }
            self.post.run(&filter, &mut part);
            samples.extend(part);
        }
        self.lines = lines;
        Ok(())
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        8000
    }

    fn speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn stored_speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn block(&self) -> usize {
        self.block
    }

    fn samples_in(&self, size: usize) -> usize {
        size / self.block * FRAME
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        // Smaller packets, as in pauses, are filled up
        let size = packet.first().map_or(0, |&first| Self::size(first));
        Decoder::decode(self, &packet[..size.min(packet.len())])
    }
}
