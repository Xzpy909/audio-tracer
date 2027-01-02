//! The start of a packet, which says where its parts are, and what the stream has.

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

/// What the stream has. Only some packets say it, and one can start to decode there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub sample_rate: u32,
    /// How many samples a packet has for each channel.
    pub samples: usize,
    /// How many parts each packet has.
    pub parts: usize,
    /// The parts to decode, with a bit for each.
    pub used: u8,
    /// The parts to decode for objects, or 0 if there are none.
    pub used_for_objects: u8,
    /// Whether what is after the parts says where the objects are.
    pub has_places: bool,
    /// The speakers in the order of the channels. If there are more of these lists, the first one
    /// with the right length counts.
    pub speakers: Vec<Vec<Speaker>>,
}

/// The start of a packet.
#[derive(Clone, Debug)]
pub(super) struct Header {
    /// In bytes.
    pub size: usize,
    pub format: Option<Format>,
    pub parts: Vec<Part>,
}

/// Where a part of the packet is.
#[derive(Clone, Copy, Debug)]
pub(super) struct Part {
    pub start: usize,
    pub end: usize,
    /// Whether it ends with two bytes to check it.
    pub has_check: bool,
}

const NO_FRAME: DecodeError = DecodeError::Invalid("a TrueHD packet does not start as it should");
pub(super) const DAMAGED: DecodeError = DecodeError::Invalid("a TrueHD packet is damaged");
pub(super) const CUT_OFF: DecodeError = DecodeError::Invalid("a TrueHD packet is cut off");
pub(super) const NO_START: DecodeError =
    DecodeError::Invalid("a TrueHD packet needs others that were before it");

/// The size of a format without its extension, in bytes.
const FORMAT_SIZE: usize = 28;

/// Whether there is a format at the start of the data.
pub(super) fn is_format(data: &[u8]) -> bool {
    matches!(data, [0xf8, 0x72, 0x6f, 0xba | 0xbb, ..])
}

impl Header {
    /// Reads the start of a packet. `parts` is what the last format said, if there was one.
    pub fn read(data: &[u8], parts: Option<usize>) -> Result<Self> {
        let start = data.first_chunk::<4>().ok_or(CUT_OFF)?;
        let size = 2 * (usize::from(start[0] & 15) << 8 | usize::from(start[1]));
        let mut position = 4;
        let mut format = None;
        if is_format(&data[4..]) {
            let (new, size) = Format::read(&data[4..])?;
            position += size;
            format = Some(new);
        }
        let count = format.as_ref().map(|format| format.parts).or(parts).ok_or(NO_START)?;

        let mut check = start.iter().fold(0, |check, byte| check ^ byte);
        let mut parts = Vec::with_capacity(count);
        let mut last = 0;
        for _ in 0..count {
            let entry = data.get(position..position + 2).ok_or(CUT_OFF)?;
            let has_more = entry[0] & 0x80 != 0;
            let end = 2 * (usize::from(entry[0] & 15) << 8 | usize::from(entry[1]));
            let entry_size = if has_more { 4 } else { 2 };
            let entry = data.get(position..position + entry_size).ok_or(CUT_OFF)?;
            check = entry.iter().fold(check, |check, byte| check ^ byte);
            position += entry_size;
            parts.push(Part { start: last, end, has_check: entry[0] & 0x20 != 0 });
            last = end;
        }
        if (check >> 4 ^ check) & 15 != 15 {
            return Err(NO_FRAME);
        }
        for part in &mut parts {
            part.start += position;
            part.end += position;
            if part.start > part.end || part.end > size {
                return Err(DAMAGED);
            }
        }
        if size < position {
            return Err(DAMAGED);
        }
        Ok(Header { size, format, parts })
    }
}

impl Format {
    /// Reads a format, and gives its size too.
    fn read(data: &[u8]) -> Result<(Self, usize)> {
        let start = data.first_chunk::<FORMAT_SIZE>().ok_or(CUT_OFF)?;
        // DVD-Audio has an older kind.
        let is_old = start[3] == 0xbb;
        let mut size = FORMAT_SIZE;
        if !is_old && start[25] & 1 != 0 {
            size += 2 + 2 * usize::from(start[26] >> 4);
        }
        let (content, check) = data.get(..size).ok_or(CUT_OFF)?.split_at(size - 2);
        if format_check(content) != [check[0], check[1]] {
            return Err(DAMAGED);
        }

        let mut bits = BitReader::new(content);
        bits.skip(32 + if is_old { 8 } else { 0 })?;
        let rate = bits.bits(4)?;
        let base = match rate {
            0..=2 => 48000,
            8..=10 => 44100,
            _ => return Err(DecodeError::Invalid("a TrueHD stream has an unknown sample rate")),
        };
        let factor = rate & 7;
        let (small, large) = if is_old {
            bits.skip(15)?;
            (bits.size(5)?, 0)
        } else {
            bits.skip(8)?;
            let small = bits.size(5)?;
            bits.skip(2)?;
            (small, bits.bits(13)?)
        };
        bits.skip(16)?;
        let flags = bits.bits(16)?;
        bits.skip(32)?;
        let parts = bits.size(4)?;
        bits.skip(2)?;
        let object_uses = bits.bits(2)?;
        let uses = bits.bits(8)? as u8;
        if !(1..=4).contains(&parts) {
            return Err(DecodeError::Invalid("a TrueHD stream has a wrong number of parts"));
        }

        // The parts for two, for up to six, and for up to eight channels. If two of them end with
        // the same part, they are the same.
        let choices = if is_old {
            [1, if uses & 8 != 0 { 3 } else { 1 }, 0]
        } else {
            [1, uses >> 2 & 3, uses >> 4 & 7]
        };
        let used = choices.into_iter().rfind(|&used| used != 0).unwrap_or(1);
        let last = used.ilog2();
        if last as usize >= parts {
            return Err(DecodeError::Invalid("a TrueHD stream has a wrong number of parts"));
        }
        // Objects are in the last part, and can need those before it.
        let has_objects = !is_old && uses >> 7 == 1 && parts == 4;
        let used_for_objects = if has_objects { 8 | (7 ^ 7 >> object_uses) } else { 0 };
        let has_places = flags & 0x1000 != 0;
        let speakers = if is_old {
            vec![old_speakers(small)]
        } else {
            let lists = [
                Vec::new(),
                new_speakers(small as u32, false),
                new_speakers(large, flags & 0x800 != 0),
            ];
            let choices = choices.iter().zip(lists);
            choices.filter(|(used, _)| used.checked_ilog2() == Some(last)).map(|(_, l)| l).collect()
        };
        let (sample_rate, samples) = (base << factor, 40 << factor);
        let format =
            Format { sample_rate, samples, parts, used, used_for_objects, has_places, speakers };
        Ok((format, size))
    }
}

/// The speakers for the bits of a number.
fn new_speakers(mask: u32, has_top_sides: bool) -> Vec<Speaker> {
    use Speaker::*;
    let groups: [&[Speaker]; 13] = [
        &[FrontLeft, FrontRight],
        &[FrontCenter],
        &[LowFrequency],
        &[SideLeft, SideRight],
        if has_top_sides { &[TopSideLeft, TopSideRight] } else { &[TopFrontLeft, TopFrontRight] },
        &[FrontLeftOfCenter, FrontRightOfCenter],
        &[BackLeft, BackRight],
        &[BackCenter],
        &[TopCenter],
        // More speakers at the sides
        &[Unknown, Unknown],
        &[WideLeft, WideRight],
        &[TopFrontCenter],
        &[LowFrequency2],
    ];
    let named = groups.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1);
    named.flat_map(|(_, group)| group.iter().copied()).collect()
}

/// The speakers for a number in DVD-Audio.
pub(crate) fn old_speakers(number: usize) -> Vec<Speaker> {
    use Speaker::*;
    const FRONT: [Speaker; 2] = [FrontLeft, FrontRight];
    let more: &[Speaker] = match number {
        0 => return vec![FrontCenter],
        1 => &[],
        2 => &[BackCenter],
        3 => &[SideLeft, SideRight],
        4 => &[LowFrequency],
        5 => &[LowFrequency, BackCenter],
        6 => &[LowFrequency, SideLeft, SideRight],
        7 => &[FrontCenter],
        8 | 13 => &[FrontCenter, BackCenter],
        9 | 14 => &[FrontCenter, SideLeft, SideRight],
        10 | 15 => &[FrontCenter, LowFrequency],
        11 | 16 => &[FrontCenter, LowFrequency, BackCenter],
        12 | 17 => &[FrontCenter, LowFrequency, SideLeft, SideRight],
        18 => &[SideLeft, SideRight, LowFrequency],
        19 => &[SideLeft, SideRight, FrontCenter],
        20 => &[SideLeft, SideRight, FrontCenter, LowFrequency],
        _ => return Vec::new(),
    };
    [&FRONT, more].concat()
}

/// Computes the two bytes that are after a format.
fn format_check(content: &[u8]) -> [u8; 2] {
    let mut check = 0u16;
    for &byte in content {
        for _ in 0..8 {
            check = check << 1 ^ if check >> 15 == 1 { 0x2d } else { 0 };
        }
        check ^= u16::from(byte);
    }
    check.to_be_bytes()
}
