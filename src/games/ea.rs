//! Files and videos of Electronic Arts. They have chunks with a name and a size.

use super::ima::{Change, State};
use super::maxis::{change, next, FACTORS};
use super::{limit, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_FORMAT, NO_SOUND};
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::pcm::mu_law;

const UNSUPPORTED: DecodeError =
    DecodeError::Unsupported("this sound in a file of Electronic Arts");

pub(super) fn is_ea(file: &[u8]) -> bool {
    // The sound or the picture can come first
    const NAMES: [&[u8]; 12] = [
        b"SCHl", b"SEAD", b"1SNh", b"kVGT", b"MADk", b"MPCh", b"MVhd", b"MVIh", b"AVP6", b"AVhd",
        b"pIQT", b"TGQs",
    ];
    file.first_chunk().is_some_and(|name: &[u8; 4]| NAMES.contains(&name.as_slice()))
}

const CDATA_HEAD: usize = 8;

/// It has no name, so this checks all that is known.
pub(super) fn is_cdata(file: &[u8]) -> bool {
    let &[4, 0 | 4 | 0x14, a, b, ref rest @ ..] = file else { return false };
    let number = |start| Order::Big.field(rest, start, 4).unwrap_or(0);
    matches!(u16::from_be_bytes([a, b]), 22050 | 24000 | 32000 | 44100 | 48000)
        && (1..=number(0)).contains(&number(8))
        && number(4) > 8
}

pub(super) fn read_cdata(file: &[u8]) -> Result<Sound<'_>> {
    let (head, mut rest) = file.split_at_checked(CDATA_HEAD).ok_or(CUT_OFF)?;
    let channels = match head[1] {
        0 => 1,
        4 => 2,
        _ => 4,
    };
    let sample_rate = u16::from_be_bytes([head[2], head[3]]).into();
    let length = u32::from_be_bytes([head[4], head[5], head[6], head[7]]).into();
    let mut packets = Vec::new();
    while rest.len() > 8 {
        // The size has the head in it, and after that there is the number of samples
        let size = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        let (packet, after) = rest.split_at(size.clamp(8, rest.len()));
        packets.extend(packet[8..].chunks(XAS_BLOCK * channels * 8));
        rest = after;
    }
    let decoder = AnyDecoder::Ea(Decoder::Xas { channels });
    Ok(Sound { length, ..Sound::new(sample_rate, channels, packets, decoder) })
}

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    // The size of the first chunk shows which byte is the first one
    let size = |order: Order| order.field(file, 4, 4).ok_or(CUT_OFF);
    let order = if size(Order::Big)? < size(Order::Little)? { Order::Big } else { Order::Little };
    let mut sound: Option<Sound> = None;
    let mut rest = file;
    while let Some(name) = rest.first_chunk::<4>() {
        let size = order.field(rest, 4, 4).unwrap_or(0) as usize;
        if size < 8 {
            break;
        }
        let (chunk, after) = rest.split_at(size.clamp(8, rest.len().max(8)).min(rest.len()));
        let body = chunk.get(8..).unwrap_or(&[]);
        rest = after;
        match (name, &mut sound) {
            (b"SCHl", None) => sound = Some(read_tags(body)?),
            (b"SEAD", None) => {
                let number =
                    |at| order.field(body, at, 4).map(|number| number as usize).ok_or(CUT_OFF);
                let channels = number(8)?;
                if !(1..=2).contains(&channels) {
                    return Err(NO_FORMAT);
                }
                let decoder =
                    Decoder::Ima { states: vec![State::default(); channels], order: None };
                let decoder = AnyDecoder::Ea(decoder);
                sound = Some(Sound::new(number(0)? as u32, channels, Vec::new(), decoder));
            }
            (b"1SNh", None) => {
                let (head, data) = body.split_at_checked(32).ok_or(CUT_OFF)?;
                let mut new = read_eacs(head, order)?;
                if !data.is_empty() {
                    new.packets.push(data);
                }
                sound = Some(new);
            }
            (b"SCDl" | b"1SNd" | b"SNDC", Some(sound)) => sound.packets.push(body),
            _ => {}
        }
    }
    sound.ok_or(NO_SOUND)
}

/// The older head, with a fixed size.
fn read_eacs(head: &[u8], order: Order) -> Result<Sound<'_>> {
    let sample_rate = order.field(head, 4, 4).ok_or(CUT_OFF)? as u32;
    let &[b'E', b'A', b'C', b'S', _, _, _, _, bytes, channels, codec, ..] = head else {
        return Err(NO_FORMAT);
    };
    let channels = usize::from(channels);
    if !(1..=2).contains(&channels) {
        return Err(NO_FORMAT);
    }
    let decoder = match (codec, bytes) {
        (0, 1 | 2) => Decoder::Plain { channels, bytes: bytes.into() },
        (1, _) => Decoder::MuLaw { channels },
        (2, _) => Decoder::Ima { states: vec![State::default(); channels], order: Some(order) },
        _ => return Err(UNSUPPORTED),
    };
    Ok(Sound::new(sample_rate, channels, Vec::new(), AnyDecoder::Ea(decoder)))
}

/// The newer head, with a list of numbers. Each one has a byte for its meaning and one for its size.
fn read_tags(body: &[u8]) -> Result<Sound<'_>> {
    let (order, mut rest) = match body {
        [b'P', b'T', _, _, rest @ ..] => (Order::Little, rest),
        [b'G', b'S', b'T', b'R', _, _, _, _, rest @ ..] => (Order::Big, rest),
        _ => return Err(UNSUPPORTED),
    };
    let (mut version, mut old_codec, mut codec) = (0, None, None);
    let (mut channels, mut sample_rate, mut length) = (1, None, u64::MAX);
    while let [tag, after @ ..] = rest {
        // These stand alone
        if matches!(tag, 0xfc..=0xfe) {
            rest = after;
            continue;
        }
        let [size, after @ ..] = after else { break };
        let Some((value, after)) = after.split_at_checked((*size).into()) else { break };
        let value = value.iter().fold(0, |sum: u64, &byte| sum << 8 | u64::from(byte));
        match tag {
            0x80 => version = value,
            0x82 => channels = value as usize,
            0x83 => old_codec = Some(value),
            0x84 => sample_rate = Some(value as u32),
            0x85 => length = value,
            0xa0 => codec = Some(value),
            0xff => break,
            _ => {}
        }
        rest = after;
    }
    if !(1..=8).contains(&channels) {
        return Err(NO_FORMAT);
    }
    let last = vec![[0; 2]; channels];
    let decoder = match (version, old_codec, codec) {
        (0, Some(7), None) if channels == 2 => Decoder::Old,
        (_, _, Some(8)) => Decoder::Split { order, channels },
        (_, _, Some(10)) | (2 | 3, None, None) => Decoder::Blocks { order, has_start: false, last },
        (1, None, None) => Decoder::Blocks { order, has_start: true, last },
        _ => return Err(UNSUPPORTED),
    };
    let sample_rate = sample_rate.unwrap_or(if version < 3 { 22050 } else { 48000 });
    let decoder = AnyDecoder::Ea(decoder);
    Ok(Sound { length, ..Sound::new(sample_rate, channels, Vec::new(), decoder) })
}

const XAS_BLOCK: usize = 76;

#[derive(Clone, Debug)]
pub(super) enum Decoder {
    /// Packets that start with their length and the last samples, where two channels share each byte.
    Old,
    /// Packets with the places of the channels. Their blocks have 28 samples, and can also have them
    /// without compression.
    Blocks {
        order: Order,
        has_start: bool,
        last: Vec<[i32; 2]>,
    },
    /// The same with samples of 16 bits.
    Split {
        order: Order,
        channels: usize,
    },
    /// Each block stands alone.
    Xas {
        channels: usize,
    },
    /// Packets that start with how the decoder goes on if there is an order for these numbers.
    Ima {
        states: Vec<State>,
        order: Option<Order>,
    },
    MuLaw {
        channels: usize,
    },
    Plain {
        channels: usize,
        bytes: usize,
    },
}

/// Reads a number with 4 bytes.
fn number(data: &[u8], order: Order, start: usize) -> Result<usize> {
    order.field(data, start, 4).map(|number| number as usize).ok_or(DAMAGED)
}

/// Reads a sample with 16 bits.
fn sample(data: &[u8], order: Order, start: usize) -> Result<i32> {
    order.field(data, start, 2).map(|number| (number as i16).into()).ok_or(DAMAGED)
}

/// The data of each channel, and how many samples a channel has.
fn parts(packet: &[u8], order: Order, count: usize) -> Result<(usize, Vec<&[u8]>)> {
    let data = packet.get(4 + 4 * count..).ok_or(DAMAGED)?;
    let parts = (0..count).map(|i| data.get(number(packet, order, 4 + 4 * i)?..).ok_or(DAMAGED));
    Ok((number(packet, order, 0)?, parts.collect::<Result<_>>()?))
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        match self {
            Decoder::Old => decode_old(packet),
            Decoder::Blocks { order, has_start, last } => {
                let (length, parts) = parts(packet, *order, last.len())?;
                let parts = parts.into_iter().zip(last);
                let parts = parts.map(|(mut data, last)| {
                    if *has_start {
                        *last = [sample(data, *order, 0)?, sample(data, *order, 2)?];
                        data = &data[4..];
                    }
                    decode_blocks(data, last, length)
                });
                parts.collect()
            }
            Decoder::Split { order, channels } => {
                let (length, parts) = parts(packet, *order, *channels)?;
                let parts = parts.into_iter().map(|data| {
                    let size = length.checked_mul(2).ok_or(DAMAGED)?;
                    Ok(super::plain::wide(data.get(..size).ok_or(DAMAGED)?).collect())
                });
                parts.collect()
            }
            Decoder::Xas { channels } => {
                let mut output = vec![Vec::new(); *channels];
                for blocks in packet.chunks_exact(XAS_BLOCK * *channels) {
                    for (block, output) in blocks.chunks_exact(XAS_BLOCK).zip(&mut output) {
                        decode_xas(block, output);
                    }
                }
                Ok(output)
            }
            Decoder::Ima { states, order } => {
                let count = states.len();
                let (length, codes) = match *order {
                    Some(order) => {
                        let value = |i: usize| number(packet, order, 4 + 4 * i);
                        for (i, state) in states.iter_mut().enumerate() {
                            *state = State::new((value(count + i)? as i32, value(i)?))?;
                        }
                        (number(packet, order, 0)?, packet.get(4 + 8 * count..).ok_or(DAMAGED)?)
                    }
                    None => (usize::MAX, packet),
                };
                let codes = codes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
                let codes = codes.take(length.saturating_mul(count)).enumerate();
                let samples = codes.map(|(i, code)| states[i % count].next(code, Change::Parts));
                Ok(super::split(samples, count))
            }
            Decoder::MuLaw { channels } => {
                Ok(super::split(packet.iter().map(|&byte| mu_law(byte).into()), *channels))
            }
            Decoder::Plain { channels, bytes: 1 } => {
                Ok(super::split(packet.iter().map(|&byte| i32::from(byte as i8) << 8), *channels))
            }
            Decoder::Plain { channels, .. } => {
                Ok(super::split(super::plain::wide(packet), *channels))
            }
        }
    }
}

fn decode_old(packet: &[u8]) -> Result<Vec<Vec<i32>>> {
    const ORDER: Order = Order::Little;
    let length = number(packet, ORDER, 0)?;
    let blocks = packet.get(12..).ok_or(DAMAGED)?;
    if blocks.len() / 30 < length.div_ceil(28) {
        return Err(DAMAGED);
    }
    let channel = |i: usize| {
        let mut last = [sample(packet, ORDER, 4 + 4 * i)?, sample(packet, ORDER, 6 + 4 * i)?];
        // The first channel has the high half of each byte
        let half = |byte: &u8| byte >> (4 * (1 - i)) & 15;
        let samples = blocks.chunks_exact(30).flat_map(|block| {
            let [a, b] = FACTORS[usize::from(half(&block[0]) & 3)];
            let shift = half(&block[1]);
            let samples = block[2..].iter().map(half).map(|code| {
                // Other than in the newer formats, this rounds down
                let sample = limit((change(code, shift) + last[0] * a + last[1] * b) >> 8);
                last = [sample, last[0]];
                sample
            });
            samples.collect::<Vec<_>>()
        });
        Ok(samples.take(length).collect())
    };
    (0..2).map(channel).collect()
}

fn decode_blocks(mut data: &[u8], last: &mut [i32; 2], length: usize) -> Result<Vec<i32>> {
    const LENGTH: usize = 28;
    let mut output = Vec::new();
    while output.len() < length {
        let &[head, ref rest @ ..] = data else { return Err(DAMAGED) };
        // Packets can end in the middle of a block
        let left = (length - output.len()).min(LENGTH);
        let size;
        if head == 0xee {
            size = 4 + 2 * LENGTH;
            let block = rest.get(..size).ok_or(DAMAGED)?;
            // These always have the highest byte first
            let sample = |pair: &[u8]| i32::from(i16::from_be_bytes([pair[0], pair[1]]));
            *last = [sample(&block[..2]), sample(&block[2..4])];
            output.extend(block[4..].chunks_exact(2).take(left).map(sample));
        } else {
            size = LENGTH / 2;
            let codes = rest.get(..size).ok_or(DAMAGED)?;
            let factors = FACTORS[usize::from(head >> 4 & 3)];
            let codes = codes.iter().flat_map(|byte| [byte >> 4, byte & 15]).take(left);
            output.extend(codes.map(|code| next(last, change(code, head & 15), factors)));
        }
        data = &rest[size..];
    }
    Ok(output)
}

/// Decodes 128 samples of a channel.
fn decode_xas(block: &[u8], output: &mut Vec<i32>) {
    let (heads, codes) = block.split_at(16);
    for (i, head) in heads.chunks_exact(4).enumerate() {
        // The first two samples have 12 bits, and the other bits are the settings
        let factors = FACTORS[usize::from(head[0] & 3)];
        let shift = head[2] & 15;
        let sample = |a, b| i32::from(i16::from_le_bytes([a & 0xf0, b]));
        let mut last = [sample(head[2], head[3]), sample(head[0], head[1])];
        output.extend([last[1], last[0]]);
        for byte in codes.iter().skip(i).step_by(4) {
            for code in [byte >> 4, byte & 15] {
                output.push(next(&mut last, change(code, shift), factors));
            }
        }
    }
}
