//! G.722, which is used for calls with wider sound than usual.
//!
//! [`G722File`] is for `.g722` files. WAV files with G.722 are read by [`wav`](crate::wav), and packets
//! from other containers by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("calypso.g722")?;
//! let g722 = audio_tracer::g722::G722File::new(&file);
//! for frame in g722.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::{BlockDecoder, PcmFile};
use std::ops::Deref;

/// A `.g722` file in memory, which has one channel with 16 kHz. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct G722File<'a>(PcmFile<'a>);

impl<'a> Deref for G722File<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> G722File<'a> {
    /// Takes a file with 64 kbit/s. There is nothing in it that could be checked.
    pub fn new(file: &'a [u8]) -> Self {
        G722File(PcmFile::with_blocks(Decoder::new(16000), file, None))
    }
}

/// The bytes that are decoded at once in files.
const BLOCK: usize = 1024;

/// Decodes packets with one channel. Each byte has two samples.
#[derive(Clone, Debug)]
pub struct Decoder {
    sample_rate: u32,
    low_bits: u32,
    low: Band,
    high: Band,
    /// The sums and differences of the two bands, for the filter.
    sums: [i32; 12],
    differences: [i32; 12],
}

impl Decoder {
    /// Makes a decoder for 64 kbit/s. The sample rate is always 16000, unless a file says something else.
    pub fn new(sample_rate: u32) -> Self {
        Decoder {
            sample_rate,
            low_bits: 6,
            low: Band::new(32),
            high: Band::new(8),
            sums: [0; 12],
            differences: [0; 12],
        }
    }

    /// Leaves out the lowest bits of each byte, as some streams have other data there: one bit for
    /// 56 kbit/s, and two for 48 kbit/s. More than two are not possible.
    pub fn with_data_bits(sample_rate: u32, data_bits: u32) -> Result<Self> {
        if data_bits > 2 {
            return Err(DecodeError::Unsupported("G.722 with this bitrate"));
        }
        Ok(Decoder { low_bits: 6 - data_bits, ..Decoder::new(sample_rate) })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        *self = Decoder { low_bits: self.low_bits, ..Decoder::new(self.sample_rate) };
    }

    /// Decodes a packet of any size.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let samples = packet.iter().flat_map(|&byte| self.next(byte)).collect();
        Ok(Frame::from_whole(self.sample_rate, self.speakers(), &[samples], 16))
    }

    fn next(&mut self, byte: u8) -> [i32; 2] {
        // The low band goes on with four bits, so that it does not matter if the others are there.
        let code = usize::from(byte & 63);
        let coarse = low_size(code >> 2, 4);
        let fine = low_size(code >> (6 - self.low_bits), self.low_bits);
        let low = (self.low.prediction + scale(self.low.step, fine)).clamp(-0x4000, 0x3fff);
        self.low.update(scale(self.low.step, coarse));
        let growth = [3042, 1198, 538, 334, 172, 58, -30, -60];
        // From the lowest to the highest size, and the lowest one is also the last negative code.
        let place = match code >> 2 {
            0 => 7,
            code @ 1..8 => code - 1,
            code => code - 8,
        };
        self.low.follow(growth[place], 18432, 8);

        let (size, growth) =
            [(-926, 798), (-202, -214), (926, 798), (202, -214)][usize::from(byte >> 6)];
        let change = scale(self.high.step, size);
        let high = (self.high.prediction + change).clamp(-0x4000, 0x3fff);
        self.high.update(change);
        self.high.follow(growth, 22528, 10);

        self.sums.rotate_right(1);
        self.sums[0] = low + high;
        self.differences.rotate_right(1);
        self.differences[0] = low - high;
        let filter = |samples: &[i32; 12], backwards: bool| {
            let factor = |i: usize| FILTER[if backwards { 11 - i } else { i }];
            let sum: i32 = samples.iter().enumerate().map(|(i, sample)| sample * factor(i)).sum();
            limit(sum >> 11)
        };
        [filter(&self.differences, false), filter(&self.sums, true)]
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn stored_speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn block(&self) -> usize {
        BLOCK
    }

    fn samples_in(&self, size: usize) -> usize {
        2 * size
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}

// The tables are from the crate `oxideav-g722`, see LICENSE-OXIDEAV.

/// Every second factor of the filter that joins the bands. The others are these backwards.
const FILTER: [i32; 12] = [3, -11, 12, 32, -210, 951, 3876, -805, 362, -156, 53, -11];

/// What the codes of the low band stand for, by the number of their bits.
const SIZES_4: [i32; 8] = [0, 150, 323, 530, 786, 1121, 1612, 2557];
const SIZES_5: [i32; 16] =
    [0, 35, 110, 190, 276, 370, 473, 587, 714, 858, 1023, 1219, 1458, 1765, 2195, 2919];
const SIZES_6: [i32; 31] = [
    0, 17, 54, 91, 130, 170, 211, 254, 300, 347, 396, 447, 501, 558, 618, 682, 750, 822, 899, 982,
    1072, 1170, 1279, 1399, 1535, 1689, 1873, 2088, 2376, 2738, 3101,
];

/// What a code of the low band stands for.
fn low_size(code: usize, bits: u32) -> i32 {
    match (bits, code) {
        (4, 0) => 0,
        (4, 1..8) => -SIZES_4[8 - code],
        (4, _) => SIZES_4[15 - code],
        // The first codes are not used, as a stream without any 1 could be taken for a pause.
        (5, 0 | 1 | 31) => -SIZES_5[1],
        (5, 2..16) => -SIZES_5[17 - code],
        (5, _) => SIZES_5[31 - code],
        (_, 0..4 | 63) => -SIZES_6[1],
        (_, 62) => -SIZES_6[2],
        (_, 4..32) => -SIZES_6[34 - code],
        _ => SIZES_6[62 - code],
    }
}

/// 2048 times the powers of two from 0 to 31/32.
const POWERS: [i32; 32] = [
    2048, 2093, 2139, 2186, 2233, 2282, 2332, 2383, 2435, 2489, 2543, 2599, 2656, 2714, 2774, 2834,
    2896, 2960, 3025, 3091, 3158, 3228, 3298, 3371, 3444, 3520, 3597, 3676, 3756, 3838, 3922, 4008,
];

fn limit(sample: i32) -> i32 {
    sample.clamp(-0x8000, 0x7fff)
}

fn scale(step: i32, size: i32) -> i32 {
    (step * (size << 3)) >> 15
}

/// What is known from the samples before, for one of the two bands.
#[derive(Clone, Debug)]
struct Band {
    prediction: i32,
    /// The part of the prediction that comes from the differences.
    from_differences: i32,
    /// The size of the steps, and its logarithm.
    step: i32,
    log: i32,
    /// The factors for the last two samples, and for the last six differences.
    a: [i32; 2],
    b: [i32; 6],
    samples: [i32; 2],
    differences: [i32; 6],
    /// Whether the last two sums were negative.
    signs: [bool; 2],
}

impl Band {
    fn new(step: i32) -> Self {
        Band {
            prediction: 0,
            from_differences: 0,
            step,
            log: 0,
            a: [0; 2],
            b: [0; 6],
            samples: [0; 2],
            differences: [0; 6],
            signs: [false; 2],
        }
    }

    /// Changes the size of the steps.
    fn follow(&mut self, growth: i32, limit: i32, shift: i32) {
        self.log = (((self.log * 32512) >> 15) + growth).clamp(0, limit);
        let power = POWERS[(self.log >> 6 & 31) as usize];
        let shift = shift - (self.log >> 11);
        self.step = (if shift < 0 { power << -shift } else { power >> shift }) << 2;
    }

    /// Makes the next prediction.
    fn update(&mut self, difference: i32) {
        let sample = limit(self.prediction + difference);
        let is_negative = limit(self.from_differences + difference) < 0;
        let [a1, a2] = self.a;
        let is_same = self.signs.map(|sign| sign == is_negative);
        self.signs = [is_negative, self.signs[0]];

        let part = limit(a1 << 2);
        let part = if is_same[0] { -part } else { part }.min(0x7fff);
        let second = (part >> 7) + if is_same[1] { 128 } else { -128 } + ((a2 * 32512) >> 15);
        let second = second.clamp(-12288, 12288);
        let bound = 15360 - second;
        let first = if is_same[0] { 192 } else { -192 } + ((a1 * 32640) >> 15);
        self.a = [first.clamp(-bound, bound), second];

        for (b, before) in self.b.iter_mut().zip(self.differences) {
            let change = match difference {
                0 => 0,
                _ if (before < 0) == (difference < 0) => 128,
                _ => -128,
            };
            *b = limit(change + ((*b * 32640) >> 15));
        }
        self.differences.rotate_right(1);
        self.differences[0] = difference;
        self.samples = [sample, self.samples[0]];

        let product = |(factor, sample): (&i32, &i32)| (factor * limit(2 * sample)) >> 15;
        let from_samples = limit(self.a.iter().zip(&self.samples).map(product).sum());
        self.from_differences = limit(self.b.iter().zip(&self.differences).map(product).sum());
        self.prediction = limit(from_samples + self.from_differences);
    }
}
