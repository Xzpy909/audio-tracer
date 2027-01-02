//! RoQ videos. A code is the square root of the change to the last sample.

use super::{limit, number, split, Decoder as AnyDecoder, Sound, NO_SOUND};
use crate::error::Result;

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let mut packets = Vec::new();
    let mut channels = 0;
    let mut rest = file.get(8..).unwrap_or(&[]);
    while rest.len() >= 8 {
        let size = number(rest, 2, 4)?;
        let (packet, after) = rest.split_at(size.saturating_add(8).min(rest.len()));
        let count = match number(rest, 0, 2)? {
            0x1020 => 1,
            0x1021 => 2,
            _ => 0,
        };
        if channels == 0 {
            channels = count;
        }
        if count == channels && count > 0 {
            packets.push(packet);
        }
        rest = after;
    }
    if channels == 0 {
        return Err(NO_SOUND);
    }
    Ok(Sound { sample_rate: 22050, channels, packets, decoder: AnyDecoder::Roq(Decoder) })
}

#[derive(Clone, Debug)]
pub(super) struct Decoder;

impl Decoder {
    /// Decodes a packet, with the head of the chunk before it.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let (head, codes) = packet.split_at(8);
        let is_stereo = head[0] & 1 == 1;
        let start = |bytes| i32::from(i16::from_le_bytes(bytes));
        let mut last = if is_stereo {
            [start([0, head[7]]), start([0, head[6]])]
        } else {
            [start([head[6], head[7]]); 2]
        };
        let channels = 1 + usize::from(is_stereo);
        let samples = codes.iter().enumerate().map(|(i, &code)| {
            let size = i32::from(code & 0x7f);
            let change = if code & 0x80 == 0 { size * size } else { -size * size };
            let last = &mut last[i % channels];
            *last = limit(*last + change);
            *last
        });
        Ok(split(samples, channels))
    }
}
