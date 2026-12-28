//! The last step: whole numbers of the right size, and floating point samples.

use super::block::{Float, LowBits};
use super::DAMAGED;
use crate::error::Result;
use crate::low_bits::BitReader;

/// A kind of samples that has a part of its bits stored on their own.
pub(super) trait Finish {
    /// Reads the settings before the extra bits.
    fn read_settings(&mut self, bits: &mut BitReader) -> Result<()>;

    /// Gives the bits of a finished sample.
    fn finish(&self, sample: i32, bits: &mut BitReader) -> Result<u32>;

    /// Adds a finished sample to the checksum.
    fn check(sum: u32, sample: u32) -> u32;
}

/// Adds the extra bits to the samples of a block.
pub(super) fn add_extra<T: Finish>(
    mut kind: T,
    channels: &mut [Vec<i32>],
    extra: &[u8],
    has_settings: bool,
) -> Result<()> {
    let (check, extra) = extra.split_first_chunk().ok_or(DAMAGED)?;
    let mut bits = BitReader::new(extra);
    if has_settings {
        kind.read_settings(&mut bits)?;
    }
    let mut sum = !0;
    for i in 0..channels[0].len() {
        for channel in channels.iter_mut() {
            let sample = kind.finish(channel[i], &mut bits)?;
            sum = T::check(sum, sample);
            channel[i] = sample as i32;
        }
    }
    if sum != u32::from_le_bytes(*check) {
        return Err(DAMAGED);
    }
    Ok(())
}

impl LowBits {
    /// Adds the bits that are always the same.
    #[inline]
    pub fn add_same(&self, sample: i32) -> i32 {
        if self.zeros > 0 {
            sample << self.zeros
        } else if self.ones > 0 {
            (sample.wrapping_add(1) << self.ones).wrapping_sub(1)
        } else if self.copies > 0 {
            let last = sample & 1;
            (sample.wrapping_add(last) << self.copies).wrapping_sub(last)
        } else {
            sample
        }
    }

    /// How many bits there are below the stored sample.
    pub fn count(&self) -> u32 {
        self.stored + self.zeros + self.ones + self.copies
    }
}

impl Finish for LowBits {
    fn read_settings(&mut self, bits: &mut BitReader) -> Result<()> {
        self.most_bits = bits.bits(5)?;
        Ok(())
    }

    #[inline]
    fn finish(&self, sample: i32, bits: &mut BitReader) -> Result<u32> {
        let mut left_out = 0;
        if self.most_bits > 0 {
            let size =
                if sample < 0 { !sample } else { sample }.checked_ilog2().map_or(0, |i| i + 1);
            left_out = (size + self.stored).saturating_sub(self.most_bits).min(self.stored);
        }
        let stored = self.stored - left_out;
        let sample = (sample << stored) as u32 | bits.bits(stored)?;
        Ok(self.add_same((sample << left_out) as i32) as u32)
    }

    fn check(sum: u32, sample: u32) -> u32 {
        sum.wrapping_mul(9).wrapping_add((sample & 0xffff) * 3).wrapping_add(sample >> 16)
    }
}

/// The bits of the flags for floating point.
const ONES: u8 = 1;
const SAME: u8 = 2;
const STORED: u8 = 4;
const SPECIAL_ZEROS: u8 = 8;
const NEGATIVE_ZEROS: u8 = 0x10;

impl Float {
    /// Gives the bits of a sample without the extra bits. It can be off a bit, or exact if nothing
    /// was left out.
    #[inline]
    pub fn finish_without_extra(&self, sample: i32) -> u32 {
        let sample = sample << self.shift;
        if sample == 0 {
            return 0;
        }
        let mut size = sample.unsigned_abs();
        let mut exponent = self.exponent;
        if size >= 1 << 24 {
            let shift = 8 - size.leading_zeros();
            size >>= shift;
            exponent += shift as i32;
        } else {
            let shift = self.normalize(&mut size, &mut exponent);
            if self.flags & ONES != 0 {
                size |= (1 << shift) - 1;
            }
        }
        join(sample < 0, exponent as u32, size)
    }

    /// Moves the highest bit to its place, as far as the exponent allows it. Gives how far.
    #[inline]
    fn normalize(&self, size: &mut u32, exponent: &mut i32) -> u32 {
        if *exponent == 0 {
            return 0;
        }
        // There is no bit above the place, and at least one bit is 1.
        let distance = size.leading_zeros() as i32 - 8;
        let shift = distance.min(*exponent - 1);
        *size <<= shift;
        // Without the highest bit, the exponent is 0.
        *exponent -= if distance > shift { shift + 1 } else { shift };
        // The last step before an exponent of 0 does not move the bits.
        shift as u32
    }
}

fn join(is_negative: bool, exponent: u32, mantissa: u32) -> u32 {
    u32::from(is_negative) << 31 | (exponent & 0xff) << 23 | mantissa & 0x7f_ffff
}

impl Finish for Float {
    fn read_settings(&mut self, bits: &mut BitReader) -> Result<()> {
        self.least_zeros = bits.bits(5)?;
        self.most_ones = bits.bits(5)?;
        Ok(())
    }

    #[inline]
    fn finish(&self, sample: i32, bits: &mut BitReader) -> Result<u32> {
        if sample == 0 {
            // Very small samples, and zeros with a sign
            return Ok(if self.flags & SPECIAL_ZEROS != 0 && bits.flag()? {
                let mantissa = bits.bits(23)?;
                let exponent = if self.exponent >= 25 { bits.bits(8)? } else { 0 };
                join(bits.flag()?, exponent, mantissa)
            } else if self.flags & (SPECIAL_ZEROS | NEGATIVE_ZEROS)
                == SPECIAL_ZEROS | NEGATIVE_ZEROS
            {
                join(bits.flag()?, 0, 0)
            } else {
                0
            });
        }
        let sample = sample << self.shift;
        let mut size = sample.unsigned_abs();
        if size == 1 << 24 {
            // Not a number, or endless
            let mantissa = if bits.flag()? { bits.bits(23)? } else { 0 };
            return Ok(join(sample < 0, 255, mantissa));
        }
        if size > 1 << 24 || size == 0 {
            return Err(DAMAGED);
        }
        let mut exponent = self.exponent;
        let shift = self.normalize(&mut size, &mut exponent);
        if shift > 0 {
            if self.flags & ONES != 0 || self.flags & SAME != 0 && bits.flag()? {
                size |= (1 << shift) - 1;
            } else if self.flags & STORED != 0 {
                let mut zeros = 0;
                if self.most_ones > 0 {
                    zeros = shift.saturating_sub(self.most_ones);
                }
                zeros = zeros.max(self.least_zeros.min(shift));
                size |= bits.bits(shift - zeros)? << zeros;
            }
        }
        Ok(join(sample < 0, exponent as u32, size))
    }

    fn check(sum: u32, sample: u32) -> u32 {
        sum.wrapping_mul(27)
            .wrapping_add((sample & 0x7f_ffff) * 9)
            .wrapping_add((sample >> 23 & 0xff) * 3)
            .wrapping_add(sample >> 31)
    }
}
