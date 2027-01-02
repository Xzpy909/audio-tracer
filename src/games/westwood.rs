//! AUD files of Westwood, with two kinds of sound.

use super::{number, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED};
use crate::adpcm::old::State;
use crate::error::{DecodeError, Result};

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let sample_rate = number(file, 0, 2)? as u32;
    let (flags, kind) = (file[10], file[11]);
    let channels = 1 + usize::from(flags & 1);
    let decoder = match kind {
        1 if channels == 1 => Decoder::Bytes,
        99 => Decoder::Ima(vec![State::default(); channels]),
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
    Ok(Sound { sample_rate, channels, packets, decoder: AnyDecoder::Westwood(decoder) })
}

#[derive(Clone, Debug)]
pub(super) enum Decoder {
    /// Samples with 8 bits.
    Bytes,
    Ima(Vec<State>),
}

impl Decoder {
    /// Decodes a packet with its head: the size, the size of the samples, and a fixed number.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let length = number(packet, 2, 2)?;
        let data = &packet[8..];
        match self {
            Decoder::Bytes => {
                let samples =
                    if length == data.len() { data.to_vec() } else { unpack(data, length)? };
                let samples = samples.iter().map(|&sample| (i32::from(sample) - 128) * 256);
                Ok(vec![samples.collect()])
            }
            Decoder::Ima(states) => {
                let count = states.len();
                // The channels take turns after each byte
                let samples = data.iter().take(length.div_ceil(4)).enumerate().map(|(i, byte)| {
                    let state = &mut states[i % count];
                    [state.duck(byte & 15), state.duck(byte >> 4)]
                });
                let mut output = vec![Vec::new(); count];
                samples.enumerate().for_each(|(i, pair)| output[i % count].extend(pair));
                let length = output[count - 1].len().min(length / 2 / count);
                output.iter_mut().for_each(|channel| channel.truncate(length));
                Ok(output)
            }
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
