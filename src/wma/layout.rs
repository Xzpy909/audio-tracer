//! What frames of WMA Professional and Lossless have in common: how blocks fill them, and what
//! comes before the blocks.

use super::Format;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// The settings for this.
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    /// Whether frames start with their size.
    pub has_sizes: bool,
    /// Whether frames say how to play them with a smaller range of loudness.
    has_compression: bool,
    /// The samples of a frame.
    pub frame: usize,
    /// How often the largest block, which is as long as the frame, can be cut in half.
    pub halves: u32,
    /// The samples of the smallest block.
    smallest: usize,
    /// Blocks of WMA Lossless can have all multiples of the smallest size. The ones of WMA
    /// Professional are halves of halves of the frame.
    is_lossless: bool,
    is_xma: bool,
}

const NOT_POSSIBLE: DecodeError = DecodeError::Invalid("the blocks of WMA do not fill a frame");

impl Layout {
    pub fn new(format: &Format, is_lossless: bool) -> Result<Self> {
        let flags = format.extra(14, 2)?;
        let usual = match format.sample_rate {
            ..=16000 => 512,
            16001..=22050 => 1024,
            22051..=48000 => 2048,
            48001..=96000 => 4096,
            _ => 8192,
        };
        let frame = match flags & 6 {
            2 => usual * 2,
            4 => usual / 2,
            6 => usual / 4,
            _ => usual,
        };
        let halves = flags >> 3 & 7;
        let smallest = frame >> halves;
        if format.channels > 8 || format.sample_rate > 384_000 || smallest < 64 {
            return Err(DecodeError::Unsupported("these settings of WMA"));
        }
        let (has_sizes, has_compression) = (flags & 0x40 != 0, flags & 0x80 != 0);
        Ok(Layout {
            has_sizes,
            has_compression,
            frame,
            halves,
            smallest,
            is_lossless,
            is_xma: false,
        })
    }

    /// The settings of XMA, which are always the same.
    pub fn xma(format: &Format) -> Result<Self> {
        if format.sample_rate > 384_000 {
            return Err(DecodeError::Unsupported("these settings of WMA"));
        }
        Ok(Layout {
            has_sizes: true,
            has_compression: true,
            frame: 512,
            halves: 2,
            smallest: 128,
            is_lossless: false,
            is_xma: true,
        })
    }

    /// Reads the sizes of all blocks. Each channel can have others.
    pub fn read_sizes(&self, bits: &mut BitReader, channels: usize) -> Result<Vec<Vec<usize>>> {
        let mut sizes = vec![Vec::new(); channels];
        let mut ends = vec![0; channels];
        // WMA Lossless has this even if there is only one size.
        let are_same = (self.halves == 0 && !self.is_lossless) || bits.flag()?;
        // The next block is for the channels that end first.
        let mut start = 0;
        while start < self.frame {
            let is_one = ends.iter().filter(|&&end| end == start).count() == 1;
            let is_last = start + self.smallest == self.frame;
            let mut members = Vec::new();
            for (channel, &end) in ends.iter().enumerate() {
                if end == start && (are_same || is_one || is_last || bits.flag()?) {
                    members.push(channel);
                }
            }
            let size = if is_last { self.smallest } else { self.read_size(bits)? };
            if members.is_empty() || start + size > self.frame {
                return Err(NOT_POSSIBLE);
            }
            for member in members {
                sizes[member].push(size);
                ends[member] += size;
            }
            start = ends.iter().copied().min().unwrap_or(self.frame);
        }
        Ok(sizes)
    }

    fn read_size(&self, bits: &mut BitReader) -> Result<usize> {
        if self.halves == 0 {
            return Ok(self.frame);
        }
        if self.is_lossless {
            return Ok(self.smallest * (bits.size(self.halves)? + 1));
        }
        let size = self.halves.ilog2() + 1;
        let halves = if self.halves == 2 || self.halves == 4 {
            // The largest size has only one bit.
            if bits.flag()? {
                1 + bits.bits(size - 1)?
            } else {
                0
            }
        } else {
            bits.bits(size)?
        };
        if halves > self.halves {
            return Err(DecodeError::Invalid("a block of WMA has a size that does not exist"));
        }
        Ok(self.frame >> halves)
    }

    /// Reads the last part before the blocks. The result is the range of samples that are part of
    /// the sound. The first and the last frame have others too. The start can be in the
    /// next frame, and the end of XMA after the last frame, in what comes out of the last block.
    pub fn read_range(&self, bits: &mut BitReader) -> Result<(usize, usize)> {
        if self.has_compression {
            bits.skip(8)?;
        }
        // XMA counts from other places. With these, a sound is as long as the file says.
        let (more_early, more_late) = if self.is_xma { (64, 192) } else { (0, 0) };
        let (mut early, mut end) = (0, self.frame);
        if bits.flag()? {
            let size = self.frame.ilog2() + 1;
            if bits.flag()? {
                early = bits.size(size)? + more_early;
            }
            if bits.flag()? {
                end = (self.frame + more_late).saturating_sub(bits.size(size)?);
            }
        }
        Ok((early, end))
    }
}
