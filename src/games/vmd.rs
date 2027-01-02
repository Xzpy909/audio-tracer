//! VMD videos of Sierra and Coktel Vision. Their samples are stored as they are, or in the codes that SOL
//! files have too.

use super::plain::from_byte;
use super::sierra::change;
use super::{limit, number, split, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_SOUND};
use crate::error::Result;

pub(super) fn is_vmd(file: &[u8]) -> bool {
    let field = |start, size| number(file, start, size).unwrap_or(0);
    // The size of the head, and where the list of the packets is
    field(0, 2) == 814
        && (816..file.len()).contains(&field(812, 4))
        && (1..=640).contains(&field(12, 2))
        && (1..=480).contains(&field(14, 2))
}

/// The file has a list of all packets. Each one is given to the decoder as its entry there, and then its
/// data.
pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let (frames, in_frame) = (number(file, 6, 2)?, number(file, 18, 2)?);
    let (sample_rate, block) = (number(file, 804, 2)? as u32, number(file, 806, 2)?);
    if sample_rate == 0 || block == 0 {
        return Err(NO_SOUND);
    }
    let channels = if file[811] & 0x82 != 0 { 2 } else { 1 };
    let is_wide = block & 0x8000 != 0;
    let block = if is_wide { 0x1_0000 - block } else { block };
    let starts = file.get(number(file, 812, 4)?..).ok_or(CUT_OFF)?;
    let entries = starts.get(6 * frames..).ok_or(CUT_OFF)?;
    let mut packets = Vec::new();
    for (start, entries) in starts.chunks_exact(6).zip(entries.chunks(16 * in_frame.max(1))) {
        let mut rest = file.get(number(start, 2, 4)?..).unwrap_or(&[]);
        for entry in entries.chunks_exact(16) {
            let (data, after) = rest.split_at(number(entry, 2, 4)?.min(rest.len()));
            rest = after;
            if entry[0] == 1 {
                packets.extend([entry, data]);
            }
        }
    }
    let decoder = AnyDecoder::Vmd(Decoder { channels, is_wide, block, kind: None });
    Ok(Sound::new(sample_rate, channels, packets, decoder))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    channels: usize,
    is_wide: bool,
    /// The samples of a block, for all channels together.
    block: usize,
    /// What the entry in the list said, if the last packet was one.
    kind: Option<u8>,
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let Some(kind) = self.kind.take() else {
            self.kind = packet.get(6).copied();
            return Ok(vec![Vec::new(); self.channels]);
        };
        let (silent, data) = match kind {
            1 => (0, packet),
            2 => {
                // Each bit that is set is a block without sound at the start.
                let (bits, data) = packet.split_first_chunk().ok_or(DAMAGED)?;
                (u32::from_le_bytes(*bits).count_ones() as usize, data)
            }
            3 => (1, &[][..]),
            _ => return Err(DAMAGED),
        };
        let mut samples = vec![0; silent * self.block];
        if !self.is_wide {
            samples.extend(data.iter().map(from_byte));
            return Ok(split(samples, self.channels));
        }
        for block in data.chunks(self.block + self.channels) {
            // The first sample of each channel is stored as it is.
            let Some((first, codes)) = block.split_at_checked(2 * self.channels) else { break };
            let mut last = [0; 2];
            for (last, pair) in last.iter_mut().zip(first.chunks_exact(2)) {
                *last = i16::from_le_bytes([pair[0], pair[1]]).into();
                samples.push(*last);
            }
            samples.extend(codes.iter().enumerate().map(|(i, &code)| {
                let last = &mut last[i % self.channels];
                *last = limit(*last + change(code));
                *last
            }));
        }
        Ok(split(samples, self.channels))
    }
}
