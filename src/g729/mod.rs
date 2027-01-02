//! G.729, a format for calls with 8 kbit/s. The sound has 8 kHz.
//!
//! Packets of Annex A, which most programs make, have the same form. Pauses are those of Annex B. [`G729File`]
//! is for `.g729` files, which only have packets with speech. Packets from calls and other containers are
//! decoded by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("calypso.g729")?;
//! let g729 = audio_tracer::g729::G729File::new(&file);
//! for frame in g729.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod gains;
mod lines;
mod noise;
mod post;
mod tables;

use crate::amr::fixed::*;
use crate::amr::synthesize;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::{BlockDecoder, PcmFile};
use gains::Gains;
use lines::Lines;
use noise::Noise;
use post::PostFilter;
use std::ops::Deref;
use tables::BETWEEN;

/// A `.g729` file in memory, which has one channel with 8 kHz. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct G729File<'a>(PcmFile<'a>);

impl<'a> Deref for G729File<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> G729File<'a> {
    /// These files have no header, so there is nothing to check.
    pub fn new(file: &'a [u8]) -> Self {
        G729File(PcmFile::with_blocks(Decoder::new(), file, None))
    }
}

/// The bytes of a packet with speech, and of one with a pause.
const SPEECH: usize = 10;
const PAUSE: usize = 2;
/// The samples of a packet, and of each of its two halves.
const PACKET: usize = 80;
const PART: usize = 40;
const ORDER: usize = 10;
const FILTER: usize = ORDER + 1;
/// How many samples before a packet are needed for the repetition.
const HISTORY: usize = 154;
/// The longest lag.
const LONGEST: i16 = 143;

/// Decodes packets with one channel.
#[derive(Clone, Debug)]
pub struct Decoder {
    lines: Lines,
    gains: Gains,
    noise: Noise,
    post: PostFilter,
    /// The sound before the filter: first what is known already, then the packet.
    source: [i16; HISTORY + PACKET],
    /// The last samples after the filter.
    memory: [i16; ORDER],
    /// The whole part of the last lag.
    lag: i16,
    /// How much pulses are repeated, with 14 bits for the fraction.
    repeat: i16,
    /// For the pulses of lost packets.
    seed: i16,
    in_pause: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new()
    }
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder {
            lines: Lines::new(),
            gains: Gains::new(),
            noise: Noise::new(),
            post: PostFilter::new(),
            source: [0; HISTORY + PACKET],
            memory: [0; ORDER],
            lag: 60,
            repeat: gains::LEAST_REPEAT,
            seed: 21845,
            in_pause: false,
        }
    }

    /// Samples per second: always 8000.
    pub fn sample_rate(&self) -> u32 {
        8000
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        *self = Decoder::new();
    }

    /// Decodes the packets that were sent together: any number with 10 bytes for 10 milliseconds of speech,
    /// and then perhaps one with 2 bytes for 10 milliseconds of a pause. An empty one is for 10 milliseconds
    /// where nothing was sent, as the pause went on.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let (speech, pause) = packet.split_at(packet.len() / SPEECH * SPEECH);
        if !matches!(pause.len(), 0 | PAUSE) {
            return Err(DecodeError::Invalid("a G.729 packet has the wrong size"));
        }
        let mut samples = Vec::with_capacity(PACKET * (packet.len() / SPEECH + 1));
        for packet in speech.chunks_exact(SPEECH) {
            samples.extend(self.speech(Some(Codes::read(packet)?)));
        }
        if !pause.is_empty() {
            samples.extend(self.pause(noise::Kind::Sent(noise::Codes::read(pause)?)));
        } else if speech.is_empty() {
            samples.extend(self.pause(noise::Kind::NotSent));
        }
        Ok(self.frame(samples))
    }

    /// Makes up 10 milliseconds that got lost.
    pub fn conceal(&mut self) -> Frame {
        let samples = if self.in_pause { self.pause(noise::Kind::Lost) } else { self.speech(None) };
        self.frame(samples.to_vec())
    }

    fn frame(&self, samples: Vec<i32>) -> Frame {
        Frame::from_whole(self.sample_rate(), self.speakers(), &[samples], 16)
    }

    /// Without codes, the packet is lost.
    fn speech(&mut self, codes: Option<Codes>) -> [i32; PACKET] {
        let filters = self.lines.next(codes.as_ref().map(|codes| codes.lines));
        let mut output = [0; PACKET];
        for (half, filter) in filters.iter().enumerate() {
            let start = HISTORY + half * PART;
            let part = codes.as_ref().map(|codes| &codes.parts[half]);
            let (lag, third) = match &codes {
                None => (self.lag, 0),
                Some(codes) if half == 0 && codes.lag_is_wrong => (self.lag, 0),
                Some(codes) if half == 0 => first_lag(codes.parts[0].lag),
                Some(codes) => second_lag(codes.parts[1].lag, self.lag),
            };
            self.lag = if codes.is_some() { lag } else { (lag + 1).min(LONGEST) };
            repeat(&mut self.source, start, lag, third);

            let (places, signs) = match part {
                Some(part) => (part.places, part.signs),
                None => (random(&mut self.seed) as u16, random(&mut self.seed) as u16),
            };
            let mut pulses = pulses(places, signs);
            for i in (lag as usize).min(PART)..PART {
                let again = mul(pulses[i - lag as usize], self.repeat << 1);
                pulses[i] = pulses[i].saturating_add(again);
            }
            let (pitch, loudness) = match part {
                Some(part) => self.gains.next(part.gains, &pulses),
                None => self.gains.lost(),
            };
            self.repeat = pitch.clamp(gains::LEAST_REPEAT, gains::MOST_REPEAT);
            for (sample, &pulse) in self.source[start..start + PART].iter_mut().zip(&pulses) {
                *sample = round(shift(mac(wide(*sample, pitch), pulse, loudness), 1));
            }
            self.finish(half, filter, Some(lag), &mut output);
        }
        self.noise.after_speech(codes.is_some().then(|| &self.source[HISTORY..]));
        self.source.copy_within(PACKET.., 0);
        self.in_pause = false;
        output
    }

    fn pause(&mut self, kind: noise::Kind) -> [i32; PACKET] {
        let filters = self.noise.start(&kind, &mut self.lines, !self.in_pause);
        for half in 0..2 {
            self.noise.part(&mut self.source, HISTORY + half * PART);
        }
        let mut output = [0; PACKET];
        for (half, filter) in filters.iter().enumerate() {
            self.finish(half, filter, None, &mut output);
        }
        if !matches!(kind, noise::Kind::Lost) {
            self.noise.measure(&self.source[HISTORY..]);
        }
        self.source.copy_within(PACKET.., 0);
        self.repeat = gains::LEAST_REPEAT;
        self.in_pause = true;
        output
    }

    /// Filters half a packet. There is no lag in pauses.
    fn finish(
        &mut self,
        half: usize,
        filter: &[i16; FILTER],
        lag: Option<i16>,
        output: &mut [i32; PACKET],
    ) {
        let start = HISTORY + half * PART;
        let mut sound = [0; PART];
        if synthesize(filter, &self.source[start..start + PART], &mut sound, &self.memory) {
            self.source.iter_mut().for_each(|sample| *sample >>= 2);
            synthesize(filter, &self.source[start..start + PART], &mut sound, &self.memory);
        }
        self.memory.copy_from_slice(&sound[PART - ORDER..]);
        let sound = self.post.apply(filter, &sound, lag);
        for (output, sample) in output[half * PART..].iter_mut().zip(sound) {
            *output = sample.into();
        }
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
        SPEECH
    }

    fn samples_in(&self, size: usize) -> usize {
        size / SPEECH * PACKET
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        if packet.len() < SPEECH {
            return Err(DecodeError::Invalid("a G.729 packet is cut off"));
        }
        Decoder::decode(self, packet)
    }
}

/// What is in a packet with speech.
struct Codes {
    lines: [usize; 4],
    lag_is_wrong: bool,
    parts: [Part; 2],
}

#[derive(Default)]
struct Part {
    lag: i16,
    places: u16,
    signs: u16,
    gains: [usize; 2],
}

impl Codes {
    fn read(packet: &[u8]) -> Result<Self> {
        let mut bits = BitReader::new(packet);
        let mut read = |count| bits.bits(count).map(|bits| bits as u16);
        let mut lines = [0; 4];
        for (line, size) in lines.iter_mut().zip([1, 7, 5, 5]) {
            *line = read(size)?.into();
        }
        let mut lag_is_wrong = false;
        let mut parts = [Part::default(), Part::default()];
        for (half, part) in parts.iter_mut().enumerate() {
            let lag = read([8, 5][half])?;
            if half == 0 {
                // One more bit makes the number of ones in the upper six bits odd.
                lag_is_wrong = ((lag >> 2).count_ones() + u32::from(read(1)?)).is_multiple_of(2);
            }
            part.lag = lag as i16;
            part.places = read(13)?;
            part.signs = read(4)?;
            part.gains = [read(3)?.into(), read(4)?.into()];
        }
        Ok(Codes { lines, lag_is_wrong, parts })
    }
}

/// The lag of the first half, and how many thirds to add to it.
fn first_lag(code: i16) -> (i16, i16) {
    if code < 197 {
        let lag = (code + 2) / 3 + 19;
        (lag, code - 3 * lag + 58)
    } else {
        (code - 112, 0)
    }
}

/// The one of the second half, which is near to the first.
fn second_lag(code: i16, first: i16) -> (i16, i16) {
    let least = (first - 5).clamp(20, LONGEST - 9);
    let more = (code + 2) / 3 - 1;
    (least + more, code - 2 - 3 * more)
}

/// Repeats the sound from before. The lag can have thirds of a sample.
fn repeat(source: &mut [i16], start: usize, lag: i16, third: i16) {
    let (lag, shift) = match third {
        0 => (lag, 0),
        1 => (lag + 1, 2),
        _ => (lag, 1),
    };
    for n in start..start + PART {
        let middle = n - lag as usize;
        let sum = (0..10).fold(0, |sum, i| {
            let sum = mac(sum, source[middle - i], BETWEEN[3 * i + shift]);
            mac(sum, source[middle + 1 + i], BETWEEN[3 * i + 3 - shift])
        });
        source[n] = round(sum);
    }
}

/// Four pulses, with 13 bits for the fraction.
fn pulses(places: u16, signs: u16) -> [i16; PART] {
    let places = usize::from(places);
    let mut pulses = [0; PART];
    for (i, pulse) in [
        5 * (places & 7),
        5 * (places >> 3 & 7) + 1,
        5 * (places >> 6 & 7) + 2,
        5 * (places >> 10 & 7) + 3 + (places >> 9 & 1),
    ]
    .into_iter()
    .enumerate()
    {
        pulses[pulse] = if signs >> i & 1 == 1 { 8191 } else { -8192 };
    }
    pulses
}

/// The next number that looks random.
fn random(seed: &mut i16) -> i16 {
    *seed = seed.wrapping_mul(31821).wrapping_add(13849);
    *seed
}
