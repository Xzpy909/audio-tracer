//! Blocks, and what they say about the sound in them.

use super::codes::{Codes, Mean};
use super::filter::Pass;
use super::shape::Shaper;
use super::DAMAGED;
use crate::error::{DecodeError, Result};
use std::f64::consts::LN_2;
use std::sync::LazyLock;

/// The size of the header.
const HEADER: usize = 32;

const SAMPLE_RATES: [u32; 15] = [
    6000, 8000, 9600, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000,
    192000,
];
/// More samples than any program puts in a block.
const MOST_SAMPLES: u32 = 1 << 20;

/// The bits of the header that say how a block is stored.
#[derive(Clone, Copy, Debug)]
pub(super) struct Flags(u32);

impl Flags {
    fn has(self, bit: u32) -> bool {
        self.0 >> bit & 1 == 1
    }

    /// The bytes of a sample.
    pub fn bytes(self) -> u32 {
        (self.0 & 3) + 1
    }

    /// The block is for one speaker.
    pub fn is_mono(self) -> bool {
        self.has(2)
    }

    /// Only one channel is stored. If the block is for two speakers, both are the same.
    pub fn has_one_channel(self) -> bool {
        self.has(2) || self.has(30)
    }

    /// Something can be lost, unless there is a correction.
    pub fn is_hybrid(self) -> bool {
        self.has(3)
    }

    /// The channels are stored as their sum and difference.
    pub fn is_joint(self) -> bool {
        self.has(4)
    }

    /// The correction is for the sound before the filters.
    pub fn is_crossed(self) -> bool {
        self.has(5)
    }

    pub fn is_shaped(self) -> bool {
        self.has(6)
    }

    pub fn is_float(self) -> bool {
        self.has(7)
    }

    /// There are settings for the lowest bits.
    pub fn has_low_bits(self) -> bool {
        self.has(8)
    }

    /// The error follows the loudness of the sound.
    pub fn follows_loudness(self) -> bool {
        self.has(9)
    }

    pub fn is_balanced(self) -> bool {
        self.has(10)
    }

    pub fn is_first(self) -> bool {
        self.has(11)
    }

    pub fn is_last(self) -> bool {
        self.has(12)
    }

    /// How far the samples move up at the end.
    pub fn shift(self) -> u32 {
        self.0 >> 13 & 31
    }

    fn sample_rate(self) -> Option<u32> {
        SAMPLE_RATES.get((self.0 >> 23 & 15) as usize).copied()
    }

    fn has_checksum(self) -> bool {
        self.has(28)
    }

    /// Another way to shape the noise.
    pub fn has_new_shape(self) -> bool {
        self.has(29)
    }

    /// The samples have one bit.
    pub fn is_dsd(self) -> bool {
        self.has(31)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Header {
    /// The size of the block with its header.
    pub size: usize,
    version: u16,
    /// The number of the first sample.
    pub start: u64,
    /// The samples of each channel. A block without samples has other information.
    pub samples: u32,
    pub flags: Flags,
    /// A checksum of the samples.
    pub check: u32,
}

impl Header {
    pub fn read(data: &[u8]) -> Result<Self> {
        let header: &[u8; HEADER] =
            data.first_chunk().ok_or(DecodeError::Invalid("a WavPack block is cut off"))?;
        let number = |at: usize| u32::from_le_bytes(std::array::from_fn(|i| header[at + i]));
        let size = number(4) as usize;
        let version = u16::from_le_bytes([header[8], header[9]]);
        let samples = number(20);
        if &header[..4] != b"wvpk" || size % 2 == 1 || !(24..1 << 20).contains(&size) {
            return Err(DecodeError::Invalid("a WavPack block does not start as it should"));
        }
        if !(0x402..=0x410).contains(&version) {
            return Err(DecodeError::Unsupported("this version of WavPack"));
        }
        if samples > MOST_SAMPLES {
            return Err(DecodeError::Invalid("a WavPack block has too many samples"));
        }
        let start = u64::from(number(16)) | u64::from(header[10]) << 32;
        Ok(Header {
            size: size + 8,
            version,
            start,
            samples,
            flags: Flags(number(24)),
            check: number(28),
        })
    }
}

/// Settings for whole numbers with more than 24 bits, or with low bits that are always the same.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LowBits {
    /// The bits that are stored on their own.
    pub stored: u32,
    /// The bits that are 0, that are 1, and that are like the one above.
    pub zeros: u32,
    pub ones: u32,
    pub copies: u32,
    /// Louder samples have less bits stored, if this is not 0.
    pub most_bits: u32,
}

/// Settings for floating point samples.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Float {
    pub flags: u8,
    pub shift: u32,
    pub exponent: i32,
    /// The exponent of the loudest samples. It is 127 if they are 1.
    pub loudest: i32,
    pub least_zeros: u32,
    pub most_ones: u32,
}

/// The parts of a block.
#[derive(Clone, Debug)]
pub(super) struct Block<'a> {
    pub header: Header,
    pub sample_rate: Option<u32>,
    /// The number of channels in all blocks that belong together, and the mask for their speakers.
    pub channels: Option<(usize, u32)>,
    pub passes: Vec<Pass>,
    pub codes: Codes,
    pub shaper: Shaper,
    pub low_bits: LowBits,
    pub float: Float,
    /// The samples, their correction, and what is too small for both.
    pub main: Option<&'a [u8]>,
    pub correction: Option<&'a [u8]>,
    pub extra: Option<&'a [u8]>,
    /// The extra bits start with settings.
    pub extra_is_new: bool,
    pub dsd: Option<&'a [u8]>,
}

impl<'a> Block<'a> {
    /// Reads the block at the start of `data`.
    pub fn read(data: &'a [u8]) -> Result<Self> {
        let header = Header::read(data)?;
        let mut block = Block {
            header,
            sample_rate: header.flags.sample_rate(),
            channels: None,
            passes: Vec::new(),
            codes: Codes::default(),
            shaper: Shaper::default(),
            low_bits: LowBits::default(),
            float: Float::default(),
            main: None,
            correction: None,
            extra: None,
            extra_is_new: false,
            dsd: None,
        };
        block.add(data)?;
        Ok(block)
    }

    /// Adds the parts of a block from a correction file.
    pub fn correct(&mut self, data: &'a [u8]) -> Result<()> {
        let header = Header::read(data)?;
        if (header.start, header.samples) != (self.header.start, self.header.samples)
            || header.flags.has_one_channel() != self.header.flags.has_one_channel()
        {
            return Err(DecodeError::Invalid("a WavPack correction belongs to another packet"));
        }
        self.header = header;
        // It has no data if nothing was lost, but the noise can still need its shaping undone.
        self.correction = Some(&[]);
        self.add(data)
    }

    fn add(&mut self, data: &'a [u8]) -> Result<()> {
        let data = data.get(..self.header.size).ok_or(DAMAGED)?;
        let mut rest = &data[HEADER..];
        let mut has_checksum = false;
        while let Some((&[id, size], after)) = rest.split_first_chunk() {
            let start = data.len() - rest.len();
            rest = after;
            let mut size = usize::from(size);
            if id & 0x80 != 0 {
                let more;
                (more, rest) = rest.split_first_chunk::<2>().ok_or(DAMAGED)?;
                size |= usize::from(more[0]) << 8 | usize::from(more[1]) << 16;
            }
            let content;
            (content, rest) = rest.split_at_checked(2 * size).ok_or(DAMAGED)?;
            // The last byte can be there only to fill up.
            let used = content.len().checked_sub(usize::from(id >> 6 & 1)).ok_or(DAMAGED)?;
            if id & 0x3f == 0x2f {
                let good = match content {
                    [a, b] => {
                        let sum = checksum(&data[..start]);
                        [*a, *b] == ((sum ^ sum >> 16) as u16).to_le_bytes()
                    }
                    [a, b, c, d] => [*a, *b, *c, *d] == checksum(&data[..start]).to_le_bytes(),
                    _ => false,
                };
                if !good {
                    return Err(DAMAGED);
                }
                has_checksum = true;
            } else {
                self.add_part(id & 0x3f, &content[..used])?;
            }
        }
        if self.header.flags.has_checksum() && !has_checksum {
            return Err(DAMAGED);
        }
        Ok(())
    }

    fn add_part(&mut self, id: u8, content: &'a [u8]) -> Result<()> {
        let count = if self.header.flags.has_one_channel() { 1 } else { 2 };
        // The numbers that are stored as their logarithm
        let mut numbers =
            content.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]).into());
        let mut number = || numbers.next().map(from_log).ok_or(DAMAGED);
        match id {
            // Bytes that only fill the block, and the name of the encoder
            0x00 => {}
            0x02 => self.passes = Pass::read_all(content, count)?,
            0x03 => {
                if content.len() / count > self.passes.len() {
                    return Err(DAMAGED);
                }
                for (pass, weights) in self.passes.iter_mut().zip(content.chunks_exact(count)) {
                    for (to, &from) in pass.weights.iter_mut().zip(weights) {
                        *to = from_byte(from);
                    }
                }
            }
            0x04 => {
                // The last filters can be left out if all of it is 0.
                let mut left = content.len() / 2;
                let mut passes = self.passes.iter_mut();
                if self.header.version == 0x402 && self.header.flags.is_hybrid() {
                    left = left.checked_sub(count).ok_or(DAMAGED)?;
                    for error in &mut self.shaper.errors[..count] {
                        *error = number()?;
                    }
                }
                while let Some(pass) = passes.next().filter(|_| left > 0) {
                    left = left.checked_sub(pass.history_size(count)).ok_or(DAMAGED)?;
                    pass.read_history(count, &mut number)?;
                }
            }
            0x05 => {
                for mean in self.codes.means[..count].iter_mut().flatten() {
                    *mean = Mean(number()? as u32);
                }
            }
            0x06 => {
                if self.header.flags.follows_loudness() {
                    for channel in &mut self.codes.limits[..count] {
                        channel.loudness = number()?;
                    }
                }
                // These two are not logarithms.
                let size = content.len() / 2;
                let used = if self.header.flags.follows_loudness() { count } else { 0 };
                for (i, limit) in self.codes.limits[..count].iter_mut().enumerate() {
                    let at = 2 * (used + i);
                    let pair = content.get(at..at + 2).ok_or(DAMAGED)?;
                    limit.bitrate = i32::from_le_bytes([0, 0, pair[0], pair[1]]);
                    number()?;
                }
                if size > used + count {
                    for limit in &mut self.codes.limits[..count] {
                        limit.bitrate_step = number()?;
                    }
                }
            }
            0x07 => {
                let shaper = &mut self.shaper;
                if let &[a, b] = content {
                    shaper.weights = [a, b].map(|byte| from_byte(byte) << 16);
                } else {
                    for i in 0..count {
                        shaper.errors[i] = number()?;
                        shaper.weights[i] = number()?;
                    }
                    if content.len() == 6 * count {
                        for step in &mut shaper.steps[..count] {
                            *step = number()?;
                        }
                    }
                }
            }
            0x08 => {
                let &[flags, shift, exponent, loudest] = content else { return Err(DAMAGED) };
                self.float = Float {
                    flags,
                    shift: u32::from(shift & 31),
                    exponent: exponent.into(),
                    loudest: loudest.into(),
                    ..Float::default()
                };
            }
            0x09 => {
                let content: [u8; 4] = content.try_into().map_err(|_| DAMAGED)?;
                let [stored, zeros, ones, copies] = content.map(|number| u32::from(number & 31));
                self.low_bits = LowBits { stored, zeros, ones, copies, most_bits: 0 };
            }
            0x0a => self.main = Some(content),
            0x0b => self.correction = Some(content),
            0x0c | 0x2c => {
                self.extra = Some(content);
                self.extra_is_new = id == 0x2c;
            }
            0x0d => {
                let (count, mask) = match *content {
                    // The number of blocks is here too.
                    [count, _, high, ref mask @ ..] if mask.len() >= 3 => {
                        (usize::from(count) + (usize::from(high & 15) << 8) + 1, mask)
                    }
                    [count, ref mask @ ..] => (count.into(), mask),
                    [] => return Err(DAMAGED),
                };
                let add = |sum: u32, &byte: &u8| sum << 8 | u32::from(byte);
                self.channels = Some((count, mask.iter().rev().fold(0, add)));
            }
            0x0e => self.dsd = Some(content),
            0x27 => {
                if let [a, b, c, ref high @ ..] = *content {
                    let high = high.first().map_or(0, |high| high & 0x7f);
                    self.sample_rate = Some(u32::from_le_bytes([a, b, c, high]));
                }
            }
            // A decoder can leave these out: tags of the WAV file, settings of the encoder, checksums.
            0x20.. => {}
            _ => {
                return Err(DecodeError::Unsupported("a part of a WavPack block that is not known"))
            }
        }
        Ok(())
    }
}

fn checksum(data: &[u8]) -> u32 {
    let add = |sum: u32, pair: &[u8]| {
        sum.wrapping_mul(3).wrapping_add(u16::from_le_bytes([pair[0], pair[1]]).into())
    };
    data.chunks_exact(2).fold(!0, add)
}

/// The factor of a filter, which is stored in one byte. A factor of 1024 stands for 1.
fn from_byte(stored: u8) -> i32 {
    let factor = i32::from(stored as i8) * 8;
    if factor > 0 {
        factor + ((factor + 64) >> 7)
    } else {
        factor
    }
}

/// How numbers grow between two powers of 2, and the logarithms for that, both without the first
/// bit.
static POWERS: LazyLock<[u8; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| ((i as f64 / 256.0).exp2() * 256.0 - 256.0).round() as u8)
});
static LOGS: LazyLock<[u8; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| ((i as f64 / 256.0).ln_1p() / LN_2 * 256.0).round() as u8)
});

/// The number for a logarithm with 8 bits after the point.
///
/// Numbers around 0 are not real logarithms, so that 0 and negative numbers are possible.
pub(super) fn from_log(log: i32) -> i32 {
    if log < 0 {
        return from_log(-log).wrapping_neg();
    }
    let part = u32::from(POWERS[(log & 0xff) as usize]) | 0x100;
    match log >> 8 {
        size @ ..=9 => (part >> (9 - size)) as i32,
        size => (part << ((size - 9) & 31)) as i32,
    }
}

/// The logarithm of a number, with 8 bits after the point.
pub(super) fn to_log(number: u32) -> i32 {
    let number = u64::from(number) + u64::from(number >> 9);
    let size = u64::BITS - number.leading_zeros();
    // The 8 bits after the first one
    let part = number << 9 >> size & 0xff;
    (size << 8) as i32 + i32::from(LOGS[part as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logarithms() {
        for number in [0, 1, 2, 100, 255, 256, 1 << 20, 3 << 29] {
            assert_eq!(from_log(to_log(number)) as u32, number);
        }
        assert_eq!(from_log(-to_log(1000)), -1000);
        assert_eq!((POWERS[1], POWERS[255], LOGS[2], LOGS[255]), (1, 255, 3, 255));
    }
}
