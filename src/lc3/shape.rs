//! The shape of the lines: how loud each band is, and how the loudness changes within a packet.

use super::bits::Bits;
use super::tables::{BANDS, FACTORS, GAINS, HIGH, LOW, ORDERS};
use super::{Kind, Result, DAMAGED};
use std::f32::consts::PI;

/// A filter over the lines, which changes how loud the sound is at each time.
#[derive(Default)]
pub struct Times {
    /// For the lower and the upper half of the lines. Without factors there is no filter.
    filters: Vec<Vec<f32>>,
}

impl Times {
    /// The sound has frequencies up to the one of this rate.
    pub fn read(bits: &mut Bits, kind: Kind, width: usize, bytes: usize) -> Result<Self> {
        let count = if kind.length > 0 && width >= 3 { 2 } else { 1 };
        let low_bitrate = bytes * 8 < 120 * (1 + kind.length);
        let mut filters = Vec::with_capacity(count);
        for _ in 0..count {
            let mut order = 0;
            if bits.flag() {
                order = 1 + bits.symbol(&ORDERS[usize::from(low_bitrate)]);
                if kind.length < 2 && order > 4 {
                    return Err(DAMAGED);
                }
            }
            let factor = |table| (PI / 17.0 * (bits.symbol(table) as f32 - 8.0)).sin();
            filters.push(FACTORS.iter().take(order).map(factor).collect());
        }
        Ok(Times { filters })
    }

    /// The lines end at `end`.
    pub fn apply(&self, kind: Kind, lines: &mut [f32], end: usize) {
        let mut memory = [0.0; 9];
        let size = end / self.filters.len();
        for (half, factors) in self.filters.iter().enumerate() {
            let start = if half == 0 { 3 * (1 + kind.length) } else { half * size };
            if factors.is_empty() {
                continue;
            }
            for line in &mut lines[start..(half + 1) * size] {
                for k in (0..factors.len()).rev() {
                    *line -= memory[k] * factors[k];
                    memory[k + 1] = memory[k] + factors[k] * *line;
                }
                memory[0] = *line;
            }
            memory[factors.len()..].fill(0.0);
        }
    }
}

/// The loudness in 16 steps, as a logarithm to the base of 2.
pub struct Loudness([f32; 16]);

impl Loudness {
    pub fn read(bits: &mut Bits) -> Result<Self> {
        let (low, high) = (&LOW[bits.number(5)], &HIGH[bits.number(5)]);
        let few = bits.flag();
        let mut gain = bits.number(1 + u32::from(few));
        let sign = bits.flag();
        let code = bits.number(25 - u32::from(few)) as u32;
        // Sixteen whole numbers with a fixed sum of their sizes
        let mut pulses = [0; 16];
        let shape = if few {
            const SIZE: u32 = 15_158_272;
            if code >= SIZE + 1_549_824 {
                return Err(DAMAGED);
            }
            if code < SIZE {
                place(code, sign, 8, &mut pulses);
                2
            } else {
                gain = 2 * gain + (code - SIZE) as usize % 2;
                place((code - SIZE) / 2, sign, 6, &mut pulses);
                3
            }
        } else {
            const SIZE: u32 = 2_390_004;
            let more = code / SIZE;
            if more >= 14 {
                return Err(DAMAGED);
            }
            place(code % SIZE, sign, 10, &mut pulses[..10]);
            if more < 2 {
                gain = 2 * gain + more as usize;
                1
            } else {
                place((more - 2) / 2, more % 2 == 1, 1, &mut pulses[10..]);
                0
            }
        };
        let size = pulses.iter().map(|&x| (x * x) as f32).sum::<f32>().sqrt();
        let gain = f32::from(GAINS[shape][gain]) / 4096.0 / size;
        Ok(Loudness(std::array::from_fn(|i| {
            let wave = |k: usize| (PI / 16.0 * (i as f32 + 0.5) * k as f32).cos();
            let sum: f32 = (1..16).map(|k| pulses[k] as f32 * wave(k)).sum();
            let fine = pulses[0] as f32 / 4.0 + sum * 0.125f32.sqrt();
            (if i < 8 { low[i] } else { high[i - 8] }) + gain * fine
        })))
    }

    /// Makes each band as loud as it was.
    pub fn apply(&self, kind: Kind, lines: &mut [f32]) {
        // Between the steps are straight lines
        let steps = &self.0;
        let fine: [f32; 64] = std::array::from_fn(|i| {
            let place = (i as f32 - 1.5) / 4.0;
            let step = (place.max(0.0) as usize).min(14);
            if i < 2 {
                steps[0]
            } else {
                steps[step] + (place - step as f32) * (steps[step + 1] - steps[step])
            }
        });
        // With fewer bands, the first ones have more than one of these
        let bands = BANDS[kind.length][kind.rate];
        let count = bands.len() - 1;
        let fours = if count < 32 { 32 % count } else { 0 };
        let twos = if count < 32 { count - fours } else { 64 - count };
        let mut rest = &fine[..];
        for (i, band) in bands.windows(2).enumerate() {
            let size = match i {
                i if i < fours => 4,
                i if i < fours + twos => 2,
                _ => 1,
            };
            let (now, next) = rest.split_at(size);
            rest = next;
            let factor = (now.iter().sum::<f32>() / size as f32).exp2();
            let band = usize::from(band[0])..usize::from(band[1]);
            lines[band].iter_mut().for_each(|line| *line *= factor);
        }
    }
}

/// How many ways there are to put up to `pulses` - 1 pulses, where the first place has one.
fn ways(places: usize, pulses: usize) -> u32 {
    // Each number is the sum of three neighbors
    let mut row = [0u32; 11];
    row[1..].fill(1);
    for _ in 0..places {
        let mut last = 0;
        for i in 1..=pulses {
            (last, row[i]) = (row[i], row[i] + last + if i > 1 { row[i - 1] } else { 0 });
        }
    }
    row[pulses]
}

/// Finds out how many pulses each place has from the number of the combination.
fn place(mut code: u32, mut negative: bool, mut pulses: usize, places: &mut [i32]) {
    let count = places.len();
    for (i, place) in places.iter_mut().enumerate() {
        let left = count - 1 - i;
        let mut here = pulses;
        if code > 0 {
            here = 0;
            while code < ways(left, pulses - here) {
                here += 1;
            }
            code -= ways(left, pulses - here);
        }
        *place = if negative { -(here as i32) } else { here as i32 };
        pulses -= here;
        if pulses == 0 && code == 0 {
            return;
        }
        if here > 0 {
            negative = code % 2 == 1;
            code /= 2;
        }
    }
}
