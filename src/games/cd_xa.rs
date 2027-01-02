//! CD-ROM XA, which the PlayStation and other consoles with CDs play on their own.

use super::{limit, Decoder as AnyDecoder, Sound, NO_SOUND};
use crate::error::Result;

/// The bytes at the start of a sector.
pub(super) const SYNC: [u8; 12] = [0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0];

const SECTOR: usize = 2352;
/// The groups of a sector, and their size.
const GROUPS: usize = 18;
const GROUP: usize = 128;

pub(super) fn read(file: &[u8], track: usize) -> Result<(usize, Sound<'_>)> {
    let start = (0..file.len().min(SECTOR)).find(|&i| file[i..].starts_with(&SYNC));
    let sectors = file[start.ok_or(NO_SOUND)?..].chunks_exact(SECTOR);
    // After the place, there are the numbers of the file and the channel, and what is in the sector
    let mut tracks = Vec::new();
    let mut packets = Vec::new();
    for sector in sectors.filter(|sector| sector[18] & 4 != 0) {
        let (key, kind) = ((sector[16], sector[17]), sector[19]);
        let found = tracks.iter().position(|&(other, _)| other == key);
        let number = found.unwrap_or_else(|| {
            tracks.push((key, kind));
            tracks.len() - 1
        });
        if number == track && kind & 0x35 == tracks[number].1 & 0x35 {
            packets.push(&sector[24..][..GROUPS * GROUP]);
        }
    }
    let &(_, kind) = tracks.get(track).ok_or(NO_SOUND)?;
    let channels = 1 + usize::from(kind & 1);
    let sample_rate = if kind & 4 == 0 { 37800 } else { 18900 };
    let is_wide = kind & 0x10 != 0;
    let decoder = AnyDecoder::CdXa(Decoder { is_wide, last: vec![[0; 2]; channels] });
    Ok((tracks.len(), Sound::new(sample_rate, channels, packets, decoder)))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    /// Whether the codes have 8 bits and not 4.
    is_wide: bool,
    /// The last two samples of each channel, with the newest one first.
    last: Vec<[i32; 2]>,
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let channels = self.last.len();
        let mut output = vec![Vec::new(); channels];
        for group in packet.chunks_exact(GROUP) {
            let (head, codes) = group.split_at(16);
            for unit in 0..if self.is_wide { 4 } else { 8 } {
                const FACTORS: [[i32; 2]; 4] = [[0, 0], [60, 0], [115, -52], [98, -55]];
                let head = head[4 + unit];
                let [a, b] = FACTORS[usize::from(head >> 4 & 3)];
                let shift = match head & 15 {
                    shift if self.is_wide => shift.min(8),
                    // Larger numbers are not allowed, and the consoles take this one for them
                    13.. => 9,
                    shift => shift,
                };
                let channel = unit % channels;
                let last = &mut self.last[channel];
                for line in codes.chunks_exact(4) {
                    let code = if self.is_wide {
                        u16::from(line[unit]) << 8
                    } else {
                        u16::from(line[unit / 2] >> (unit % 2 * 4)) << 12
                    };
                    let change = i32::from(code as i16 >> shift);
                    let sample = limit(change + ((last[0] * a + last[1] * b + 32) >> 6));
                    *last = [sample, last[0]];
                    output[channel].push(sample);
                }
            }
        }
        Ok(output)
    }
}
