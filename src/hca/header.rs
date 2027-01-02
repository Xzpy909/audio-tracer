//! The start of a file, which has all settings.

use super::tables::HEARING;
use super::{BLOCKS, LINES};
use crate::chunks::Order;
use crate::crc::crc16;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

const NOT_HCA: DecodeError = DecodeError::Invalid("this is not HCA");
const NOT_POSSIBLE: DecodeError =
    DecodeError::Invalid("the settings of an HCA file are not possible");

/// What a channel is in a pair. The upper lines of a pair are only stored once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Alone,
    First,
    Second,
}

#[derive(Clone, Debug)]
pub(super) struct Header {
    pub version: u16,
    /// The bytes of the header.
    pub size: usize,
    pub channels: usize,
    pub sample_rate: u32,
    pub packets: usize,
    /// The samples that the encoder added at the start and at the end.
    pub delay: usize,
    pub padding: usize,
    pub packet_size: usize,
    /// The limits for how finely lines are stored.
    pub finest: (u8, u8),
    /// Groups of channels that do not belong together.
    tracks: usize,
    /// Which channels are pairs.
    pairs: u8,
    pub total_lines: usize,
    pub base_lines: usize,
    pub stereo_lines: usize,
    /// The highest lines are not stored. This many share one number for their loudness.
    pub group_size: usize,
    pub high_groups: usize,
    /// Whether pairs are stored as the sum and the difference.
    pub has_sides: bool,
    pub cipher: u16,
    /// How loud each line has to be to be heard.
    pub hearing: [u8; LINES],
}

/// Takes fields from the start of some bytes.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn take(&mut self, size: usize) -> Result<usize> {
        let (bytes, rest) = self.0.split_at_checked(size).ok_or(NOT_HCA)?;
        self.0 = rest;
        Ok(Order::Big.number(bytes) as usize)
    }

    /// Goes to the next part if it has this name. In encrypted files, the highest bit of each letter
    /// can be 1.
    fn is_part(&mut self, name: &[u8; 4]) -> bool {
        let is_part = self.0.len() >= 4 && self.0.iter().zip(name).all(|(a, b)| a & 0x7f == *b);
        if is_part {
            self.0 = &self.0[4..];
        }
        is_part
    }
}

impl Header {
    pub fn read(file: &[u8]) -> Result<Self> {
        let mut fields = Fields(file);
        if !fields.is_part(b"HCA\0") {
            return Err(NOT_HCA);
        }
        let version = fields.take(2)? as u16;
        if !matches!(version, 0x101..=0x103 | 0x200 | 0x300) {
            return Err(DecodeError::Unsupported("this version of HCA"));
        }
        let size = fields.take(2)?;
        let head =
            file.get(..size).ok_or(DecodeError::Invalid("the start of an HCA file is cut off"))?;
        if crc16(head) != 0 {
            return Err(DecodeError::Invalid("the start of an HCA file is damaged"));
        }
        fields.0 = head.get(8..).unwrap_or(&[]);

        if !fields.is_part(b"fmt\0") {
            return Err(NOT_HCA);
        }
        let channels = fields.take(1)?;
        let sample_rate = fields.take(3)? as u32;
        let (packets, delay, padding) = (fields.take(4)?, fields.take(2)?, fields.take(2)?);

        let is_new = fields.is_part(b"comp");
        if !is_new && !fields.is_part(b"dec\0") {
            return Err(NOT_HCA);
        }
        let packet_size = fields.take(2)?;
        let finest = (fields.take(1)? as u8, fields.take(1)? as u8);
        let (tracks, pairs);
        let (total_lines, base_lines, stereo_lines, group_size, has_sides);
        if is_new {
            (tracks, pairs) = (fields.take(1)?, fields.take(1)? as u8);
            (total_lines, base_lines) = (fields.take(1)?, fields.take(1)?);
            (stereo_lines, group_size) = (fields.take(1)?, fields.take(1)?);
            has_sides = fields.take(1)? != 0;
            fields.take(1)?;
        } else {
            let (total, base) = (fields.take(1)? + 1, fields.take(1)? + 1);
            let both = fields.take(1)?;
            (tracks, pairs) = (both >> 4, both as u8 & 15);
            total_lines = total;
            base_lines = if fields.take(1)? == 0 { total } else { base };
            stereo_lines = total.checked_sub(base_lines).ok_or(NOT_POSSIBLE)?;
            (group_size, has_sides) = (0, false);
        }

        if fields.is_part(b"vbr\0") {
            return Err(DecodeError::Unsupported("HCA packets with different sizes"));
        }
        let has_curve =
            if fields.is_part(b"ath\0") { fields.take(2)? } else { (version < 0x200).into() };
        if fields.is_part(b"loop") {
            fields.take(12)?;
        }
        let cipher = if fields.is_part(b"ciph") { fields.take(2)? as u16 } else { 0 };

        let tracks = tracks.max(1);
        let high_lines = total_lines.checked_sub(base_lines + stereo_lines).ok_or(NOT_POSSIBLE)?;
        let high_groups = if group_size == 0 { 0 } else { high_lines.div_ceil(group_size) };
        let has_lines = (1..=LINES).contains(&total_lines) && base_lines + stereo_lines > 0;
        let is_possible = (1..=16).contains(&channels)
            && sample_rate > 0
            && packet_size >= 8
            && finest.0 <= finest.1
            && finest.1 <= 15
            && channels.is_multiple_of(tracks)
            && has_lines
            && packets.saturating_mul(BLOCKS * LINES) >= padding;
        if !is_possible {
            return Err(NOT_POSSIBLE);
        }
        let hearing = match has_curve {
            0 => [0; LINES],
            1 => std::array::from_fn(|i| {
                let place = ((i as u64 + 1) * u64::from(sample_rate)) >> 13;
                let value = HEARING.get(place as usize);
                value.copied().unwrap_or(255)
            }),
            _ => return Err(NOT_POSSIBLE),
        };
        Ok(Header {
            version,
            size,
            channels,
            sample_rate,
            packets,
            delay,
            padding,
            packet_size,
            finest,
            tracks,
            pairs,
            total_lines,
            base_lines,
            stereo_lines,
            group_size,
            high_groups,
            has_sides,
            cipher,
            hearing,
        })
    }

    /// The speakers in the order of the channels.
    pub fn speakers(&self) -> Vec<Speaker> {
        use Speaker::*;
        match self.channels {
            7 => vec![
                FrontLeft,
                FrontRight,
                FrontCenter,
                LowFrequency,
                SideLeft,
                SideRight,
                BackCenter,
            ],
            channels => Speaker::usual(channels),
        }
    }

    /// What each channel is, and how many lines it stores.
    pub fn parts(&self) -> Vec<(Part, usize)> {
        let count = self.channels / self.tracks;
        let firsts: &[usize] = match count {
            _ if self.stereo_lines == 0 => &[],
            0 | 1 => &[],
            4 if self.pairs == 0 => &[0, 2],
            5 if self.pairs <= 2 => &[0, 3],
            6 | 7 => &[0, 4],
            8 => &[0, 4, 6],
            _ => &[0],
        };
        let part = |channel: usize| {
            let channel = channel % count;
            if firsts.contains(&channel) {
                (Part::First, self.base_lines + self.stereo_lines)
            } else if channel > 0 && firsts.contains(&(channel - 1)) {
                (Part::Second, self.base_lines)
            } else {
                (Part::Alone, self.base_lines + self.stereo_lines)
            }
        };
        (0..self.channels).map(part).collect()
    }
}
