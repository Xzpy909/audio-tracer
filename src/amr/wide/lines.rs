//! The filter for the sound of the mouth, which is stored as 16 line frequencies.

use super::tables::*;
use super::{ORDER, ORDER_HIGH};
use crate::amr::fixed::*;
use crate::bits::BitReader;
use crate::error::Result;

pub type Lines = [i16; ORDER];
pub type Filter = [i16; ORDER + 1];

/// What later packets need.
#[derive(Clone, Debug)]
pub struct Memory {
    /// The differences from the usual lines.
    differences: Lines,
    /// The lines of the last three packets that had them.
    history: [Lines; 3],
}

impl Memory {
    pub fn new() -> Self {
        Memory { differences: [0; ORDER], history: [FIRST_LINES; 3] }
    }

    /// Forgets the differences when noise starts.
    pub fn forget(&mut self) {
        self.differences = [0; ORDER];
    }

    /// Reads the lines. 6.6 kbit/s have fewer bits for them.
    pub fn read(&mut self, lowest: bool, bits: &mut BitReader) -> Result<Lines> {
        let mut at = |count: u32| Ok(bits.bits(count)? as usize);
        let mut lines = [0; ORDER];
        lines[..9].copy_from_slice(&LINES_1[at(8)?]);
        lines[9..].copy_from_slice(&LINES_2[at(8)?]);
        let mut from = 0;
        let mut add = |more: &[i16]| {
            for (line, &more) in lines[from..].iter_mut().zip(more) {
                *line = line.saturating_add(more);
            }
            from += more.len();
        };
        if lowest {
            add(&MORE_1_LOW[at(7)?]);
            add(&MORE_2_LOW[at(7)?]);
            add(&MORE_3_LOW[at(6)?]);
        } else {
            add(&MORE_1[at(6)?]);
            add(&MORE_2[at(7)?]);
            add(&MORE_3[at(7)?]);
            add(&MORE_4[at(5)?]);
            add(&MORE_5[at(5)?]);
        }
        let old = std::mem::replace(&mut self.differences, lines);
        for i in 0..ORDER {
            lines[i] = lines[i].saturating_add(MEAN_LINES[i]).saturating_add(mul(old[i], 10923));
        }
        self.history.rotate_right(1);
        self.history[0] = lines;
        keep_apart(&mut lines);
        Ok(lines)
    }

    /// Makes up the lines of a damaged packet. They go slowly to the usual ones.
    pub fn guess(&mut self, last: &Lines) -> Lines {
        let mut lines = [0; ORDER];
        for i in 0..ORDER {
            let sum = self
                .history
                .iter()
                .fold(wide(MEAN_LINES[i], 8192), |sum, lines| mac(sum, lines[i], 8192));
            let usual = round(sum);
            lines[i] = mul(29491, last[i]).saturating_add(mul(3277, usual));
            let expected = usual.saturating_add(mul(self.differences[i], 10923));
            self.differences[i] = lines[i].saturating_sub(expected) >> 1;
        }
        keep_apart(&mut lines);
        lines
    }
}

/// Reads the lines of noise.
pub fn read_noise(bits: &mut BitReader) -> Result<Lines> {
    let mut at = |count: u32| Ok(bits.bits(count)? as usize);
    let mut lines = [0; ORDER];
    lines[..2].copy_from_slice(&NOISE_LINES_1[at(6)?]);
    lines[2..5].copy_from_slice(&NOISE_LINES_2[at(6)?]);
    lines[5..8].copy_from_slice(&NOISE_LINES_3[at(6)?]);
    lines[8..12].copy_from_slice(&NOISE_LINES_4[at(5)?]);
    lines[12..].copy_from_slice(&NOISE_LINES_5[at(5)?]);
    for (line, mean) in lines.iter_mut().zip(MEAN_NOISE_LINES) {
        *line = line.saturating_add(mean);
    }
    keep_apart(&mut lines);
    Ok(lines)
}

/// The smallest distance between two lines.
pub const GAP: i16 = 128;

/// Makes sure that the lines have their order. The last one is something else.
fn keep_apart(lines: &mut Lines) {
    let mut lowest = GAP;
    for line in &mut lines[..ORDER - 1] {
        *line = (*line).max(lowest);
        lowest = line.saturating_add(GAP);
    }
}

/// How much the lines are like the last ones: 32767 if nothing changed.
pub fn steadiness(lines: &Lines, last: &Lines) -> i16 {
    let change = lines[..ORDER - 1].iter().zip(last).fold(0, |sum, (&line, &last)| {
        let change = line.saturating_sub(last);
        mac(sum, change, change)
    });
    let change = mul((shift(change, 8) >> 16) as i16, 26214);
    20480i16.saturating_sub(change).saturating_mul(2).max(0)
}

/// The cosines of the lines.
pub fn cosines<const N: usize>(lines: &[i16; N]) -> [i16; N] {
    let mut lines = *lines;
    lines[N - 1] = lines[N - 1].saturating_mul(2);
    lines.map(|line| {
        let line = line.clamp(0, 16384);
        let i = (line >> 7).min(127);
        let (from, to) = (COSINES[i as usize], COSINES[i as usize + 1]);
        from.saturating_add((wide(to - from, line - (i << 7)) >> 8) as i16)
    })
}

/// Makes the filter from the cosines of the lines. Its first number is 4096, or less if `fit` is set
/// and the others would be too large.
pub fn filter<const N: usize, const M: usize>(cosines: &[i16; N], fit: bool) -> [i16; M] {
    let half = N / 2;
    let last = cosines[N - 1];
    let mut sums = product(cosines, 0, half);
    let mut differences = product(cosines, 1, half - 1);
    for i in (2..half).rev() {
        differences[i] = differences[i].saturating_sub(differences[i - 2]);
    }
    for i in 0..half {
        sums[i] = sums[i].saturating_add(mul_long(sums[i], last));
        differences[i] = differences[i].saturating_sub(mul_long(differences[i], last));
    }

    let mut right = 12;
    if fit {
        let largest = (1..half).fold(1, |largest, i| {
            let (a, b) =
                (sums[i].saturating_add(differences[i]), sums[i].saturating_sub(differences[i]));
            largest | a.saturating_abs() | b.saturating_abs()
        });
        right += (4 - room(largest)).max(0);
    }
    let mut filter = [0; M];
    filter[0] = 4096 >> (right - 12);
    for i in 1..half {
        filter[i] = shift_round(sums[i].saturating_add(differences[i]), right) as i16;
        filter[N - i] = shift_round(sums[i].saturating_sub(differences[i]), right) as i16;
    }
    let middle = sums[half].saturating_add(mul_long(sums[half], last));
    filter[half] = shift_round(middle, right) as i16;
    filter[N] = shift_round(last.into(), right - 9) as i16;
    filter
}

/// Multiplies the polynomials of every second line.
fn product(cosines: &[i16], first: usize, count: usize) -> [i32; ORDER_HIGH / 2 + 1] {
    // More lines need more room for the sums.
    let many = cosines.len() > ORDER;
    let one = if many { 64 } else { 256 };
    let mut factors = [0; ORDER_HIGH / 2 + 1];
    factors[0] = i32::from(one) << 15;
    factors[1] = wide(cosines[first], -one);
    for i in 2..=count {
        let cosine = cosines[first + 2 * (i - 1)];
        factors[i] = factors[i - 2];
        for j in (2..=i).rev() {
            let (high, low) =
                (i64::from(factors[j - 1] >> 16), i64::from(factors[j - 1] >> 1 & 0x7fff));
            let part = high * i64::from(cosine) + ((low * i64::from(cosine)) >> 15);
            let part = (4 * part).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
            factors[j] = factors[j].saturating_sub(part).saturating_add(factors[j - 2]);
        }
        factors[1] = msu(factors[1], cosine, one);
    }
    if many {
        factors[..=count].iter_mut().for_each(|factor| *factor = shift(*factor, 2));
    }
    factors
}

/// How much of the new lines each part has.
pub const SHARES: [i16; 4] = [14746, 26214, 31457, 32767];

/// The filters for the four parts of a packet.
pub fn filters(old: &Lines, new: &Lines) -> [Filter; 4] {
    let between = |share: i16| -> Lines {
        let rest = 32767 - share + 1;
        std::array::from_fn(|i| round(mac(wide(old[i], rest), new[i], share)))
    };
    let [a, b, c, _] = SHARES;
    [between(a), between(b), between(c), *new].map(|cosines| filter(&cosines, false))
}

/// The lines of a part, for the highest notes of 6.6 kbit/s.
pub fn at_part(old: &Lines, new: &Lines, part: usize) -> Lines {
    let share = SHARES[part];
    std::array::from_fn(|i| round(mac(wide(old[i], 32767 - share), new[i], share)))
}

/// Makes a filter for the highest notes, by going on with the lines where they end.
pub fn extend(old: &Lines) -> [i16; ORDER_HIGH + 1] {
    let mut lines = [0i16; ORDER_HIGH];
    lines[..ORDER].copy_from_slice(old);
    lines[ORDER_HIGH - 1] = lines[ORDER - 1];

    // Finds after how many lines their distances look alike.
    let mut steps: [i16; ORDER - 2] =
        std::array::from_fn(|i| lines[i + 1].saturating_sub(lines[i]));
    let mean = round(steps[2..].iter().fold(0, |sum, &step| mac(sum, step, 2731)));
    let room = room16(steps.iter().copied().max().unwrap_or(0).max(0));
    steps.iter_mut().for_each(|step| *step = shift16(*step, room));
    let mean = shift16(mean, room);
    let likeness = [2, 3, 4].map(|distance| {
        (7..ORDER - 2).fold(0i32, |sum, i| {
            let product =
                wide(steps[i].saturating_sub(mean), steps[i - distance].saturating_sub(mean));
            let (high, low) = ((product >> 16) as i16, (product >> 1 & 0x7fff) as i16);
            let square = mac(wide(high, high), mul(high, low), 1);
            sum.saturating_add(mac(square, mul(low, high), 1))
        })
    });
    let mut best = if likeness[0] > likeness[1] { 0 } else { 1 };
    if likeness[2] > likeness[best] {
        best = 2;
    }
    for i in ORDER - 1..ORDER_HIGH - 1 {
        let step = lines[i - 2 - best].saturating_sub(lines[i - 3 - best]);
        lines[i] = lines[i - 1].saturating_add(step);
    }

    // Makes them fit below the highest frequency.
    let end = lines[2].saturating_sub(lines[4].saturating_add(lines[3]));
    let end = mul(end, 5461).wrapping_add(20390).min(19456).saturating_sub(lines[ORDER - 2]);
    let now = lines[ORDER_HIGH - 2].saturating_sub(lines[ORDER - 2]);
    let (end_room, now_room) = (room16(end) - 1, room16(now));
    let moved = |value: i16, left: i32| (i32::from(value)).wrapping_shl(left as u32) as i16;
    let factor = div(moved(end, end_room), moved(now, now_room));
    let mut steps: [i16; ORDER_HIGH - ORDER] = std::array::from_fn(|i| {
        let step = lines[ORDER - 1 + i].saturating_sub(lines[ORDER - 2 + i]);
        shift16(mul(step, factor), now_room - end_room)
    });
    for i in 1..steps.len() {
        let (b, a) = (steps[i - 1], steps[i]);
        if a.wrapping_add(b).wrapping_sub(1280) < 0 {
            if a > b {
                steps[i - 1] = 1280i16.wrapping_sub(a);
            } else {
                steps[i] = 1280i16.wrapping_sub(b);
            }
        }
    }
    for (i, step) in steps.into_iter().enumerate() {
        lines[ORDER - 1 + i] = lines[ORDER - 2 + i].saturating_add(step);
    }
    // The other lines are for 12.8 kHz, and these for 16 kHz.
    lines[..ORDER_HIGH - 1].iter_mut().for_each(|line| *line = mul(*line, 26214));
    filter(&cosines(&lines), false)
}

/// Makes a filter weaker.
pub fn weaken<const N: usize>(filter: &[i16; N], factor: i16) -> [i16; N] {
    let mut power = factor;
    let mut weaker = *filter;
    for value in &mut weaker[1..] {
        *value = round(wide(*value, power));
        power = round(wide(power, factor));
    }
    weaker
}
