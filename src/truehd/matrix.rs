//! Turns the channels as they are stored into those for the speakers.

use super::channels::{Rows, CHANNELS};
use super::header::DAMAGED;
use crate::bits::BitReader;
use crate::error::Result;

/// Replaces one channel by a sum of all channels.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Matrix {
    channel: usize,
    /// In steps of 1/16384.
    factors: [i32; CHANNELS],
    /// Whether the lowest bit of the sum is in the stream.
    pub has_low_bit: bool,
    /// How loud the noise is that is added, or 0 for none.
    noise: u32,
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
            matrix.has_low_bit = bits.flag()?;
            if matrix.channel >= channels || precision > 14 {
                return Err(DAMAGED);
            }
            let count = channels + if has_noise_channels { 2 } else { 0 };
            for factor in &mut matrix.factors[..count] {
                if bits.flag()? {
                    *factor = bits.signed(precision + 2)? << (14 - precision);
                }
            }
            if !has_noise_channels {
                matrix.noise = bits.bits(4)?;
            }
        }
        Ok(matrices)
    }
}

/// Runs all matrices for some samples. `low_bits` has the lowest bits for each matrix, in the bit
/// with its number. `steps` has how many of the lowest bits of each channel are not used.
pub(super) fn run_matrices(
    matrices: &[Matrix],
    rows: &mut Rows,
    range: std::ops::Range<usize>,
    low_bits: &[u16],
    steps: &[u32; CHANNELS],
    noise: &[i32; 256],
    noise_mask: usize,
) {
    for (i, matrix) in matrices.iter().enumerate() {
        let mask = -1 << steps[matrix.channel];
        let distance = matrices.len() - i;
        for (at, low_bits) in range.clone().zip(low_bits) {
            let row = &mut rows[at];
            let products = row.iter().zip(&matrix.factors);
            let mut sum: i64 = products.map(|(&a, &b)| i64::from(a) * i64::from(b)).sum();
            if matrix.noise > 0 {
                let noise = noise[(distance * (2 * at + 1) + at) & noise_mask];
                sum += i64::from(noise) << (7 + matrix.noise);
            }
            row[matrix.channel] = ((sum >> 14) as i32 & mask) + i32::from(low_bits >> i & 1);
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
