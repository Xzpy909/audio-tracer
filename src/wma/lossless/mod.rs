//! WMA Lossless.
//!
//! Filters guess each sample from the ones before, and the stream has the differences. The filters
//! learn from each sample, so decoding can only start at a block that sets all of them again.

mod filters;

use super::frames::{DecodeFrame, Frames};
use super::layout::Layout;
use super::{Format, Sound};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use filters::{Cascade, Fixed, Together};

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    frames: Frames,
    samples: Samples,
}

/// Turns frames into samples.
#[derive(Clone, Debug)]
struct Samples {
    layout: Layout,
    /// The bits of a sample.
    depth: u32,
    /// Whether the encoder is not one of the first ones. Then blocks also say if they have a filter
    /// that this decoder does not know.
    is_new: bool,
    channels: Vec<Channel>,
    /// The settings of the last block that set everything again. Without them there is no sound.
    setup: Option<Setup>,
}

#[derive(Clone, Debug, Default)]
struct Channel {
    samples: Vec<i32>,
    is_coded: bool,
    /// The usual size of the differences, times the time it takes to change.
    mean: u32,
    cascade: Cascade,
}

/// What stays the same from one block to the next.
#[derive(Clone, Debug)]
struct Setup {
    has_sum: bool,
    fixed: Option<Fixed>,
    together: Option<Together>,
    /// How slowly the usual size of the differences changes.
    slowness: u32,
    /// All samples are multiples of this.
    step: i32,
}

const RESERVED: DecodeError = DecodeError::Unsupported("a part of WMA Lossless");

impl Decoder {
    pub fn new(format: &Format) -> Result<Self> {
        let layout = Layout::new(format, true)?;
        let depth = format.extra(0, 2)?;
        if !(8..=24).contains(&depth) {
            return Err(DecodeError::Unsupported("these settings of WMA Lossless"));
        }
        Ok(Decoder {
            frames: Frames::new(format.block, layout.has_sizes),
            samples: Samples {
                layout,
                depth,
                is_new: format.extra(14, 2)? & 0x100 != 0,
                channels: (0..format.channels).map(|_| Channel::default()).collect(),
                setup: None,
            },
        })
    }

    pub fn reset(&mut self) {
        self.frames.reset();
        self.samples.forget();
    }

    pub fn decode(&mut self, packet: &[u8], sound: &mut Sound) {
        self.frames.read(packet, &mut self.samples, sound);
    }

    pub fn finish(&mut self, sound: &mut Sound) {
        self.frames.finish(&mut self.samples, sound);
    }
}

impl DecodeFrame for Samples {
    const HAS_END: bool = false;

    fn decode(&mut self, bits: &mut BitReader) -> Result<Vec<Vec<f32>>> {
        let mut sizes = self.layout.read_sizes(bits, self.channels.len())?;
        let blocks = sizes.pop().unwrap_or_default();
        if sizes.iter().any(|others| *others != blocks) {
            return Err(DecodeError::Unsupported("WMA Lossless with different blocks"));
        }
        let (start, end) = self.layout.read_range(bits)?;
        let mut sound = vec![Vec::with_capacity(self.layout.frame); self.channels.len()];
        for size in blocks {
            let zeros = self.read_block(bits, size)?;
            // This also keeps damaged samples in the range.
            let unused = 32 - self.depth;
            for (sound, channel) in sound.iter_mut().zip(&self.channels) {
                let samples = channel.samples.iter();
                sound.extend(samples.map(|sample| {
                    (sample.wrapping_shl(zeros + unused)) as f32 * (1.0 / (1u32 << 31) as f32)
                }));
            }
        }
        for sound in &mut sound {
            sound.truncate(end);
            sound.drain(..start.min(end));
        }
        Ok(sound)
    }

    fn forget(&mut self) {
        self.setup = None;
    }
}

impl Samples {
    /// Reads a block. The result is how many bits at the end of each sample are 0 and left out.
    fn read_block(&mut self, bits: &mut BitReader, size: usize) -> Result<u32> {
        // Decoding can start here.
        let is_start = bits.flag()?;
        if is_start {
            self.setup = None;
            self.setup = Some(self.read_setup(bits)?);
        }
        let is_raw = bits.flag()?;
        for channel in &mut self.channels {
            channel.is_coded = is_raw || bits.flag()?;
        }
        if !is_raw && self.is_new && bits.flag()? {
            return Err(RESERVED);
        }
        let zeros = if bits.flag()? { bits.bits(5)? } else { 0 };
        if is_raw {
            let depth = self.depth.checked_sub(zeros).filter(|&depth| depth > 0);
            let depth = depth.ok_or(DecodeError::Invalid("a sample of WMA has no bits"))?;
            for channel in &mut self.channels {
                channel.samples.clear();
                for _ in 0..size {
                    channel.samples.push(bits.signed(depth)?);
                }
            }
            return Ok(zeros);
        }
        let missing = DecodeError::Invalid("a block of WMA needs a frame that is missing");
        let setup = self.setup.as_mut().ok_or(missing)?;
        for channel in &mut self.channels {
            channel.samples.clear();
            if channel.is_coded {
                channel.read(bits, size, is_start.then_some(self.depth), setup)?;
                channel.cascade.set_speed(is_start);
                channel.cascade.undo(&mut channel.samples);
            } else {
                channel.samples.resize(size, 0);
            }
        }
        if let Some(together) = &mut setup.together {
            together.undo(&mut self.channels);
        }
        if let ([left, right], true) = (&mut self.channels[..], setup.has_sum) {
            for (left, right) in left.samples.iter_mut().zip(&mut right.samples) {
                *left = left.wrapping_sub(*right >> 1);
                *right = right.wrapping_add(*left);
            }
        }
        if let Some(fixed) = &mut setup.fixed {
            for (i, channel) in self.channels.iter_mut().enumerate() {
                fixed.undo(i, &mut channel.samples);
            }
        }
        if setup.step != 1 {
            for sample in self.channels.iter_mut().flat_map(|channel| &mut channel.samples) {
                *sample = sample.wrapping_mul(setup.step);
            }
        }
        Ok(zeros)
    }

    fn read_setup(&mut self, bits: &mut BitReader) -> Result<Setup> {
        if bits.flag()? {
            // Another way to store the differences
            return Err(RESERVED);
        }
        let has_fixed = bits.flag()?;
        let has_sum = bits.flag()?;
        let has_together = bits.flag()?;
        let count = self.channels.len();
        let fixed = if has_fixed { Some(Fixed::read(bits, count)?) } else { None };
        let together =
            if has_together { Some(Together::read(bits, count, self.depth)?) } else { None };
        let has_start = bits.flag()?;
        for channel in &mut self.channels {
            channel.mean = 0;
            channel.cascade = Cascade::read(bits, has_start, !self.is_new, self.depth)?;
        }
        Ok(Setup {
            has_sum,
            fixed,
            together,
            slowness: bits.bits(3)?,
            step: bits.bits(8)? as i32 + 1,
        })
    }
}

impl Channel {
    /// Reads the differences. `depth` is only there if the decoder starts here.
    fn read(
        &mut self,
        bits: &mut BitReader,
        size: usize,
        depth: Option<u32>,
        setup: &Setup,
    ) -> Result<()> {
        if bits.flag()? {
            // Where the sound changes suddenly. This is only a help for encoders.
            bits.skip(size.ilog2() as usize)?;
        }
        let slowness = setup.slowness;
        if let Some(depth) = depth {
            self.mean = bits.bits(depth)? << (slowness + 1);
            self.samples.push(bits.signed(depth + u32::from(setup.has_sum))?);
        }
        while self.samples.len() < size {
            let mut value = 0;
            while bits.flag()? {
                value += 1;
            }
            if value >= 32 {
                let size = bits.bits(5)? + 1;
                value += bits.bits(size)?;
            }
            let mean = (self.mean + (1 << slowness)) >> (slowness + 1);
            if mean > 1 {
                let size = (mean - 1).ilog2() + 1;
                value = value.wrapping_shl(size).wrapping_add(bits.bits(size)?);
            }
            self.mean = self.mean.wrapping_add(value).wrapping_sub(self.mean >> slowness);
            self.samples.push((value >> 1) as i32 ^ -((value & 1) as i32));
        }
        Ok(())
    }
}
