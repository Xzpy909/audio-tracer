//! GDV videos of Gremlin. Each code stands for the change to the last sample of its channel.

use super::plain::{self, Encoding};
use super::{number, split, Decoder as AnyDecoder, Sound, NO_SOUND};
use crate::error::Result;

/// The changes of the odd codes. The next even one is the same down.
const CHANGES: [i32; 128] = [
    2, 5, 9, 15, 23, 32, 43, 56, 71, 87, 105, 125, 148, 173, 200, 229, 261, 295, 331, 370, 412,
    456, 503, 553, 606, 661, 719, 780, 845, 913, 984, 1058, 1136, 1217, 1301, 1389, 1481, 1576,
    1675, 1778, 1885, 1995, 2109, 2227, 2350, 2477, 2608, 2743, 2883, 3027, 3175, 3328, 3486, 3648,
    3815, 3987, 4164, 4345, 4531, 4722, 4919, 5121, 5328, 5540, 5758, 5981, 6209, 6443, 6683, 6928,
    7179, 7436, 7699, 7967, 8241, 8521, 8808, 9101, 9400, 9705, 10017, 10335, 10659, 10990, 11328,
    11672, 12023, 12381, 12746, 13117, 13495, 13880, 14273, 14673, 15080, 15494, 15916, 16345,
    16781, 17225, 17677, 18136, 18603, 19078, 19561, 20051, 20549, 21055, 21570, 22093, 22624,
    23163, 23711, 24267, 24831, 25404, 25986, 26576, 27175, 27783, 28400, 29025, 29659, 30302,
    30955, 31617, 32288, 32968,
];

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let (frames, per_second) = (number(file, 6, 2)?, number(file, 8, 2)?);
    let (flags, sample_rate) = (number(file, 10, 2)?, number(file, 12, 2)?);
    if flags & 1 == 0 || per_second == 0 {
        return Err(NO_SOUND);
    }
    let channels = 1 + (flags >> 1 & 1);
    let is_wide = flags & 4 != 0;
    let is_packed = flags & 8 != 0;
    let size = sample_rate / per_second * channels * (1 + usize::from(is_wide));
    let size = size >> usize::from(is_packed);
    // Videos with up to 256 colors start with them.
    let colors = if matches!(number(file, 14, 2)? & 7, 0 | 1) { 768 } else { 0 };
    let has_video = number(file, 16, 2)? != 0;
    let mut rest = file.get(24 + colors..).unwrap_or(&[]);
    let mut packets = Vec::new();
    for _ in 0..frames {
        let (sound, after) = rest.split_at(size.min(rest.len()));
        if sound.is_empty() {
            break;
        }
        packets.push(sound);
        rest = after;
        if has_video {
            let Ok(size) = number(rest, 2, 2) else { break };
            rest = rest.get(8 + size..).unwrap_or(&[]);
        }
    }
    let decoder = if is_packed {
        AnyDecoder::Gremlin(Decoder { last: vec![0; channels] })
    } else {
        let encoding = if is_wide { Encoding::Wide } else { Encoding::Bytes };
        AnyDecoder::Plain(plain::Decoder::new(channels, encoding))
    };
    Ok(Sound::new(sample_rate as u32, channels, packets, decoder))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    last: Vec<i16>,
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let channels = self.last.len();
        let samples = packet.iter().enumerate().map(|(i, &code)| {
            let change = match code {
                0 => 0,
                _ if code % 2 == 1 => CHANGES[usize::from(code / 2)],
                _ => -CHANGES[usize::from(code / 2 - 1)],
            };
            let last = &mut self.last[i % channels];
            // Sounds use that it starts again from the other end.
            *last = last.wrapping_add(change as i16);
            i32::from(*last)
        });
        Ok(split(samples, channels))
    }
}
