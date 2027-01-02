//! The filter for the sound of the mouth, which is stored as ten line frequencies.

use super::tables::*;
use super::{FILTER, ORDER, R475, R515, R795};
use crate::amr::fixed::*;

pub type Lines = [i16; ORDER];

/// The smallest distance between two lines.
const GAP: i16 = 205;

/// What later packets need.
#[derive(Clone, Debug)]
pub struct Memory {
    /// The differences from the usual lines.
    pub differences: Lines,
    pub last: Lines,
}

impl Memory {
    pub fn new() -> Self {
        Memory { differences: [0; ORDER], last: MEAN_LINES_1220 }
    }

    /// Reads the lines for all bitrates but 12.2 kbit/s, or for background noise.
    /// A packet that is missing has no codes.
    pub fn read(&mut self, rate: usize, noise: bool, codes: Option<&[i16]>) -> Lines {
        // What is known before the lines are read.
        let base: Lines = std::array::from_fn(|i| {
            let old = self.differences[i];
            MEAN_LINES[i].saturating_add(if noise { old } else { mul(old, PREDICTION[i]) })
        });
        let mut lines = [0; ORDER];
        if let Some(codes) = codes {
            let low = !noise && matches!(rate, R475 | R515);
            let at = |i: usize| codes[i] as usize;
            let first = if !noise && rate == R795 { LINES_1_795[at(0)] } else { LINES_1[at(0)] };
            self.differences[..3].copy_from_slice(&first);
            self.differences[3..6].copy_from_slice(&LINES_2[if low { 2 * at(1) } else { at(1) }]);
            let last = if low { LINES_3_LOW[at(2)] } else { LINES_3[at(2)] };
            self.differences[6..].copy_from_slice(&last);
            for i in 0..ORDER {
                lines[i] = self.differences[i].saturating_add(base[i]);
            }
        } else {
            // Goes slowly to the usual lines.
            for i in 0..ORDER {
                lines[i] = mul(MEAN_LINES[i], 3277).saturating_add(mul(self.last[i], 29491));
                self.differences[i] = lines[i].saturating_sub(base[i]);
            }
        }
        keep_apart(&mut lines);
        self.last = lines;
        lines
    }

    /// Reads the lines for 12.2 kbit/s, which come for both halves of a packet.
    pub fn read_two(&mut self, codes: Option<&[i16]>) -> [Lines; 2] {
        let base: Lines = std::array::from_fn(|i| {
            MEAN_LINES_1220[i].saturating_add(mul(self.differences[i], 21299))
        });
        let mut lines = [[0; ORDER]; 2];
        if let Some(codes) = codes {
            let at = |i: usize| codes[i] as usize;
            let mut third = PAIRS_3[at(2) >> 1];
            if codes[2] & 1 == 1 {
                third = third.map(|line| -line);
            }
            let pairs = [PAIRS_1[at(0)], PAIRS_2[at(1)], third, PAIRS_4[at(3)], PAIRS_5[at(4)]];
            for (half, lines) in lines.iter_mut().enumerate() {
                for i in 0..ORDER {
                    self.differences[i] = pairs[i / 2][2 * half + i % 2];
                    lines[i] = self.differences[i].saturating_add(base[i]);
                }
            }
        } else {
            for i in 0..ORDER {
                let line = mul(MEAN_LINES_1220[i], 1639).saturating_add(mul(self.last[i], 31128));
                lines[0][i] = line;
                lines[1][i] = line;
                self.differences[i] = line.saturating_sub(base[i]);
            }
        }
        lines.iter_mut().for_each(keep_apart);
        self.last = lines[1];
        lines
    }
}

/// Makes sure that the lines have their order.
pub fn keep_apart(lines: &mut Lines) {
    let mut lowest = GAP;
    for line in lines {
        *line = (*line).max(lowest);
        lowest = line.saturating_add(GAP);
    }
}

/// The cosines of the lines.
pub fn cosines(lines: &Lines) -> Lines {
    lines.map(|line| {
        let line = line.clamp(0, 0x3fff);
        let (i, fraction) = ((line >> 8) as usize, line & 255);
        let step = COSINES[i + 1] - COSINES[i];
        COSINES[i] + (wide(step, fraction) >> 9) as i16
    })
}

/// The way back from the cosines.
pub fn from_cosines(cosines: &Lines) -> Lines {
    let mut lines = [0; ORDER];
    let mut i = 63;
    for (line, &cosine) in lines.iter_mut().zip(cosines).rev() {
        while COSINES[i] < cosine && i > 0 {
            i -= 1;
        }
        let change = wide(cosine.saturating_sub(COSINES[i]), SLOPES[i]);
        *line = round(shift(change, 3)).saturating_add((i as i16) << 8);
    }
    lines
}

/// Makes the filter from the cosines of the lines.
pub fn filter(cosines: &Lines) -> [i16; FILTER] {
    let mut sums = product(cosines, 0);
    let mut differences = product(cosines, 1);
    for i in (1..6).rev() {
        sums[i] = sums[i].saturating_add(sums[i - 1]);
        differences[i] = differences[i].saturating_sub(differences[i - 1]);
    }
    let mut filter = [0x1000; FILTER];
    for i in 1..6 {
        filter[i] = shift_round(sums[i].saturating_add(differences[i]), 13) as i16;
        filter[11 - i] = shift_round(sums[i].saturating_sub(differences[i]), 13) as i16;
    }
    filter
}

/// Multiplies the polynomials of every second line.
fn product(cosines: &Lines, first: usize) -> [i32; 6] {
    let mut factors = [0; 6];
    factors[0] = 1 << 24;
    factors[1] = msu(0, cosines[first], 512);
    for i in 2..6 {
        let cosine = cosines[first + 2 * (i - 1)];
        factors[i] = factors[i - 2];
        for j in (2..=i).rev() {
            let part = shift(mul_long(factors[j - 1], cosine), 1);
            factors[j] = factors[j].saturating_add(factors[j - 2]).saturating_sub(part);
        }
        factors[1] = msu(factors[1], cosine, 512);
    }
    factors
}

/// The filters for the four parts of a packet. With 12.2 kbit/s there are lines for the middle too.
pub fn filters(old: &Lines, middle: Option<&Lines>, new: &Lines) -> [[i16; FILTER]; 4] {
    let half =
        |a: &Lines, b: &Lines| -> Lines { std::array::from_fn(|i| (a[i] >> 1) + (b[i] >> 1)) };
    let most = |a: &Lines, b: &Lines| -> Lines {
        std::array::from_fn(|i| a[i] - (a[i] >> 2) + (b[i] >> 2))
    };
    let all = match middle {
        Some(middle) => [half(old, middle), *middle, half(middle, new), *new],
        None => [most(old, new), half(new, old), most(new, old), *new],
    };
    all.map(|cosines| filter(&cosines))
}

/// The lines of a part, as if they moved evenly.
pub fn at_part(old: &Lines, new: &Lines, part: usize) -> Lines {
    std::array::from_fn(|i| match part {
        0 => old[i] - (old[i] >> 2) + (new[i] >> 2),
        1 => (old[i] >> 1) + (new[i] >> 1),
        2 => (old[i] >> 2) + new[i] - (new[i] >> 2),
        _ => new[i],
    })
}
