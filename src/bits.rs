//! Reads numbers from packets that start with the highest bit of each byte.

use crate::error::{DecodeError, Result};

/// Reads bits from the highest to the lowest bit of each byte.
#[derive(Clone, Debug)]
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// In bits, from the start of `data`.
    position: usize,
}

pub(crate) const TOO_SHORT: DecodeError = DecodeError::Invalid("a packet ends too early");

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        BitReader { data, position: 0 }
    }

    /// The next bits, from the highest one down. At least 57 are filled. After the end of the data
    /// they are 0.
    #[inline]
    pub fn ahead(&self) -> u64 {
        let start = self.position / 8;
        let bytes = match self.data.get(start..start + 8) {
            Some(bytes) => bytes.try_into().unwrap(),
            None => {
                let rest = self.data.get(start..).unwrap_or(&[]);
                std::array::from_fn(|i| rest.get(i).copied().unwrap_or(0))
            }
        };
        u64::from_be_bytes(bytes) << (self.position % 8)
    }

    #[inline]
    pub fn skip(&mut self, bits: usize) -> Result<()> {
        if bits > self.remaining() {
            return Err(TOO_SHORT);
        }
        self.position += bits;
        Ok(())
    }

    #[inline]
    pub fn flag(&mut self) -> Result<bool> {
        Ok(self.bits(1)? == 1)
    }

    /// An unsigned number of `count` bits, at most 32.
    #[inline]
    pub fn bits(&mut self, count: u32) -> Result<u32> {
        let next = self.ahead();
        self.skip(count as usize)?;
        Ok((next >> 1 >> (63 - count)) as u32)
    }

    /// Like `bits`, for numbers that are used as an index or a size.
    #[inline]
    pub fn size(&mut self, count: u32) -> Result<usize> {
        Ok(self.bits(count)? as usize)
    }

    /// A number of `count` bits with a sign. There is at least one bit.
    #[inline]
    pub fn signed(&mut self, count: u32) -> Result<i32> {
        Ok((self.bits(count)? << (32 - count)) as i32 >> (32 - count))
    }

    /// How many bits are left.
    #[inline]
    pub fn remaining(&self) -> usize {
        self.data.len() * 8 - self.position
    }

    /// Moves past `count` bits, and gives a reader for them. It can also read what is left of their
    /// last byte.
    pub fn split(&mut self, count: usize) -> Result<BitReader<'a>> {
        let position = self.position;
        self.skip(count)?;
        Ok(BitReader { data: &self.data[..self.position.div_ceil(8)], position })
    }

    /// How many bits were read.
    pub fn position(&self) -> usize {
        self.position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_across_bytes() {
        let mut bits = BitReader::new(&[0b1010_0000, 0b1111_1111]);
        assert_eq!(bits.bits(3).unwrap(), 0b101);
        assert_eq!(bits.bits(6).unwrap(), 1);
        assert_eq!(bits.bits(0).unwrap(), 0);
        assert_eq!((bits.remaining(), bits.position()), (7, 9));
        assert_eq!(bits.signed(6).unwrap(), -1);
        assert!(bits.flag().unwrap());
        assert!(bits.flag().is_err());
    }
}
