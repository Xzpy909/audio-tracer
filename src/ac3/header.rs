//! The start of a frame, of both AC-3 and E-AC-3.

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Ac3,
    /// E-AC-3 that can be played by itself.
    Independent,
    /// More channels for the independent frame before.
    Dependent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub kind: Kind,
    /// Whether it is E-AC-3 that was not made from AC-3. It has more settings.
    pub is_first_kind: bool,
    /// Files can have several programs, which have different numbers.
    pub number: u32,
    /// In bytes.
    pub size: usize,
    pub sample_rate: u32,
    /// Which tables are for this sample rate.
    pub rate_index: usize,
    /// How many times the sample rate is halved, as in old extensions of AC-3.
    pub halvings: u32,
    /// How many blocks of 256 samples there are.
    pub blocks: usize,
    /// The arrangement of the channels.
    pub mode: usize,
    pub low_frequency: bool,
    /// The speakers a dependent frame is for.
    pub map: Option<u32>,
}

const RATES: [u32; 3] = [48000, 44100, 32000];
const BITRATES: [u32; 19] =
    [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640];
const BAD_RATE: DecodeError = DecodeError::Invalid("an AC-3 frame has an unknown sample rate");

/// How many channels each mode has, without the one for low frequencies.
pub(super) const CHANNELS: [usize; 8] = [2, 1, 2, 3, 3, 4, 4, 5];

/// The number of bytes that are needed to find out the size of a frame.
pub(super) const SHORTEST: usize = 6;

impl Header {
    /// Reads the start of a frame. The bits are at the first audio block afterwards, or for E-AC-3
    /// at the settings of the frame.
    pub fn read(bits: &mut BitReader) -> Result<Self> {
        if bits.bits(16)? != 0x0b77 {
            return Err(DecodeError::Invalid("an AC-3 frame does not start as it should"));
        }
        // The version is at the same place in both formats.
        let version = bits.clone().bits(29)? & 31;
        match version {
            0..=10 => Self::read_ac3(bits, version),
            11..=16 => Self::read_eac3(bits),
            _ => Err(DecodeError::Unsupported("a new version of AC-3")),
        }
    }

    fn read_ac3(bits: &mut BitReader, version: u32) -> Result<Self> {
        bits.skip(16)?;
        let rate_index = bits.size(2)?;
        let size = bits.size(6)?;
        let rate = *RATES.get(rate_index).ok_or(BAD_RATE)?;
        let bitrate = BITRATES.get(size / 2);
        let bitrate = bitrate.ok_or(DecodeError::Invalid("an AC-3 frame has an unknown size"))?;
        let words = match rate_index {
            0 => 2 * bitrate,
            1 => 320 * bitrate / 147 + size as u32 % 2,
            _ => 3 * bitrate,
        };
        // The version and the kind of program
        bits.skip(8)?;
        let mode = bits.size(3)?;
        if mode & 1 == 1 && mode != 1 {
            bits.skip(2)?;
        }
        if mode & 4 != 0 {
            bits.skip(2)?;
        }
        if mode == 2 {
            bits.skip(2)?;
        }
        let low_frequency = bits.flag()?;
        for _ in 0..if mode == 0 { 2 } else { 1 } {
            // The loudness, and facts about the recording
            bits.skip(5)?;
            for size in [8, 8, 7] {
                skip_if_there(bits, size)?;
            }
        }
        bits.skip(2)?;
        skip_if_there(bits, 14)?;
        skip_if_there(bits, 14)?;
        skip_extra(bits)?;
        Ok(Header {
            kind: Kind::Ac3,
            is_first_kind: false,
            number: 0,
            size: 2 * words as usize,
            sample_rate: rate >> version.saturating_sub(8),
            rate_index,
            halvings: version.saturating_sub(8),
            blocks: 6,
            mode,
            low_frequency,
            map: None,
        })
    }

    fn read_eac3(bits: &mut BitReader) -> Result<Self> {
        let kind = bits.bits(2)?;
        let number = bits.bits(3)?;
        let size = 2 * (bits.size(11)? + 1);
        let mut rate_index = bits.size(2)?;
        let count = bits.size(2)?;
        let (sample_rate, blocks) = match RATES.get(rate_index) {
            Some(&rate) => (rate, [1, 2, 3, 6][count]),
            None => {
                rate_index = count;
                (RATES.get(count).ok_or(BAD_RATE)? / 2, 6)
            }
        };
        let half_rate = sample_rate < 32000;
        let mode = bits.size(3)?;
        let low_frequency = bits.flag()?;
        bits.skip(5)?;
        let programs = if mode == 0 { 2 } else { 1 };
        for _ in 0..programs {
            bits.skip(5)?;
            skip_if_there(bits, 8)?;
        }
        let map = if kind == 1 && bits.flag()? { Some(bits.bits(16)?) } else { None };
        if bits.flag()? {
            Self::skip_mixing(bits, kind, mode, low_frequency, blocks)?;
        }
        if bits.flag()? {
            // Facts about the recording
            bits.skip(5)?;
            match mode {
                2 => bits.skip(4)?,
                6 | 7 => bits.skip(2)?,
                _ => {}
            }
            for _ in 0..programs {
                skip_if_there(bits, 8)?;
            }
            if !half_rate {
                bits.skip(1)?;
            }
        }
        if kind == 0 && blocks != 6 {
            bits.skip(1)?;
        }
        if kind == 2 && (blocks == 6 || bits.flag()?) {
            bits.skip(6)?;
        }
        skip_extra(bits)?;
        Ok(Header {
            kind: match kind {
                0 | 2 => Kind::Independent,
                1 => Kind::Dependent,
                _ => return Err(DecodeError::Invalid("an E-AC-3 frame has an unknown kind")),
            },
            is_first_kind: kind == 0,
            number,
            size,
            sample_rate,
            rate_index,
            halvings: 0,
            blocks,
            mode,
            low_frequency,
            map,
        })
    }

    /// How to mix the channels, or several programs.
    fn skip_mixing(
        bits: &mut BitReader,
        kind: u32,
        mode: usize,
        low_frequency: bool,
        blocks: usize,
    ) -> Result<()> {
        if mode > 2 {
            bits.skip(2)?;
            if mode & 1 == 1 {
                bits.skip(6)?;
            }
            if mode & 4 != 0 {
                bits.skip(6)?;
            }
        }
        if low_frequency {
            skip_if_there(bits, 5)?;
        }
        if kind != 0 {
            return Ok(());
        }
        let programs = if mode == 0 { 2 } else { 1 };
        for _ in 0..programs + 1 {
            skip_if_there(bits, 6)?;
        }
        match bits.bits(2)? {
            0 => {}
            1 => bits.skip(5)?,
            2 => bits.skip(12)?,
            _ => {
                let size = bits.size(5)? + 2;
                bits.skip(8 * size)?;
            }
        }
        if mode < 2 {
            for _ in 0..programs {
                skip_if_there(bits, 14)?;
            }
        }
        if bits.flag()? {
            for _ in 0..blocks {
                if blocks == 1 {
                    bits.skip(5)?;
                } else {
                    skip_if_there(bits, 5)?;
                }
            }
        }
        Ok(())
    }

    /// The speakers in the order of the channels.
    pub fn speakers(&self) -> Result<Vec<Speaker>> {
        use Speaker::*;
        if let Some(map) = self.map {
            const MAP: [&[Speaker]; 16] = [
                &[FrontLeft],
                &[FrontCenter],
                &[FrontRight],
                &[SideLeft],
                &[SideRight],
                &[FrontLeftOfCenter, FrontRightOfCenter],
                &[BackLeft, BackRight],
                &[BackCenter],
                &[TopCenter],
                // More speakers at the side, for which there are no usual names
                &[Unknown, Unknown],
                &[WideLeft, WideRight],
                &[TopFrontLeft, TopFrontRight],
                &[TopFrontCenter],
                &[TopSideLeft, TopSideRight],
                &[LowFrequency2],
                &[LowFrequency],
            ];
            let used = MAP.iter().enumerate().filter(|(i, _)| map << i & 0x8000 != 0);
            let speakers: Vec<_> = used.flat_map(|(_, &speakers)| speakers).copied().collect();
            if speakers.len() != CHANNELS[self.mode] + usize::from(self.low_frequency) {
                return Err(DecodeError::Invalid("an E-AC-3 frame has channels for no speaker"));
            }
            return Ok(speakers);
        }
        let speakers: &[Speaker] = match self.mode {
            0 | 2 => &[FrontLeft, FrontRight],
            1 => &[FrontCenter],
            3 => &[FrontLeft, FrontCenter, FrontRight],
            4 => &[FrontLeft, FrontRight, BackCenter],
            5 => &[FrontLeft, FrontCenter, FrontRight, BackCenter],
            6 => &[FrontLeft, FrontRight, SideLeft, SideRight],
            _ => &[FrontLeft, FrontCenter, FrontRight, SideLeft, SideRight],
        };
        let mut speakers = speakers.to_vec();
        speakers.extend(self.low_frequency.then_some(LowFrequency));
        Ok(speakers)
    }
}

/// Skips a value that follows a bit if that is 1.
fn skip_if_there(bits: &mut BitReader, size: usize) -> Result<()> {
    if bits.flag()? {
        bits.skip(size)?;
    }
    Ok(())
}

/// Skips data at the end of the header that decoders do not have to know.
fn skip_extra(bits: &mut BitReader) -> Result<()> {
    if bits.flag()? {
        let size = bits.size(6)? + 1;
        bits.skip(8 * size)?;
    }
    Ok(())
}
