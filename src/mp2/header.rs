//! The start of a frame.

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// The kinds of MPEG audio that this module knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    /// MP1
    One,
    /// MP2
    Two,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Header {
    /// Whether it is MPEG-2, which has the low sample rates.
    pub is_low_rate: bool,
    pub has_check: bool,
    /// For all channels, in thousands of bits per second. It is 0 if the stream does not say it, which is
    /// known as the free format.
    pub bitrate: usize,
    pub sample_rate: u32,
    /// In bytes, if there is a bitrate.
    pub size: Option<usize>,
    /// The bytes that are added to some frames.
    pub padding: usize,
    pub channels: usize,
    /// The first band whose samples are the same in both channels, apart from their loudness.
    pub joint_start: usize,
}

/// In bytes.
pub(super) const HEADER_SIZE: usize = 4;

const NO_FRAME: DecodeError =
    DecodeError::Invalid("an MPEG audio frame does not start as it should");

impl Header {
    /// Reads the start of a frame.
    pub fn read(bits: &mut BitReader, layer: Layer) -> Result<Self> {
        if bits.bits(12)? != 0xfff {
            return Err(NO_FRAME);
        }
        let is_low_rate = !bits.flag()?;
        match (bits.bits(2)?, layer) {
            (3, Layer::One) | (2, Layer::Two) => {}
            (0, _) => return Err(NO_FRAME),
            _ => return Err(DecodeError::Unsupported("MPEG audio of another layer")),
        }
        let has_check = !bits.flag()?;
        const BITRATES: [usize; 15] =
            [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384];
        const LOW_BITRATES: [usize; 15] =
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
        const FIRST_LOW_BITRATES: [usize; 15] =
            [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256];
        let index = bits.size(4)?;
        let bitrates = match (layer, is_low_rate) {
            (Layer::One, false) => std::array::from_fn(|i| 32 * i),
            (Layer::One, true) => FIRST_LOW_BITRATES,
            (Layer::Two, false) => BITRATES,
            (Layer::Two, true) => LOW_BITRATES,
        };
        let bitrate = *bitrates.get(index).ok_or(NO_FRAME)?;
        let sample_rate = *[44100, 48000, 32000].get(bits.size(2)?).ok_or(NO_FRAME)?;
        let sample_rate = if is_low_rate { sample_rate / 2 } else { sample_rate };
        let unit = if layer == Layer::One { 4 } else { 1 };
        let padding = unit * bits.size(1)?;
        bits.skip(1)?;
        let mode = bits.bits(2)?;
        let joint_start = 4 * (bits.size(2)? + 1);
        // Facts about the recording
        bits.skip(4)?;
        let rate = sample_rate as usize;
        let size = match layer {
            Layer::One => 4 * (12_000 * bitrate / rate) + padding,
            Layer::Two => 144_000 * bitrate / rate + padding,
        };
        Ok(Header {
            is_low_rate,
            has_check,
            bitrate,
            sample_rate,
            size: (bitrate > 0).then_some(size),
            padding,
            channels: if mode == 3 { 1 } else { 2 },
            joint_start: if mode == 1 { joint_start } else { 32 },
        })
    }

    /// Whether another frame can be from the same stream.
    pub fn is_like(&self, other: &Header) -> bool {
        (self.is_low_rate, self.sample_rate, self.channels, self.bitrate == 0)
            == (other.is_low_rate, other.sample_rate, other.channels, other.bitrate == 0)
    }
}
