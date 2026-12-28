//! Turns the channels as they are stored into those for the speakers.

use super::channels::{Rows, CHANNELS};
use super::header::DAMAGED;
use crate::bits::BitReader;
use crate::error::Result;

/// How many bits of a factor are for what is less than 1.
const SHIFT: u32 = 18;

/// Factors are never larger than this. With it, no sum has more than 64 bits.
const MOST: i64 = 1 << 26;

/// Replaces one channel by a sum of all channels.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Matrix {
    channel: usize,
    /// How much of each channel it takes. See [`SHIFT`].
    factors: [i64; CHANNELS],
    /// How much the factors change with each packet.
    changes: [i64; CHANNELS],
    /// How many of the lowest bits of the sum are in the stream.
    pub low_bits: u32,
    /// How loud the noise is that is added, or 0 for none.
    noise: u32,
    /// How the factors are stored. This is only for parts with objects, which can change the factors
    /// without all of this.
    precision: u32,
    shift: u32,
    /// The channels that have a factor, with a bit for each.
    used: u32,
    change_size: u32,
    change_precision: u32,
}

/// The noise that some streams need. It is the same in every decoder.
#[derive(Clone, Debug, Default)]
pub(super) struct Noise {
    pub seed: u32,
    /// How loud it is, if it has channels of its own.
    pub shift: u32,
    /// Whether it has two channels of its own. If not, the matrices add it.
    pub has_channels: bool,
}

impl Matrix {
    /// Reads all matrices. `channels` is how many channels there are without noise.
    pub fn read_all(
        bits: &mut BitReader,
        channels: usize,
        has_noise_channels: bool,
    ) -> Result<Vec<Self>> {
        let mut matrices = vec![Matrix::default(); bits.size(4)?];
        for matrix in &mut matrices {
            matrix.channel = bits.size(4)?;
            let precision = bits.bits(4)?;
            matrix.low_bits = bits.bits(1)?;
            if matrix.channel >= channels || precision > 14 {
                return Err(DAMAGED);
            }
            let count = channels + if has_noise_channels { 2 } else { 0 };
            for factor in &mut matrix.factors[..count] {
                if bits.flag()? {
                    *factor = i64::from(bits.signed(precision + 2)?) << (SHIFT - precision);
                }
            }
            if !has_noise_channels {
                matrix.noise = bits.bits(4)?;
            }
        }
        Ok(matrices)
    }

    /// Reads what is new in the matrices of a part with objects.
    pub fn update_all(
        matrices: &mut Vec<Self>,
        bits: &mut BitReader,
        channels: usize,
    ) -> Result<()> {
        if bits.flag()? {
            if bits.flag()? {
                // How they change stays the same.
                matrices.resize(bits.size(4)? + 1, Matrix::default());
                for matrix in matrices.iter_mut() {
                    matrix.channel = bits.size(4)?;
                    matrix.precision = bits.bits(4)?;
                    if matrix.channel >= channels || matrix.precision > 14 {
                        return Err(DAMAGED);
                    }
                    matrix.shift = SHIFT - 1 + bits.bits(3)? - matrix.precision;
                    matrix.low_bits = bits.bits(2)?;
                    matrix.noise = bits.bits(4)?;
                    matrix.used = bits.bits(channels as u32)?;
                }
            }
            for matrix in matrices.iter_mut() {
                let size = matrix.precision + 2;
                matrix.factors = matrix.read_numbers(bits, size, matrix.shift)?;
            }
        }
        if !bits.flag()? {
            matrices.iter_mut().for_each(|matrix| matrix.changes = [0; CHANNELS]);
        } else if bits.flag()? {
            if bits.flag()? {
                for matrix in matrices.iter_mut() {
                    matrix.change_size = bits.bits(4)?;
                    matrix.change_precision = bits.bits(2)?;
                }
            }
            for matrix in matrices.iter_mut() {
                matrix.changes = if matrix.change_size == 0 {
                    [0; CHANNELS]
                } else {
                    // At least 0, as the precision is at most 14
                    let shift = matrix.shift - matrix.change_precision;
                    matrix.read_numbers(bits, matrix.change_size + 1, shift)?
                };
            }
        }
        Ok(())
    }

    /// Reads a number for each channel that has a factor.
    fn read_numbers(&self, bits: &mut BitReader, size: u32, shift: u32) -> Result<[i64; CHANNELS]> {
        let mut numbers = [0; CHANNELS];
        for (i, number) in numbers.iter_mut().enumerate() {
            if self.used >> i & 1 == 1 {
                *number = i64::from(bits.signed(size)?) << shift;
                if number.abs() > MOST {
                    return Err(DAMAGED);
                }
            }
        }
        Ok(numbers)
    }

    /// Goes on with the factors at the end of a packet.
    pub fn finish_packet(&mut self) -> Result<()> {
        for (factor, change) in self.factors.iter_mut().zip(&self.changes) {
            *factor += change;
            if factor.abs() > MOST {
                return Err(DAMAGED);
            }
        }
        Ok(())
    }
}

/// Runs all matrices for some samples. `low_bits` has the lowest bits for each matrix, with three
/// bits for each. `steps` has how many of the lowest bits of each channel are not used, and `samples`
/// is how many a packet has.
pub(super) fn run_matrices(
    matrices: &[Matrix],
    rows: &mut Rows,
    range: std::ops::Range<usize>,
    low_bits: &[u64],
    steps: &[u32; CHANNELS],
    noise: &[i32; 256],
    samples: usize,
) {
    let noise_mask = samples.next_power_of_two() - 1;
    for (i, matrix) in matrices.iter().enumerate() {
        let mask = -1 << steps[matrix.channel];
        let distance = matrices.len() - i;
        for (at, low_bits) in range.clone().zip(low_bits) {
            let row = &mut rows[at];
            let products = row.iter().zip(&matrix.factors);
            let mut sum: i64 = products.map(|(&a, &b)| i64::from(a) * b).sum();
            if matrix.changes != [0; CHANNELS] {
                let products = row.iter().zip(&matrix.changes);
                let change: i64 = products.map(|(&a, &b)| i64::from(a) * b).sum();
                // The part of the packet that is over
                let part = at * ((1 << 16) / samples);
                sum += ((change >> SHIFT) * part as i64) << (SHIFT - 16);
            }
            if matrix.noise > 0 {
                let noise = noise[(distance * (2 * at + 1) + at) & noise_mask];
                sum += i64::from(noise) << (11 + matrix.noise);
            }
            row[matrix.channel] =
                ((sum >> SHIFT) as i32 & mask).wrapping_add((low_bits >> (3 * i) & 7) as i32);
        }
    }
}

impl Noise {
    /// Fills two channels with noise.
    pub fn fill_channels(&mut self, rows: &mut [[i32; CHANNELS]], first: usize) {
        for row in rows {
            let next = self.seed >> 7;
            row[first] = i32::from((self.seed >> 15) as i8) << self.shift;
            row[first + 1] = i32::from(next as i8) << self.shift;
            self.seed = (next ^ next << 5 ^ self.seed << 16) & 0x7f_ffff;
        }
    }

    /// Makes the noise that the matrices of a packet can add.
    pub fn fill(&mut self, noise: &mut [i32]) {
        for value in noise {
            let next = self.seed >> 15;
            *value = i32::from(NOISE[next as usize & 255]);
            self.seed = (self.seed << 8 ^ next ^ next << 5) & 0x7f_ffff;
        }
    }
}

/// This table is from the crate `truehd`, see NOTICE.
#[rustfmt::skip]
const NOISE: [i8; 256] = [
    30, 51, 22, 54, 3, 7, -4, 38, 14, 55, 46, 81, 22, 58, -3, 2,
    52, 31, -7, 51, 15, 44, 74, 30, 85, -17, 10, 33, 18, 80, 28, 62,
    10, 32, 23, 69, 72, 26, 35, 17, 73, 60, 8, 56, 2, 6, -2, -5,
    51, 4, 11, 50, 66, 76, 21, 44, 33, 47, 1, 26, 64, 48, 57, 40,
    38, 16, -10, -28, 92, 22, -18, 29, -10, 5, -13, 49, 19, 24, 70, 34,
    61, 48, 30, 14, -6, 25, 58, 33, 42, 60, 67, 17, 54, 17, 22, 30,
    67, 44, -9, 50, -11, 43, 40, 32, 59, 82, 13, 49, -14, 55, 60, 36,
    48, 49, 31, 47, 15, 12, 4, 65, 1, 23, 29, 39, 45, -2, 84, 69,
    0, 72, 37, 57, 27, 41, -15, -16, 35, 31, 14, 61, 24, 0, 27, 24,
    16, 41, 55, 34, 53, 9, 56, 12, 25, 29, 53, 5, 20, -20, -8, 20,
    13, 28, -3, 78, 38, 16, 11, 62, 46, 29, 21, 24, 46, 65, 43, -23,
    89, 18, 74, 21, 38, -12, 19, 12, -19, 8, 15, 33, 4, 57, 9, -8,
    36, 35, 26, 28, 7, 83, 63, 79, 75, 11, 3, 87, 37, 47, 34, 40,
    39, 19, 20, 42, 27, 34, 39, 77, 13, 42, 59, 64, 45, -1, 32, 37,
    45, -5, 53, -6, 7, 36, 50, 23, 6, 32, 9, -21, 18, 71, 27, 52,
    -25, 31, 35, 42, -1, 68, 63, 52, 26, 43, 66, 37, 41, 25, 40, 70,
];
