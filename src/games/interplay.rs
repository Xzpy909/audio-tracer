//! Videos of Interplay. Each code stands for the change to the last sample.

use super::{limit, number, split, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_SOUND};
use crate::error::{DecodeError, Result};

pub(super) fn read(file: &[u8], track: usize) -> Result<(usize, Sound<'_>)> {
    let mut format = None;
    let mut packets = Vec::new();
    let mut tracks = 0;
    let mut rest = file.get(26..).ok_or(CUT_OFF)?;
    while rest.len() >= 4 {
        let size = number(rest, 0, 2)?;
        let (chunk, after) = rest[4..].split_at(size.min(rest.len() - 4));
        rest = after;
        let mut parts = chunk;
        while parts.len() >= 4 {
            let size = number(parts, 0, 2)?;
            let kind = parts[2];
            let (part, after) = parts[4..].split_at(size.min(parts.len() - 4));
            parts = after;
            match kind {
                3 if format.is_none() => format = Some((number(part, 2, 2)?, number(part, 4, 2)?)),
                // A bit for each track, the number of bytes, and the sound
                8 | 9 if part.len() >= 6 => {
                    let mask = number(part, 2, 2)?;
                    if kind == 8 {
                        // The unused ones are in a part with silence
                        tracks = tracks.max(16 - (mask as u16).leading_zeros() as usize);
                    }
                    if track < 16 && mask >> track & 1 == 1 {
                        packets.push(if kind == 8 { &part[6..] } else { &part[4..6] });
                    }
                }
                _ => {}
            }
        }
    }
    let (flags, sample_rate) = format.ok_or(NO_SOUND)?;
    let decoder =
        Decoder { is_stereo: flags & 1 == 1, is_wide: flags & 2 == 2, is_packed: flags & 4 == 4 };
    if decoder.is_packed && !decoder.is_wide {
        return Err(DecodeError::Unsupported("this sound in a video of Interplay"));
    }
    let channels = 1 + usize::from(decoder.is_stereo);
    let decoder = AnyDecoder::Interplay(decoder);
    Ok((tracks, Sound { sample_rate: sample_rate as u32, channels, packets, decoder }))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    is_stereo: bool,
    is_wide: bool,
    is_packed: bool,
}

/// The changes for the codes from 44 on, which get larger by about 9 percent each. Lower codes are the
/// change. Those from 129 on have the changes backwards, with the other sign.
const CHANGES: [u16; 84] = [
    47, 51, 56, 61, 66, 72, 79, 86, 94, 102, 112, 122, 133, 145, 158, 173, 189, 206, 225, 245, 267,
    292, 318, 348, 379, 414, 452, 493, 538, 587, 640, 699, 763, 832, 908, 991, 1081, 1180, 1288,
    1405, 1534, 1673, 1826, 1993, 2175, 2373, 2590, 2826, 3084, 3365, 3672, 4008, 4373, 4772, 5208,
    5683, 6202, 6767, 7385, 8059, 8794, 9597, 10472, 11428, 12471, 13609, 14851, 16206, 17685,
    19298, 21060, 22981, 25078, 27367, 29864, 32589, 35563, 38808, 42350, 46214, 50431, 55033,
    60055, 65535,
];

fn change(code: u8) -> i32 {
    match code {
        0..=43 => code.into(),
        // The original program stores them with 16 bits, so that the largest ones change their sign
        44..=127 => i32::from(CHANGES[usize::from(code) - 44] as i16),
        128 => 1,
        129.. => -change(code.wrapping_neg()),
    }
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let channels = 1 + usize::from(self.is_stereo);
        // Silence has only the number of bytes
        if let &[a, b] = packet {
            let bytes = usize::from(u16::from_le_bytes([a, b]));
            let length = bytes / channels / if self.is_wide { 2 } else { 1 };
            return Ok(vec![vec![0; length]; channels]);
        }
        let wide = |pair: &[u8]| i32::from(i16::from_le_bytes([pair[0], pair[1]]));
        if !self.is_packed {
            if self.is_wide {
                return Ok(split(packet.chunks_exact(2).map(wide), channels));
            }
            return Ok(split(packet.iter().map(|&byte| (i32::from(byte) - 128) * 256), channels));
        }
        let (starts, codes) = packet.split_at_checked(2 * channels).ok_or(DAMAGED)?;
        let starts: Vec<_> = starts.chunks_exact(2).map(wide).collect();
        let mut last = starts.clone();
        let codes = codes.iter().enumerate().map(|(i, &code)| {
            let last = &mut last[i % channels];
            *last = limit(*last + change(code));
            *last
        });
        Ok(split(starts.iter().copied().chain(codes), channels))
    }
}
