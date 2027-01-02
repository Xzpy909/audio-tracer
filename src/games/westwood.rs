//! AUD and VQA files of Westwood, with two kinds of sound.

use super::ima::{Change, State};
use super::plain::{self, Encoding};
use super::{number, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_FORMAT, NO_SOUND};
use crate::chunks::Order;
use crate::error::{DecodeError, Result};

pub(super) fn read_aud(file: &[u8]) -> Result<Sound<'_>> {
    let sample_rate = number(file, 0, 2)? as u32;
    let (flags, kind) = (file[10], file[11]);
    let channels = 1 + usize::from(flags & 1);
    let decoder = match kind {
        1 if channels == 1 => Decoder::Bytes { head: 8 },
        99 => Decoder::ima(channels, Some(8), false),
        _ => return Err(DecodeError::Unsupported("this sound in an AUD file")),
    };
    let mut packets = Vec::new();
    let mut rest = file.get(12..).ok_or(CUT_OFF)?;
    while rest.len() >= 8 {
        let size = number(rest, 0, 2)? + 8;
        let (packet, after) = rest.split_at(size.min(rest.len()));
        packets.push(packet);
        rest = after;
    }
    Ok(Sound::new(sample_rate, channels, packets, AnyDecoder::Westwood(decoder)))
}

/// VQA videos have chunks like IFF files.
pub(super) fn read_vqa(file: &[u8]) -> Result<Sound<'_>> {
    if !file[12..].starts_with(b"VQHD") {
        return Err(DAMAGED);
    }
    let version = number(file, 20, 2)?;
    let (rate, channels, bits) =
        (number(file, 44, 2)?, usize::from(file[46]), *file.get(47).ok_or(CUT_OFF)?);
    // The first version does not use these
    let sample_rate = if rate == 0 { 22050 } else { rate as u32 };
    let channels = channels.max(1);
    if channels > 2 {
        return Err(NO_FORMAT);
    }
    let mut decoder = None;
    let mut packets = Vec::new();
    let mut rest = &file[12..];
    while let Some(name) = rest.first_chunk::<4>() {
        let size = Order::Big.field(rest, 4, 4).unwrap_or(0) as usize;
        let packet = &rest[..size.saturating_add(8).min(rest.len())];
        let after = rest.get(packet.len() + (size & 1)..).unwrap_or(&[]);
        let new = match name {
            b"SND0" if bits == 16 => {
                Some(Decoder::Plain(plain::Decoder::new(channels, Encoding::Wide)))
            }
            b"SND0" => Some(Decoder::Plain(plain::Decoder::new(channels, Encoding::Bytes))),
            b"SND1" if channels == 1 => Some(Decoder::Bytes { head: 4 }),
            b"SND2" => Some(Decoder::ima(channels, None, version == 3)),
            _ => None,
        };
        if new.is_some() {
            packets.push(packet.get(8..).unwrap_or(&[]));
            decoder = decoder.or(new);
        }
        rest = after;
    }
    let decoder = AnyDecoder::Westwood(decoder.ok_or(NO_SOUND)?);
    Ok(Sound::new(sample_rate, channels, packets, decoder))
}

#[derive(Clone, Debug)]
pub(super) enum Decoder {
    /// Samples with 8 bits. The head has the size of the packet and of its samples, in AUD files in this order.
    Bytes {
        head: usize,
    },
    Ima {
        states: Vec<State>,
        /// The size of the head, if there is one.
        head: Option<usize>,
        /// Whether all of the first channel comes first. Otherwise, they take turns after each byte.
        is_split: bool,
    },
    Plain(plain::Decoder),
}

impl Decoder {
    fn ima(channels: usize, head: Option<usize>, is_split: bool) -> Self {
        Decoder::Ima { states: vec![State::default(); channels], head, is_split }
    }

    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        match self {
            Decoder::Bytes { head } => {
                let data = packet.get(*head..).ok_or(DAMAGED)?;
                let length = number(packet, if *head == 8 { 2 } else { 0 }, 2)?;
                let samples = if length == number(packet, if *head == 8 { 0 } else { 2 }, 2)? {
                    data[..length.min(data.len())].to_vec()
                } else {
                    unpack(data, length)?
                };
                Ok(vec![samples.iter().map(plain::from_byte).collect()])
            }
            Decoder::Ima { states, head, is_split } => {
                let count = states.len();
                let (data, length) = match *head {
                    Some(head) => (&packet[head..], number(packet, 2, 2)? / 2 / count),
                    None => (packet, usize::MAX),
                };
                let size = data.len() / count;
                let samples = states.iter_mut().enumerate().map(|(i, state)| {
                    let (start, step) = if *is_split { (i * size, 1) } else { (i, count) };
                    let codes = data[start.min(data.len())..].iter().step_by(step).take(size);
                    let codes = codes.flat_map(|byte| [byte & 15, byte >> 4]);
                    codes.take(length).map(|code| state.next(code, Change::Parts)).collect()
                });
                Ok(samples.collect())
            }
            Decoder::Plain(decoder) => decoder.decode(packet),
        }
    }
}

/// The codes say how many of the next ones have which size.
fn unpack(data: &[u8], length: usize) -> Result<Vec<u8>> {
    const CHANGES: [i32; 16] = [-9, -8, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 8];
    let mut output = Vec::with_capacity(length);
    let mut last = 0x80;
    let mut data = data.iter();
    while output.len() < length {
        let &code = data.next().ok_or(DAMAGED)?;
        let count = usize::from(code & 0x3f) + 1;
        let mut add = |change: i32| {
            last = (last + change).clamp(0, 255);
            output.push(last as u8);
        };
        match code >> 6 {
            0 => {
                for &byte in data.by_ref().take(count) {
                    (0..4).for_each(|i| add(i32::from(byte >> (2 * i) & 3) - 2));
                }
            }
            1 => {
                for &byte in data.by_ref().take(count) {
                    add(CHANGES[usize::from(byte & 15)]);
                    add(CHANGES[usize::from(byte >> 4)]);
                }
            }
            // A change with 5 bits and a sign
            2 if code & 0x20 != 0 => add(i32::from(((code & 0x1f) << 3) as i8 >> 3)),
            2 => {
                output.extend(data.by_ref().take(count));
                last = output.last().map_or(last, |&byte| byte.into());
            }
            _ => output.resize(output.len() + count, last as u8),
        }
    }
    output.truncate(length);
    Ok(output)
}
