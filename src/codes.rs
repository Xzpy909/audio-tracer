//! Codes with different lengths, where no code is the start of another one (Huffman codes).

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// The codes of a table that is part of a format.
#[derive(Clone, Debug)]
pub(crate) struct Codes<T> {
    /// For all numbers of `FAST` bits: the code they start with, as its length and its value. The
    /// length is 0 if the code is longer.
    fast: Vec<(u8, T)>,
    /// The longer codes with their first bit at the top, from the lowest one: the code, its length
    /// and its value.
    slow: Vec<(u32, u8, T)>,
}

const FAST: u32 = 9;
const NO_CODE: DecodeError = DecodeError::Invalid("a packet has a code that does not exist");

impl<T: Copy + Default> Codes<T> {
    /// Takes the length and the value of each code. The first code has only zeros, and each one is
    /// the next that is possible.
    pub fn new(codes: impl IntoIterator<Item = (u32, T)>) -> Self {
        let mut fast = vec![(0, T::default()); 1 << FAST];
        let mut slow = Vec::new();
        let mut next = 0u64;
        for (length, value) in codes {
            let code = next as u32;
            debug_assert!(next < 1 << 32 && next.is_multiple_of(1 << (32 - length)));
            next += 1 << (32 - length);
            if length <= FAST {
                let start = (code >> (32 - FAST)) as usize;
                fast[start..start + (1 << (FAST - length))].fill((length as u8, value));
            } else {
                slow.push((code, length as u8, value));
            }
        }
        debug_assert!(next <= 1 << 32);
        Codes { fast, slow }
    }

    /// Reads a code and gives its value.
    #[inline]
    pub fn read(&self, bits: &mut BitReader) -> Result<T> {
        let ahead = (bits.ahead() >> 32) as u32;
        let (length, value) = self.fast[(ahead >> (32 - FAST)) as usize];
        if length > 0 {
            bits.skip(length.into())?;
            return Ok(value);
        }
        // The last code that is not above the bits
        let after = self.slow.partition_point(|code| code.0 <= ahead);
        let &(code, length, value) = after.checked_sub(1).map(|i| &self.slow[i]).ok_or(NO_CODE)?;
        if (code ^ ahead).leading_zeros() < length.into() {
            return Err(NO_CODE);
        }
        bits.skip(length.into())?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_long_codes() {
        // 0, 10, 110 and so on. The last one, with only ones, does not exist.
        let codes = Codes::new((1..=20).map(|length| (length, length)));
        for length in 1..=20 {
            let data = ((!0u64 << (33 - length)) as u32).to_be_bytes();
            let mut bits = BitReader::new(&data);
            assert_eq!(codes.read(&mut bits).unwrap(), length);
            assert_eq!(bits.position(), length as usize);
        }
        assert!(codes.read(&mut BitReader::new(&[0xff; 4])).is_err());
        assert!(codes.read(&mut BitReader::new(&[0xff])).is_err());
    }
}
