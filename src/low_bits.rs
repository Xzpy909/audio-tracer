//! Reads numbers from packets that start with the lowest bit of each byte.

use crate::bits::TOO_SHORT;
use crate::error::Result;

/// Reads bits from the lowest to the highest bit of each byte.
#[derive(Clone, Debug)]
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// In bits, from the start of `data`.
    position: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        BitReader { data, position: 0 }
    }

    /// The next bits, from the lowest one up. At least 57 are filled. After the end of the data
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
        u64::from_le_bytes(bytes) >> (self.position % 8)
    }

    #[inline]
    pub fn skip(&mut self, bits: usize) -> Result<()> {
        if bits > self.remaining() {
            // Nothing can be read after the end, not even what is shorter.
            self.position = self.data.len() * 8;
            return Err(TOO_SHORT);
        }
        self.position += bits;
        Ok(())
    }

    /// An unsigned number of `count` bits, at most 32.
    #[inline]
    pub fn bits(&mut self, count: u32) -> Result<u32> {
        let next = self.ahead();
        self.skip(count as usize)?;
        Ok((next & ((1 << count) - 1)) as u32)
    }

    /// Like `bits`, for numbers that are used as an index or a size.
    #[inline]
    pub fn size(&mut self, count: u32) -> Result<usize> {
        Ok(self.bits(count)? as usize)
    }

    #[inline]
    pub fn flag(&mut self) -> Result<bool> {
        Ok(self.bits(1)? == 1)
    }

    /// How many bits are 1 before the next 0, which is read too.
    #[inline]
    pub fn ones(&mut self) -> Result<u32> {
        let mut count = 0;
        loop {
            // The last bits of `ahead` can be missing.
            let ones = self.ahead().trailing_ones().min(56);
            count += ones;
            if ones < 56 {
                self.skip(ones as usize + 1)?;
                return Ok(count);
            }
            self.skip(56)?;
        }
    }

    /// How many bits are left.
    #[inline]
    pub fn remaining(&self) -> usize {
        self.data.len() * 8 - self.position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_across_bytes() {
        let mut bits = BitReader::new(&[0b0000_0101, 0b1111_1110]);
        assert_eq!(bits.bits(3).unwrap(), 0b101);
        assert_eq!(bits.bits(7).unwrap(), 0b100_0000);
        assert_eq!(bits.remaining(), 6);
        assert!(bits.ones().is_err());
        let mut data = [0xff; 20];
        data[19] = 0x7f;
        assert_eq!(BitReader::new(&data).ones().unwrap(), 159);
    }
}
