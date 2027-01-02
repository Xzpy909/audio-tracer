//! The start of a frame, and the four ways to pack one.

use std::borrow::Cow;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub has_checks: bool,
    /// How many samples each band has in this frame.
    pub band_samples: usize,
    /// In bytes, if all bits are used.
    pub size: usize,
    /// The arrangement of the channels.
    pub mode: usize,
    pub sample_rate: u32,
    /// Whether it has the highest bitrate, with smaller steps.
    pub is_fine: bool,
    /// Whether there is a number for making loud parts more quiet.
    pub has_compression: bool,
    /// Whether there are more check words between the samples.
    pub has_more_words: bool,
    /// For how many samples each low frequency sample stands, if there are any.
    pub low_frequency: Option<usize>,
    /// Whether bands are predicted from the frame before.
    pub uses_last: bool,
    /// Whether the filter that joins the bands is the one without a loss.
    pub is_exact: bool,
    /// Whether the two front channels are the sum and the difference.
    pub front_sum: bool,
    /// The same for the surround channels.
    pub surround_sum: bool,
    /// Whether there is more in the frame for twice the sample rate (DTS 96/24).
    pub is_wide: bool,
    /// Whether there are channels of DTS-HD in the frame.
    pub has_more_channels: bool,
    /// Whether there is a channel for the back center after the other ones (DTS-ES).
    pub has_back_center: bool,
    /// Whether the surround channels have the back center in them too.
    pub is_center_mixed: bool,
}

const RATES: [u32; 16] =
    [0, 8000, 16000, 32000, 0, 0, 11025, 22050, 44100, 0, 0, 12000, 24000, 48000, 0, 0];

/// The number of bytes that are needed to find out the size of a frame, in every packing.
pub(super) const SHORTEST: usize = 14;

/// The first bytes of a frame that is not packed in another way.
pub(super) const SYNC: [u8; 4] = [0x7f, 0xfe, 0x80, 0x01];

/// The first bytes of an extension, which can follow the frame.
pub(super) const EXTENSION_SYNC: [u8; 4] = [0x64, 0x58, 0x20, 0x25];

const NO_FRAME: DecodeError = DecodeError::Invalid("a DTS frame does not start as it should");

impl Header {
    /// Reads the start of a frame. The bits are at the settings of the channels afterwards.
    pub fn read(bits: &mut BitReader) -> Result<Self> {
        if bits.bits(32)? != u32::from_be_bytes(SYNC) {
            return Err(NO_FRAME);
        }
        // Whether it is a normal frame, and how many samples the last one of a stream has
        bits.skip(6)?;
        let has_checks = bits.flag()?;
        let band_samples = bits.size(7)? + 1;
        let size = bits.size(14)? + 1;
        let mode = bits.size(6)?;
        let sample_rate = RATES[bits.size(4)?];
        let bitrate = bits.bits(5)?;
        bits.skip(1)?;
        let has_compression = bits.flag()?;
        // Times, more data after the channels, and facts about the recording
        bits.skip(3)?;
        let extension = bits.bits(3)?;
        let extension = bits.flag()?.then_some(extension);
        let has_more_words = bits.flag()?;
        let low_frequency = match bits.bits(2)? {
            0 => None,
            1 => Some(128),
            2 => Some(64),
            _ => return Err(DecodeError::Invalid("a DTS frame has unknown low frequencies")),
        };
        let uses_last = bits.flag()?;
        if has_checks {
            bits.skip(16)?;
        }
        let is_exact = bits.flag()?;
        // The version, and more facts about the recording
        bits.skip(8)?;
        let is_center_mixed = bits.flag()?;
        let front_sum = bits.flag()?;
        let surround_sum = bits.flag()?;
        bits.skip(4)?;
        if sample_rate == 0 {
            return Err(DecodeError::Invalid("a DTS frame has an unknown sample rate"));
        }
        if band_samples < 6 || size < 96 {
            return Err(DecodeError::Invalid("a DTS frame has a wrong size"));
        }
        Ok(Header {
            has_checks,
            band_samples,
            size,
            mode,
            sample_rate,
            is_fine: bitrate == 31,
            has_compression,
            has_more_words,
            low_frequency,
            uses_last,
            is_exact,
            front_sum: front_sum || mode == 3,
            surround_sum,
            is_wide: extension == Some(2),
            has_more_channels: extension == Some(6),
            has_back_center: extension == Some(0),
            is_center_mixed,
        })
    }

    /// The speakers in the order of the channels, without the one for low frequencies.
    pub fn speakers(&self) -> Result<&'static [Speaker]> {
        use Speaker::*;
        Ok(match self.mode {
            0 => &[FrontCenter],
            1..=4 => &[FrontLeft, FrontRight],
            5 => &[FrontCenter, FrontLeft, FrontRight],
            6 => &[FrontLeft, FrontRight, BackCenter],
            7 => &[FrontCenter, FrontLeft, FrontRight, BackCenter],
            8 => &[FrontLeft, FrontRight, SideLeft, SideRight],
            9 => &[FrontCenter, FrontLeft, FrontRight, SideLeft, SideRight],
            _ => return Err(DecodeError::Unsupported("DTS with more than five main channels")),
        })
    }
}

/// How the bits of a frame are packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Packing {
    /// Only 14 bits of every 16 are used. This is for audio CDs, where it is less loud.
    pub is_short: bool,
    /// The bytes of each pair are swapped.
    pub is_swapped: bool,
}

impl Packing {
    /// Finds out the packing from the start of a frame.
    pub fn find(data: &[u8]) -> Option<Self> {
        let start = *data.first_chunk::<6>()?;
        let swapped = [start[1], start[0], start[3], start[2], start[5], start[4]];
        [(start, false), (swapped, true)].into_iter().find_map(|(start, is_swapped)| {
            let is_short = start[..4] == [0x1f, 0xff, 0xe8, 0x00]
                && start[4] == 0x07
                && start[5] & 0xf0 == 0xf0;
            (is_short || start[..4] == SYNC).then_some(Packing { is_short, is_swapped })
        })
    }

    /// The size of a frame in its packing.
    pub fn packed_size(self, size: usize) -> usize {
        if self.is_short {
            2 * (8 * size).div_ceil(14)
        } else if self.is_swapped {
            size.next_multiple_of(2)
        } else {
            size
        }
    }

    /// Gives the bytes in the normal order.
    pub fn unpack(self, data: &[u8]) -> Cow<'_, [u8]> {
        if !self.is_short && !self.is_swapped {
            return Cow::Borrowed(data);
        }
        let read = if self.is_swapped { u16::from_le_bytes } else { u16::from_be_bytes };
        let words = data.chunks_exact(2).map(|pair| read([pair[0], pair[1]]));
        if !self.is_short {
            return Cow::Owned(words.flat_map(u16::to_be_bytes).collect());
        }
        let mut bytes = Vec::with_capacity(data.len());
        let (mut rest, mut count) = (0u32, 0);
        for word in words {
            rest = rest << 14 | u32::from(word & 0x3fff);
            count += 14;
            while count >= 8 {
                count -= 8;
                bytes.push((rest >> count) as u8);
            }
        }
        Cow::Owned(bytes)
    }
}
