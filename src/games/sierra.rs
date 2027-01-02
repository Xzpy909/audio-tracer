//! SOL files of Sierra. Each code stands for the change to the last sample.

use super::plain::{from_byte, wide};
use super::{limit, number, split, Decoder as AnyDecoder, Sound, CUT_OFF};
use crate::error::Result;

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let sample_rate = number(file, 6, 2)? as u32;
    let flags = *file.get(8).ok_or(CUT_OFF)?;
    let size = number(file, 9, 4)?;
    let data = file.get(2 + usize::from(file[1])..).ok_or(CUT_OFF)?;
    let data = &data[..size.min(data.len())];
    let is_old = file[1] == 11;
    let decoder = Decoder {
        is_packed: flags & 1 == 1,
        is_wide: flags & 4 == 4 && !is_old,
        is_mirrored: file[0] == 0x8d,
        channels: if flags & 16 == 16 && !is_old { 2 } else { 1 },
        last: [0; 2],
    };
    // The size is even for samples that have two bytes
    let packets = data.chunks(4096).collect();
    Ok(Sound::new(sample_rate, decoder.channels, packets, AnyDecoder::Sierra(decoder)))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    is_packed: bool,
    is_wide: bool,
    /// Whether the codes that go down have the largest change first.
    is_mirrored: bool,
    channels: usize,
    last: [i32; 2],
}

/// How much a code of a sample with 16 bits changes it.
pub(super) fn change(code: u8) -> i32 {
    let size = i32::from(code & 0x7f);
    let size = match size {
        0..=2 => 8 * size,
        3..=33 => 16 * (size - 1),
        34..=97 => 512 + 8 * (size - 33),
        98..=113 => 1024 + 64 * (size - 97),
        114..=121 => 2048 + 256 * (size - 113),
        122..=125 => 4096 + 1024 * (size - 121),
        _ => 8192 + 4096 * (size - 125),
    };
    if code & 0x80 == 0 {
        size
    } else {
        -size
    }
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let channels = self.channels;
        Ok(match (self.is_packed, self.is_wide) {
            (false, false) => split(packet.iter().map(from_byte), channels),
            (false, true) => split(wide(packet), channels),
            (true, true) => {
                let samples = packet.iter().enumerate().map(|(i, &code)| {
                    let last = &mut self.last[i % channels];
                    *last = limit(*last + change(code));
                    *last
                });
                split(samples, channels)
            }
            (true, false) => {
                let codes = packet.iter().flat_map(|byte| [byte >> 4, byte & 15]);
                let samples = codes.enumerate().map(|(i, code)| {
                    const CHANGES: [i32; 8] = [0, 1, 2, 3, 6, 10, 15, 21];
                    let size = CHANGES[usize::from(code & 7)];
                    let change = match code & 8 {
                        0 => size,
                        _ if self.is_mirrored => -CHANGES[usize::from(15 - code)],
                        _ => -size,
                    };
                    let last = &mut self.last[i % channels];
                    *last = (*last + change).clamp(-128, 127);
                    *last * 256
                });
                split(samples, channels)
            }
        })
    }
}
