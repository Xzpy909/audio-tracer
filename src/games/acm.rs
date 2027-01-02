//! ACM files of Interplay. A block is a table of numbers, which a filter bank turns into samples.

use super::{number, split, Decoder as AnyDecoder, Sound, CUT_OFF, NO_FORMAT};
use crate::error::{DecodeError, Result};
use crate::low_bits::BitReader;

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let (samples, channels) = (number(file, 4, 4)?, number(file, 8, 2)?);
    let (sample_rate, form) = (number(file, 10, 2)? as u32, number(file, 12, 2)?);
    let (level, rows) = (form & 15, form >> 4);
    if !(1..=2).contains(&channels) || rows == 0 || form >> 4 << level > 1 << 20 {
        return Err(NO_FORMAT);
    }
    let data = file.get(14..).ok_or(CUT_OFF)?;
    // The blocks have no size, so each step of the iterator decodes one from the same data.
    let blocks = samples.div_ceil(rows << level);
    // Even a block of silence has a few bytes.
    let blocks = blocks.min(data.len() / 3 + 1);
    let decoder = Decoder {
        level,
        rows,
        channels,
        position: 0,
        history: vec![0; 2 << level],
        rest: Vec::new(),
    };
    let sound = Sound::new(sample_rate, channels, vec![data; blocks], AnyDecoder::Acm(decoder));
    Ok(Sound { length: (samples / channels) as u64, ..sound })
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    /// A row of the table has two to the power of this columns.
    level: usize,
    rows: usize,
    channels: usize,
    /// The bits that were read before.
    position: usize,
    /// The last numbers in each part of the filter bank.
    history: Vec<i32>,
    /// A sample whose other channels are in the next block.
    rest: Vec<i32>,
}

const WRONG: DecodeError = DecodeError::Invalid("a block of ACM has a wrong code");

impl Decoder {
    pub fn decode(&mut self, file: &[u8]) -> Result<Vec<Vec<i32>>> {
        if self.position == file.len() * 8 {
            return Ok(vec![Vec::new(); self.channels]);
        }
        let mut bits = BitReader::new(file);
        bits.skip(self.position)?;
        let table = self.read(&mut bits);
        self.position = file.len() * 8 - bits.remaining();
        let mut table = table.inspect_err(|_| self.position = file.len() * 8)?;
        self.filter(&mut table);
        let mut samples = std::mem::take(&mut self.rest);
        samples.extend(table.iter().map(|&sample| i32::from((sample >> self.level) as i16)));
        self.rest = samples.split_off(samples.len() / self.channels * self.channels);
        Ok(split(samples, self.channels))
    }

    /// Reads the table of a block, one column after the other.
    fn read(&self, bits: &mut BitReader) -> Result<Vec<i32>> {
        let columns = 1 << self.level;
        let mut table = vec![0; self.rows * columns];
        bits.skip(4)?;
        let gain = bits.bits(16)? as i32;
        let mut numbers = Vec::new();
        for column in 0..columns {
            numbers.clear();
            read_column(bits, self.rows, &mut numbers)?;
            for (row, number) in table.chunks_exact_mut(columns).zip(&numbers) {
                row[column] = number * gain;
            }
        }
        Ok(table)
    }

    /// Puts the columns together, first the two halves of each row, and then the halves of those.
    fn filter(&mut self, table: &mut [i32]) {
        if self.level == 0 {
            return;
        }
        // The samples are made in groups of rows. This changes the result, as each one adds something.
        let rows = if self.level > 9 { 1 } else { (2048 >> self.level) - 2 };
        for group in table.chunks_mut(rows << self.level) {
            let mut history = &mut self.history[..];
            let mut width = 1 << (self.level - 1);
            mix(&mut history, group, width);
            group.iter_mut().step_by(width).for_each(|number| *number = number.wrapping_add(1));
            while width > 1 {
                width /= 2;
                mix(&mut history, group, width);
            }
        }
    }
}

/// Filters each of the `width` columns, where two numbers in a column make two new ones.
fn mix(history: &mut &mut [i32], group: &mut [i32], width: usize) {
    let (own, rest) = std::mem::take(history).split_at_mut(2 * width);
    *history = rest;
    for (column, last) in own.chunks_exact_mut(2).enumerate() {
        let (mut a, mut b) = (last[0], last[1]);
        for pair in group.chunks_exact_mut(2 * width) {
            let (c, d) = (pair[column], pair[column + width]);
            pair[column] = a.wrapping_add(b.wrapping_mul(2)).wrapping_add(c);
            pair[column + width] = c.wrapping_mul(2).wrapping_sub(b).wrapping_sub(d);
            (a, b) = (c, d);
        }
        (last[0], last[1]) = (a, b);
    }
}

/// Reads the numbers of a column. There can be some more than `rows`.
fn read_column(bits: &mut BitReader, rows: usize, numbers: &mut Vec<i32>) -> Result<()> {
    let kind = bits.bits(5)?;
    while numbers.len() < rows {
        match kind {
            0 => numbers.resize(rows, 0),
            3..=16 => numbers.push(bits.bits(kind)? as i32 - (1 << (kind - 1))),
            // Three numbers up to 1 or 2, or two up to 5, in one code
            19 | 22 | 29 => {
                let (size, count, most) = match kind {
                    19 => (5, 3, 3),
                    22 => (7, 3, 5),
                    _ => (7, 2, 11),
                };
                let mut code = bits.bits(size)? as i32;
                for _ in 0..count {
                    numbers.push(code % most - most / 2);
                    code /= most;
                }
                if code > 0 {
                    return Err(WRONG);
                }
            }
            17 | 18 | 20 | 21 | 23 | 24 | 26 | 27 => {
                // Every second of them has a code for two zeros.
                if matches!(kind, 17 | 20 | 23 | 26) && !bits.flag()? {
                    numbers.extend([0, 0]);
                    continue;
                }
                if !bits.flag()? {
                    numbers.push(0);
                    continue;
                }
                const NEAR: [i32; 4] = [-2, -1, 1, 2];
                const FAR: [i32; 4] = [-3, -2, 2, 3];
                let sign = |bit: u32| 2 * bit as i32 - 1;
                numbers.push(match kind {
                    17 | 18 => sign(bits.bits(1)?),
                    20 | 21 => NEAR[bits.size(2)?],
                    23 | 24 if !bits.flag()? => sign(bits.bits(1)?),
                    23 | 24 => FAR[bits.size(2)?],
                    _ => {
                        let code = bits.bits(3)? as i32;
                        code - if code < 4 { 4 } else { 3 }
                    }
                });
            }
            _ => return Err(WRONG),
        }
    }
    Ok(())
}
