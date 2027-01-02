//! The frequencies of the filter.

use super::tables::*;
use super::{FILTER, ORDER};
use crate::amr::filter;
use crate::amr::fixed::*;

/// Frequencies with 13 bits for the fraction, or their cosines with 15.
pub type Line = [i16; ORDER];

/// What the cosines are at the start.
const START: Line = [30000, 26000, 21000, 15000, 8000, 0, -8000, -15000, -21000, -26000];

#[derive(Clone, Debug)]
pub struct Lines {
    /// The last four packets before the guess was added. The newest one comes first.
    past: [Line; 4],
    /// The last frequencies, and the way to guess that they used.
    last: Line,
    way: usize,
    /// The cosines at the end of the last packet.
    cosines: Line,
}

impl Lines {
    pub fn new() -> Self {
        // All have the same distance
        let even =
            std::array::from_fn(|i| (8192.0 * std::f64::consts::PI * (i + 1) as f64 / 11.0) as i16);
        Lines { past: [even; 4], last: even, way: 0, cosines: START }
    }

    /// The filters of both halves. Without codes, the packet is lost.
    pub fn next(&mut self, codes: Option<[usize; 4]>) -> [[i16; FILTER]; 2] {
        if let Some([way, first, low, high]) = codes {
            let mut lines = sum(&LINES[first], &CHANGES[low], &CHANGES[high]);
            spread(&mut lines, 10);
            spread(&mut lines, 5);
            self.last = self.add(lines, &NOW[way], &PAST[way]);
            self.way = way;
        } else {
            let way = self.way;
            let lines = std::array::from_fn(|i| {
                let rest = (0..4).fold(i32::from(self.last[i]) << 16, |sum, packet| {
                    msu(sum, self.past[packet][i], PAST[way][packet][i])
                });
                (shift(wide((rest >> 16) as i16, PER_NOW[way][i]), 3) >> 16) as i16
            });
            self.remember(lines);
        }
        self.filters(cosines(&self.last))
    }

    /// The cosines of a packet with a pause. It changes what later packets are guessed from.
    pub fn noise(&mut self, way: usize, first: usize, second: usize) -> Line {
        let [low, high] = [0, 1].map(|half| NOISE_CHANGES[half][second] as usize);
        let mut lines = sum(&LINES[NOISE_LINES[first] as usize], &CHANGES[low], &CHANGES[high]);
        spread(&mut lines, 10);
        let mut past = PAST[0];
        if way == 1 {
            // A mix of both ways
            for (a, b) in past.as_flattened_mut().iter_mut().zip(PAST[1].as_flattened()) {
                *a = ((i32::from(*a) * 19660 + i32::from(*b) * 13107) >> 15) as i16;
            }
        }
        cosines(&self.add(lines, &NOISE_NOW[way], &past))
    }

    /// The filters of both halves, when these are the cosines at the end.
    pub fn filters(&mut self, cosines: Line) -> [[i16; FILTER]; 2] {
        let middle = std::array::from_fn(|i| (self.cosines[i] >> 1) + (cosines[i] >> 1));
        self.cosines = cosines;
        [filter(&middle), filter(&cosines)]
    }

    fn remember(&mut self, lines: Line) {
        self.past.rotate_right(1);
        self.past[0] = lines;
    }

    /// Adds what the last packets let one guess, and makes sure that the filter is possible.
    fn add(&mut self, lines: Line, now: &Line, past: &[Line; 4]) -> Line {
        let mut sum: Line = std::array::from_fn(|i| {
            let sum = (0..4).fold(wide(lines[i], now[i]), |sum, packet| {
                mac(sum, self.past[packet][i], past[packet][i])
            });
            (sum >> 16) as i16
        });
        self.remember(lines);
        sum.sort_unstable();
        sum[0] = sum[0].max(40);
        for i in 1..ORDER {
            sum[i] = sum[i].max(sum[i - 1].saturating_add(321));
        }
        sum[ORDER - 1] = sum[ORDER - 1].min(25681);
        sum
    }
}

fn sum(first: &Line, low: &Line, high: &Line) -> Line {
    std::array::from_fn(|i| first[i] + if i < ORDER / 2 { low[i] } else { high[i] })
}

/// Moves frequencies apart that are too near to each other.
fn spread(lines: &mut Line, distance: i16) {
    for i in 1..ORDER {
        let missing = lines[i - 1] - lines[i] + distance;
        if missing > 0 {
            lines[i - 1] -= missing >> 1;
            lines[i] += missing >> 1;
        }
    }
}

fn cosines(lines: &Line) -> Line {
    lines.map(|line| {
        let place = mul(line, 20861);
        let index = usize::from((place >> 8) as u16).min(63);
        COSINES[index].saturating_add((wide(SLOPES[index], place & 0xff) >> 13) as i16)
    })
}

/// The cosines of the noise at the start.
pub fn even_cosines() -> Line {
    [31441, 27566, 21458, 13612, 4663, -4663, -13612, -21458, -27566, -31441]
}
