//! Banks with sounds of Cunning Developments. Each track is one sound.

use super::{limit, number, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_FORMAT, NO_SOUND};
use crate::error::Result;

const HEAD: usize = 20;

/// Whether a file looks like one. It has no name at its start.
pub(super) fn is_bank(file: &[u8]) -> bool {
    let number = |start| number(file, start, 4).unwrap_or(0);
    let rate = number(4);
    matches!(rate, 5512 | 11025 | 22050 | 44100)
        && number(0) > 0
        && (number(8), number(28)) == (1, rate)
        && (number(32), number(36)) == (1, 1)
        && matches!(number(16), 1 | 2)
}

pub(super) fn read(file: &[u8], track: usize) -> Result<(usize, Sound<'_>)> {
    let sample_rate = number(file, 4, 4)? as u32;
    let parts = number(file, 12, 4)?;
    // A bank has many sounds with one channel each, or one with all of them
    let channels = if number(file, 16, 4)? == 2 { parts } else { 1 };
    if !(1..=2).contains(&channels) {
        return Err(NO_FORMAT);
    }
    let mut packets = Vec::new();
    let mut rest = file.get(HEAD..).ok_or(CUT_OFF)?;
    // A part for each channel, with a number, its size, and the same settings as above
    while packets.len() < parts / channels && rest.len() > HEAD {
        let mut end = 0;
        for _ in 0..channels {
            let size = rest.get(end..).map_or(Ok(0), |part| number(part, 4, 4))?;
            end = (end + HEAD).saturating_add(size).min(rest.len());
        }
        let (packet, after) = rest.split_at(end);
        packets.push(packet);
        rest = after;
    }
    let packet = *packets.get(track).ok_or(NO_SOUND)?;
    let decoder = AnyDecoder::Cunning(Decoder { channels });
    Ok((packets.len(), Sound::new(sample_rate, channels, vec![packet], decoder)))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    channels: usize,
}

const STEPS: [i32; 61] = [
    1, 1, 1, 1, 2, 2, 3, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96,
    112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 640, 768, 896, 1024, 1280, 1536, 1792, 2048,
    2560, 3072, 3584, 4096, 5120, 6144, 7168, 8192, 10240, 12288, 14336, 16384, 20480, 24576,
    28672, 0,
];

impl Decoder {
    /// Decodes a whole sound, with one channel after the other.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let mut output = Vec::new();
        let mut rest = packet;
        for _ in 0..self.channels {
            let size = number(rest, 4, 4).map_err(|_| DAMAGED)?;
            let data = rest.get(HEAD..).ok_or(DAMAGED)?;
            let (data, after) = data.split_at(size.min(data.len()));
            let (mut last, mut step) = (0, 0usize);
            let samples = data.iter().flat_map(|byte| [byte << 4, byte & 0xf0]).map(|code| {
                let code = code as i8 >> 4;
                last = limit(last + i32::from(code) * STEPS[step]);
                let growth = match code.unsigned_abs() {
                    size @ 4..=7 => size as isize - 3,
                    _ => -1,
                };
                step = step.saturating_add_signed(growth).min(STEPS.len() - 1);
                last
            });
            output.push(samples.collect::<Vec<_>>());
            rest = after;
        }
        let length = output.iter().map(Vec::len).min().unwrap_or(0);
        output.iter_mut().for_each(|channel| channel.truncate(length));
        Ok(output)
    }
}
