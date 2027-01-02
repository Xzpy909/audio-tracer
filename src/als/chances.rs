//! The arithmetic code of MPEG-4 ALS, which is for the upper bits of the numbers.

use super::tables::CHANCES;
use crate::bits::BitReader;
use crate::error::Result;

/// The bits that the decoder holds.
const BITS: u32 = 18;
const HALF: u32 = 1 << (BITS - 1);
const QUARTER: u32 = 1 << (BITS - 2);
/// The bits of the numbers in the table.
const SCALE: u32 = 14;

/// The bits that the decoder is ahead of the symbols.
const AHEAD: usize = BITS as usize - 2;

/// Reads symbols with an arithmetic code.
pub(super) struct Decoder<'a> {
    bits: BitReader<'a>,
    /// How many bits were read, also after the end of the packet, where they are 0.
    used: usize,
    low: u32,
    high: u32,
    value: u32,
}

impl<'a> Decoder<'a> {
    pub fn new(bits: &BitReader<'a>) -> Self {
        let mut decoder =
            Decoder { bits: bits.clone(), used: 0, low: 0, high: (1 << BITS) - 1, value: 0 };
        (0..BITS).for_each(|_| decoder.read());
        decoder
    }

    fn read(&mut self) {
        self.value = 2 * self.value + self.bits.bits(1).unwrap_or(0);
        self.used += 1;
    }

    /// Moves the reader that this one was made from to the end of the symbols.
    pub fn finish(self, bits: &mut BitReader) -> Result<()> {
        bits.skip(self.used - AHEAD)
    }

    /// Reads a symbol. With a larger `step`, the table has fewer symbols.
    pub fn next(&mut self, kind: usize, step: u32) -> u16 {
        let table = CHANCES[kind];
        let chance = |symbol: usize| u64::from(table[symbol << step]);
        let range = u64::from(self.high - self.low + 1);
        let target = ((u64::from(self.value - self.low + 1) << SCALE) - 1) / range;
        // The symbols come from the one with the largest number to the one with the smallest.
        let (mut from, mut to) = (0, (table.len() - 1) >> step);
        while to - from > 1 {
            let middle = (from + to) / 2;
            if chance(middle) > target {
                from = middle;
            } else {
                to = middle;
            }
        }
        self.high = self.low + ((range * chance(from)) >> SCALE) as u32 - 1;
        self.low += ((range * chance(from + 1)) >> SCALE) as u32;
        loop {
            if self.high >= HALF {
                let less = match self.low {
                    HALF.. => HALF,
                    QUARTER.. if self.high < HALF + QUARTER => QUARTER,
                    _ => return from as u16,
                };
                self.low -= less;
                self.high -= less;
                self.value -= less;
            }
            self.low *= 2;
            self.high = 2 * self.high + 1;
            self.read();
        }
    }
}
