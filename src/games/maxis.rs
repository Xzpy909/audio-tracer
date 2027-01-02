//! Sound of Maxis games, which Electronic Arts used too. 28 samples of a channel have 15 bytes.

use super::{limit, number, Decoder as AnyDecoder, Sound, CUT_OFF, NO_FORMAT};
use crate::error::Result;

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let channels = number(file, 10, 2)?;
    let sample_rate = number(file, 12, 4)? as u32;
    if !(1..=2).contains(&channels) || number(file, 22, 2)? != 16 {
        return Err(NO_FORMAT);
    }
    let data = file.get(24..).ok_or(CUT_OFF)?;
    let packets = data.chunks(15 * channels * 64).collect();
    let decoder = AnyDecoder::Maxis(Decoder { last: vec![[0; 2]; channels] });
    Ok(Sound::new(sample_rate, channels, packets, decoder))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    /// The last two samples of each channel, with the newest one first.
    last: Vec<[i32; 2]>,
}

/// Factors for the last two samples, in steps of 1/256.
pub(super) const FACTORS: [[i32; 2]; 4] = [[0, 0], [240, 0], [460, -208], [392, -220]];

/// Turns a code into a number with a sign and 24 bits.
pub(super) fn change(code: u8, shift: u8) -> i32 {
    (i32::from(code) << 28) >> (shift + 8)
}

/// Adds a change to what the last samples make likely.
pub(super) fn next(last: &mut [i32; 2], change: i32, [a, b]: [i32; 2]) -> i32 {
    let sample = limit((change + last[0] * a + last[1] * b + 128) >> 8);
    *last = [sample, last[0]];
    sample
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let count = self.last.len();
        let mut output = vec![Vec::new(); count];
        for block in packet.chunks_exact(15 * count) {
            let (heads, codes) = block.split_at(count);
            for (i, (last, output)) in self.last.iter_mut().zip(&mut output).enumerate() {
                let factors = FACTORS[usize::from(heads[i] >> 4 & 3)];
                let shift = heads[i] & 15;
                for byte in codes.iter().skip(i).step_by(count) {
                    for code in [byte >> 4, byte & 15] {
                        output.push(next(last, change(code, shift), factors));
                    }
                }
            }
        }
        Ok(output)
    }
}
