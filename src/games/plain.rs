//! Samples without compression.

use super::{number, split, Decoder as AnyDecoder, Sound, CUT_OFF, NO_SOUND};
use crate::chunks::{Layout, Order};
use crate::error::Result;

#[derive(Clone, Copy, Debug)]
pub(super) enum Encoding {
    /// 8 bits, where silence is 128.
    Bytes,
    /// 16 bits with the lowest byte first.
    Wide,
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    channels: usize,
    encoding: Encoding,
}

impl Decoder {
    pub fn new(channels: usize, encoding: Encoding) -> Self {
        Decoder { channels, encoding }
    }

    /// Decodes samples where the channels take turns.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        Ok(match self.encoding {
            Encoding::Bytes => split(packet.iter().map(from_byte), self.channels),
            Encoding::Wide => split(wide(packet), self.channels),
        })
    }
}

/// Turns a sample with 8 bits into one with 16.
pub(super) fn from_byte(byte: &u8) -> i32 {
    (i32::from(*byte) - 128) * 256
}

/// Samples with 16 bits.
pub(super) fn wide(data: &[u8]) -> impl Iterator<Item = i32> + '_ {
    data.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]).into())
}

/// RL2 videos of Entertainment Software Partners.
pub(super) fn read_rl2(file: &[u8]) -> Result<Sound<'_>> {
    let count = number(file, 16, 4)?;
    let (sample_rate, channels) = (number(file, 24, 2)? as u32, number(file, 26, 2)?);
    // After the colors, there can be a picture, and then lists of the sizes of the packets, where they
    // start, and how much of them is sound.
    let picture = if file.get(8..12) == Some(b"RLV3") { number(file, 4, 4)? } else { 0 };
    let lists = file.get(804 + picture..).ok_or(CUT_OFF)?;
    if count > lists.len() / 12 {
        return Err(CUT_OFF);
    }
    let mut packets = Vec::new();
    for i in 0..count {
        let start = number(lists, 4 * (count + i), 4)?;
        let size = number(lists, 4 * (2 * count + i), 2)?;
        let data = file.get(start..).unwrap_or(&[]);
        packets.push(&data[..size.min(data.len())]);
    }
    if sample_rate == 0 || packets.iter().all(|packet| packet.is_empty()) {
        return Err(NO_SOUND);
    }
    let decoder = AnyDecoder::Plain(Decoder::new(channels.clamp(1, 2), Encoding::Bytes));
    Ok(Sound::new(sample_rate, channels.clamp(1, 2), packets, decoder))
}

/// SIFF files of Beam Software, which are videos or only have sound.
pub(super) fn read_siff(file: &[u8]) -> Result<Sound<'_>> {
    let layout = Layout { order: Order::Big, name: 4, size: 4, counted: 0, align: 1 };
    let (mut head, mut body) = (None, None);
    for chunk in layout.chunks(file.get(12..).ok_or(CUT_OFF)?) {
        match chunk.name {
            b"VBHD" | b"SHDR" => head = Some(chunk.data),
            b"BODY" => body = body.or(Some(chunk.data)),
            _ => {}
        }
    }
    let (Some(head), Some(body)) = (head, body) else { return Err(CUT_OFF) };
    let is_video = file[8..].starts_with(b"VBV1");
    let (bits, sample_rate) = match is_video {
        true => (number(head, 12, 2)?, number(head, 14, 2)?),
        false => (number(head, 6, 2)?, number(head, 4, 2)?),
    };
    let mut packets = Vec::new();
    if is_video {
        let mut rest = body;
        while let (Ok(size), Ok(parts)) = (number(rest, 0, 4), number(rest, 4, 2)) {
            let (packet, after) = rest.split_at(size.clamp(6, rest.len()));
            rest = after;
            if parts & 4 == 0 {
                continue;
            }
            // How the whole picture moves comes before the sound. The size counts itself.
            let start = if parts & 1 == 1 { 10 } else { 6 };
            let size = number(packet, start, 4).unwrap_or(0);
            let data = packet.get(start + 4..).unwrap_or(&[]);
            packets.push(&data[..size.saturating_sub(4).min(data.len())]);
        }
    } else {
        packets.extend(body.chunks(4096));
    }
    let encoding = if bits == 16 { Encoding::Wide } else { Encoding::Bytes };
    let decoder = AnyDecoder::Plain(Decoder::new(1, encoding));
    Ok(Sound::new(sample_rate as u32, 1, packets, decoder))
}

/// MVE videos of Wing Commander III.
pub(super) fn read_wing_commander(file: &[u8]) -> Result<Sound<'_>> {
    let layout = Layout { order: Order::Big, name: 4, size: 4, counted: 0, align: 2 };
    let chunks = layout.chunks(file.get(12..).ok_or(CUT_OFF)?);
    let packets = chunks.filter(|chunk| chunk.name == b"AUDI").map(|chunk| chunk.data).collect();
    let decoder = AnyDecoder::Plain(Decoder::new(1, Encoding::Wide));
    Ok(Sound::new(22050, 1, packets, decoder))
}
