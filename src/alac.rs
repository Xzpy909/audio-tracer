//! ALAC, the Apple Lossless Audio Codec.
//!
//! The packets come from a demuxer for MP4 or CAF. The decoder needs the settings that are in the
//! same file: the content of the `alac` box in MP4, or of the `kuki` part in CAF.
//!
//! ```no_run
//! use audio_tracer::alac::Decoder;
//!
//! # let (settings, packets) = (vec![], vec![vec![]]);
//! let mut decoder = Decoder::new(&settings)?;
//! for packet in &packets {
//!     let frame = decoder.decode(packet)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```
//!
//! Nothing is lost with up to 24 bits. Samples with 32 bits are rounded, because `f32` can not hold
//! all of them.

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// Decodes the packets of a stream. No packet needs the one before.
#[derive(Clone, Debug)]
pub struct Decoder {
    /// The most samples a packet can have for each channel.
    frame_size: usize,
    /// The bits of a sample.
    depth: u32,
    codes: CodeSettings,
    sample_rate: u32,
    /// In the order in which the channels are stored.
    stored: &'static [Speaker],
    speakers: Vec<Speaker>,
}

/// How the size of the codes follows the size of the samples.
#[derive(Clone, Copy, Debug)]
struct CodeSettings {
    /// How fast the mean changes.
    speed: u32,
    /// The mean at the start.
    start: u32,
    /// The most bits after the first part of a code.
    most_bits: u32,
}

const NO_SETTINGS: DecodeError = DecodeError::Invalid("the ALAC settings are not complete");
const DAMAGED: DecodeError = DecodeError::Invalid("an ALAC packet is damaged");

impl Decoder {
    /// Makes a decoder from the settings in the file. They have 24 bytes or more. The headers of
    /// the boxes around them can be there too.
    pub fn new(mut settings: &[u8]) -> Result<Self> {
        for name in [b"frma", b"alac"] {
            if settings.get(4..8) == Some(name) {
                settings = settings.get(12..).ok_or(NO_SETTINGS)?;
            }
        }
        // An MP4 box has four more bytes at its start: its version and its flags. Without them, the
        // samples in a packet are there, and they are never 0.
        if settings.len() >= 28 && settings.starts_with(&[0; 4]) {
            settings = &settings[4..];
        }
        let settings = settings.first_chunk::<24>().ok_or(NO_SETTINGS)?;
        let number = |at: usize| u32::from_be_bytes(std::array::from_fn(|i| settings[at + i]));
        let (frame_size, sample_rate) = (number(0), number(20));
        let [version, depth, speed, start, most_bits, channels] =
            std::array::from_fn(|i| u32::from(settings[4 + i]));
        if version != 0 {
            return Err(DecodeError::Unsupported("a newer version of ALAC"));
        }
        if !matches!(depth, 16 | 20 | 24 | 32) {
            return Err(DecodeError::Unsupported("ALAC samples of this size"));
        }
        if !(1..=1 << 20).contains(&frame_size) || sample_rate == 0 || most_bits == 0 {
            return Err(DecodeError::Invalid("the ALAC settings are not possible"));
        }
        let stored = speakers(channels)?;
        Ok(Decoder {
            frame_size: frame_size as usize,
            depth,
            codes: CodeSettings { speed, start, most_bits: most_bits.min(31) },
            sample_rate,
            stored,
            speakers: Speaker::sorted(stored),
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Decodes a packet. It mostly gives 4096 samples for each channel.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let mut bits = BitReader::new(packet);
        let mut channels: Vec<Vec<i32>> = Vec::with_capacity(self.stored.len());
        while channels.len() < self.stored.len() {
            match bits.bits(3)? {
                // One channel, also when it is for low frequencies
                0 | 3 => self.read_channels::<1>(&mut bits, &mut channels)?,
                1 => self.read_channels::<2>(&mut bits, &mut channels)?,
                // Other data
                4 => {
                    bits.skip(4)?;
                    let is_aligned = bits.flag()?;
                    let mut size = bits.size(8)?;
                    if size == 255 {
                        size += bits.size(8)?;
                    }
                    if is_aligned {
                        bits.skip(bits.remaining() % 8)?;
                    }
                    bits.skip(8 * size)?;
                }
                // Bytes that only fill the packet
                6 => {
                    let mut size = bits.size(4)?;
                    if size == 15 {
                        size += bits.size(8)?.saturating_sub(1);
                    }
                    bits.skip(8 * size)?;
                }
                7 => return Err(DecodeError::Invalid("an ALAC packet lacks channels")),
                _ => return Err(DecodeError::Unsupported("coupled channels in ALAC")),
            }
        }
        let size = channels[0].len();
        if channels.len() != self.stored.len() || channels.iter().any(|c| c.len() != size) {
            return Err(DAMAGED);
        }
        Ok(Frame::from_whole(self.sample_rate, self.stored, &channels, self.depth))
    }

    /// Reads one channel or a pair.
    fn read_channels<const COUNT: usize>(
        &self,
        bits: &mut BitReader,
        output: &mut Vec<Vec<i32>>,
    ) -> Result<()> {
        // The number of the element, and bits without a use
        bits.skip(4 + 12)?;
        let has_size = bits.flag()?;
        let low_bits = 8 * bits.bits(2)?;
        let is_stored = bits.flag()?;
        let size = if has_size { bits.size(32)? } else { self.frame_size };
        if size > self.frame_size || low_bits == 24 {
            return Err(DAMAGED);
        }
        if is_stored {
            if bits.remaining() < size * COUNT * self.depth as usize {
                return Err(DAMAGED);
            }
            let mut channels = [(); COUNT].map(|()| Vec::with_capacity(size));
            for _ in 0..size {
                for channel in &mut channels {
                    channel.push(bits.signed(self.depth)?);
                }
            }
            output.extend(channels);
            return Ok(());
        }

        // The difference of two channels needs one more bit.
        let depth = self.depth.checked_sub(low_bits).filter(|&depth| depth > 0).ok_or(DAMAGED)?
            + (COUNT as u32 - 1);
        if depth > 32 {
            return Err(DAMAGED);
        }
        let mix_shift = bits.bits(8)?;
        let mix = bits.signed(8)?;
        let mut predictors = [Predictor::default(); COUNT];
        for predictor in &mut predictors {
            *predictor = Predictor::read(bits)?;
        }
        // The lowest bits are not compressed.
        let mut low = bits.clone();
        bits.skip(size * COUNT * low_bits as usize)?;

        let mut channels = [(); COUNT].map(|()| Vec::new());
        for (channel, predictor) in channels.iter_mut().zip(&mut predictors) {
            *channel = read_codes(bits, self.codes, predictor.speed, size, depth)?;
            if predictor.is_double {
                add_last(channel, depth);
            }
            predictor.run(channel, depth);
        }
        if let [first, second] = &mut channels[..] {
            if mix != 0 {
                for (a, b) in first.iter_mut().zip(second) {
                    let part = mix.wrapping_mul(*b).checked_shr(mix_shift).ok_or(DAMAGED)?;
                    let left = a.wrapping_add(*b).wrapping_sub(part);
                    (*a, *b) = (left, left.wrapping_sub(*b));
                }
            }
        }
        if low_bits > 0 {
            for i in 0..size {
                for channel in &mut channels {
                    channel[i] = channel[i] << low_bits | low.bits(low_bits)? as i32;
                }
            }
        }
        // Pairs had one bit more. It is only in use if the packet is damaged.
        for sample in channels.iter_mut().flatten() {
            *sample = wrap(*sample, self.depth);
        }
        output.extend(channels);
        Ok(())
    }
}

/// The speakers in the order in which the channels are stored.
fn speakers(channels: u32) -> Result<&'static [Speaker]> {
    use Speaker::*;
    Ok(match channels {
        1 => &[FrontCenter],
        2 => &[FrontLeft, FrontRight],
        3 => &[FrontCenter, FrontLeft, FrontRight],
        4 => &[FrontCenter, FrontLeft, FrontRight, BackCenter],
        5 => &[FrontCenter, FrontLeft, FrontRight, BackLeft, BackRight],
        6 => &[FrontCenter, FrontLeft, FrontRight, BackLeft, BackRight, LowFrequency],
        7 => &[FrontCenter, FrontLeft, FrontRight, BackLeft, BackRight, BackCenter, LowFrequency],
        8 => &[
            FrontCenter,
            FrontLeftOfCenter,
            FrontRightOfCenter,
            FrontLeft,
            FrontRight,
            BackLeft,
            BackRight,
            LowFrequency,
        ],
        _ => return Err(DecodeError::Unsupported("ALAC with this number of channels")),
    })
}

/// Reads numbers that are mostly small. Each has a part with only ones, which is longer for large
/// numbers, and then some bits. How many follows the mean of the numbers before.
fn read_codes(
    bits: &mut BitReader,
    settings: CodeSettings,
    speed: u32,
    size: usize,
    depth: u32,
) -> Result<Vec<i32>> {
    let speed = settings.speed * speed / 4;
    // In steps of 1/512
    let mut mean = settings.start;
    let mut after_zeros = 0;
    let mut output = Vec::with_capacity(size);
    while output.len() < size {
        let count = ((mean >> 9) + 3).ilog2().min(settings.most_bits);
        let code = read_code(bits, count, (1 << count) - 1, depth)?;
        let number = code.wrapping_add(after_zeros);
        // The lowest bit is the sign.
        output.push((number >> 1) as i32 ^ -((number & 1) as i32));
        mean = speed
            .wrapping_mul(number)
            .wrapping_add(mean)
            .wrapping_sub(speed.wrapping_mul(mean) >> 9);
        if code > 0xffff {
            mean = 0xffff;
        }
        after_zeros = 0;
        // After small numbers comes the count of zeros that follow.
        if mean < 128 && output.len() < size {
            let count = mean.leading_zeros() - 24 + ((mean + 16) >> 6);
            let factor = ((1 << count) - 1) & ((1 << settings.most_bits) - 1);
            let zeros = read_code(bits, count, factor, 16)? as usize;
            if zeros > size - output.len() {
                return Err(DAMAGED);
            }
            output.resize(output.len() + zeros, 0);
            after_zeros = u32::from(zeros < 0xffff);
            mean = 0;
        }
    }
    Ok(output)
}

/// Reads a number: how many ones there are times the factor, and `count` bits more. After nine
/// ones, it is stored with `depth` bits instead.
#[inline]
fn read_code(bits: &mut BitReader, count: u32, factor: u32, depth: u32) -> Result<u32> {
    let next = bits.ahead();
    let ones = next.leading_ones();
    if ones >= 9 {
        bits.skip(9)?;
        return bits.bits(depth);
    }
    let rest = (next << (ones + 1) >> 1 >> (63 - count)) as u32;
    // If the last bits are 0 or 1, one bit less is enough.
    let (used, rest) = if rest < 2 { (count - 1, 0) } else { (count, rest - 1) };
    bits.skip((ones + 1 + used) as usize)?;
    Ok(ones * factor + rest)
}

/// Cuts a number to its lowest bits.
#[inline]
fn wrap(number: i32, depth: u32) -> i32 {
    number << (32 - depth) >> (32 - depth)
}

/// Turns differences into samples.
fn add_last(samples: &mut [i32], depth: u32) {
    let mut last = 0;
    for sample in samples {
        last = wrap(sample.wrapping_add(last), depth);
        *sample = last;
    }
}

/// Predicts each sample from the ones before. The factors change with every sample.
#[derive(Clone, Copy, Default)]
struct Predictor {
    /// Whether the samples were predicted twice, the second time from the one before only.
    is_double: bool,
    shift: u32,
    /// How fast the size of the codes changes.
    speed: u32,
    count: usize,
    /// The first one is for the newest sample.
    factors: [i16; 32],
}

impl Predictor {
    fn read(bits: &mut BitReader) -> Result<Self> {
        let mut predictor = Predictor {
            is_double: bits.bits(4)? != 0,
            shift: bits.bits(4)?,
            speed: bits.bits(3)?,
            count: bits.size(5)?,
            factors: [0; 32],
        };
        for factor in &mut predictor.factors[..predictor.count] {
            *factor = bits.signed(16)? as i16;
        }
        Ok(predictor)
    }

    /// Turns the errors of the prediction into samples.
    fn run(&mut self, samples: &mut [i32], depth: u32) {
        match self.count {
            0 => {}
            31 => add_last(samples, depth),
            // These are the usual counts. The compiler makes faster code if it knows them.
            4 => self.run_with::<4>(samples, depth),
            8 => self.run_with::<8>(samples, depth),
            _ => self.run_with::<0>(samples, depth),
        }
    }

    fn run_with<const COUNT: usize>(&mut self, samples: &mut [i32], depth: u32) {
        let count = if COUNT > 0 { COUNT } else { self.count };
        let start = samples.len().min(count + 1);
        add_last(&mut samples[..start], depth);
        // The first one is for the oldest sample.
        let factors = &mut self.factors[..count];
        factors.reverse();
        let half = 1 << self.shift >> 1;
        for i in start..samples.len() {
            let (before, rest) = samples.split_at_mut(i);
            let [base, last @ ..] = &before[i - count - 1..] else { return };
            let error = rest[0];
            let mut sum = half;
            for (&sample, &factor) in last.iter().zip(&*factors) {
                sum = i32::from(factor).wrapping_mul(sample.wrapping_sub(*base)).wrapping_add(sum);
            }
            rest[0] = wrap(error.wrapping_add(*base).wrapping_add(sum >> self.shift), depth);

            let sign = error.signum();
            let mut left = error.wrapping_abs();
            for (k, (&sample, factor)) in last.iter().zip(&mut *factors).enumerate() {
                if left <= 0 {
                    break;
                }
                let difference = sample.wrapping_sub(*base);
                let change = difference.signum() * sign;
                *factor = factor.wrapping_add(change as i16);
                // The shift rounds down, so the sign makes a difference.
                let size = difference.wrapping_abs().wrapping_mul(sign) >> self.shift;
                left = left.wrapping_sub(size.wrapping_mul(sign).wrapping_mul(k as i32 + 1));
            }
        }
    }
}
