//! The start of a frame.

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Header {
    /// Whether it is MPEG-2, which has the low sample rates.
    pub is_low_rate: bool,
    pub has_check: bool,
    /// For all channels, in thousands of bits per second.
    pub bitrate: usize,
    pub sample_rate: u32,
    /// In bytes.
    pub size: usize,
    pub channels: usize,
    /// The first band whose samples are the same in both channels, apart from their loudness.
    pub joint_start: usize,
}

/// In bytes.
pub(super) const HEADER_SIZE: usize = 4;

const NO_FRAME: DecodeError = DecodeError::Invalid("an MP2 frame does not start as it should");

impl Header {
    /// Reads the start of a frame.
    pub fn read(bits: &mut BitReader) -> Result<Self> {
        if bits.bits(12)? != 0xfff {
            return Err(NO_FRAME);
        }
        let is_low_rate = !bits.flag()?;
        match bits.bits(2)? {
            2 => {}
            0 => return Err(NO_FRAME),
            _ => return Err(DecodeError::Unsupported("MPEG audio of another layer than MP2")),
        }
        let has_check = !bits.flag()?;
        const BITRATES: [usize; 15] =
            [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384];
        const LOW_BITRATES: [usize; 15] =
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
        let bitrates = if is_low_rate { LOW_BITRATES } else { BITRATES };
        let bitrate = *bitrates.get(bits.size(4)?).ok_or(NO_FRAME)?;
        let rate = *[44100, 48000, 32000].get(bits.size(2)?).ok_or(NO_FRAME)?;
        let sample_rate = if is_low_rate { rate / 2 } else { rate };
        if bitrate == 0 {
            return Err(DecodeError::Unsupported("MP2 without a fixed bitrate"));
        }
        let padding = bits.size(1)?;
        bits.skip(1)?;
        let mode = bits.bits(2)?;
        let joint_start = 4 * (bits.size(2)? + 1);
        // Facts about the recording
        bits.skip(4)?;
        Ok(Header {
            is_low_rate,
            has_check,
            bitrate,
            sample_rate,
            size: 144_000 * bitrate / sample_rate as usize + padding,
            channels: if mode == 3 { 1 } else { 2 },
            joint_start: if mode == 1 { joint_start } else { 32 },
        })
    }

    /// Whether another frame can be from the same stream.
    pub fn is_like(&self, other: &Header) -> bool {
        (self.is_low_rate, self.sample_rate, self.channels)
            == (other.is_low_rate, other.sample_rate, other.channels)
    }
}
