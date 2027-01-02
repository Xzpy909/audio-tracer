//! Reading one or two channels of a frame.

use super::lines::{unit, Extension, UNITS};
use super::tables::{Codes, COUNTS, CURVES, LINES, SIGNED_STEPS, STEPS};
use super::MOST;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// What is in a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    One,
    Two,
    /// The channel for low frequencies.
    Low,
}

impl Kind {
    pub fn channels(self) -> usize {
        if self == Kind::Two {
            2
        } else {
            1
        }
    }
}

/// The loudness of each unit, which is a group of 2 to 16 lines. There is one more, as the last one is
/// compared with the next.
type Loudness = [i32; UNITS + 1];

/// How many units there are, which can stay from one frame to the next.
#[derive(Clone, Copy, Debug, Default)]
struct Sizes {
    /// The units with lines. None are possible before the first packet.
    units: usize,
    /// Above this one, both channels have the same lines.
    shared: usize,
    /// The units including those that are made from the lower ones, if there are any.
    extended: Option<usize>,
}

/// One or two channels, with what is kept from the frame before.
#[derive(Clone, Debug)]
pub struct Block {
    kind: Kind,
    /// The place of the sample rate in the list.
    rate: usize,
    sizes: Sizes,
    /// The loudness of the last frame, and how many units it had.
    last: [Loudness; 2],
    last_count: usize,
    extensions: [Extension; 2],
    /// The end of the last frame, which fades out.
    pub overlap: Vec<[f32; MOST]>,
}

const DAMAGED: DecodeError = DecodeError::Invalid("an ATRAC9 packet is damaged");

/// Where the lines start to be more or less exact than their loudness.
struct Slope {
    values: [i32; 48],
    mode: usize,
    /// The units up to here are a bit more exact.
    boundary: usize,
}

impl Block {
    pub fn new(kind: Kind, rate: usize) -> Self {
        Block {
            kind,
            rate,
            sizes: Sizes::default(),
            last: [[0; UNITS + 1]; 2],
            last_count: 0,
            extensions: Default::default(),
            overlap: vec![[0.0; MOST]; kind.channels()],
        }
    }

    pub fn reset(&mut self) {
        *self = Block::new(self.kind, self.rate);
    }

    /// Whether the sample rate has its own rules.
    fn is_high(&self) -> bool {
        self.rate > 7
    }

    /// Gives the lines of each channel.
    pub fn decode(&mut self, is_first: bool, bits: &mut BitReader) -> Result<Vec<[f32; MOST]>> {
        let is_alone = !bits.flag()?;
        let has_old_sizes = bits.flag()?;
        if is_alone && !is_first {
            return Err(DAMAGED);
        }
        if self.kind == Kind::Low {
            return read_low(has_old_sizes, bits);
        }
        if is_alone && has_old_sizes {
            return Err(DAMAGED);
        }
        if !has_old_sizes {
            self.sizes = self.read_sizes(bits)?;
        }
        let Sizes { units, shared, extended } = self.sizes;
        if units == 0 {
            return Err(DAMAGED);
        }
        let slope = Slope::read(units, bits)?;
        let channels = self.kind.channels();

        // The second channel can have only some lines of its own, and the signs of the others
        let mut full = 0;
        let mut negative = [false; UNITS];
        if channels == 2 {
            full = bits.size(1)?;
            if bits.flag()? {
                for sign in &mut negative[shared..units] {
                    *sign = bits.flag()?;
                }
            }
        }
        let has_extension =
            Extension::read(&mut self.extensions[..channels], units, extended.is_some(), bits)?;

        let count = extended.unwrap_or(units);
        let mut lines = vec![[0.0; MOST]; channels];
        let mut loudness = [[0; UNITS + 1]; 2];
        for i in 0..channels {
            let other = (i == 1).then_some(loudness[0]);
            let last = (!is_alone).then_some((&self.last[i], self.last_count));
            loudness[i] = read_loudness(count, last, other, bits)?;
            self.last[i] = loudness[i];
            let own = if i == full { units } else { shared };
            let exact = slope.exactness(&loudness[i], units)?;
            self.read_lines(&loudness[i], &exact[..own], &mut lines[i], bits)?;
        }
        self.last_count = count;

        if let [first, second] = &mut lines[..] {
            let (from, to) = if full == 0 { (first, second) } else { (second, first) };
            for i in shared..units {
                let sign = if negative[i] { -1.0 } else { 1.0 };
                for (to, from) in to[unit(i)].iter_mut().zip(&from[unit(i)]) {
                    *to = sign * from;
                }
            }
        }
        for (i, lines) in lines.iter_mut().enumerate() {
            for k in 0..units {
                let factor = super::lines::loudness(loudness[i][k]);
                lines[unit(k)].iter_mut().for_each(|line| *line *= factor);
            }
            if has_extension && extended.is_some() {
                self.extensions[i].apply(lines, &loudness[i], units);
            }
        }
        Ok(lines)
    }

    fn read_sizes(&self, bits: &mut BitReader) -> Result<Sizes> {
        /// How many units a number of bands has.
        const COUNTS: [usize; 19] =
            [0, 4, 8, 10, 12, 13, 14, 15, 16, 18, 20, 21, 22, 23, 24, 25, 26, 28, 30];
        const MOST: [usize; 16] = [8, 8, 12, 12, 12, 18, 18, 18, 8, 8, 12, 12, 12, 16, 16, 16];
        let (least, most_extended) = if self.is_high() { (1, 16) } else { (3, 18) };
        let bands = bits.size(4)? + least;
        let shared = if self.kind == Kind::Two { bits.size(4)? + least } else { bands };
        if bands > MOST[self.rate] || shared > bands {
            return Err(DAMAGED);
        }
        let mut extended = None;
        if bits.flag()? {
            let count = bits.size(4)? + least;
            if !(bands..=most_extended).contains(&count) {
                return Err(DAMAGED);
            }
            extended = Some(COUNTS[count]);
        }
        Ok(Sizes { units: COUNTS[bands], shared: COUNTS[shared], extended })
    }

    /// Reads the lines of the units for which there is a number of bits.
    fn read_lines(
        &self,
        loudness: &Loudness,
        exact: &[i32],
        lines: &mut [f32; MOST],
        bits: &mut BitReader,
    ) -> Result<()> {
        let sets = if self.is_high() { [false; UNITS] } else { find_peaks(loudness, exact.len()) };
        let most = if self.is_high() { 1 } else { 7 };
        for (i, &exact) in exact.iter().enumerate() {
            let size = exact.min(15) as u32 + 1;
            let step = 2.0 / ((1 << size) - 1) as f32;
            let lines = &mut lines[unit(i)];
            if size > most {
                for line in lines {
                    *line = bits.signed(size)? as f32 * step;
                }
                continue;
            }
            let width = lines.len().ilog2() as usize - 1;
            let table = 24 * usize::from(sets[i]) + 4 * (size as usize - 2) + width;
            for group in lines.chunks_exact_mut(1 << COUNTS[table]) {
                let mut code = read_code(LINES[table], bits)?;
                for line in group {
                    *line = with_sign(code, size) as f32 * step;
                    code >>= size;
                }
            }
        }
        for (i, &exact) in exact.iter().enumerate().filter(|(_, &exact)| exact > 15) {
            let size = exact as u32 - 15;
            let step = 2.0 / 65535.0 / ((2 << size) - 1) as f32;
            for line in &mut lines[unit(i)] {
                *line += bits.signed(size + 1)? as f32 * step;
            }
        }
        Ok(())
    }
}

/// Reads the channel for low frequencies, which has only four lines.
fn read_low(is_exact: bool, bits: &mut BitReader) -> Result<Vec<[f32; MOST]>> {
    let mut lines = [0.0; MOST];
    let loudness = [bits.bits(5)?, bits.bits(5)?];
    let size = if is_exact { 9 } else { 5 };
    for (i, line) in lines[..4].iter_mut().enumerate() {
        let factor = super::lines::loudness(loudness[i / 2] as i32);
        *line = bits.signed(size)? as f32 * 2.0 / ((1 << size) - 1) as f32 * factor;
    }
    Ok(vec![lines])
}

/// Takes the lowest bits as a number with a sign.
fn with_sign(value: i32, size: u32) -> i32 {
    value << (32 - size) >> (32 - size)
}

fn read_code(codes: &Codes, bits: &mut BitReader) -> Result<i32> {
    let ahead = bits.ahead();
    // The codes are in order, so the start of each is where the one before ends
    let mut start = 0u64;
    for &code in codes {
        let length = u32::from(code >> 8);
        start += 1 << (64 - length - 1);
        if ahead >> 1 < start {
            bits.skip(length as usize)?;
            return Ok(i32::from(code & 0xff));
        }
    }
    Err(DAMAGED)
}

impl Slope {
    fn read(units: usize, bits: &mut BitReader) -> Result<Self> {
        let mode = bits.size(2)?;
        let (start, end, first, last);
        if mode > 0 {
            (start, first) = (bits.size(5)?, bits.bits(5)? as i32);
            (end, last) = (31, 31);
        } else {
            (start, end) = (bits.size(6)?, bits.size(6)? + 1);
            (first, last) = (bits.bits(5)? as i32, bits.bits(5)? as i32);
        }
        let boundary = bits.size(4)?;
        if boundary > units || start > end || end >= 48 {
            return Err(DAMAGED);
        }
        let mut values = [last; 48];
        values[..end].fill(first);
        let change = last - first;
        if change != 0 {
            const CURVE: [i32; 48] = [
                1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16,
                18, 19, 20, 21, 22, 23, 24, 25, 26, 26, 27, 27, 28, 28, 28, 29, 29, 29, 29, 30, 30,
                30, 30,
            ];
            for (i, value) in values[start..end].iter_mut().enumerate() {
                let point = CURVE[i * 48 / (end - start)];
                *value += change.signum() * (1 + point * (change.abs() - 1) / 31);
            }
        }
        Ok(Slope { values, mode, boundary })
    }

    /// How exact the lines of each unit are. This gives the number of their bits.
    fn exactness(&self, loudness: &Loudness, units: usize) -> Result<[i32; UNITS]> {
        let mut exact = [0; UNITS];
        // Units that are louder than the ones next to them are more exact
        if self.mode > 0 {
            for i in 1..units {
                let change = loudness[i] - loudness[i - 1];
                let unit = if change > 0 { i } else { i - 1 };
                exact[unit] += (change.abs() - 1).clamp(0, 5);
            }
        }
        for (i, exact) in exact[..units].iter_mut().enumerate() {
            *exact += loudness[i] - self.values[i];
            if *exact > 0 {
                *exact = match self.mode {
                    0 => *exact,
                    1 => *exact / 2,
                    2 => 3 * *exact / 8,
                    _ => *exact / 4,
                };
            }
            *exact = (*exact).max(1) + i32::from(i < self.boundary);
            if *exact > 30 {
                return Err(DAMAGED);
            }
        }
        Ok(exact)
    }
}

/// Reads how loud the units are.
fn read_loudness(
    count: usize,
    last: Option<(&Loudness, usize)>,
    other: Option<Loudness>,
    bits: &mut BitReader,
) -> Result<Loudness> {
    let mut loudness = [0; UNITS + 1];
    let values = &mut loudness[..count];
    let mode = bits.size(2)?;
    // The second and the third way need something to compare with
    let other = other.as_ref().map(|other| (other, count));
    let (old, goes_up) = match (mode, other.is_some()) {
        (0, _) => (None, true),
        (1, false) => (None, false),
        (2, false) => (Some(last.ok_or(DAMAGED)?), false),
        (3, false) => (Some(last.ok_or(DAMAGED)?), true),
        (1, true) => (other, false),
        (2, true) => (other, true),
        _ => (Some(last.ok_or(DAMAGED)?), false),
    };
    match (old, goes_up) {
        (None, false) => {
            let size = bits.bits(2)? + 2;
            let base = if size < 5 { bits.bits(5)? } else { 0 };
            for value in values {
                *value = (bits.bits(size)? + base) as i32;
            }
        }
        (None, true) => {
            let curve = &CURVES[bits.size(3)?];
            let base = bits.bits(5)? as i32;
            let size = bits.bits(2)? + 3;
            read_steps(values, size, bits)?;
            for (value, &curve) in values.iter_mut().zip(curve) {
                *value += base - i32::from(curve);
            }
        }
        (Some((old, old_count)), goes_up) => {
            let (values, rest) = values.split_at_mut(count.min(old_count));
            if goes_up {
                let base = bits.bits(5)? as i32 - 16;
                let size = bits.bits(2)? + 1;
                read_steps(values, size, bits)?;
                for (value, old) in values.iter_mut().zip(old) {
                    *value += base + old;
                }
            } else {
                let size = bits.bits(2)? + 2;
                for (value, old) in values.iter_mut().zip(old) {
                    let step = read_code(SIGNED_STEPS[size as usize - 2], bits)?;
                    *value = (old + with_sign(step, size)) & 31;
                }
            }
            for value in rest {
                *value = bits.bits(5)? as i32;
            }
        }
    }
    if loudness.iter().all(|value| (0..32).contains(value)) {
        Ok(loudness)
    } else {
        Err(DAMAGED)
    }
}

/// Reads numbers with this many bits. Only the first one is stored, and the others as steps.
fn read_steps(values: &mut [i32], size: u32, bits: &mut BitReader) -> Result<()> {
    let mut value = bits.bits(size)? as i32;
    for (i, to) in values.iter_mut().enumerate() {
        if i > 0 {
            value = (value + read_code(STEPS[size as usize - 1], bits)?) & ((1 << size) - 1);
        }
        *to = value;
    }
    Ok(())
}

/// Finds the units that are much louder than those next to them. They have other codes.
fn find_peaks(loudness: &Loudness, count: usize) -> [bool; UNITS] {
    let mut peaks = [false; UNITS];
    let mut loudness = *loudness;
    if count > 0 {
        loudness[count] = loudness[count - 1];
    }
    let average = if count > 12 { (loudness[..12].iter().sum::<i32>() + 6) / 12 } else { 0 };
    for i in 8..count {
        let (now, before, after) = (loudness[i], loudness[i - 1], loudness[i + 1]);
        let least = before.min(after);
        let enough = average - i32::from(unit(i).len() == 16);
        peaks[i] = now - least >= 3
            || 2 * now - before - after >= 3
            || i >= 12 && now - least >= 2 && now >= enough;
    }
    peaks
}
