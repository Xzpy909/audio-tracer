//! ASF files of Argonaut. 32 samples of a channel have 17 bytes.

use super::{limit, number, Decoder as AnyDecoder, Sound, CUT_OFF, NO_FORMAT};
use crate::error::Result;

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let (minor, major) = (number(file, 4, 2)?, number(file, 6, 2)?);
    let chunk = file.get(number(file, 12, 4)?..).ok_or(CUT_OFF)?;
    let blocks = number(chunk, 0, 4)?;
    let sample_rate = number(chunk, 12, 2)? as u32;
    let flags = number(chunk, 16, 4)?;
    if number(chunk, 4, 4)? != 32 || flags & 4 == 0 {
        return Err(NO_FORMAT);
    }
    // The first version always says 44100, but the sound has half of it
    let sample_rate = if (major, minor) == (1, 1) { 22050 } else { sample_rate };
    let channels = 1 + (flags >> 1 & 1);
    let data = chunk.get(20..).ok_or(CUT_OFF)?;
    let data = &data[..data.len().min(blocks.saturating_mul(17 * channels))];
    let packets = data.chunks(17 * channels * 32).collect();
    let decoder = AnyDecoder::Argonaut(Decoder { last: vec![[0; 2]; channels] });
    Ok(Sound::new(sample_rate, channels, packets, decoder))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    /// The last two samples of each channel, with the newest one first.
    last: Vec<[i32; 2]>,
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let count = self.last.len();
        let mut output = vec![Vec::new(); count];
        for block in packet.chunks_exact(17 * count) {
            for (i, block) in block.chunks_exact(17).enumerate() {
                let last = &mut self.last[i];
                let (shift, is_line) = ((block[0] >> 4) + 2, block[0] & 4 != 0);
                for code in block[1..].iter().flat_map(|byte| [byte & 0xf0, byte << 4]) {
                    let change = (i32::from(code as i8) >> 4) << shift;
                    let guess = if is_line { 2 * last[0] - last[1] } else { last[0] };
                    let sample = limit((change + 4 * guess) >> 2);
                    *last = [sample, last[0]];
                    output[i].push(sample);
                }
            }
        }
        Ok(output)
    }
}
