//! The codes for the samples.

use super::block::{from_log, to_log, Flags};
use super::{Channels, DAMAGED};
use crate::error::Result;
use crate::low_bits::BitReader;

/// About 5 of 7 numbers are below the first mean, 5 of 7 of the others are below the sum of the
/// first two, and so on. It has 4 bits after the point.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Mean(pub u32);

impl Mean {
    #[inline]
    fn get(self) -> u32 {
        (self.0 >> 4) + 1
    }

    /// A number was above it. `speed` is 128 for the first mean, and half of it for each other.
    #[inline]
    fn rise(&mut self, speed: u32) {
        self.0 = self.0.wrapping_add((self.0.wrapping_add(speed) / speed).wrapping_mul(5));
    }

    /// A number was below it.
    #[inline]
    fn fall(&mut self, speed: u32) {
        self.0 = self.0.wrapping_sub((self.0.wrapping_add(speed - 2) / speed).wrapping_mul(2));
    }
}

/// How much the samples of a channel can be off.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Limit {
    /// A slow mean of the logarithms of the samples. It has 8 more bits after the point.
    pub loudness: i32,
    /// The bitrate, with 16 more bits after the point, and how it changes.
    pub bitrate: i32,
    pub bitrate_step: i32,
    /// The most that a sample can be off. If it is 0, all is exact.
    error: u32,
}

impl Limit {
    fn loudness(&self) -> i32 {
        self.loudness.wrapping_add(128) >> 8
    }

    /// Moves the loudness closer to this one.
    #[inline]
    fn hear(&mut self, logarithm: i32) {
        self.loudness = self.loudness.wrapping_sub(self.loudness()).wrapping_add(logarithm);
    }
}

/// What is known from the samples before.
#[derive(Clone, Debug, Default)]
pub(super) struct Codes {
    pub means: [[Mean; 3]; 2],
    pub limits: [Limit; 2],
    /// How many samples from here are 0.
    zeros: u32,
    /// The code of the last sample also says that this one is below the first mean, or that it is
    /// not.
    next_is_low: bool,
    next_is_high: bool,
}

impl Codes {
    /// Reads the samples of the channels. With a correction, it also gives how much to add to each
    /// sample.
    pub fn read(
        &mut self,
        flags: Flags,
        samples: usize,
        main: &[u8],
        correction: Option<&[u8]>,
    ) -> Result<(Channels, Option<Channels>)> {
        let mut bits = BitReader::new(main);
        let mut correction_bits = correction.filter(|data| !data.is_empty()).map(BitReader::new);
        let count = if flags.has_one_channel() { 1 } else { 2 };
        let mut channels = vec![Vec::with_capacity(samples); count];
        let mut corrections = correction.map(|_| channels.clone());
        for _ in 0..samples {
            for (i, channel) in channels.iter_mut().enumerate() {
                let (sample, off) = self.read_one(flags, i, &mut bits, correction_bits.as_mut())?;
                channel.push(sample);
                if let Some(corrections) = &mut corrections {
                    corrections[i].push(off);
                }
            }
        }
        Ok((channels, corrections))
    }

    #[inline]
    fn read_one(
        &mut self,
        flags: Flags,
        i: usize,
        bits: &mut BitReader,
        correction: Option<&mut BitReader>,
    ) -> Result<(i32, i32)> {
        let is_quiet = self.means[0][0].0 < 2 && self.means[1][0].0 < 2;
        if is_quiet && !self.next_is_low && !self.next_is_high {
            if self.zeros > 0 {
                self.zeros -= 1;
            } else {
                self.zeros = read_count(bits)?;
                if self.zeros > 0 {
                    self.means = Default::default();
                }
            }
            if self.zeros > 0 {
                if flags.is_hybrid() {
                    self.limits[i].hear(0);
                }
                return Ok((0, 0));
            }
        }

        // How many means are below the sample
        let above = if self.next_is_low {
            self.next_is_low = false;
            0
        } else {
            let mut ones = bits.ones()?;
            if ones > 15 {
                if ones > 16 {
                    return Err(DAMAGED);
                }
                ones = read_count(bits)?.wrapping_add(16);
            }
            let before = u32::from(self.next_is_high);
            self.next_is_high = ones & 1 == 1;
            self.next_is_low = !self.next_is_high;
            (ones >> 1) + before
        };
        if flags.is_hybrid() && i == 0 {
            self.update_limits(flags);
        }

        let means = &mut self.means[i];
        let mut low = 0u32;
        let range;
        if above == 0 {
            range = means[0].get();
            means[0].fall(128);
        } else {
            low = means[0].get();
            means[0].rise(128);
            if above == 1 {
                range = means[1].get();
                means[1].fall(64);
            } else {
                low = low.wrapping_add(means[1].get());
                means[1].rise(64);
                range = means[2].get();
                if above == 2 {
                    means[2].fall(32);
                } else {
                    low = low.wrapping_add((above - 2).wrapping_mul(range));
                    means[2].rise(32);
                }
            }
        }

        let error = self.limits[i].error;
        if error == 0 {
            // This is the only way without a loss.
            low = low.wrapping_add(read_below(bits, range - 1)?);
            if flags.is_hybrid() && flags.follows_loudness() {
                self.limits[i].hear(to_log(low & 0x7fff_ffff));
            }
            return Ok((if bits.flag()? { !low } else { low } as i32, 0));
        }

        let first = low & 0x7fff_ffff;
        let last = (low.wrapping_add(range - 1) & 0x7fff_ffff).max(first);
        let (mut low, mut high) = (first, last);
        let mut middle = (low + high + 1) >> 1;
        while high - low > error {
            if bits.flag()? {
                low = middle;
            } else {
                high = middle - 1;
            }
            middle = (low + high + 1) >> 1;
        }
        let is_negative = bits.flag()?;
        let mut off = 0;
        if let Some(correction) = correction {
            let exact = low.wrapping_add(read_below(correction, high - low)?);
            off = exact.wrapping_sub(middle) as i32;
        }
        if flags.follows_loudness() {
            self.limits[i].hear(to_log(middle));
        }
        Ok(if is_negative { (!middle as i32, off.wrapping_neg()) } else { (middle as i32, off) })
    }

    fn update_limits(&mut self, flags: Flags) {
        let count = if flags.has_one_channel() { 1 } else { 2 };
        let mut bitrates = [0; 2];
        for (limit, bitrate) in self.limits[..count].iter_mut().zip(&mut bitrates) {
            limit.bitrate = limit.bitrate.wrapping_add(limit.bitrate_step);
            *bitrate = limit.bitrate >> 16;
        }
        if !flags.follows_loudness() {
            for (limit, bitrate) in self.limits.iter_mut().zip(bitrates) {
                limit.error = from_log(bitrate) as u32;
            }
            return;
        }
        let loudness = [self.limits[0].loudness(), self.limits[1].loudness()];
        if count == 2 && flags.is_balanced() {
            // The second number is the difference of the channels here.
            let balance = (loudness[1] - loudness[0] + bitrates[1] + 1) >> 1;
            let both = bitrates[0];
            bitrates = if balance > both {
                [0, 2 * both]
            } else if -balance > both {
                [2 * both, 0]
            } else {
                [both - balance, both + balance]
            };
        }
        for ((limit, bitrate), loudness) in self.limits.iter_mut().zip(bitrates).zip(loudness) {
            let log = loudness - bitrate + 0x100;
            limit.error = if log > 0 { from_log(log) as u32 } else { 0 };
        }
    }
}

/// Reads a number that starts with how many bits it has.
fn read_count(bits: &mut BitReader) -> Result<u32> {
    match bits.ones()? {
        size @ 0..=1 => Ok(size),
        size @ 2..=32 => Ok(bits.bits(size - 1)? | 1 << (size - 1)),
        _ => Err(DAMAGED),
    }
}

/// Reads a number from 0 to `most`. The low ones can have one bit less.
#[inline]
fn read_below(bits: &mut BitReader, most: u32) -> Result<u32> {
    if most == 0 {
        return Ok(0);
    }
    let size = most.ilog2();
    let short_codes = ((2u64 << size) - 1 - u64::from(most)) as u32;
    let next = bits.ahead();
    let code = (next & ((1 << size) - 1)) as u32;
    if code < short_codes {
        bits.skip(size as usize)?;
        return Ok(code);
    }
    bits.skip(size as usize + 1)?;
    Ok((code << 1 | (next >> size & 1) as u32) - short_codes)
}
