//! Smush videos of LucasArts with VIMA, an ADPCM whose codes have 4 to 7 bits.

use super::{limit, number, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_SOUND};
use crate::adpcm::STEPS;
use crate::bits::BitReader;
use crate::chunks::{Layout, Order};
use crate::error::Result;

const CHUNKS: Layout = Layout { order: Order::Big, name: 4, size: 4, counted: 0, align: 2 };

/// How codes with 4, 5, 6 and 7 bits change the step: how many codes in a row change it by how much. The
/// last one is for the code that has the whole sample after it.
const CHANGES: [&[(usize, i32)]; 4] = [
    &[(4, -1), (1, 1), (1, 2), (1, 4), (1, 6)],
    &[(8, -1), (3, 1), (2, 2), (1, 4), (1, 5), (1, 6)],
    &[(16, -1), (5, 1), (4, 2), (3, 4), (2, 5), (2, 6)],
    &[(32, -1), (10, 1), (8, 2), (6, 4), (4, 5), (4, 6)],
];

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let mut settings = None;
    let mut packets = Vec::new();
    for chunk in CHUNKS.chunks(file.get(8..).ok_or(CUT_OFF)?) {
        match chunk.name {
            b"FLHD" => {
                let mut parts = CHUNKS.chunks(chunk.data);
                settings = parts.find(|part| part.name == b"Wave").map(|part| part.data);
            }
            b"FRME" => {
                let parts = CHUNKS.chunks(chunk.data).filter(|part| part.name == b"Wave");
                packets.extend(parts.map(|part| part.data));
            }
            _ => {}
        }
    }
    let settings = settings.ok_or(NO_SOUND)?;
    let (sample_rate, channels) = (number(settings, 0, 4)? as u32, number(settings, 4, 4)?);
    if !(1..=2).contains(&channels) {
        return Err(NO_SOUND);
    }
    Ok(Sound::new(sample_rate, channels, packets, AnyDecoder::Smush(Decoder { channels })))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    channels: usize,
}

/// The size of a code after this step.
fn size(step: usize) -> u32 {
    match step {
        0..=44 => 4,
        45..=58 => 5,
        59..=73 => 6,
        _ => 7,
    }
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let mut bits = BitReader::new(packet);
        let mut count = bits.size(32)?;
        if count == 0xffff_ffff {
            bits.skip(32)?;
            count = bits.size(32)?;
        }
        // Every sample takes at least four bits.
        if count > 2 * packet.len() {
            return Err(DAMAGED);
        }
        // The step is stored with all bits the other way around if there is a second channel.
        let mut starts = Vec::new();
        let step = bits.signed(8)?;
        starts.push((if step < 0 { !step } else { step }, bits.signed(16)?));
        if step < 0 {
            starts.push((bits.signed(8)?, bits.signed(16)?));
        }
        let mut output = Vec::new();
        for (step, mut last) in starts {
            let mut step = usize::try_from(step).map_err(|_| DAMAGED)?.min(88);
            let mut samples = Vec::with_capacity(count);
            for _ in 0..count {
                let size = size(step);
                let is_down = bits.flag()?;
                let code = bits.size(size - 1)?;
                last = if code == (1 << (size - 1)) - 1 {
                    bits.signed(16)?
                } else {
                    let parts = (0..size - 1).filter(|i| code >> (size - 2 - i) & 1 == 1);
                    let change: i32 = parts.map(|i| STEPS[step] >> i).sum();
                    let change = change + if code > 0 { STEPS[step] >> (size - 1) } else { 0 };
                    limit(if is_down { last - change } else { last + change })
                };
                samples.push(last);
                let mut left = code;
                for &(codes, change) in CHANGES[size as usize - 4] {
                    if left < codes {
                        step = step.saturating_add_signed(change as isize).min(88);
                        break;
                    }
                    left -= codes;
                }
            }
            output.push(samples);
        }
        // Packets can have another number of channels than the file says.
        let first = output[0].clone();
        output.resize(self.channels, first);
        Ok(output)
    }
}
