//! Samples without compression.

use super::split;
use crate::error::Result;

#[derive(Clone, Copy, Debug)]
pub(super) enum Encoding {
    /// 8 bits, where silence is 128.
    Bytes,
    /// 16 bits with the lowest byte first.
    Wide,
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    channels: usize,
    encoding: Encoding,
}

impl Decoder {
    pub fn new(channels: usize, encoding: Encoding) -> Self {
        Decoder { channels, encoding }
    }

    /// Decodes samples where the channels take turns.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        Ok(match self.encoding {
            Encoding::Bytes => split(packet.iter().map(from_byte), self.channels),
            Encoding::Wide => split(wide(packet), self.channels),
        })
    }
}

/// Turns a sample with 8 bits into one with 16.
pub(super) fn from_byte(byte: &u8) -> i32 {
    (i32::from(*byte) - 128) * 256
}

/// Samples with 16 bits.
pub(super) fn wide(data: &[u8]) -> impl Iterator<Item = i32> + '_ {
    data.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]).into())
}
