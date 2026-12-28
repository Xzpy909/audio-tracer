//! Codebooks: Huffman codes, and the numbers they stand for.

use super::bits::{length, read_float, BitReader};
use crate::error::{DecodeError, Result};

#[derive(Debug)]
pub(super) struct Codebook {
    /// How many numbers belong to each code.
    pub dimensions: usize,
    /// The numbers of each code, one after the other. Empty if the book only gives codes.
    numbers: Vec<f32>,
    /// For all numbers of `FAST` bits: the entry they start with, times 64, plus the length of the
    /// code. It is 0 when the code is longer.
    fast: Vec<u32>,
    /// The longer codes, with their first bit at the top: the code, its length and the entry.
    slow: Vec<(u32, u8, u32)>,
}

const FAST: u32 = 10;
const BAD_CODES: DecodeError = DecodeError::Invalid("the codes of a Vorbis codebook do not fit");
const NO_CODE: DecodeError = DecodeError::Invalid("a Vorbis code does not exist");
/// Far more than any encoder uses for all codebooks together.
pub(super) const MOST_NUMBERS: usize = 1 << 23;

impl Codebook {
    /// Reads a codebook of the setup. `left` is how many numbers it may still have.
    pub fn read(bits: &mut BitReader, left: &mut usize) -> Result<Self> {
        if bits.bits(24)? != 0x56_4342 {
            return Err(DecodeError::Invalid("a Vorbis codebook does not start as it should"));
        }
        let dimensions = bits.size(16)?;
        let entries = bits.size(24)?;
        let mut take = |count: Option<usize>| {
            let rest = count.and_then(|count| left.checked_sub(count));
            *left = rest.ok_or(DecodeError::Unsupported("a very large Vorbis codebook"))?;
            Ok(())
        };
        take(Some(entries))?;
        let mut lengths = vec![0u8; entries];
        if bits.flag()? {
            // The lengths only go up, and there is a count for each.
            let mut size = bits.bits(5)? as u8 + 1;
            let mut start = 0;
            while start < entries {
                let count = bits.size(length(entries - start))?;
                if size > 32 || count > entries - start {
                    return Err(BAD_CODES);
                }
                lengths[start..start + count].fill(size);
                start += count;
                size += 1;
            }
        } else {
            let sparse = bits.flag()?;
            for size in &mut lengths {
                if !sparse || bits.flag()? {
                    *size = bits.bits(5)? as u8 + 1;
                }
            }
        }
        let (fast, slow) = make_codes(&lengths)?;

        let kind = bits.bits(4)?;
        let mut numbers = Vec::new();
        if kind == 1 || kind == 2 {
            let lowest = read_float(bits)?;
            let step = read_float(bits)?;
            let size = bits.bits(4)? + 1;
            let adds_up = bits.flag()?;
            if dimensions == 0 {
                return Err(DecodeError::Invalid("a Vorbis codebook has no dimensions"));
            }
            take(entries.checked_mul(dimensions))?;
            let steps = if kind == 1 { root(entries, dimensions) } else { entries * dimensions };
            let steps: Vec<f32> =
                (0..steps).map(|_| Ok(bits.bits(size)? as f32)).collect::<Result<_>>()?;
            numbers.reserve_exact(entries * dimensions);
            for entry in 0..entries {
                let mut last = 0.0;
                let mut rest = entry;
                for i in 0..dimensions {
                    let place = if kind == 1 { rest % steps.len() } else { entry * dimensions + i };
                    if kind == 1 {
                        rest /= steps.len();
                    }
                    let number = steps[place] * step + lowest + last;
                    if !number.is_finite() {
                        return Err(DecodeError::Invalid("a Vorbis codebook has bad numbers"));
                    }
                    if adds_up {
                        last = number;
                    }
                    numbers.push(number);
                }
            }
        } else if kind != 0 {
            return Err(DecodeError::Invalid("a Vorbis codebook has an unknown kind"));
        }
        Ok(Codebook { dimensions, numbers, fast, slow })
    }

    /// Whether the codes stand for numbers.
    pub fn has_numbers(&self) -> bool {
        !self.numbers.is_empty()
    }

    /// Reads a code. Gives the index of its entry.
    #[inline]
    pub fn entry(&self, bits: &mut BitReader) -> Result<usize> {
        let next = bits.ahead();
        let found = self.fast[(next & ((1 << FAST) - 1)) as usize];
        if found != 0 {
            bits.skip((found & 63) as usize)?;
            return Ok((found >> 6) as usize);
        }
        let next = (next as u32).reverse_bits();
        // The last code that is not above the bits
        let after = self.slow.partition_point(|code| code.0 <= next);
        let &(code, length, entry) = after.checked_sub(1).map(|i| &self.slow[i]).ok_or(NO_CODE)?;
        if (code ^ next).leading_zeros() < u32::from(length) {
            return Err(NO_CODE);
        }
        bits.skip(usize::from(length))?;
        Ok(entry as usize)
    }

    /// Reads a code. Gives the numbers it stands for.
    #[inline]
    pub fn numbers(&self, bits: &mut BitReader) -> Result<&[f32]> {
        let entry = self.entry(bits)?;
        Ok(&self.numbers[entry * self.dimensions..][..self.dimensions])
    }
}

/// The largest number that is at most `entries` when it is raised to the power of `dimensions`.
fn root(entries: usize, dimensions: usize) -> usize {
    let fits = |number: usize| {
        let power = u32::try_from(dimensions).ok().and_then(|power| number.checked_pow(power));
        power.is_some_and(|power| power <= entries)
    };
    let mut number = (entries as f64).powf(1.0 / dimensions as f64) as usize;
    while fits(number + 1) {
        number += 1;
    }
    while number > 0 && !fits(number) {
        number -= 1;
    }
    number
}

type Codes = (Vec<u32>, Vec<(u32, u8, u32)>);

/// Gives each entry the first code of its length that is still free.
fn make_codes(lengths: &[u8]) -> Result<Codes> {
    let mut fast = vec![0; 1 << FAST];
    let mut slow = Vec::new();
    let mut used = lengths.iter().enumerate().filter(|(_, &length)| length > 0);
    if let (Some((entry, 1)), None) = (used.next(), used.next()) {
        // A book with one code. It has one bit, and both of its values are fine.
        fast.fill((entry as u32) << 6 | 1);
        return Ok((fast, slow));
    }
    // For each length, the start of a free range of codes that has this length. At most one can be
    // free for each.
    let mut free = [None; 33];
    free[0] = Some(0u32);
    for (entry, &length) in lengths.iter().enumerate().filter(|(_, &length)| length > 0) {
        let (entry, size) = (entry as u32, usize::from(length));
        let from = (0..=size).rev().find(|&i| free[i].is_some()).ok_or(BAD_CODES)?;
        let code = free[from].take().unwrap();
        for (i, free) in free.iter_mut().enumerate().take(size + 1).skip(from + 1) {
            *free = Some(code | 1 << (32 - i));
        }
        if u32::from(length) <= FAST {
            let start = code.reverse_bits() as usize;
            for place in (start..1 << FAST).step_by(1 << length) {
                fast[place] = entry << 6 | u32::from(length);
            }
        } else {
            slow.push((code, length, entry));
        }
    }
    if free.iter().any(Option::is_some) && !slow.is_empty() | fast.iter().any(|&code| code != 0) {
        return Err(BAD_CODES);
    }
    slow.sort_unstable();
    Ok((fast, slow))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_of_the_specification() {
        // The example in section 3.2.1, with one long code split up to test both tables
        let (fast, slow) = make_codes(&[2, 4, 4, 4, 4, 2, 3, 3]).unwrap();
        let codes = ["00", "0100", "0101", "0110", "0111", "10", "110", "111"];
        for (entry, code) in codes.iter().enumerate() {
            let bits = code.chars().rev().fold(0, |sum, bit| sum << 1 | usize::from(bit == '1'));
            assert_eq!(fast[bits], (entry << 6 | code.len()) as u32, "{code}");
        }
        assert!(slow.is_empty());
        let lengths: Vec<u8> = (1..=20).chain([20]).collect();
        let (fast, slow) = make_codes(&lengths).unwrap();
        let book = Codebook { dimensions: 1, numbers: Vec::new(), fast, slow };
        for entry in 0..20 {
            let data = ((1u64 << entry) - 1).to_le_bytes();
            assert_eq!(book.entry(&mut BitReader::new(&data)).unwrap(), entry);
        }
    }

    #[test]
    fn codes_that_do_not_fit() {
        assert!(make_codes(&[1, 1, 1]).is_err());
        assert!(make_codes(&[1, 2]).is_err());
        assert!(make_codes(&[0, 1, 0]).is_ok());
    }

    #[test]
    fn roots() {
        assert_eq!((root(81, 4), root(80, 4), root(6561, 8), root(5, 1)), (3, 2, 3, 5));
        assert_eq!((root(0, 3), root(1, 70000)), (0, 1));
    }
}
