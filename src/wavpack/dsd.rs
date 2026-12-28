//! Sound with one bit for each sample, as it is on SACD.

use super::DAMAGED;
use crate::error::Result;

/// Unpacks the bytes of the channels. The first byte says how many times faster they are than the
/// sample rate of the block.
pub(super) fn unpack(data: &[u8], channels: usize, samples: usize) -> Result<(u32, Vec<Vec<u8>>)> {
    let (&[speed, method], data) = data.split_first_chunk().ok_or(DAMAGED)?;
    if speed > 15 {
        return Err(DAMAGED);
    }
    let bytes = match method {
        0 if data.len() == channels * samples => data.to_vec(),
        1 => unpack_fast(data, channels, channels * samples)?,
        3 => unpack_high(data, channels, samples)?,
        _ => return Err(DAMAGED),
    };
    let channel = |i: usize| bytes.iter().skip(i).step_by(channels).copied().collect();
    Ok((1 << speed, (0..channels).map(channel).collect()))
}

/// Reads parts of a range. How large a part is depends on how likely it is.
struct RangeReader<'a> {
    data: &'a [u8],
    low: u32,
    high: u32,
    value: u32,
}

impl<'a> RangeReader<'a> {
    fn new(data: &'a [u8]) -> Result<Self> {
        let mut reader = RangeReader { data, low: 0, high: 0, value: 0 };
        reader.restart()?;
        Ok(reader)
    }

    fn restart(&mut self) -> Result<()> {
        let value;
        (value, self.data) = self.data.split_first_chunk().ok_or(DAMAGED)?;
        (self.low, self.high, self.value) = (0, u32::MAX, u32::from_be_bytes(*value));
        Ok(())
    }

    /// Leaves out the bytes that are done.
    #[inline]
    fn go_on(&mut self) -> Result<()> {
        while (self.low ^ self.high) >> 24 == 0 {
            let (&next, data) = self.data.split_first().ok_or(DAMAGED)?;
            self.data = data;
            self.value = self.value << 8 | u32::from(next);
            self.high = self.high << 8 | 0xff;
            self.low <<= 8;
        }
        Ok(())
    }
}

/// The method that looks up how likely each byte is after the one before.
fn unpack_fast(data: &[u8], channels: usize, count: usize) -> Result<Vec<u8>> {
    let (&[bits, most], mut data) = data.split_first_chunk().ok_or(DAMAGED)?;
    if bits > 5 {
        return Err(DAMAGED);
    }
    let size = 256 << bits;
    let mut chances = Vec::with_capacity(size);
    if most == 255 {
        let stored;
        (stored, data) = data.split_at_checked(size).ok_or(DAMAGED)?;
        chances.extend(stored);
    } else {
        while chances.len() < size {
            let (&code, rest) = data.split_first().ok_or(DAMAGED)?;
            data = rest;
            match code {
                0 => return Err(DAMAGED),
                code if code > most => {
                    let zeros = usize::from(code - most).min(size - chances.len());
                    chances.resize(chances.len() + zeros, 0);
                }
                code => chances.push(code),
            }
        }
        data = data.strip_prefix(&[0]).ok_or(DAMAGED)?;
    }
    // Where the part of each byte starts, and which byte each place of the range belongs to
    let mut tables = Vec::with_capacity(size / 256);
    for chances in chances.chunks_exact(256) {
        let mut starts = [0u32; 256];
        let mut bytes = Vec::new();
        for ((byte, &chance), start) in (0..=255).zip(chances).zip(&mut starts) {
            *start = bytes.len() as u32;
            bytes.resize(bytes.len() + usize::from(chance), byte);
        }
        tables.push((chances, starts, bytes));
    }

    let mut range = RangeReader::new(data)?;
    let mask = tables.len() - 1;
    let mut last = [0; 2];
    let mut output = Vec::with_capacity(count);
    for i in 0..count {
        // The last byte of the same channel
        let last = &mut last[i % channels];
        let (chances, starts, bytes) = &tables[usize::from(*last) & mask];
        let total = bytes.len() as u32;
        let mut part = (range.high - range.low).checked_div(total).ok_or(DAMAGED)?;
        if part == 0 {
            range.restart()?;
            part = range.high / total;
        }
        let place = range.value.wrapping_sub(range.low) / part;
        let byte = *bytes.get(place as usize).ok_or(DAMAGED)?;
        range.low += starts[usize::from(byte)] * part;
        range.high = range.low + (u32::from(chances[usize::from(byte)]) * part - 1);
        output.push(byte);
        *last = byte;
        range.go_on()?;
    }
    Ok(output)
}

/// The numbers of the filters have this many bits after the point.
const POINT: u32 = 20;

/// The filters that guess the next bit of a channel.
#[derive(Default)]
struct BitFilter {
    /// Five means of the bits before, some of them of each other
    means: [i32; 5],
    /// How the last mean changes
    change: i32,
    /// How far ahead the change counts
    factor: i32,
}

impl BitFilter {
    fn guess(&self) -> i32 {
        self.means[0]
            .wrapping_sub(self.means[4])
            .wrapping_add(self.change.wrapping_mul(self.factor) >> 2)
    }

    #[inline]
    fn update(&mut self, guess: i32, bit: bool) {
        // Whether a lower or a higher factor gives another guess for the bit
        let later = guess.wrapping_add(self.change.wrapping_mul(8));
        let earlier = later.wrapping_sub(self.change.wrapping_mul(16));
        if (later ^ earlier) < 0 {
            self.factor += if (later < 0) == bit { 1 } else { -1 };
        }
        let one = if bit { 1 << POINT } else { 0 };
        let [a, b, c, d, e] = &mut self.means;
        *a += (one - *a) >> 6;
        *b += (one - *b) >> 4;
        *c += (*b - *c) >> 4;
        *d += (*c - *d) >> 4;
        let step = (*d - *e) >> 4;
        *e += step;
        self.change += (step - self.change) >> 3;
    }
}

/// The method that guesses each bit.
fn unpack_high(data: &[u8], channels: usize, samples: usize) -> Result<Vec<u8>> {
    let (&[start, slope], mut data) = data.split_first_chunk().ok_or(DAMAGED)?;
    if slope != 20 {
        return Err(DAMAGED);
    }
    let mut chances = first_chances(start.into(), slope.into());
    let mut filters = Vec::with_capacity(channels);
    for _ in 0..channels {
        let head;
        (head, data) = data.split_first_chunk::<7>().ok_or(DAMAGED)?;
        filters.push(BitFilter {
            means: std::array::from_fn(|i| i32::from(head[i]) << (POINT - 8)),
            change: 0,
            factor: i16::from_le_bytes([head[5], head[6]]).into(),
        });
    }
    let mut range = RangeReader::new(data)?;
    let mut output = vec![0; channels * samples];
    for bytes in output.chunks_exact_mut(channels) {
        for _ in 0..8 {
            for (filter, byte) in filters.iter_mut().zip(bytes.iter_mut()) {
                let guess = filter.guess();
                let chance = &mut chances[(guess >> (POINT - 12) & 0xff) as usize];
                let split = range.low + ((range.high - range.low) >> 8) * (*chance >> 16) as u32;
                let bit = range.value <= split;
                if bit {
                    range.high = split;
                    *chance += (LIKELY - *chance) >> 8;
                } else {
                    range.low = split.wrapping_add(1);
                    *chance += (UNLIKELY - *chance) >> 8;
                }
                range.go_on()?;
                *byte = *byte << 1 | u8::from(bit);
                filter.update(guess, bit);
            }
        }
        for filter in &mut filters {
            filter.factor -= (filter.factor + 512) >> 10;
        }
    }
    Ok(output)
}

/// The highest and the lowest chance for a 1, with 16 bits after the point. 256 stands for certain.
const LIKELY: i32 = 0x100_00fe;
const UNLIKELY: i32 = 0x1_0000;

/// How likely a 1 is for each guess, before anything is known.
fn first_chances(start: i32, slope: i32) -> [i32; 256] {
    let mut chances = [0; 256];
    let mut value = 0x80_8000;
    let mut rate = start << 8;
    let lower = |value: &mut i32, count: i32| {
        for _ in 0..count {
            *value += (UNLIKELY - *value) >> 8;
        }
    };
    lower(&mut value, (rate + 128) >> 8);
    for i in 0..128 {
        chances[i] = value;
        chances[255 - i] = 0x100_ffff - value;
        if value > 0x1_0000 {
            rate += (rate * slope + 128) >> 8;
            lower(&mut value, (rate + 64) >> 7);
        }
    }
    chances
}
