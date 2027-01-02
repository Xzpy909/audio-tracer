//! Musepack 4 to 6: the start of a file, and its frames. What is not here is like in version 7.

use super::frame::{Bands, BAND_SAMPLES, FRAME_SAMPLES};
use super::{codes, old_tables as tables, seven, Header, DELAY};
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};

/// What the first four bytes say, if this can be such a file. There is no other sign of it.
struct Start {
    version: u32,
    can_be_joint: bool,
    last_band: usize,
}

impl Start {
    fn read(file: &[u8]) -> Option<Self> {
        let start = u32::from_le_bytes(*file.first_chunk()?);
        let version = start >> 11 & 0x3ff;
        // The highest bits are for a constant bitrate and for intensity stereo, which are not used. The
        // lowest ones are the size of the blocks.
        let is_usual = start >> 22 == 0 && start & 63 == 1;
        (is_usual && matches!(version, 4..=6)).then_some(Start {
            version,
            can_be_joint: start >> 21 & 1 != 0,
            last_band: (start >> 6 & 31) as usize,
        })
    }
}

pub(super) fn is_old(file: &[u8]) -> bool {
    Start::read(file).is_some()
}

/// Reads the start of a file, with its bytes in order. It also gives the number of frames, and where
/// they start in bits.
pub(super) fn read_header(file: &[u8], data: &[u8]) -> Result<(Header, u32, usize)> {
    const DAMAGED: DecodeError = DecodeError::Invalid("the start of a Musepack file is damaged");
    let start = Start::read(file).ok_or(DAMAGED)?;
    let mut bits = BitReader::new(data);
    bits.skip(32)?;
    let count = bits.bits(if start.version == 4 { 16 } else { 32 })?;
    // The last frame was not written well before version 6.
    let frames = if start.version == 6 { count } else { count.saturating_sub(1) };
    let position = bits.position();

    let all = u64::from(frames) * FRAME_SAMPLES as u64;
    let length = match start.version {
        // The length of the last frame is after it.
        6 => match last_length(data, position, frames) {
            Some(last) => all - FRAME_SAMPLES as u64 + last,
            None => all,
        },
        _ => all.saturating_sub(DELAY),
    };
    let header = Header {
        sample_rate: 44100,
        channels: 2,
        length,
        silence: 0,
        bands: start.last_band + 1,
        can_be_joint: start.can_be_joint,
    };
    Ok((header, frames, position))
}

/// Goes over all frames to find the length of the last one.
fn last_length(data: &[u8], mut position: usize, frames: u32) -> Option<u64> {
    let read = |position: usize, size: u32| {
        let mut bits = BitReader::new(data.get(position / 8..)?);
        bits.skip(position % 8).ok()?;
        bits.size(size).ok()
    };
    if frames == 0 {
        return None;
    }
    for _ in 0..frames {
        position += 20 + read(position, 20)?;
    }
    match read(position, 11)? {
        0 => None,
        length => Some(length.min(FRAME_SAMPLES) as u64),
    }
}

pub(super) struct Books {
    /// For low, middle and high bands.
    kinds: [Codes<i8>; 3],
    shared: Codes<i8>,
    scales: Codes<i8>,
    samples: [Codes<i8>; 7],
}

impl Books {
    pub fn new() -> Self {
        Books {
            kinds: [tables::LOW_KINDS, tables::MIDDLE_KINDS, tables::HIGH_KINDS].map(codes),
            shared: codes(tables::SHARED),
            scales: codes(tables::SCALES),
            samples: tables::SAMPLES.map(codes),
        }
    }
}

pub(super) fn read_frame(
    header: &Header,
    books: &Books,
    bits: &mut BitReader,
    bands: &mut Bands,
) -> Result<()> {
    let count = header.bands;
    for (i, pair) in bands.channels[..count].iter_mut().enumerate() {
        let book = match i {
            0..11 => &books.kinds[0],
            11..23 => &books.kinds[1],
            _ => &books.kinds[2],
        };
        pair[0].kind = book.read(bits)?.into();
        bands.is_joint[i] = header.can_be_joint && bits.flag()?;
        pair[1].kind = book.read(bits)?.into();
    }

    let mut shared = Vec::with_capacity(2 * count);
    for _ in bands.used(count) {
        shared.push(books.shared.read(bits)?);
    }
    for (band, shared) in bands.used(count).zip(shared) {
        let mut scale = |before: i32| {
            Ok(if shared & 1 != 0 {
                before.wrapping_add(books.scales.read(bits)?.into())
            } else {
                bits.bits(6)? as i32
            })
        };
        let first = scale(band.scales[2])?;
        let second = if shared & 4 == 0 { scale(first)? } else { first };
        let third = if shared & 2 == 0 { scale(second)? } else { second };
        band.scales = [first, second, third];
    }

    // The samples of both channels take turns, but those without a code come after the others.
    for pair in &mut bands.channels[..count] {
        for has_code in [true, false] {
            for i in 0..BAND_SAMPLES {
                for band in pair.iter_mut() {
                    if band.kind == 0 || (band.kind <= 7) != has_code {
                        continue;
                    }
                    band.samples[i] = match books.samples.get(band.kind as usize - 1) {
                        Some(book) => book.read(bits)?.into(),
                        None => seven::read_plain(bits, band.kind)?,
                    };
                }
            }
        }
    }
    Ok(())
}
