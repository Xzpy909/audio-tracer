//! Reads the settings of a lossless frame.

use super::mix::Mix;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

pub(super) const DAMAGED: DecodeError = DecodeError::Invalid("a lossless DTS frame is damaged");

const SYNC: u32 = 0x41a2_9547;

/// The rates by their number.
const RATES: [u32; 16] = [
    8000, 16000, 32000, 64000, 128000, 22050, 44100, 88200, 176400, 352800, 12000, 24000, 48000,
    96000, 192000, 384000,
];

/// The start of a frame.
#[derive(Clone, Debug)]
pub(super) struct Header {
    /// In bytes, with this header.
    pub size: usize,
    pub header_size: usize,
    /// How many sets of channels there are.
    pub sets: usize,
    /// The frame is cut into this many segments.
    pub segments: usize,
    /// How many bits the number of samples of a segment has.
    pub segment_bits: u32,
    /// How many bits the size of a segment has.
    size_bits: u32,
    /// Which parts have a check.
    checks: u32,
    /// Whether the lowest bits are stored on their own.
    has_low_bits: bool,
    speaker_bits: u32,
    /// How many low bits there are, if it is the same everywhere.
    low_bits: u32,
}

/// Channels that are stored together.
#[derive(Clone, Debug, Default)]
pub(super) struct Set {
    pub channels: usize,
    /// For each channel: whether it is only the difference to the normal DTS frame.
    pub is_difference: Vec<bool>,
    /// The bits of a sample.
    pub depth: u32,
    /// How many bits the numbers for the size of codes have.
    pub code_bits: u32,
    pub sample_rate: u32,
    /// Whether it adds channels to the sets before.
    pub is_in_order: bool,
    /// How many channels the sets before have, if they are in order.
    pub before: usize,
    /// How this is mixed into the sets before, so that they can be played alone.
    pub mix: Option<Mix>,
    /// The speaker of each channel. It is empty if they are not known.
    pub speakers: Vec<Speaker>,
    /// Low and high frequencies.
    pub bands: Vec<Band>,
}

/// A frequency band of a set.
#[derive(Clone, Debug, Default)]
pub(super) struct Band {
    /// Where each channel goes.
    pub order: Vec<usize>,
    /// For each pair of channels: how much of the first one is in the second one, in steps of 1/8.
    pub pairs: Vec<i32>,
    pub predictors: Vec<Predictor>,
    /// Whether the set is mixed into those before.
    pub is_mixed: bool,
    /// The size of the low bits of a segment, in bytes.
    pub low_size: usize,
    pub low_bits: Vec<LowBits>,
}

/// How a sample is predicted from those before.
#[derive(Clone, Debug)]
pub(super) enum Predictor {
    /// How often the samples are differences.
    Fixed(usize),
    /// Reflection coefficients, in steps of 1/65536.
    Adaptive(Vec<i32>),
}

/// The low bits of a channel.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LowBits {
    /// How many bits are in the stream.
    pub count: u32,
    /// How many lower bits are not used.
    pub unused: u32,
    /// How many bits the other samples have to be moved.
    pub shift: u32,
}

impl Header {
    pub fn read(data: &[u8]) -> Result<Self> {
        let mut bits = BitReader::new(data);
        if bits.bits(32)? != SYNC {
            return Err(DecodeError::Invalid("a lossless DTS frame does not start as it should"));
        }
        // The version
        bits.skip(4)?;
        let header_size = bits.size(8)? + 1;
        let frame_bits = bits.bits(5)? + 1;
        let size = bits.size(frame_bits)?.checked_add(1).ok_or(DAMAGED)?;
        let sets = bits.size(4)? + 1;
        let segments = 1 << bits.bits(4)?;
        let segment_bits = bits.bits(4)?;
        let size_bits = bits.bits(5)? + 1;
        let checks = bits.bits(2)?;
        let has_low_bits = bits.flag()?;
        let speaker_bits = bits.bits(5)? + 1;
        let low_bits = if has_low_bits { bits.bits(4)? } else { 0 };
        let header = Header {
            size,
            header_size,
            sets,
            segments,
            segment_bits,
            size_bits,
            checks,
            has_low_bits,
            speaker_bits,
            low_bits,
        };
        // 65536 samples are far more than any stream has.
        if header.samples() > 1 << 16 || header_size > size {
            return Err(DAMAGED);
        }
        Ok(header)
    }

    /// How many samples a band has for each channel.
    pub fn samples(&self) -> usize {
        self.segments << self.segment_bits
    }

    /// Reads the settings of all sets. The bits are at the start of the first one.
    pub fn read_sets(&self, bits: &mut BitReader, has_speakers: bool) -> Result<Vec<Set>> {
        let mut sets: Vec<Set> = Vec::new();
        for _ in 0..self.sets {
            let before =
                sets.iter().filter(|set| set.is_in_order).map(|set| set.channels).sum::<usize>();
            let next = bits.position() + 8 * (bits.size(10)? + 1);
            let set = self.read_set(bits, before, has_speakers)?;
            if !has_speakers && set.channels != 2 {
                return Err(DecodeError::Unsupported("lossless DTS with channels for no speaker"));
            }
            if let Some(first) = sets.first() {
                if set.sample_rate != first.sample_rate || set.bands.len() != first.bands.len() {
                    return Err(DecodeError::Unsupported(
                        "lossless DTS with channels of different rates",
                    ));
                }
            }
            bits.skip(next.checked_sub(bits.position()).ok_or(DAMAGED)?)?;
            sets.push(set);
        }
        Ok(sets)
    }

    /// Reads the settings of a set, without their size. `before` is how many channels it can be
    /// mixed into.
    pub fn read_set(&self, bits: &mut BitReader, before: usize, has_speakers: bool) -> Result<Set> {
        let channels = bits.size(4)? + 1;
        let is_whole = bits.bits(channels as u32)?;
        let depth = bits.bits(5)? + 1;
        let space = bits.bits(5)? + 1;
        let sample_rate = RATES[bits.size(4)?];
        // What to multiply the rate with
        bits.skip(2)?;
        if bits.bits(2)? != 0 {
            return Err(DecodeError::Unsupported("lossless DTS with sets that replace others"));
        }
        if depth > 24 || !(depth..=24).contains(&space) {
            return Err(DAMAGED);
        }
        let mut set = Set {
            channels,
            is_difference: (0..channels).map(|i| is_whole >> i & 1 == 0).collect(),
            depth,
            code_bits: match space {
                0..=8 => 3,
                9..=16 => 4,
                _ => 5,
            },
            sample_rate,
            is_in_order: true,
            before,
            ..Set::default()
        };
        let mut is_mixed = false;
        if has_speakers {
            let is_first = bits.flag()?;
            let has_mix = bits.flag()?;
            is_mixed = has_mix && bits.flag()?;
            let kind = if has_mix && is_first { bits.size(3)? } else { 0 };
            set.is_in_order = bits.flag()?;
            if has_mix {
                if is_first {
                    // How to play this with less speakers
                    let count = *[1, 2, 2, 3, 3, 4, 4].get(kind).ok_or(DAMAGED)?;
                    bits.skip(9 * count * channels)?;
                } else {
                    set.mix = Some(Mix::read(bits, before, channels)?);
                }
            }
            if !is_mixed || !set.is_in_order {
                set.mix = None;
            }
            if bits.flag()? {
                let mask = bits.bits(self.speaker_bits)?;
                set.speakers = find_speakers(mask);
                if set.speakers.len() != channels {
                    return Err(DAMAGED);
                }
            } else {
                // The direction and distance of each speaker
                bits.skip((9 + 9 + 7) * channels)?;
            }
        } else {
            if bits.flag()? {
                return Err(DecodeError::Unsupported("lossless DTS that is mixed for speakers"));
            }
            set.speakers = vec![Speaker::FrontLeft, Speaker::FrontRight];
        }
        let count = if sample_rate > 96000 {
            if bits.flag()? {
                return Err(DecodeError::Unsupported("lossless DTS with more than two bands"));
            }
            2
        } else {
            1
        };
        // Mixing and the filter for two bands can make samples louder than they were.
        if self.sets > 1 || count > 1 {
            set.code_bits = 5.min(set.code_bits + 1);
        }
        for i in 0..count {
            set.bands.push(self.read_band(bits, channels, i, is_mixed)?);
        }
        Ok(set)
    }

    fn read_band(
        &self,
        bits: &mut BitReader,
        channels: usize,
        number: usize,
        is_mixed: bool,
    ) -> Result<Band> {
        let mut band = Band {
            order: (0..channels).collect(),
            pairs: vec![0; channels / 2],
            low_bits: vec![LowBits::default(); channels],
            ..Band::default()
        };
        if bits.flag()? {
            let size = usize::BITS - (channels - 1).leading_zeros();
            let mut found = 0u32;
            for to in &mut band.order {
                *to = bits.size(size)?;
                if *to >= channels || found >> *to & 1 == 1 {
                    return Err(DAMAGED);
                }
                found |= 1 << *to;
            }
            for pair in &mut band.pairs {
                if bits.flag()? {
                    *pair = to_signed(bits.bits(7)?);
                }
            }
        }
        let mut counts = Vec::new();
        for _ in 0..channels {
            counts.push(bits.size(4)?);
        }
        let mut fixed = vec![0; channels];
        for (fixed, _) in fixed.iter_mut().zip(&counts).filter(|(_, &count)| count == 0) {
            *fixed = bits.size(2)?;
        }
        for (count, fixed) in counts.into_iter().zip(fixed) {
            let mut factors = Vec::new();
            for _ in 0..count {
                factors.push(reflection(to_signed(bits.bits(8)?)));
            }
            band.predictors.push(match count {
                0 => Predictor::Fixed(fixed),
                _ => Predictor::Adaptive(factors),
            });
        }
        // The first band has some settings from the header instead of a bit.
        band.is_mixed = is_mixed && (number == 0 || bits.flag()?);
        if number == 0 && self.has_low_bits || number > 0 && bits.flag()? {
            band.low_size = bits.size(self.size_bits)?;
            if band.low_size > 0 && (self.checks > 2 || number == 0 && self.checks > 1) {
                band.low_size += 2;
            }
            for low in &mut band.low_bits {
                low.count = bits.bits(4)?;
                if low.count > 0 && band.low_size == 0 {
                    return Err(DAMAGED);
                }
            }
        }
        if number == 0 && self.has_low_bits || number > 0 && bits.flag()? {
            for low in &mut band.low_bits {
                low.unused = bits.bits(4)?;
            }
        }
        for low in &mut band.low_bits {
            low.shift = match (self.low_bits, low.count, low.unused) {
                (0, 0, unused) => unused,
                (0, count, 0) => count,
                (0, count, unused) => count + unused - 1,
                (all, _, _) => all,
            };
        }
        Ok(band)
    }

    /// Reads the sizes of all segments in bytes. They are for each band, then each segment, then
    /// each set.
    pub fn read_sizes(&self, bits: &mut BitReader, sets: &[Set]) -> Result<Vec<usize>> {
        let count = self.segments * sets.iter().map(|set| set.bands.len()).sum::<usize>();
        let mut sizes = Vec::new();
        for _ in 0..count {
            sizes.push(bits.size(self.size_bits)?.checked_add(1).ok_or(DAMAGED)?);
        }
        // The check starts at a whole byte.
        bits.skip(bits.remaining() % 8 + 16)?;
        Ok(sizes)
    }
}

/// The lowest bit of a code is the sign.
#[inline]
pub(super) fn to_signed(code: u32) -> i32 {
    (code >> 1) as i32 ^ -((code & 1) as i32)
}

/// Reflection coefficients are close to each other near 1, where small differences matter more.
fn reflection(code: i32) -> i32 {
    let value = match code.unsigned_abs() {
        0 => 0.0,
        size => 65536.0 * (f64::from(2 * size + 1) / 64.0).tanh(),
    };
    value.round() as i32 * code.signum()
}

/// Gives the speakers for the bits of a mask, from the lowest one on.
pub(crate) fn find_speakers(mask: u32) -> Vec<Speaker> {
    use Speaker::*;
    let speakers = [
        FrontCenter,
        FrontLeft,
        FrontRight,
        SideLeft,
        SideRight,
        LowFrequency,
        BackCenter,
        BackLeft,
        BackRight,
        SideLeft,
        SideRight,
        FrontLeftOfCenter,
        FrontRightOfCenter,
        TopFrontLeft,
        TopFrontCenter,
        TopFrontRight,
        LowFrequency2,
        WideLeft,
        WideRight,
        TopCenter,
        TopSideLeft,
        TopSideRight,
        TopBackCenter,
        TopBackLeft,
        TopBackRight,
    ];
    let bits = (0..32).filter(|i| mask >> i & 1 == 1);
    bits.map(|i| speakers.get(i).copied().unwrap_or(Unknown)).collect()
}
