//! Reads the frequencies of a granule, which are stored with Huffman codes.

use super::bands::LINES;
use super::huffman_tables::{PairCodes, PAIR_CODES, QUADS_A_CODES, QUADS_A_LENGTHS, TABLES};
use super::side_info::Granule;
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};
use std::sync::LazyLock;

/// The first value of a pair is in the upper four bits.
static PAIRS: LazyLock<Vec<Codes<u8>>> = LazyLock::new(|| PAIR_CODES.iter().map(pairs).collect());

/// There is one bit for each of the four values. The first one is the highest.
static QUADS: LazyLock<[Codes<u8>; 2]> = LazyLock::new(|| {
    let first = (0..16).map(|i| (QUADS_A_LENGTHS[i], QUADS_A_CODES[i], i as u8));
    [sorted(first), Codes::new((0..16).rev().map(|value| (4, value)))]
});

fn pairs(table: &PairCodes) -> Codes<u8> {
    let codes = table.lengths.iter().zip(table.codes).enumerate();
    sorted(
        codes.map(|(i, (&length, &code))| {
            (length, code, (i / table.size * 16 + i % table.size) as u8)
        }),
    )
}

/// Takes the length, the bits and the value of each code.
fn sorted(codes: impl Iterator<Item = (u8, u16, u8)>) -> Codes<u8> {
    let mut codes: Vec<_> = codes.collect();
    codes.sort_by_key(|&(length, code, _)| u32::from(code) << (32 - length));
    Codes::new(codes.into_iter().map(|(length, _, value)| (length.into(), value)))
}

/// Reads the stored value of each line, up to the bit at `end`. The first number of the result is
/// how many lines have values. If the data is damaged, these are the ones before the damage.
pub(super) fn read_lines(
    bits: &mut BitReader,
    end: usize,
    granule: &Granule,
    lines: &mut [i16; LINES],
) -> (usize, Result<()>) {
    let mut line = 0;
    let region_ends = [granule.region_starts[0], granule.region_starts[1], LINES];
    for (region_end, table) in region_ends.into_iter().zip(granule.tables) {
        let region_end = region_end.min(granule.paired_lines);
        let Some((codes, extra_bits)) = TABLES[usize::from(table)] else {
            line = line.max(region_end);
            continue;
        };
        let codes = &PAIRS[usize::from(codes)];
        while line < region_end {
            match read_pair(bits, codes, extra_bits) {
                Ok(pair) if bits.position() <= end => {
                    lines[line..line + 2].copy_from_slice(&pair);
                    line += 2;
                }
                _ => return (line, Err(DecodeError::Invalid("an MP3 frame is damaged"))),
            }
        }
    }

    let codes = &QUADS[usize::from(granule.quad_table)];
    while line + 4 <= LINES && bits.position() < end {
        match read_quad(bits, codes) {
            Ok(quad) if bits.position() <= end => {
                lines[line..line + 4].copy_from_slice(&quad);
                line += 4;
            }
            // Some encoders fill the end of the granule with bits that are not a whole code.
            _ => break,
        }
    }
    (line, Ok(()))
}

#[inline]
fn read_pair(bits: &mut BitReader, codes: &Codes<u8>, extra_bits: u8) -> Result<[i16; 2]> {
    let pair = codes.read(bits)?;
    Ok([read_value(bits, pair >> 4, extra_bits)?, read_value(bits, pair & 15, extra_bits)?])
}

#[inline]
fn read_quad(bits: &mut BitReader, codes: &Codes<u8>) -> Result<[i16; 4]> {
    let quad = codes.read(bits)?;
    let mut value = |shift: u32| read_value(bits, quad >> shift & 1, 0);
    Ok([value(3)?, value(2)?, value(1)?, value(0)?])
}

/// Reads what follows the code of a value: the rest of a large one, and the sign.
#[inline]
fn read_value(bits: &mut BitReader, value: u8, extra_bits: u8) -> Result<i16> {
    let mut value = i16::from(value);
    if value == 0 {
        return Ok(0);
    }
    if value == 15 && extra_bits > 0 {
        value += bits.bits(extra_bits.into())? as i16;
    }
    Ok(if bits.flag()? { -value } else { value })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_is_found() {
        for (table, codes) in PAIR_CODES.iter().zip(PAIRS.iter()) {
            assert_eq!(table.lengths.len(), table.size * table.size);
            for (i, (&length, &code)) in table.lengths.iter().zip(table.codes).enumerate() {
                let bytes = (u32::from(code) << (32 - length)).to_be_bytes();
                let mut bits = BitReader::new(&bytes);
                let value = usize::from(codes.read(&mut bits).unwrap());
                assert_eq!((value / 16, value % 16), (i / table.size, i % table.size));
                assert_eq!(bits.position(), usize::from(length));
            }
        }
    }

    #[test]
    fn codes_leave_no_gaps() {
        // Every sequence of bits starts with a code if the lengths add up to exactly 1.
        let quads: &[u8] = &QUADS_A_LENGTHS;
        for lengths in PAIR_CODES.iter().map(|table| table.lengths).chain([quads]) {
            let sum: u32 = lengths.iter().map(|&length| 1 << (20 - length)).sum();
            assert_eq!(sum, 1 << 20);
        }
    }
}
