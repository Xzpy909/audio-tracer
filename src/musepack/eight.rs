//! Musepack 8: the parts of a file, and the frames in them.

use super::frame::{check_kind, Bands, BAND_SAMPLES};
use super::tables::eight;
use super::{codes, Header, Lost, SAMPLE_RATES};
use crate::bits::{BitReader, TOO_SHORT};
use crate::codes::Codes;
use crate::crc::crc32;
use crate::error::{DecodeError, Result};

/// A part of a file.
struct Packet<'a> {
    name: [u8; 2],
    data: &'a [u8],
}

const CUT_OFF: DecodeError = DecodeError::Invalid("a Musepack file is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("the start of a Musepack file is damaged");

/// Reads a number with 7 bits in each byte. The highest bit says that more follow.
fn read_number(data: &mut &[u8]) -> Result<u64> {
    let mut number = 0u64;
    loop {
        let (&byte, rest) = data.split_first().ok_or(CUT_OFF)?;
        *data = rest;
        if number >> 57 > 0 {
            return Err(DAMAGED);
        }
        number = number << 7 | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok(number);
        }
    }
}

fn read_packet<'a>(data: &mut &'a [u8]) -> Result<Packet<'a>> {
    let whole = *data;
    let (&name, mut rest) = whole.split_first_chunk().ok_or(CUT_OFF)?;
    if !name.iter().all(u8::is_ascii_uppercase) {
        return Err(DecodeError::Invalid("a part of a Musepack file has no name"));
    }
    // The size has the name and itself in it.
    let size = read_number(&mut rest)?;
    let head = whole.len() - rest.len();
    let size = usize::try_from(size).ok().and_then(|size| size.checked_sub(head));
    let size = size.ok_or(DecodeError::Invalid("a part of a Musepack file has no size"))?;
    let (content, rest) = rest.split_at_checked(size).ok_or(CUT_OFF)?;
    *data = rest;
    Ok(Packet { name, data: content })
}

/// Reads the start of a file, after its first four letters. It gives how many frames are in a packet,
/// and the file from the first packet with sound on.
pub(super) fn read_header(mut data: &[u8]) -> Result<(Header, u32, &[u8])> {
    let mut header = None;
    loop {
        let before = data;
        let packet = read_packet(&mut data)?;
        match (&packet.name, header) {
            (b"SH", _) => header = Some(read_settings(packet.data)?),
            (b"AP" | b"SE", Some((header, frames))) => return Ok((header, frames, before)),
            (b"AP" | b"SE", None) => {
                return Err(DecodeError::Invalid("a Musepack file does not say what it holds"))
            }
            _ => {}
        }
    }
}

fn read_settings(data: &[u8]) -> Result<(Header, u32)> {
    let (check, mut data) = data.split_first_chunk().ok_or(DAMAGED)?;
    if crc32(data) != u32::from_be_bytes(*check) {
        return Err(DAMAGED);
    }
    let (version, rest) = data.split_first().ok_or(DAMAGED)?;
    if *version != 8 {
        return Err(DecodeError::Unsupported("this version of Musepack"));
    }
    data = rest;
    let (end, silence) = (read_number(&mut data)?, read_number(&mut data)?);
    let mut bits = BitReader::new(data);
    let sample_rate = *SAMPLE_RATES.get(bits.size(3)?).ok_or(DAMAGED)?;
    let bands = bits.size(5)? + 1;
    let channels = bits.size(4)? + 1;
    let can_be_joint = bits.flag()?;
    let frames = 1 << (2 * bits.bits(3)?);
    if channels > 2 {
        return Err(DecodeError::Unsupported("Musepack with more than two channels"));
    }
    let length = end.checked_sub(silence).ok_or(DAMAGED)?;
    Ok((Header { sample_rate, channels, length, silence, bands, can_be_joint }, frames))
}

/// Reads one frame after the other.
pub(super) struct Reader<'a> {
    file: &'a [u8],
    packet: BitReader<'a>,
    /// How many frames are in a packet.
    frames: u32,
    /// How many frames are left in this packet.
    left: u32,
    /// How many bands had sound in the frame before.
    used: usize,
    header: Header,
    books: Books,
}

struct Books {
    bands: Codes<i8>,
    kinds: [Codes<i8>; 2],
    shared: [Codes<i8>; 2],
    scales: [Codes<i8>; 2],
    counts: Codes<i8>,
    /// Three samples in a number
    triples: [Codes<i8>; 2],
    /// Two samples in a number
    pairs: [Codes<i8>; 2],
    single: [[Codes<i8>; 2]; 4],
    high: Codes<i8>,
}

impl<'a> Reader<'a> {
    pub fn new(file: &'a [u8], header: Header, frames: u32) -> Self {
        let books = Books {
            bands: codes(eight::BANDS),
            kinds: eight::KINDS.map(codes),
            shared: eight::SHARED.map(codes),
            scales: eight::SCALES.map(codes),
            counts: codes(eight::COUNTS),
            triples: eight::SAMPLES_2.map(codes),
            pairs: [eight::SAMPLES_3, eight::SAMPLES_4].map(codes),
            single: [eight::SAMPLES_5, eight::SAMPLES_6, eight::SAMPLES_7, eight::SAMPLES_8]
                .map(|books| books.map(codes)),
            high: codes(eight::SAMPLES_9),
        };
        Reader { file, packet: BitReader::new(&[]), frames, left: 0, used: 0, header, books }
    }

    /// Reads the next frame. There is none at the end of the file.
    pub fn next(&mut self, bands: &mut Bands) -> Option<Result<(), Lost>> {
        let is_first = self.left == 0;
        while self.left == 0 {
            // What is damaged here is the rest of the file.
            let packet = read_packet(&mut self.file).ok()?;
            match &packet.name {
                b"AP" => {
                    self.packet = BitReader::new(packet.data);
                    self.left = self.frames;
                }
                b"SE" => {
                    self.file = &[];
                    return None;
                }
                _ => {}
            }
        }
        let mut bits = self.packet.clone();
        let result = self.read_frame(&mut bits, bands, is_first);
        self.packet = bits;
        Some(match result {
            Ok(()) => {
                self.left -= 1;
                Ok(())
            }
            // Nothing in the packet can be found without this frame.
            Err(error) => Err(Lost { error, frames: std::mem::take(&mut self.left) }),
        })
    }

    fn read_frame(
        &mut self,
        bits: &mut BitReader,
        bands: &mut Bands,
        is_first: bool,
    ) -> Result<()> {
        let books = &self.books;
        let count = if is_first {
            // One more than there are is possible, but not used.
            read_limited(bits, self.header.bands as u32 + 1)? as usize
        } else {
            let count = self.used + books.bands.read(bits)? as usize;
            if count > 32 {
                count - 33
            } else {
                count
            }
        };
        if count > 32 {
            return Err(DecodeError::Invalid("a Musepack frame has too many bands"));
        }
        self.used = count;

        let mut above = [0; 2];
        for pair in bands.channels[..count].iter_mut().rev() {
            for (band, above) in pair.iter_mut().zip(&mut above) {
                let kind = *above + i32::from(books.kinds[usize::from(*above > 2)].read(bits)?);
                *above = check_kind(if kind > 15 { kind - 17 } else { kind })?;
                band.kind = *above;
            }
        }
        for band in bands.channels[count..].iter_mut().flatten() {
            band.kind = 0;
        }
        bands.is_joint = [false; 32];
        if self.header.can_be_joint {
            read_joint(bits, bands)?;
        }

        let mut shared = [[0; 2]; 32];
        for (pair, shared) in bands.channels[..count].iter().zip(&mut shared) {
            *shared = match pair.each_ref().map(|band| band.kind != 0) {
                [false, false] => [0; 2],
                [true, true] => {
                    let both = books.shared[1].read(bits)?;
                    [both >> 2, both & 3]
                }
                _ => [books.shared[0].read(bits)?; 2],
            };
        }
        if is_first {
            // The scale of no frame before is needed.
            bands.channels.iter_mut().flatten().for_each(|band| band.scales[2] = NO_SCALE);
        }
        for (pair, shared) in bands.channels[..count].iter_mut().zip(shared) {
            for (band, shared) in pair.iter_mut().zip(shared).filter(|(band, _)| band.kind != 0) {
                let scale = |bits: &mut BitReader, before: i32, book: usize| {
                    let change = i32::from(books.scales[book].read(bits)?);
                    let last = [31, 64][book];
                    let change = if change == last { 64 + bits.bits(6)? as i32 } else { change };
                    Ok(((before - 25 + change) & 127) - 6)
                };
                let first = match band.scales[2] {
                    NO_SCALE => bits.bits(7)? as i32 - 6,
                    before => scale(bits, before, 1)?,
                };
                let second = if shared & 2 == 0 { scale(bits, first, 0)? } else { first };
                let third = if shared & 1 == 0 { scale(bits, second, 0)? } else { second };
                band.scales = [first, second, third];
            }
        }
        for band in bands.used(count) {
            self.read_samples(bits, band.kind, &mut band.samples)?;
        }
        Ok(())
    }

    fn read_samples(
        &self,
        bits: &mut BitReader,
        kind: i32,
        samples: &mut [i32; BAND_SAMPLES],
    ) -> Result<()> {
        let books = &self.books;
        match kind {
            1 => {
                for samples in samples.chunks_exact_mut(18) {
                    let count = books.counts.read(bits)? as u32;
                    let places = read_places(bits, count, 18)?;
                    for (i, sample) in samples.iter_mut().enumerate() {
                        let is_used = places >> (17 - i) & 1 == 1;
                        *sample = if is_used { 2 * bits.bits(1)? as i32 - 1 } else { 0 };
                    }
                }
            }
            2 => {
                let mut size = 6;
                for samples in samples.chunks_exact_mut(3) {
                    let mut number = i32::from(books.triples[usize::from(size > 3)].read(bits)?);
                    size /= 2;
                    for sample in samples {
                        *sample = number % 5 - 2;
                        number /= 5;
                        size += sample.abs();
                    }
                }
            }
            3 | 4 => {
                for samples in samples.chunks_exact_mut(2) {
                    let number = i32::from(books.pairs[kind as usize - 3].read(bits)?);
                    samples[0] = number << 28 >> 28;
                    samples[1] = number >> 4;
                }
            }
            5..=8 => {
                // Which code is used depends on how large the samples before are.
                let limit = [1, 3, 4, 8][kind as usize - 5];
                let mut size = 2 * limit;
                for sample in samples {
                    let book = &books.single[kind as usize - 5][usize::from(size > limit)];
                    *sample = book.read(bits)?.into();
                    size = size / 2 + sample.abs();
                }
            }
            9.. => {
                for sample in samples {
                    let high = i32::from(books.high.read(bits)? as u8);
                    let low = bits.bits(kind as u32 - 9)? as i32;
                    *sample = (high << (kind - 9) | low) - ((1 << (kind - 2)) - 1);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Stands for the scale of a band that did not have one in this packet.
const NO_SCALE: i32 = i32::MIN;

/// Reads which bands have the sum and the difference of the channels.
fn read_joint(bits: &mut BitReader, bands: &mut Bands) -> Result<()> {
    let has_sound = |pair: &[_; 2]| pair.iter().any(|band: &super::frame::Band| band.kind != 0);
    let total = bands.channels.iter().filter(|pair| has_sound(pair)).count() as u32;
    let count = read_limited(bits, total)?;
    let mut places = read_places(bits, count, total)?;
    for (pair, is_joint) in bands.channels.iter().zip(&mut bands.is_joint).rev() {
        if has_sound(pair) {
            *is_joint = places & 1 == 1;
            places >>= 1;
        }
    }
    Ok(())
}

/// Reads one of `count` numbers. The first ones have one bit less, if there is room.
fn read_one_of(bits: &mut BitReader, count: u32) -> Result<u32> {
    let Some(size) = count.checked_sub(1).filter(|&last| last > 0).map(|last| last.ilog2() + 1)
    else {
        return Ok(0);
    };
    let short = ((1u64 << size) - u64::from(count)) as u32;
    let number = bits.bits(size - 1)?;
    Ok(if number < short { number } else { (number << 1 | bits.bits(1)?) - short })
}

/// Reads a number that is not above a limit.
fn read_limited(bits: &mut BitReader, limit: u32) -> Result<u32> {
    read_one_of(bits, limit + 1)
}

/// Reads which `count` of `total` places are used. The last place is the lowest bit.
fn read_places(bits: &mut BitReader, count: u32, total: u32) -> Result<u32> {
    // The places that are not used are stored if there are fewer of them.
    let is_other = 2 * count > total;
    let mut left = if is_other { total.checked_sub(count).ok_or(TOO_SHORT)? } else { count };
    let mut places = 0;
    if left > 0 {
        let mut number = match ways(total, left) {
            // For 16 of 32 places, no number has fewer bits.
            601_080_390 => bits.bits(30)?,
            ways => read_one_of(bits, ways)?,
        };
        for place in (0..total).rev() {
            let without = ways(place, left);
            if number >= without {
                number -= without;
                places |= 1 << place;
                left -= 1;
                if left == 0 {
                    break;
                }
            }
        }
    }
    Ok(if is_other { !places } else { places })
}

/// In how many ways it is possible to take some of `total` places. There are up to 32 places.
fn ways(total: u32, taken: u32) -> u32 {
    if taken > total {
        return 0;
    }
    (0..u64::from(taken)).fold(1, |ways, i| ways * (u64::from(total) - i) / (i + 1)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_with_a_limit() {
        // Of three numbers, the first one has one bit less.
        for (data, expected) in [(0x00, 0), (0x7f, 0), (0x80, 1), (0xc0, 2)] {
            assert_eq!(read_limited(&mut BitReader::new(&[data]), 2).unwrap(), expected);
        }
        assert_eq!(read_limited(&mut BitReader::new(&[]), 0).unwrap(), 0);
    }

    #[test]
    fn places() {
        assert_eq!((ways(18, 9), ways(32, 16), ways(3, 4)), (48620, 601_080_390, 0));
        // Two of four places have six ways.
        let all = [0b0011, 0b0101, 0b0110, 0b1001, 0b1010, 0b1100];
        for (data, expected) in [0x00, 0x20 << 1, 0x80, 0xa0, 0xc0, 0xe0].iter().zip(all) {
            assert_eq!(read_places(&mut BitReader::new(&[*data]), 2, 4).unwrap(), expected);
        }
        assert_eq!(read_places(&mut BitReader::new(&[]), 4, 4).unwrap() & 15, 15);
    }
}
