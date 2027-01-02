//! Musepack 7: the start of a file, and its frames.

use super::frame::{check_kind, Bands, BAND_SAMPLES, FRAME_SAMPLES};
use super::tables::{seven, Book};
use super::{codes, old, Header, Lost, SAMPLE_RATES};
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};

/// The bytes come in groups of four, with the first one at the end. This puts them in order.
pub(super) fn sort_bytes(file: &[u8]) -> Vec<u8> {
    let mut bytes = file.to_vec();
    bytes.resize(file.len().next_multiple_of(4), 0);
    bytes.chunks_exact_mut(4).for_each(|four| four.reverse());
    bytes
}

/// In bits.
const HEADER_SIZE: usize = 200;

/// Reads the start of a file, with its bytes in order. It also gives the number of frames.
pub(super) fn read_header(data: &[u8]) -> Result<(Header, u32)> {
    let mut bits = BitReader::new(data);
    bits.skip(32)?;
    let frames = bits.bits(32)?;
    let has_intensity = bits.flag()?;
    let can_be_joint = bits.flag()?;
    let last_band = bits.size(6)?;
    if has_intensity || last_band >= 32 {
        return Err(DecodeError::Invalid("the start of a Musepack file is damaged"));
    }
    // The quality, and what follows after this title
    bits.skip(6)?;
    let sample_rate = SAMPLE_RATES[bits.size(2)?];
    // How loud the title and the album are
    bits.skip(16 + 64)?;
    let is_exact = bits.flag()?;
    let last_length = match bits.bits(11)? {
        0 => FRAME_SAMPLES as u32,
        length => length.min(FRAME_SAMPLES as u32),
    };
    let all = u64::from(frames) * FRAME_SAMPLES as u64;
    // Older files do not say where the sound ends, and it is as long as the frames.
    let left_out = if is_exact { FRAME_SAMPLES as u32 - last_length } else { super::DELAY as u32 };
    let header = Header {
        sample_rate,
        channels: 2,
        length: all.saturating_sub(left_out.into()),
        silence: 0,
        bands: last_band + 1,
        can_be_joint,
    };
    Ok((header, frames))
}

/// Reads one frame after the other.
pub(super) struct Reader<'a> {
    data: &'a [u8],
    version: Version,
    /// In bits.
    position: usize,
    /// How many frames are left. There can be another one after them.
    left: u32,
    is_at_end: bool,
    header: Header,
}

enum Version {
    Old(Box<old::Books>),
    Seven(Box<Books>),
}

struct Books {
    kinds: Codes<i8>,
    shared: Codes<i8>,
    scales: Codes<i8>,
    samples: [[Codes<i8>; 2]; 7],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], header: Header, frames: u32) -> Self {
        let books = Books {
            kinds: codes(seven::KINDS),
            shared: codes(seven::SHARED),
            scales: codes(seven::SCALES),
            samples: [
                seven::SAMPLES_1,
                seven::SAMPLES_2,
                seven::SAMPLES_3,
                seven::SAMPLES_4,
                seven::SAMPLES_5,
                seven::SAMPLES_6,
                seven::SAMPLES_7,
            ]
            .map(|books: [Book; 2]| books.map(codes)),
        };
        let version = Version::Seven(Box::new(books));
        Reader { data, version, position: HEADER_SIZE, left: frames, is_at_end: false, header }
    }

    /// Starts after `position` bits of a file with an older version.
    pub fn old(data: &'a [u8], header: Header, frames: u32, position: usize) -> Self {
        let version = Version::Old(Box::new(old::Books::new()));
        Reader { data, version, position, left: frames, is_at_end: false, header }
    }

    /// Reads the next frame. There is none at the end of the file.
    pub fn next(&mut self, bands: &mut Bands) -> Option<Result<(), Lost>> {
        if self.is_at_end {
            return None;
        }
        let is_extra = self.left == 0;
        if is_extra && matches!(self.version, Version::Old(_)) {
            return None;
        }
        self.left = self.left.saturating_sub(1);
        self.is_at_end = is_extra;
        let mut start = BitReader::new(self.data.get(self.position / 8..)?);
        let size = start.skip(self.position % 8).and_then(|_| start.size(20));
        let begin = self.position + 20;
        let Some(data) = size.ok().and_then(|size| self.data.get(..(begin + size).div_ceil(8)))
        else {
            // The file is cut off.
            self.is_at_end = true;
            return None;
        };
        let end = begin + size.unwrap_or(0);
        // The length of the last frame is after it.
        self.position = if self.left == 0 { end + 11 } else { end };

        let mut bits = BitReader::new(&data[begin / 8..]);
        let result = bits.skip(begin % 8).and_then(|_| {
            match &self.version {
                Version::Old(books) => old::read_frame(&self.header, books, &mut bits, bands)?,
                Version::Seven(books) => read_frame(&self.header, books, &mut bits, bands)?,
            }
            if begin / 8 * 8 + bits.position() == end {
                Ok(())
            } else {
                Err(DecodeError::Invalid("a Musepack frame does not have the size that it should"))
            }
        });
        match result {
            Ok(()) => Some(Ok(())),
            // This is something else that is after the sound.
            Err(_) if is_extra => None,
            Err(error) => Some(Err(Lost { error, frames: 1 })),
        }
    }
}

fn read_frame(
    header: &Header,
    books: &Books,
    bits: &mut BitReader,
    bands: &mut Bands,
) -> Result<()> {
    let count = header.bands;
    let mut before = [0; 2];
    for (i, (pair, is_joint)) in
        bands.channels[..count].iter_mut().zip(&mut bands.is_joint).enumerate()
    {
        for (band, before) in pair.iter_mut().zip(&mut before) {
            let change = if i == 0 { 4 } else { books.kinds.read(bits)? };
            *before = match change {
                4 => bits.bits(4)? as i32,
                change => *before + i32::from(change),
            };
            band.kind = check_kind(*before)?;
        }
        let has_sound = pair.iter().any(|band| band.kind != 0);
        *is_joint = header.can_be_joint && has_sound && bits.flag()?;
    }

    let mut shared = Vec::with_capacity(2 * count);
    for _ in bands.used(count) {
        shared.push(books.shared.read(bits)?);
    }
    for (band, shared) in bands.used(count).zip(shared) {
        let mut scale = |before: i32| {
            Ok(match books.scales.read(bits)? {
                8 => bits.bits(6)? as i32,
                change => before.wrapping_add(change.into()),
            })
        };
        let first = scale(band.scales[2])?;
        let second = if shared & 2 == 0 { scale(first)? } else { first };
        let third = if shared & 1 == 0 { scale(second)? } else { second };
        band.scales = [first, second, third];
    }
    for band in bands.used(count) {
        read_samples(books, bits, band.kind, &mut band.samples)?;
    }
    Ok(())
}

fn read_samples(
    books: &Books,
    bits: &mut BitReader,
    kind: i32,
    samples: &mut [i32; BAND_SAMPLES],
) -> Result<()> {
    if kind == -1 {
        return Ok(());
    }
    if kind > 7 {
        for sample in samples {
            *sample = read_plain(bits, kind)?;
        }
        return Ok(());
    }
    let book = &books.samples[kind as usize - 1][bits.size(1)?];
    // Few steps have more than one sample in a number.
    let (group, steps) = match kind {
        1 => (3, 3),
        2 => (2, 5),
        _ => (1, 0),
    };
    for group in samples.chunks_exact_mut(group) {
        let mut number = i32::from(book.read(bits)?);
        if let [sample] = group {
            *sample = number;
            continue;
        }
        for sample in group {
            *sample = number % steps - steps / 2;
            number /= steps;
        }
    }
    Ok(())
}
/// Reads a sample that has no code.
pub(super) fn read_plain(bits: &mut BitReader, kind: i32) -> Result<i32> {
    Ok(bits.bits(kind as u32 - 1)? as i32 - ((1 << (kind - 2)) - 1))
}
