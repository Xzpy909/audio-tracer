//! Reads the lines of a block and how loud its bands are.

use super::super::steps::{unpack, Coefficients, Step};
use super::settings::Settings;
use super::tables::*;
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};

/// The codes of the format.
#[derive(Clone, Debug)]
pub(crate) struct Books {
    scales: Codes<u16>,
    changes: Codes<u16>,
    fours: Codes<u16>,
    pairs: Codes<u16>,
    singles: Codes<u16>,
    coefficients: [Codes<Step>; 2],
}

const TOO_MANY: DecodeError = DecodeError::Invalid("a block of WMA has too many lines");

impl Books {
    pub fn new() -> Self {
        Books {
            scales: Codes::new(unpack(&SCALES)),
            changes: Codes::new(unpack(&CHANGES)),
            fours: Codes::new(unpack(&FOURS)),
            pairs: Codes::new(unpack(&PAIRS)),
            singles: Codes::new(unpack(&SINGLES)),
            coefficients: COEFFICIENTS.each_ref().map(Coefficients::codes),
        }
    }

    /// Reads the levels of all lines. `dense` is where they start to be mostly 0. If the stream
    /// does not say it, some zeros in a row show it.
    pub fn read_lines(
        &self,
        bits: &mut BitReader,
        lines: &mut [f32],
        dense: usize,
        is_dense_known: bool,
    ) -> Result<()> {
        let size = lines.len();
        let codes = &self.coefficients[bits.size(1)?];
        let (mut line, mut zeros) = (0, 0);
        while line + 3 < dense && (is_dense_known || zeros <= size / 256) {
            // Once there were many zeros, the four lines are still read to the end.
            let mut is_sparse = false;
            for level in self.read_four(bits)? {
                lines[line] = 0.0;
                if level > 0 {
                    let level = level as f32;
                    lines[line] = if bits.flag()? { level } else { -level };
                    zeros = 0;
                } else {
                    zeros += 1;
                    is_sparse |= zeros > size / 256;
                }
                line += 1;
            }
            if is_sparse && !is_dense_known {
                break;
            }
        }
        lines[line..].fill(0.0);
        while line < size {
            let level = match codes.read(bits)? {
                Step::End => break,
                Step::Direct => {
                    let level = read_large(bits)?;
                    if bits.flag()? {
                        line += if !bits.flag()? {
                            bits.size(2)? + 1
                        } else if !bits.flag()? {
                            bits.size(size.ilog2())? + 4
                        } else {
                            return Err(DecodeError::Invalid("a block of WMA has a wrong code"));
                        };
                    }
                    level as f32
                }
                Step::Level { zeros, level } => {
                    line += usize::from(zeros);
                    level.into()
                }
            };
            let is_positive = bits.flag()?;
            *lines.get_mut(line).ok_or(TOO_MANY)? = if is_positive { level } else { -level };
            line += 1;
        }
        Ok(())
    }

    fn read_four(&self, bits: &mut BitReader) -> Result<[u32; 4]> {
        let four = u32::from(self.fours.read(bits)?);
        if four != NO_FOUR.into() {
            return Ok([four / 216, four / 36 % 6, four / 6 % 6, four % 6]);
        }
        let mut levels = [0; 4];
        for levels in levels.chunks_exact_mut(2) {
            let pair = self.pairs.read(bits)?;
            if pair != NO_PAIR {
                (levels[0], levels[1]) = (u32::from(pair) / 16, u32::from(pair) % 16);
                continue;
            }
            for level in levels {
                *level = self.singles.read(bits)?.into();
                if *level == LARGE.into() {
                    *level += read_large(bits)?;
                }
            }
        }
        Ok(levels)
    }
}

/// Reads a large level.
fn read_large(bits: &mut BitReader) -> Result<u32> {
    let mut size = 8;
    for more in [8, 8, 7] {
        if !bits.flag()? {
            break;
        }
        size += more;
    }
    bits.bits(size)
}

/// How loud the bands of a channel are.
#[derive(Clone, Debug, Default)]
pub(crate) struct Weights {
    /// The last ones that were read, and the size of the block they were for.
    read: Vec<i32>,
    place: usize,
    /// The ones for this block.
    now: Vec<i32>,
    step: i32,
    largest: i32,
    /// Whether this frame had weights before.
    is_known: bool,
}

impl Weights {
    /// Starts a frame.
    pub fn start(&mut self) {
        self.is_known = false;
    }

    /// `place` is the size of the block, as the steps from the largest size down.
    pub fn read(
        &mut self,
        bits: &mut BitReader,
        books: &Books,
        settings: &Settings,
        place: usize,
        is_first: bool,
    ) -> Result<()> {
        let bands = settings.sizes[place].edges.len() - 1;
        let is_new = is_first || bits.flag()?;
        self.now.clear();
        if is_new && !self.is_known {
            self.step = bits.bits(2)? as i32 + 1;
            let mut weight = 45 / self.step;
            for _ in 0..bands {
                weight += i32::from(books.scales.read(bits)?) - 60;
                self.now.push(weight);
            }
        } else {
            if self.read.is_empty() {
                return Err(DecodeError::Invalid("a block of WMA needs a frame that is missing"));
            }
            // Each band takes the weight from the band that was at its middle.
            let mut last = 0;
            let edges = &settings.sizes[self.place].edges;
            for band in settings.sizes[place].edges.windows(2) {
                let middle = ((band[0] + band[1] - 1) << place) / 2;
                while edges[last + 1] << self.place < middle {
                    last += 1;
                }
                self.now.push(self.read[last]);
            }
            let mut band = 0;
            while is_new && band < bands {
                let (same, change) = match books.changes.read(bits)? {
                    0 => break,
                    1 => {
                        let change = bits.bits(8)? as i32;
                        (bits.size(5)?, change)
                    }
                    code => (usize::from(code % 32), i32::from(code / 32)),
                };
                let is_louder = bits.flag()?;
                band += same;
                let weight = self.now.get_mut(band);
                *weight.ok_or(DecodeError::Invalid("a block of WMA has too many bands"))? +=
                    if is_louder { change } else { -change };
                band += 1;
            }
        }
        if is_new {
            self.read.clone_from(&self.now);
            self.place = place;
            self.is_known = true;
        }
        self.largest = self.now.iter().copied().max().unwrap_or(0);
        Ok(())
    }

    /// Makes the lines as loud as they should be.
    pub fn apply(&self, lines: &mut [f32], gain: i32, scale: f32, edges: &[usize]) -> Result<()> {
        for (band, &weight) in edges.windows(2).zip(&self.now) {
            let gain = gain - (self.largest - weight) * self.step;
            let gain = 10f32.powf(gain as f32 / 20.0) * scale;
            lines[band[0]..band[1]].iter_mut().for_each(|line| *line *= gain);
        }
        // Damaged packets can have numbers that are far too large.
        if lines.iter().all(|line| line.abs() < 1e10) {
            Ok(())
        } else {
            Err(DecodeError::Invalid("a block of WMA is far too loud"))
        }
    }
}
