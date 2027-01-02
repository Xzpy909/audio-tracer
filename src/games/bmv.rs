//! BMV videos of Discworld II. 32 samples of two channels have 65 bytes.

use super::{limit, number, Decoder as AnyDecoder, Sound, NO_SOUND};
use crate::error::Result;

/// How much louder the samples of a block become.
const GAINS: [i32; 16] =
    [16512, 8256, 4128, 2064, 1032, 516, 258, 192, 129, 88, 64, 56, 48, 40, 36, 32];

/// The blocks of a packet of the file, and everything after it.
fn packet(file: &[u8]) -> Option<(Option<&[u8]>, &[u8])> {
    let (&kind, rest) = file.split_first()?;
    match kind {
        // Nothing
        0 => return Some((None, rest)),
        // The end
        1 => return None,
        _ => {}
    }
    let (data, after) = rest.get(3..)?.split_at_checked(number(rest, 0, 3).ok()?)?;
    if kind & 0x20 == 0 {
        return Some((None, after));
    }
    let (&count, blocks) = data.split_first()?;
    Some((Some(blocks.get(..65 * usize::from(count))?), after))
}

/// The files have no head, so this checks some packets.
pub(super) fn is_bmv(file: &[u8]) -> bool {
    let mut rest = file;
    let mut count = 0;
    while let Some((sound, after)) = packet(rest) {
        let is_known = rest[0] & 0x40 == 0;
        // Every picture comes with sound.
        if !is_known || (sound.is_none_or(<[u8]>::is_empty) && count == 0) {
            return false;
        }
        count += 1;
        if count == 4 {
            return true;
        }
        rest = after;
    }
    false
}

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let mut packets = Vec::new();
    let mut rest = file;
    while let Some((sound, after)) = packet(rest) {
        packets.extend(sound);
        rest = after;
    }
    if packets.is_empty() {
        return Err(NO_SOUND);
    }
    Ok(Sound::new(22050, 2, packets, AnyDecoder::Bmv(Decoder)))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder;

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let mut output = vec![Vec::new(); 2];
        for block in packet.chunks_exact(65) {
            let gains = block[0].rotate_right(1);
            for (i, output) in output.iter_mut().enumerate() {
                let gain = GAINS[usize::from(gains >> (4 * i) & 15)];
                let samples = block[1 + i..].iter().step_by(2);
                output.extend(samples.map(|&byte| limit((i32::from(byte as i8) * gain) >> 5)));
            }
        }
        Ok(output)
    }
}
