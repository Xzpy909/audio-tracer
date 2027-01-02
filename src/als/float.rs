//! What floating point samples in MPEG-4 ALS have apart from whole numbers.

use super::DAMAGED;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// Turns whole numbers with 24 bits into the samples that were stored.
#[derive(Clone, Debug)]
pub(super) struct Floats {
    /// The exponent for the loudest sound of each channel.
    exponents: Vec<u32>,
    words: Words,
}

impl Floats {
    pub fn new(channels: usize) -> Self {
        Floats { exponents: vec![127; channels], words: Words::new() }
    }

    /// Reads the rest of a frame.
    pub fn read(
        &mut self,
        bits: &mut BitReader,
        samples: &[&[i32]],
        is_start: bool,
    ) -> Result<Vec<Vec<f32>>> {
        // The size in bytes
        bits.skip(32)?;
        if is_start {
            self.words.clear();
        }
        if bits.flag()? {
            return Err(DecodeError::Unsupported("ALS with a factor for all samples"));
        }
        let mut channels = Vec::with_capacity(samples.len());
        for (&samples, exponent) in samples.iter().zip(&mut self.exponents) {
            // How many bytes the lowest bits need at most
            let most = 8 * bits.bits(2)?;
            let has_small = bits.flag()?;
            if bits.flag()? {
                *exponent = bits.bits(8)?;
            }
            // The samples that are 0 as a whole number are stored on their own.
            let mut more = vec![0; samples.len()];
            if has_small {
                let sizes = samples.iter().map(|&sample| if sample == 0 { 32 } else { 0 });
                self.words.read_numbers(bits, sizes, &mut more)?;
            }
            if most != 0 {
                let sizes = samples.iter().map(|&sample| match sample {
                    0 => 0,
                    _ => most.min(sample.unsigned_abs().leading_zeros().saturating_sub(8)),
                });
                self.words.read_numbers(bits, sizes, &mut more)?;
            }
            super::align(bits)?;
            let scale = 2f64.powi(*exponent as i32 - 127 - 23);
            let pairs = samples.iter().zip(&more);
            channels.push(pairs.map(|(&sample, &more)| join(sample, more, scale)).collect());
        }
        Ok(channels)
    }
}

/// Makes a sample from its whole number and the lowest bits of its mantissa.
fn join(sample: i32, more: u32, scale: f64) -> f32 {
    if sample == 0 {
        return crate::pcm::finite(f32::from_bits(more));
    }
    let whole = sample.unsigned_abs();
    // With the highest bit of the whole number at the top of the 24 bits
    let up = whole.leading_zeros().saturating_sub(8);
    let mantissa = (u64::from(whole) << up) + u64::from(more);
    let value = (mantissa as f64 * scale / f64::from(1 << up)) as f32;
    if sample < 0 {
        -value
    } else {
        value
    }
}

/// The code that starts the words anew, and the one that stops new words.
const CLEAR: usize = 256;
const STOP: usize = 257;
/// The number of the first word.
const FIRST: usize = 258;
const MOST: usize = 1 << 15;

/// Reads bytes with a code for words that were there before (LZW).
#[derive(Clone, Debug)]
struct Words {
    /// The word without its last byte, and that byte. These start from `FIRST`.
    words: Vec<(u16, u8)>,
    is_full: bool,
    /// The bits of a code.
    size: u32,
}

impl Words {
    fn new() -> Self {
        Words { words: Vec::new(), is_full: false, size: 9 }
    }

    fn clear(&mut self) {
        self.words.clear();
        (self.is_full, self.size) = (false, 9);
    }

    /// Reads a number for each sample with some bits. The others stay as they are.
    fn read_numbers(
        &mut self,
        bits: &mut BitReader,
        sizes: impl Iterator<Item = u32> + Clone,
        numbers: &mut [u32],
    ) -> Result<()> {
        let pairs = numbers.iter_mut().zip(sizes.clone()).filter(|&(_, size)| size != 0);
        if !bits.flag()? {
            for (number, size) in pairs {
                *number = bits.bits(size)?;
            }
            return Ok(());
        }
        let count = sizes.map(|size| size.div_ceil(8) as usize).sum();
        let bytes = self.read(bits, count)?;
        let mut rest = &bytes[..];
        for (number, size) in pairs {
            let (bytes, after) = rest.split_at(size.div_ceil(8) as usize);
            rest = after;
            let all = bytes.iter().fold(0, |number, &byte| number << 8 | u32::from(byte));
            *number = all >> (size.wrapping_neg() % 8);
        }
        Ok(())
    }

    fn read(&mut self, bits: &mut BitReader, count: usize) -> Result<Vec<u8>> {
        let mut output = Vec::with_capacity(count);
        let mut last = None;
        while output.len() < count {
            // The lowest bit comes first
            let code = (bits.bits(self.size)?.reverse_bits() >> (32 - self.size)) as usize;
            if code == CLEAR || code == MOST - 1 {
                self.clear();
                last = None;
            } else if code == STOP {
                self.is_full = true;
            } else if code == (1 << self.size) - 1 {
                self.size += 1;
            } else if code > FIRST + self.words.len() {
                // Words are only made one after the other.
                return Err(DAMAGED);
            } else {
                let start = output.len();
                if code < FIRST + self.words.len() {
                    self.write(code, &mut output);
                } else {
                    // The word that is made right now: the last one and its first byte again
                    self.write(last.ok_or(DAMAGED)?, &mut output);
                    output.push(output[start]);
                }
                if let Some(last) = last {
                    if !self.is_full && FIRST + self.words.len() < MOST {
                        self.words.push((last as u16, output[start]));
                    }
                }
                last = Some(code.min(FIRST + self.words.len()));
            }
        }
        output.truncate(count);
        Ok(output)
    }

    fn write(&self, mut code: usize, output: &mut Vec<u8>) {
        let start = output.len();
        while let Some(&(before, byte)) = code.checked_sub(FIRST).and_then(|i| self.words.get(i)) {
            output.push(byte);
            code = before.into();
        }
        output.push(code as u8);
        output[start..].reverse();
    }
}
