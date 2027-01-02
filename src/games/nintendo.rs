//! Streams of GameCube games: AST, and DTK, which the console plays on its own from the disc.

use super::{limit, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_FORMAT};
use crate::chunks::Order;
use crate::error::{DecodeError, Result};

const DTK_BLOCK: usize = 32;

/// Whether a file looks like DTK. It has no head, but each block has its settings twice.
pub(super) fn is_dtk(file: &[u8]) -> bool {
    const COUNT: usize = 32;
    let is_block = |block: &[u8]| block[..2] == block[2..4] && block[0] < 0x40 && block[1] < 0x40;
    file.len() >= COUNT * DTK_BLOCK
        && file.chunks_exact(DTK_BLOCK).take(COUNT).all(is_block)
        && file.chunks_exact(DTK_BLOCK).take(COUNT).any(|block| block[..2] != [0, 0])
}

pub(super) fn read_dtk(file: &[u8]) -> Result<Sound<'_>> {
    let packets = file.chunks(DTK_BLOCK * 32).collect();
    Ok(Sound::new(48000, 2, packets, AnyDecoder::Nintendo(Decoder::Dtk([[0; 2]; 2]))))
}

pub(super) fn read_ast(file: &[u8]) -> Result<Sound<'_>> {
    let number = |start, size| {
        Order::Big.field(file, start, size).map(|number| number as usize).ok_or(CUT_OFF)
    };
    let channels = number(12, 2)?;
    if !(1..=8).contains(&channels) {
        return Err(NO_FORMAT);
    }
    let decoder = match number(8, 2)? {
        0 => Decoder::Afc(vec![[0; 2]; channels]),
        1 => Decoder::Plain(channels),
        _ => return Err(DecodeError::Unsupported("this sound in an AST file")),
    };
    let mut packets = Vec::new();
    let mut rest = file.get(64..).ok_or(CUT_OFF)?;
    while rest.len() > 32 && rest.starts_with(b"BLCK") {
        let size = u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]) as usize;
        // The rest of the head has samples from the end of the block
        let (packet, after) =
            rest[32..].split_at(size.saturating_mul(channels).min(rest.len() - 32));
        packets.push(packet);
        rest = after;
    }
    let sound = Sound::new(number(16, 4)? as u32, channels, packets, AnyDecoder::Nintendo(decoder));
    Ok(Sound { length: number(20, 4)? as u64, ..sound })
}

/// The decoders have the last two samples of each channel, with the newest one first.
#[derive(Clone, Debug)]
pub(super) enum Decoder {
    /// They have 6 more bits.
    Dtk([[i32; 2]; 2]),
    Afc(Vec<[i32; 2]>),
    Plain(usize),
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        Ok(match self {
            Decoder::Dtk(last) => decode_dtk(packet, last)?,
            Decoder::Afc(last) => {
                let size = packet.len() / last.len();
                let channels = packet.chunks_exact(size.max(1)).zip(last);
                channels.map(|(data, last)| decode_afc(data, last)).collect()
            }
            Decoder::Plain(channels) => {
                let size = packet.len() / *channels;
                let wide = |pair: &[u8]| i16::from_be_bytes([pair[0], pair[1]]).into();
                let channels = packet.chunks_exact(size.max(1)).take(*channels);
                channels.map(|data| data.chunks_exact(2).map(wide).collect()).collect()
            }
        })
    }
}

/// The codes of both channels take turns, with the left one in the low half.
fn decode_dtk(packet: &[u8], last: &mut [[i32; 2]; 2]) -> Result<Vec<Vec<i32>>> {
    const FACTORS: [[i32; 2]; 4] = [[0, 0], [60, 0], [115, -52], [98, -55]];
    let mut output = vec![Vec::new(); 2];
    for block in packet.chunks_exact(DTK_BLOCK) {
        for (i, (last, output)) in last.iter_mut().zip(&mut output).enumerate() {
            let [a, b] = *FACTORS.get(usize::from(block[i] >> 4)).ok_or(DAMAGED)?;
            for byte in &block[4..] {
                let code = if i == 0 { byte << 4 } else { byte & 0xf0 };
                let change = i32::from((i16::from(code as i8) << 8) >> (block[i] & 15));
                let guess = (last[0] * a + last[1] * b + 32) >> 6;
                let sample = change * 64 + guess.clamp(-0x200000, 0x1fffff);
                *last = [sample, last[0]];
                output.push(limit(sample >> 6));
            }
        }
    }
    Ok(output)
}

/// 16 samples have 9 bytes.
fn decode_afc(data: &[u8], last: &mut [i32; 2]) -> Vec<i32> {
    /// In steps of 1/2048
    const FACTORS: [[i32; 2]; 16] = [
        [0, 0],
        [2048, 0],
        [0, 2048],
        [1024, 1024],
        [4096, -2048],
        [3584, -1536],
        [3072, -1024],
        [4608, -2560],
        [4200, -2248],
        [4800, -2300],
        [5120, -3072],
        [2048, -2048],
        [1024, -1024],
        [-1024, 1024],
        [-1024, 0],
        [-2048, 0],
    ];
    let mut output = Vec::with_capacity(data.len() / 9 * 16);
    for block in data.chunks_exact(9) {
        let [a, b] = FACTORS[usize::from(block[0] & 15)];
        for code in block[1..].iter().flat_map(|byte| [byte & 0xf0, byte << 4]) {
            let change = i64::from(code as i8 >> 4) << (block[0] >> 4) << 11;
            let guess = i64::from(last[0] * a) + i64::from(last[1] * b);
            let sample = ((change + guess) >> 11).clamp(-0x8000, 0x7fff) as i32;
            *last = [sample, last[0]];
            output.push(sample);
        }
    }
    output
}
