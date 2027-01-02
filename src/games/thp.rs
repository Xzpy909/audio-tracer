//! Videos of the GameCube and the Wii. Their sound is ADPCM with new factors in each packet.

use super::{Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_FORMAT, NO_SOUND};
use crate::adpcm::old::State;
use crate::chunks::Order;
use crate::error::Result;

fn number(data: &[u8], start: usize) -> Result<usize> {
    Order::Big.field(data, start, 4).map(|number| number as usize).ok_or(CUT_OFF)
}

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let is_new = number(file, 4)? != 0x10000;
    let frames = number(file, 20)?;
    let mut size = number(file, 24)?;
    let parts = number(file, 32)?;
    let mut position = number(file, 40)?;

    let count = number(file, parts)?;
    let kinds = file.get(parts + 4..parts + 20).ok_or(CUT_OFF)?;
    let mut place = parts + 20;
    let mut format = None;
    for kind in kinds.iter().take(count) {
        match kind {
            0 => place += if is_new { 12 } else { 8 },
            1 => {
                format = Some((number(file, place)?, number(file, place + 4)?));
                break;
            }
            _ => break,
        }
    }
    let (channels, sample_rate) = format.ok_or(NO_SOUND)?;
    if !(1..=2).contains(&channels) {
        return Err(NO_FORMAT);
    }
    let mut packets = Vec::new();
    for _ in 0..frames {
        let Some(frame) = file.get(position..) else { break };
        let (Ok(next), Ok(image)) = (number(frame, 0), number(frame, 8)) else { break };
        let Some(packet) = frame.get(16..).and_then(|frame| frame.get(image..)) else { break };
        packets.push(&packet[..number(frame, 12)?.min(packet.len())]);
        position = position.saturating_add(size);
        size = next;
    }
    let decoder = AnyDecoder::Thp(Decoder { channels });
    Ok(Sound { sample_rate: sample_rate as u32, channels, packets, decoder })
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    channels: usize,
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        const HEAD: usize = 8 + 2 * (32 + 4);
        let (head, data) = packet.split_at_checked(HEAD).ok_or(DAMAGED)?;
        let (size, length) = (number(head, 0)?, number(head, 4)?);
        // With one channel, the first number can be 0
        let size = if size == 0 { length.div_ceil(14) * 8 } else { size };
        let word = |at: usize| i16::from_be_bytes([head[at], head[at + 1]]);
        let mut output = Vec::new();
        for i in 0..self.channels {
            let factors = std::array::from_fn(|k| {
                let at = 8 + 32 * i + 4 * k;
                [word(at), word(at + 2)]
            });
            let at = 72 + 4 * i;
            let mut state =
                State { last: word(at).into(), before: word(at + 2).into(), ..State::default() };
            let data = data.get(i * size..).and_then(|data| data.get(..size)).ok_or(DAMAGED)?;
            let mut samples = Vec::new();
            for block in data.chunks_exact(8) {
                state.gamecube(block, &factors, &mut samples);
            }
            if samples.len() < length {
                return Err(DAMAGED);
            }
            samples.truncate(length);
            output.push(samples);
        }
        Ok(output)
    }
}
