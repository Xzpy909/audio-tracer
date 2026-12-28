//! The third packet of a stream, which has everything that is needed to decode the others.

use super::bits::{length, BitReader};
use super::codebook::{Codebook, MOST_NUMBERS};
use super::floor::Floor;
use super::residue::Residue;
use crate::error::{DecodeError, Result};

#[derive(Debug)]
pub(super) struct Setup {
    pub books: Vec<Codebook>,
    pub floors: Vec<Floor>,
    pub residues: Vec<Residue>,
    pub mappings: Vec<Mapping>,
    pub modes: Vec<Mode>,
}

/// How the channels are stored.
#[derive(Debug)]
pub(super) struct Mapping {
    /// Channels that are stored as their size and angle.
    pub couples: Vec<(usize, usize)>,
    /// The part each channel belongs to.
    pub channels: Vec<usize>,
    /// The floor and the residue of each part.
    pub parts: Vec<(usize, usize)>,
}

#[derive(Debug)]
pub(super) struct Mode {
    pub long: bool,
    pub mapping: usize,
}

const BAD: DecodeError = DecodeError::Invalid("the setup of a Vorbis stream is damaged");

impl Setup {
    pub fn read(packet: &[u8], channels: usize, rate: u32, blocks: [usize; 2]) -> Result<Self> {
        if packet.get(..7) != Some(b"\x05vorbis") {
            return Err(DecodeError::Invalid("a Vorbis stream has no setup"));
        }
        let bits = &mut BitReader::new(&packet[7..]);
        let mut left = MOST_NUMBERS;
        let books: Vec<Codebook> = {
            let count = bits.size(8)? + 1;
            (0..count).map(|_| Codebook::read(bits, &mut left)).collect::<Result<_>>()?
        };
        // Something that was planned but never used
        for _ in 0..bits.bits(6)? + 1 {
            if bits.bits(16)? != 0 {
                return Err(BAD);
            }
        }
        let count = bits.size(6)? + 1;
        let lines = blocks.map(|block| block / 2);
        let floors: Vec<Floor> =
            (0..count).map(|_| Floor::read(bits, &books, rate, lines)).collect::<Result<_>>()?;
        let count = bits.size(6)? + 1;
        let residues: Vec<Residue> =
            (0..count).map(|_| Residue::read(bits, &books)).collect::<Result<_>>()?;
        let count = bits.size(6)? + 1;
        let mappings: Vec<Mapping> = (0..count)
            .map(|_| Mapping::read(bits, channels, floors.len(), residues.len()))
            .collect::<Result<_>>()?;
        let count = bits.size(6)? + 1;
        let modes: Vec<Mode> = (0..count)
            .map(|_| {
                let long = bits.flag()?;
                // The kinds of the window and of the transform. There is only one of each.
                let kinds = bits.bits(32)?;
                let mapping = bits.size(8)?;
                if kinds != 0 || mapping >= mappings.len() {
                    return Err(BAD);
                }
                Ok(Mode { long, mapping })
            })
            .collect::<Result<_>>()?;
        if !bits.flag()? {
            return Err(BAD);
        }
        Ok(Setup { books, floors, residues, mappings, modes })
    }
}

impl Mapping {
    fn read(bits: &mut BitReader, channels: usize, floors: usize, residues: usize) -> Result<Self> {
        if bits.bits(16)? != 0 {
            return Err(BAD);
        }
        let parts = if bits.flag()? { bits.size(4)? + 1 } else { 1 };
        let mut couples = Vec::new();
        if bits.flag()? {
            let size = length(channels - 1);
            for _ in 0..bits.bits(8)? + 1 {
                let (a, b) = (bits.size(size)?, bits.size(size)?);
                if a == b || a.max(b) >= channels {
                    return Err(BAD);
                }
                couples.push((a, b));
            }
        }
        if bits.bits(2)? != 0 {
            return Err(BAD);
        }
        let mut of = vec![0; channels];
        if parts > 1 {
            for part in &mut of {
                *part = bits.size(4)?;
                if *part >= parts {
                    return Err(BAD);
                }
            }
        }
        let parts = (0..parts)
            .map(|_| {
                bits.skip(8)?;
                let (floor, residue) = (bits.size(8)?, bits.size(8)?);
                if floor >= floors || residue >= residues {
                    return Err(BAD);
                }
                Ok((floor, residue))
            })
            .collect::<Result<_>>()?;
        Ok(Mapping { couples, channels: of, parts })
    }
}
