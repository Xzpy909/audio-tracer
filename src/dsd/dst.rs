//! DST, which makes DSD smaller without a loss.
//!
//! A filter guesses each bit from the 128 before it, and the packet says where that is wrong.

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

pub(super) const MOST_CHANNELS: usize = 6;
const DAMAGED: DecodeError = DecodeError::Invalid("a DST packet is damaged");

/// How the numbers of a table are guessed from those before.
const FILTER_GUESSES: [&[i32]; 3] = [&[-8], &[-16, 8], &[-9, -5, 6]];
const CHANCE_GUESSES: [&[i32]; 3] = [&[-8], &[-16, 8], &[-24, 24, -8]];

/// Decodes a packet. It gives `size` bytes for each channel.
pub(super) fn decode(packet: &[u8], channels: usize, size: usize) -> Result<Vec<Vec<u8>>> {
    let mut bits = BitReader::new(packet);
    if !bits.flag()? {
        // This one is not compressed.
        if bits.bits(7)? & 0x3f != 0 {
            return Err(DAMAGED);
        }
        let sound = packet[1..].get(..size * channels).ok_or(DAMAGED)?;
        let channel = |i| sound.iter().skip(i).step_by(channels).copied().collect();
        return Ok((0..channels).map(channel).collect());
    }

    let has_same_ends = bits.flag()?;
    let filter_ends = read_ends(&mut bits, channels, size, 4, 1024)?;
    let chance_ends = if has_same_ends {
        filter_ends.clone()
    } else {
        read_ends(&mut bits, channels, size, 8, 32)?
    };
    let has_same_map = bits.flag()?;
    let (filter_map, filter_count) = read_map(&mut bits, &filter_ends)?;
    let (chance_map, chance_count) = if !has_same_map {
        read_map(&mut bits, &chance_ends)?
    } else if filter_ends.iter().zip(&chance_ends).all(|(a, b)| a.len() == b.len()) {
        (filter_map.clone(), filter_count)
    } else {
        return Err(DAMAGED);
    };
    let has_even_start: Vec<bool> = (0..channels).map(|_| bits.flag()).collect::<Result<_>>()?;
    let filters: Vec<Vec<i32>> =
        (0..filter_count).map(|_| read_filter(&mut bits)).collect::<Result<_>>()?;
    let chances: Vec<Vec<i32>> =
        (0..chance_count).map(|_| read_chances(&mut bits)).collect::<Result<_>>()?;

    let sums: Vec<Sums> = filters.iter().map(|filter| Sums::new(filter)).collect();
    let mut states: Vec<Channel> = (0..channels)
        .map(|i| Channel {
            last: u128::from_ne_bytes([0xaa; 16]),
            even_bits: if has_even_start[i] { filters[filter_map[i][0]].len() } else { 0 },
            filters: Parts::new(&filter_ends[i], &filter_map[i]),
            chances: Parts::new(&chance_ends[i], &chance_map[i]),
            bytes: vec![0; size],
        })
        .collect();

    let mut coder = Coder::new(bits)?;
    // The first bit has no meaning.
    coder.bit((filters[0][0] as u8 & 0x7f).reverse_bits() as u32 / 2 + 1);
    for i in 0..8 * size {
        for state in &mut states {
            let guess = sums[state.filters.at(i)].guess(state.last);
            let chances = &chances[state.chances.at(i)];
            let chance = if i < state.even_bits {
                128
            } else {
                let certainty = usize::from(guess.unsigned_abs() >> 3);
                chances[certainty.min(chances.len() - 1)]
            };
            let bit = coder.bit(chance as u32) ^ (guess < 0);
            state.bytes[i / 8] |= u8::from(bit) << (7 - i % 8);
            state.last = state.last << 1 | u128::from(bit);
        }
    }
    // The packet ends together with the sound.
    if coder.bits.remaining() > 7 {
        return Err(DAMAGED);
    }
    Ok(states.into_iter().map(|state| state.bytes).collect())
}

struct Channel<'a> {
    /// The bits before. The last one is the lowest.
    last: u128,
    /// How many bits at the start do not use the chances.
    even_bits: usize,
    filters: Parts<'a>,
    chances: Parts<'a>,
    bytes: Vec<u8>,
}

/// Which table each part of a channel uses.
struct Parts<'a> {
    ends: &'a [usize],
    map: &'a [usize],
}

impl<'a> Parts<'a> {
    fn new(ends: &'a [usize], map: &'a [usize]) -> Self {
        Parts { ends, map }
    }

    /// The table for a bit. The bits have to come in their order.
    #[inline]
    fn at(&mut self, bit: usize) -> usize {
        if bit == self.ends[0] {
            (self.ends, self.map) = (&self.ends[1..], &self.map[1..]);
        }
        self.map[0]
    }
}

/// Reads where the parts of each channel end, in bits.
fn read_ends(
    bits: &mut BitReader,
    channels: usize,
    size: usize,
    most: usize,
    shortest: usize,
) -> Result<Vec<Vec<usize>>> {
    let is_same = bits.flag()?;
    // Parts can not be too close to the end. This is in bytes, like the unit.
    let last = size.checked_sub(shortest / 8).filter(|&last| last > 0).ok_or(DAMAGED)?;
    let mut unit = None;
    let mut all = Vec::new();
    for _ in 0..if is_same { 1 } else { channels } {
        let mut ends = Vec::new();
        let mut start = 0;
        while !bits.flag()? {
            let unit = match unit {
                Some(unit) => unit,
                None => *unit.insert(bits.size(bit_length(last))?),
            };
            if unit == 0 || unit > last || ends.len() + 1 >= most {
                return Err(DAMAGED);
            }
            let length = unit * bits.size(bit_length((last - start) / unit))?;
            if 8 * length < shortest || start + length > last {
                return Err(DAMAGED);
            }
            start += length;
            ends.push(8 * start);
        }
        ends.push(8 * size);
        all.push(ends);
    }
    all.resize(channels, all[0].clone());
    Ok(all)
}

/// How many bits a number has.
fn bit_length(number: usize) -> u32 {
    usize::BITS - number.leading_zeros()
}

/// Reads which table each part uses, and how many tables there are.
fn read_map(bits: &mut BitReader, ends: &[Vec<usize>]) -> Result<(Vec<Vec<usize>>, usize)> {
    let is_same = bits.flag()?;
    let mut count = 0;
    let mut map: Vec<Vec<usize>> = Vec::new();
    for ends in ends {
        if is_same && !map.is_empty() {
            if ends.len() != map[0].len() {
                return Err(DAMAGED);
            }
            map.push(map[0].clone());
            continue;
        }
        let mut tables = Vec::new();
        for _ in ends {
            // The first number is always 0, and is not stored.
            let table = bits.size(bit_length(count))?;
            if table > count {
                return Err(DAMAGED);
            }
            count = count.max(table + 1);
            tables.push(table);
        }
        map.push(tables);
    }
    if count > 2 * ends.len() {
        return Err(DAMAGED);
    }
    Ok((map, count))
}

fn read_filter(bits: &mut BitReader) -> Result<Vec<i32>> {
    let length = bits.size(7)? + 1;
    read_table(bits, length, FILTER_GUESSES, -256..=255, |bits| bits.signed(9))
}

/// Reads how likely it is that a guess is wrong, from 1 to 128 of 256.
fn read_chances(bits: &mut BitReader) -> Result<Vec<i32>> {
    let length = bits.size(6)? + 1;
    if length == 1 {
        return Ok(vec![128]);
    }
    read_table(bits, length, CHANCE_GUESSES, 1..=128, |bits| Ok(bits.bits(7)? as i32 + 1))
}

fn read_table(
    bits: &mut BitReader,
    length: usize,
    guesses: [&[i32]; 3],
    range: std::ops::RangeInclusive<i32>,
    read: impl Fn(&mut BitReader) -> Result<i32>,
) -> Result<Vec<i32>> {
    if !bits.flag()? {
        return (0..length).map(|_| read(bits)).collect();
    }
    let guess = guesses.get(bits.size(2)?).ok_or(DAMAGED)?;
    if guess.len() >= length {
        return Err(DAMAGED);
    }
    let mut table = (0..guess.len()).map(|_| read(bits)).collect::<Result<Vec<i32>>>()?;
    let low_bits = bits.bits(3)?;
    while table.len() < length {
        let sum: i32 = guess.iter().zip(table.iter().rev()).map(|(a, b)| a * b).sum();
        // This rounds to the next number, and a half down.
        let value = read_rest(bits, low_bits)? - ((sum + 4) >> 3);
        if !range.contains(&value) {
            return Err(DAMAGED);
        }
        table.push(value);
    }
    Ok(table)
}

/// Reads a number with a sign. Its high part is a row of zeros.
fn read_rest(bits: &mut BitReader, low_bits: u32) -> Result<i32> {
    let mut high = 0;
    while !bits.flag()? {
        high += 1;
        // No table has numbers that need more.
        if high > 1 << 12 {
            return Err(DAMAGED);
        }
    }
    let value = high << low_bits | bits.bits(low_bits)? as i32;
    Ok(if value != 0 && bits.flag()? { -value } else { value })
}

/// A filter, with the sums for all values of each byte.
struct Sums(Box<[[i16; 256]; 16]>);

impl Sums {
    fn new(filter: &[i32]) -> Self {
        let mut sums = Box::new([[0; 256]; 16]);
        for (sums, factors) in sums.iter_mut().zip(filter.chunks(8)) {
            for (byte, sum) in sums.iter_mut().enumerate() {
                let sign = |i: usize| if byte >> i & 1 == 1 { 1 } else { -1 };
                *sum = factors.iter().enumerate().map(|(i, f)| sign(i) * f).sum::<i32>() as i16;
            }
        }
        Sums(sums)
    }

    /// Guesses the next bit: it is 0 if this is negative.
    #[inline]
    fn guess(&self, last: u128) -> i16 {
        let bytes = last.to_le_bytes();
        let parts = self.0.iter().zip(bytes).map(|(sums, byte)| sums[usize::from(byte)]);
        parts.fold(0, i16::wrapping_add)
    }
}

/// Reads bits that are not equally likely.
struct Coder<'a> {
    bits: BitReader<'a>,
    range: u32,
    value: u32,
}

impl<'a> Coder<'a> {
    fn new(mut bits: BitReader<'a>) -> Result<Self> {
        if bits.flag()? {
            return Err(DAMAGED);
        }
        let mut coder = Coder { bits, range: 0xfff, value: 0 };
        coder.fill(12);
        Ok(coder)
    }

    /// Takes the next bits. After the end, they are 0.
    #[inline]
    fn fill(&mut self, count: usize) {
        self.value = self.value << count | (self.bits.ahead() >> (64 - count)) as u32;
        let _ = self.bits.skip(count.min(self.bits.remaining()));
    }

    /// Reads a bit. The chance is for `false`, out of 256.
    #[inline]
    fn bit(&mut self, chance: u32) -> bool {
        let part = ((self.range >> 8) | (self.range >> 7 & 1)) * chance;
        let rest = self.range - part;
        let bit = self.value < rest;
        if bit {
            self.range = rest;
        } else {
            self.value -= rest;
            self.range = part;
        }
        if self.range < 1 << 11 {
            let count = self.range.leading_zeros() - 20;
            self.range <<= count;
            self.fill(count as usize);
        }
        bit
    }
}
