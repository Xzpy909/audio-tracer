//! Reads numbers and codes from Vorbis packets, which start with the lowest bit of each byte.

use crate::bits::TOO_SHORT;
use crate::error::Result;

#[derive(Clone)]
pub(super) struct BitReader<'a> {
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
        if bits > self.data.len() * 8 - self.position {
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

    /// A number in the floating point format of Vorbis.
    pub fn float(&mut self) -> Result<f32> {
        let bits = self.bits(32)?;
        let mantissa = f64::from(bits & 0x1f_ffff) * if bits >> 31 == 1 { -1.0 } else { 1.0 };
        let exponent = (bits >> 21 & 0x3ff) as i32 - 788;
        Ok((mantissa * 2f64.powi(exponent)) as f32)
    }
}

/// How many bits a number has.
pub(super) fn length(number: usize) -> u32 {
    usize::BITS - number.leading_zeros()
}
