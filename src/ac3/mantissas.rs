//! Reads the values of the lines, without their exponents.

use super::codebooks::*;
use super::tables::{FRAME_QUANTIZERS, QUANTIZERS};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// Values that were read together with others but are not used yet.
#[derive(Default)]
pub(super) struct Groups {
    three: Vec<f32>,
    five: Vec<f32>,
    eleven: Vec<f32>,
}

/// The value for a code of a quantizer with this number of steps.
#[inline]
fn step(code: u32, steps: u32) -> f32 {
    (2 * code as i32 - (steps as i32 - 1)) as f32 / steps as f32
}

/// A number with a sign, as a fraction from -1 to 1.
#[inline]
fn fraction(bits: &mut BitReader, size: u32) -> Result<f32> {
    Ok(bits.signed(size)? as f32 / (1 << (size - 1)) as f32)
}

impl Groups {
    /// Reads the value of a line. `level` is the result of the bit allocation. Gives `None` if
    /// nothing is stored for the line.
    #[inline]
    pub fn read(&mut self, bits: &mut BitReader, level: u8) -> Result<Option<f32>> {
        let take = |group: &mut Vec<f32>, bits: &mut BitReader, size, steps: u32, count: u32| {
            if group.is_empty() {
                let mut code = bits.bits(size)?;
                // The last value is the lowest digit, so the first one ends up on top.
                for _ in 0..count {
                    group.push(step(code % steps, steps));
                    code /= steps;
                }
            }
            Ok(group.pop())
        };
        let sizes = [5, 6, 7, 8, 9, 10, 11, 12, 14, 16];
        match QUANTIZERS[usize::from(level)] {
            0 => Ok(None),
            1 => take(&mut self.three, bits, 5, 3, 3),
            2 => take(&mut self.five, bits, 7, 5, 3),
            3 => Ok(Some(step(bits.bits(3)?, 7))),
            4 => take(&mut self.eleven, bits, 7, 11, 2),
            5 => Ok(Some(step(bits.bits(4)?, 15))),
            quantizer => Ok(Some(fraction(bits, sizes[usize::from(quantizer) - 6])?)),
        }
    }
}

/// Reads the lines of a channel for all six blocks at once ("adaptive hybrid transform"). Lines
/// that are not stored are `None`.
pub(super) fn read_frame(bits: &mut BitReader, levels: &[u8]) -> Result<Vec<Option<[f32; 6]>>> {
    let quantizers = levels.iter().map(|&level| FRAME_QUANTIZERS[usize::from(level)]);
    let mode = bits.bits(2)?;
    let highest = if mode < 2 { 12 } else { 17 };
    let has_gain = |quantizer: u8| mode > 0 && (8..highest).contains(&quantizer);
    let count = quantizers.clone().filter(|&quantizer| has_gain(quantizer)).count();
    // Quiet values can be stored with fewer bits: 1 fewer for 1, and 2 fewer for 2.
    let mut gains = Vec::with_capacity(count + 2);
    while gains.len() < count {
        match mode {
            3 => {
                let code = bits.bits(5)?;
                if code > 26 {
                    return Err(DecodeError::Invalid("a block of an AC-3 frame is damaged"));
                }
                gains.extend([code / 9, code / 3 % 3, code % 3]);
            }
            _ => gains.push(bits.bits(1)? * mode),
        }
    }
    let mut gains = gains.into_iter();
    quantizers
        .map(|quantizer| {
            let book: &[[i16; 6]] = match quantizer {
                0 => return Ok(None),
                1 => &BOOK_1,
                2 => &BOOK_2,
                3 => &BOOK_3,
                4 => &BOOK_4,
                5 => &BOOK_5,
                6 => &BOOK_6,
                7 => &BOOK_7,
                _ => {
                    let gain = if has_gain(quantizer) { gains.next().unwrap_or(0) } else { 0 };
                    let mut values = [0.0; 6];
                    for value in &mut values {
                        *value = read_scaled(bits, usize::from(quantizer) - 8, gain)?;
                    }
                    return Ok(Some(to_blocks(values)));
                }
            };
            let entry = book[bits.size(book.len().trailing_zeros())?];
            Ok(Some(to_blocks(entry.map(|value| f32::from(value) / 32768.0))))
        })
        .collect()
}

/// Reads one value of a quantizer that can have a gain.
fn read_scaled(bits: &mut BitReader, quantizer: usize, gain: u32) -> Result<f32> {
    /// The sizes of the values, and how the large ones are changed: a factor, and what is added to
    /// those that are positive or negative. In steps of 1/32768.
    const LARGE: [(u32, i16, [[i16; 3]; 2]); 12] = [
        (3, 0x1249, [[-0x2aab, 0x4000, -0x1555], [-0x1249, 0x2000, -0x0492]]),
        (4, 0x0889, [[-0x36db, 0x4000, -0x2db7], [-0x199a, 0x2000, -0x1333]]),
        (5, 0x0421, [[-0x3bbc, 0x4000, -0x3777], [-0x1ce7, 0x2000, -0x19ce]]),
        (6, 0x0208, [[-0x3def, 0x4000, -0x3bdf], [-0x1e7a, 0x2000, -0x1cf4]]),
        (7, 0x0102, [[-0x3efc, 0x4000, -0x3df8], [-0x1f3e, 0x2000, -0x1e7d]]),
        (8, 0x0081, [[-0x3f7f, 0x4000, -0x3efe], [-0x1fa0, 0x2000, -0x1f3f]]),
        (9, 0x0040, [[-0x3fc0, 0x4000, -0x3f7f], [-0x1fd0, 0x2000, -0x1fa0]]),
        (10, 0x0020, [[-0x3fe0, 0x4000, -0x3fc0], [-0x1fe8, 0x2000, -0x1fd0]]),
        (11, 0x0010, [[-0x3ff0, 0x4000, -0x3fe0], [-0x1ff4, 0x2000, -0x1fe8]]),
        (12, 0x0008, [[0; 3]; 2]),
        (14, 0x0002, [[0; 3]; 2]),
        (16, 0x0000, [[0; 3]; 2]),
    ];
    let (size, symmetric, large) = LARGE[quantizer];
    if gain == 0 {
        return Ok(fraction(bits, size)? * (1.0 + f32::from(symmetric) / 32768.0));
    }
    let small = fraction(bits, size - gain)?;
    if small > -1.0 {
        return Ok(small / (1 << gain) as f32);
    }
    // The lowest number means that a large value follows.
    let value = fraction(bits, if gain == 1 { size - 1 } else { size })?;
    let [factor, above, below] = large[gain as usize - 1].map(|c| f32::from(c) / 32768.0);
    Ok(value + value * factor + if value >= 0.0 { above } else { below })
}

/// The inverse of the transform over the six blocks.
fn to_blocks(values: [f32; 6]) -> [f32; 6] {
    use std::f32::consts::{FRAC_1_SQRT_2 as HALF, SQRT_2};
    // cos(j · (2i + 1) · π / 12) · √2, for the odd numbers
    const A: f32 = 1.366_025_4;
    const B: f32 = 0.366_025_4;
    // The same for 2: √2 · cos(π / 6)
    const C: f32 = 1.224_744_9;
    let [a, b, c, d, e, f] = values;
    let even = [a + C * c + HALF * e, a - SQRT_2 * e, a - C * c + HALF * e];
    let odd = [A * b + d + B * f, b - d - f, B * b - d + A * f];
    std::array::from_fn(|i| if i < 3 { even[i] + odd[i] } else { even[5 - i] - odd[5 - i] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_a_cosine_transform() {
        let values = [0.3, -0.5, 0.7, 0.2, -0.9, 0.4];
        for (i, block) in to_blocks(values).into_iter().enumerate() {
            let term = |(j, value): (usize, &f32)| {
                let angle = (j * (2 * i + 1)) as f32 * std::f32::consts::PI / 12.0;
                value * angle.cos() * if j == 0 { 1.0 } else { std::f32::consts::SQRT_2 }
            };
            let sum: f32 = values.iter().enumerate().map(term).sum();
            assert!((block - sum).abs() < 1e-5, "{i}: {block} and not {sum}");
        }
    }
}
