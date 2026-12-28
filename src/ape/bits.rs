//! Reads the codes for the samples. Each version of the format has its own.

use super::DAMAGED;
use crate::error::Result;

/// Reads a packet. It has numbers of 4 bytes with the lowest byte first, and the bits of each number
/// start with the highest one.
pub(super) struct BitReader<'a> {
    data: &'a [u8],
    /// In bits, from the start of `data`.
    position: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8], position: usize) -> Self {
        BitReader { data, position }
    }

    /// The next bits, from the highest one down. At least 33 are filled.
    #[inline]
    fn ahead(&self) -> u64 {
        let start = self.position / 32 * 4;
        let bytes: [u8; 8] = match self.data.get(start..start + 8) {
            Some(bytes) => bytes.try_into().unwrap(),
            None => {
                let rest = self.data.get(start..).unwrap_or(&[]);
                std::array::from_fn(|i| rest.get(i).copied().unwrap_or(0))
            }
        };
        u64::from_le_bytes(bytes).rotate_left(32) << (self.position % 32)
    }

    fn skip(&mut self, bits: u32) -> Result<()> {
        self.position += bits as usize;
        // The range decoder reads a bit more than it needs.
        if self.position > self.data.len() * 8 + 64 {
            return Err(DAMAGED);
        }
        Ok(())
    }

    /// A number of `count` bits, at most 32.
    pub fn bits(&mut self, count: u32) -> Result<u32> {
        let next = self.ahead();
        self.skip(count)?;
        Ok((next >> 32 >> (32 - count)) as u32)
    }

    #[inline]
    fn byte(&mut self) -> Result<u32> {
        // This is only for whole bytes, and then the last two bits turn the order around.
        let byte = self.data.get((self.position / 8) ^ 3).copied().unwrap_or(0);
        self.skip(8)?;
        Ok(byte.into())
    }

    /// The number of bits that are 0 before the next one that is 1. This reads all of them.
    fn zeros(&mut self) -> Result<u32> {
        let mut count = 0;
        loop {
            let zeros = (self.ahead() >> 32 << 32).leading_zeros();
            if zeros < 32 {
                self.skip(zeros + 1)?;
                return Ok(count + zeros);
            }
            self.skip(32)?;
            count += 32;
        }
    }

    /// A number that starts with its high part as a row of zeros.
    pub fn rice(&mut self, size: u32) -> Result<u32> {
        let high = self.zeros()?;
        let low = self.bits(size)?;
        Ok(high.wrapping_shl(size) | low)
    }
}

/// Positive and negative numbers take turns.
fn with_sign(value: u32) -> i32 {
    let half = (value >> 1) as i32;
    if value & 1 == 1 {
        half + 1
    } else {
        -half
    }
}

/// How many bits a number has.
fn bit_length(value: u32) -> u32 {
    32 - value.leading_zeros()
}

/// Reads the samples of a channel up to version 3.85. The size of the codes comes from the mean of
/// the last 64 samples.
pub(super) fn read_by_mean(bits: &mut BitReader, count: usize) -> Result<Vec<i32>> {
    let mut values: Vec<u32> = Vec::new();
    let mut sum = 0u32;
    for i in 0..count {
        let size = match i {
            0..=4 => 10,
            5..=63 => bit_length(sum / i as u32 / 2),
            _ => bit_length(sum >> 7),
        };
        let value = bits.rice(size.min(31))?;
        values.push(value);
        sum = sum.wrapping_add(value);
        if i >= 64 {
            sum = sum.wrapping_sub(values[i - 64]);
        }
    }
    Ok(values.into_iter().map(with_sign).collect())
}

/// Reads the samples of a channel from version 3.86 to 3.89.
pub(super) fn read_by_sum(bits: &mut BitReader, count: usize, version: u16) -> Result<Vec<i32>> {
    let mut size = Size::START;
    let mut values = Vec::new();
    for _ in 0..count {
        let mut high = bits.zeros()?;
        if version > 3880 {
            size.bits += high / 16 * 4;
            high %= 16;
        }
        if size.bits > 27 {
            return Err(DAMAGED);
        }
        let value = high.wrapping_shl(size.bits) | bits.bits(size.bits)?;
        size.sum = size.sum.wrapping_add(value).wrapping_sub(size.sum.wrapping_add(8) >> 4);
        size.update();
        values.push(with_sign(value));
    }
    Ok(values)
}

/// How large the numbers of a channel are. It follows them slowly.
#[derive(Clone, Copy, Debug)]
pub(super) struct Size {
    bits: u32,
    sum: u32,
}

impl Size {
    pub const START: Self = Size { bits: 10, sum: 1 << 14 };

    /// Moves the bits one step closer to the sum.
    fn update(&mut self) {
        if self.bits > 0 && self.sum < 1 << (self.bits + 4) {
            self.bits -= 1;
        } else if self.bits < 27 && self.sum >= 1 << (self.bits + 5) {
            self.bits += 1;
        }
    }
}

/// How often each high part comes up, summed up, out of 65536. After the last one here, each has
/// one more. There are 64.
///
/// These tables come from Monkey's Audio, and are also in the crate `oxideav-ape`. See LICENSE-OXIDEAV.
type Chances = &'static [u32];

const CHANCES_BEFORE_3990: Chances = &[
    0, 14824, 28224, 39348, 47855, 53994, 58171, 60926, 62682, 63786, 64463, 64878, 65126, 65276,
    65365, 65419, 65450, 65469, 65480, 65487, 65491, 65493,
];
const CHANCES: Chances = &[
    0, 19578, 36160, 48417, 56323, 60899, 63265, 64435, 64971, 65232, 65351, 65416, 65447, 65466,
    65476, 65482, 65485, 65488, 65490,
];

/// Stands for a number that does not fit.
const LAST_HIGH_PART: u32 = 63;

/// Reads codes that have a part of a bit, from version 3.90 on.
pub(super) struct RangeDecoder<'a, 'b> {
    bits: &'b mut BitReader<'a>,
    version: u16,
    range: u32,
    low: u32,
    last_byte: u32,
}

impl<'a, 'b> RangeDecoder<'a, 'b> {
    pub fn new(bits: &'b mut BitReader<'a>, version: u16) -> Result<Self> {
        bits.position = bits.position.next_multiple_of(8);
        // The first byte is never used.
        bits.skip(8)?;
        let first = bits.byte()?;
        Ok(RangeDecoder { bits, version, range: 1 << 7, low: first >> 1, last_byte: first })
    }

    /// Goes to the place where the codes of the next channel start.
    pub fn finish(mut self) -> Result<()> {
        self.fill()?;
        self.bits.position = self.bits.position.saturating_sub(16);
        Ok(())
    }

    #[inline]
    fn fill(&mut self) -> Result<()> {
        while self.range <= 1 << 23 {
            let byte = self.bits.byte()?;
            self.low = self.low << 8 | (self.last_byte << 7 | byte >> 1) & 0xff;
            self.last_byte = byte;
            self.range <<= 8;
            if self.range == 0 {
                return Err(DAMAGED);
            }
        }
        Ok(())
    }

    /// Reads a number below `count`, if the data is not damaged. All of them have the same size.
    #[inline]
    fn below(&mut self, count: u32) -> Result<u32> {
        self.fill()?;
        self.range /= count;
        let value = self.low.checked_div(self.range).ok_or(DAMAGED)?;
        self.low %= self.range;
        Ok(value)
    }

    #[inline]
    fn high_part(&mut self, chances: Chances) -> Result<u32> {
        self.fill()?;
        self.range >>= 16;
        let place = self.low / self.range;
        let (part, start, width) = match chances.iter().position(|&end| place < end) {
            Some(next) => (next - 1, chances[next - 1], chances[next] - chances[next - 1]),
            None if place < 1 << 16 => {
                let last = chances.len() - 1;
                (last + (place - chances[last]) as usize, place, 1)
            }
            None => return Err(DAMAGED),
        };
        self.low -= start * self.range;
        self.range *= width;
        Ok(part as u32)
    }

    /// Reads the next number of a channel.
    #[inline]
    pub fn read(&mut self, size: &mut Size) -> Result<i64> {
        let value = if self.version >= 3990 {
            self.read_new(size)?
        } else {
            let value = self.read_old(*size)?;
            u64::from(value)
        };
        let half_up = value.div_ceil(2) as u32;
        size.sum = size.sum.wrapping_add(half_up).wrapping_sub(size.sum.wrapping_add(16) >> 5);
        size.update();
        let half = (value >> 1) as i64;
        Ok(if value & 1 == 1 { half + 1 } else { -half })
    }

    fn read_new(&mut self, size: &Size) -> Result<u64> {
        let mut unit = (size.sum / 32).max(1);
        let mut high = self.high_part(CHANCES)?;
        while high == LAST_HIGH_PART {
            high = self.below(1 << 16)? << 16 | self.below(1 << 16)?;
            if high != 1 {
                break;
            }
            // Newer programs use this for numbers that are still too large.
            unit = 1 << 15;
            high = self.high_part(CHANCES)?;
        }
        let low = if unit < 1 << 16 {
            self.below(unit)?.into()
        } else {
            let step = 1 << (bit_length(unit) - 16);
            let first = self.below(unit / step + 1)?;
            u64::from(first) * u64::from(step) + u64::from(self.below(step)?)
        };
        Ok(u64::from(high) * u64::from(unit) + low)
    }

    fn read_old(&mut self, size: Size) -> Result<u32> {
        let mut high = self.high_part(CHANCES_BEFORE_3990)?;
        let count = if high == LAST_HIGH_PART {
            high = 0;
            self.below(1 << 5)?
        } else {
            size.bits.saturating_sub(1)
        };
        if count > 31 {
            return Err(DAMAGED);
        }
        let low = if count <= 16 || self.version < 3910 {
            self.below(1 << count)?
        } else {
            self.below(1 << 16)? | self.below(1 << (count - 16))? << 16
        };
        Ok((high << count).wrapping_add(low))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_across_words() {
        let mut bits = BitReader::new(&[0x04, 0x03, 0x02, 0x01, 0x08, 0x07, 0x06, 0x05], 0);
        assert_eq!(bits.byte().unwrap(), 1);
        assert_eq!(bits.bits(12).unwrap(), 0x020);
        assert_eq!(bits.bits(32).unwrap(), 0x3040_5060);
        assert_eq!(bits.rice(2).unwrap(), 1 << 2 | 0b11);
    }
}
