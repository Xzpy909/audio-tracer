//! G.728, a format for calls with a very short delay, also known as LD-CELP.
//!
//! In packets from other containers, 5 bytes have 20 samples. [`WavFile`](crate::wav::WavFile) also takes
//! WAV files with this format.
//!
//! ```
//! let mut decoder = audio_tracer::g728::Decoder::new();
//! let frame = decoder.decode(&[0; 20])?;
//! assert_eq!(frame.len(), 80);
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```

mod adapt;
mod post;
mod tables;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::BlockDecoder;
use adapt::{solve, History};
use post::PostFilter;
use tables::{LOUDNESS_WINDOW, SHAPES, SOUND_WINDOW};

/// The samples that have a code.
const PART: usize = 5;
/// The samples after which the filters change.
const CYCLE: usize = 4 * PART;
/// The bytes of a cycle.
const BYTES: usize = 5;
/// The factors of the filter.
const ORDER: usize = 50;
/// The factors of the one for the loudness.
const LOUD_ORDER: usize = 10;

/// The loudness of silence, in decibels below the usual one.
const SILENT: f64 = -32.0;

/// Decodes G.728 packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    /// The sound before the filter that makes it clearer, with the newest sample last.
    sound: [f64; ORDER],
    history: History<ORDER>,
    /// How the next sample follows from those before. The newest sample has the first factor.
    solution: [f64; ORDER + 1],
    /// Whether the last sound had a solution.
    is_solved: bool,
    filter: [f64; ORDER + 1],

    /// What was put into the filter, with the newest sample last.
    added: [f64; 145],
    loud_history: History<LOUD_ORDER>,
    /// The loudness of the last parts in decibels, with the newest one last.
    loud: [f64; LOUD_ORDER],
    loud_filter: [f64; LOUD_ORDER + 1],

    post: PostFilter,
    loss: Loss,
}

/// What is known for packets that are missing.
#[derive(Clone, Debug)]
struct Loss {
    /// How many cycles are missing in a row.
    lost: usize,
    /// For how many cycles the sound can not get much louder.
    careful: usize,
    /// The last loudness in decibels.
    last: f64,
    /// How much the last sound repeats itself, and after how many samples.
    repetition: (f64, usize),
    /// The same for the sound that is made up. Noise has none.
    repeat: Option<usize>,
    factor: f64,
    loudness: f64,
    random: u32,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        let mut filter = [0.0; ORDER + 1];
        filter[0] = 1.0;
        let mut loud_filter = [0.0; LOUD_ORDER + 1];
        loud_filter[..2].copy_from_slice(&[1.0, -1.0]);
        Decoder {
            sound: [0.0; ORDER],
            history: History::new(&SOUND_WINDOW),
            solution: filter,
            is_solved: false,
            filter,
            added: [0.0; 145],
            loud_history: History::new(&LOUDNESS_WINDOW),
            loud: [SILENT; LOUD_ORDER],
            loud_filter,
            post: PostFilter::new(),
            loss: Loss {
                lost: 0,
                careful: 0,
                last: SILENT,
                repetition: (0.0, 0),
                repeat: None,
                factor: 0.0,
                loudness: 0.0,
                random: 0x1234_5678,
            },
        }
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
        *self = Self::new();
    }

    /// Decodes a packet of any length. The number of bytes is a multiple of 5.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        if !packet.len().is_multiple_of(BYTES) {
            return Err(DecodeError::Invalid("a G.728 packet has the wrong size"));
        }
        let mut bits = BitReader::new(packet);
        let mut samples = Vec::with_capacity(packet.len() / BYTES * CYCLE);
        for _ in 0..packet.len() / BYTES {
            let mut codes = [0; 4];
            for code in &mut codes {
                *code = bits.size(10)?;
            }
            self.decode_cycle(Some(codes), &mut samples);
        }
        Ok(Frame::new(8000, self.speakers(), vec![samples]))
    }

    /// Makes up the sound of a lost packet with this many bytes.
    pub fn conceal(&mut self, bytes: usize) -> Frame {
        let mut samples = Vec::new();
        (0..bytes / BYTES).for_each(|_| self.decode_cycle(None, &mut samples));
        Frame::new(8000, self.speakers(), vec![samples])
    }

    /// Decodes 20 samples. Without codes, they are made up.
    fn decode_cycle(&mut self, codes: Option<[usize; 4]>, samples: &mut Vec<f32>) {
        let was_lost = self.loss.lost > 0;
        let is_step = self.loss.start(codes.is_none(), &self.added);
        self.post.change();
        let mut cycle = [0.0; CYCLE];
        let mut louds = [0.0; 4];
        for (i, part) in cycle.chunks_exact_mut(PART).enumerate() {
            if i == 2 {
                if codes.is_none() {
                    if is_step {
                        self.fade_filter();
                    }
                } else if self.is_solved {
                    self.filter = widened(&self.solution, 253.0 / 256.0);
                }
            }

            // The loudness of the part before
            let before = self.added.last_chunk::<PART>().unwrap();
            let energy = before.iter().map(|x| x * x).sum::<f64>() / PART as f64;
            let energy = 10.0 * energy.max(1.0).log10();
            self.loud.copy_within(1.., 0);
            self.loud[LOUD_ORDER - 1] = energy + SILENT;
            if i == 1 {
                louds.copy_from_slice(self.loud.last_chunk::<4>().unwrap());
                let products = self.loud_history.add(&louds);
                if let Some(solution) =
                    products.filter(|_| codes.is_some()).and_then(|products| solve(&products))
                {
                    self.loud_filter = widened(&solution, 29.0 / 32.0);
                }
            }
            if if i == 0 { was_lost } else { codes.is_none() } {
                self.loss.last = energy;
            }

            let new: [f64; PART] = match codes {
                Some(codes) => {
                    let gain = self.next_gain();
                    const GAINS: [f64; 4] = [0.515625, 0.90234375, 1.579101563, 2.763427734];
                    let code = codes[i];
                    let gain = if code & 4 == 0 { gain } else { -gain } * GAINS[code % 4] / 2048.0;
                    SHAPES[code >> 3].map(|x| gain * f64::from(x))
                }
                None => self.loss.make_up(&self.added),
            };
            self.added.copy_within(PART.., 0);
            *self.added.last_chunk_mut().unwrap() = new;
            self.run_filter(&new, part);

            let output = self.post.run(part, i, |beta, period| {
                if codes.is_some() {
                    self.loss.repetition = (beta, period);
                }
            });
            samples.extend(output.map(|sample| (sample / 4096.0) as f32));
        }
        self.adapt(&cycle, codes.is_none());
    }

    /// The factor for the next part, which follows from how loud the ones before were.
    fn next_gain(&mut self) -> f64 {
        let past = self.loud.iter().rev().zip(&self.loud_filter[1..]);
        let mut gain = -SILENT - past.map(|(a, b)| a * b).sum::<f64>();
        gain = gain.clamp(0.0, 60.0);
        if self.loss.careful > 0 {
            gain = gain.min(self.loss.last + 2.0);
        }
        self.loss.last = gain;
        10f64.powf(gain / 20.0)
    }

    fn run_filter(&mut self, input: &[f64; PART], output: &mut [f64]) {
        let mut sound = [0.0; ORDER + PART];
        sound[..ORDER].copy_from_slice(&self.sound);
        for (i, sample) in input.iter().enumerate() {
            let past = sound[i..ORDER + i].iter().rev().zip(&self.filter[1..]);
            sound[ORDER + i] = sample - past.map(|(a, b)| a * b).sum::<f64>();
        }
        // The limit is only for what comes after this part
        for (sample, output) in sound[ORDER..].iter_mut().zip(output) {
            *sample = sample.clamp(-4095.0, 4095.0);
            *output = *sample;
        }
        self.sound.copy_from_slice(&sound[PART..]);
    }

    /// Finds the filters that fit the last sound.
    fn adapt(&mut self, cycle: &[f64; CYCLE], is_lost: bool) {
        let Some(products) = self.history.add(cycle) else {
            self.is_solved = false;
            return;
        };
        let short: [f64; post::ORDER + 1] = std::array::from_fn(|i| products[i]);
        let short_solution = solve(&short);
        self.is_solved = false;
        if is_lost {
            // Only the first factors are found out now
            if let Some(solution) = &short_solution {
                self.solution[..solution.len()].copy_from_slice(solution);
                self.is_solved = true;
            }
        } else if let Some(solution) = solve(&products) {
            self.solution = solution;
            self.is_solved = true;
        }
        if let Some(solution) = short_solution.filter(|_| self.is_solved) {
            self.post.set(solution, -products[1] / products[0]);
        }
    }

    /// Makes the filter weaker if more and more packets are missing.
    fn fade_filter(&mut self) {
        if self.loss.lost == 1 && self.is_solved {
            self.filter = self.solution;
        }
        let mut factor = 1.0;
        for value in &mut self.filter {
            *value *= factor;
            factor *= 0.97;
        }
    }
}

/// Makes the peaks of a filter wider. The factors are rounded like in the standard.
fn widened<const N: usize>(filter: &[f64; N], width: f64) -> [f64; N] {
    std::array::from_fn(|i| filter[i] * (width.powi(i as i32) * 16384.0).round() / 16384.0)
}

impl Loss {
    /// Starts the next cycle. Gives whether the made up sound changes now.
    fn start(&mut self, is_lost: bool, added: &[f64; 145]) -> bool {
        if self.lost == 0 {
            self.careful = self.careful.saturating_sub(1);
        }
        if !is_lost {
            self.careful = (self.careful + self.lost).min(16);
            self.lost = 0;
            return false;
        }
        self.lost += 1;
        if self.lost == 1 {
            let (strength, period) = self.repetition;
            self.repeat = (strength > 0.6 / 1.4).then_some(period.clamp(PART, 140));
            self.loudness = added[added.len() - 40..].iter().map(|x| x.abs()).sum::<f64>() / 8.0;
        }
        if self.lost % 4 != 1 {
            return false;
        }
        let time = self.lost / 4;
        self.factor = match self.repeat {
            Some(_) => [0.8, 0.8, 0.6, 0.4, 0.2].get(time).copied().unwrap_or(0.0),
            None => {
                self.loudness * [1.0, 1.0, 0.8, 0.6, 0.4, 0.2].get(time).copied().unwrap_or(0.0)
            }
        };
        true
    }

    /// Repeats a part of what was put into the filter before.
    fn make_up(&mut self, added: &[f64; 145]) -> [f64; PART] {
        let copy = |back: usize| -> [f64; PART] { std::array::from_fn(|i| added[145 - back + i]) };
        if let Some(period) = self.repeat {
            return copy(period).map(|x| x * self.factor);
        }
        self.random = self.random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let part = copy(PART + (self.random >> 16) as usize % 136);
        let size = part.iter().map(|x| x.abs()).sum::<f64>();
        part.map(|x| x * self.factor / if size == 0.0 { 1.0 } else { size })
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
        40 * BYTES
    }

    fn samples_in(&self, size: usize) -> usize {
        size / BYTES * CYCLE
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        // The end of a file can be cut off
        Decoder::decode(self, &packet[..packet.len() / BYTES * BYTES])
    }
}
