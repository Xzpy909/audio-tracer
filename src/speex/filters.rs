//! What all bands of Speex share: the filters, and how they are stored.

use super::tables::JOIN;
use crate::bits::BitReader;
use crate::error::Result;
use std::f64::consts::{FRAC_PI_2, PI};

/// The samples that come out of each filter of a narrow band, and half of those of the widest.
pub const PARTS: usize = 4;

/// The noise of libspeex, with an average power of 1.
#[derive(Clone, Debug)]
pub struct Noise(u32);

impl Noise {
    pub fn new() -> Self {
        Noise(1000)
    }

    pub fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let value = f32::from_bits(0x3f80_0000 | self.0 & 0x007f_ffff) - 1.5;
        (3.4642 * f64::from(value)) as f32
    }
}

/// How loud sound is.
pub fn loudness(sound: &[f32]) -> f32 {
    let sum: f32 = sound.iter().map(|sample| sample * sample).sum();
    (0.1 + f64::from(sum / sound.len() as f32)).sqrt() as f32
}

/// Pulses of a table, which are made of pieces.
#[derive(Clone, Copy, Debug)]
pub struct Pulses {
    pub table: &'static [i8],
    /// The samples of each piece.
    pub size: usize,
    /// The bits for the number of each piece.
    pub bits: u32,
    pub has_sign: bool,
}

impl Pulses {
    /// Adds pulses to `sound`.
    pub fn add(&self, bits: &mut BitReader, gain: f32, sound: &mut [f32]) -> Result<()> {
        for piece in sound.chunks_exact_mut(self.size) {
            let gain = if self.has_sign && bits.flag()? { -gain } else { gain };
            let number = bits.size(self.bits)?;
            for (sample, &pulse) in piece.iter_mut().zip(&self.table[number * self.size..]) {
                *sample += gain * (0.03125 * f32::from(pulse));
            }
        }
        Ok(())
    }
}

/// Adds a correction of the frequencies, which is the next number in the bits.
pub fn correct(
    bits: &mut BitReader,
    lines: &mut [f32],
    table: &'static [i8],
    step: f64,
) -> Result<()> {
    let start = bits.size(6)? * lines.len();
    for (line, &change) in lines.iter_mut().zip(&table[start..]) {
        *line = (f64::from(*line) + step * f64::from(change)) as f32;
    }
    Ok(())
}

/// The one of libspeex, which is not exact.
fn cosine(angle: f32) -> f32 {
    let curve = |x: f32| {
        let x = x * x;
        0.999_993_3 + x * (-0.499_912_44 + x * (0.041_487_746 - 0.0012712095 * x))
    };
    if f64::from(angle) < FRAC_PI_2 {
        curve(angle)
    } else {
        -curve((PI - f64::from(angle)) as f32)
    }
}

/// The filter of one part, between the frequencies before and the new ones.
pub fn between<const N: usize>(
    old: &[f32; N],
    new: &[f32; N],
    part: usize,
    distance: f32,
) -> [f32; N] {
    let share = (1 + part) as f32 / PARTS as f32;
    let mut lines: [f32; N] = std::array::from_fn(|i| (1.0 - share) * old[i] + share * new[i]);
    lines[0] = lines[0].max(distance);
    lines[N - 1] = lines[N - 1].min((PI - f64::from(distance)) as f32);
    for i in 1..N - 1 {
        lines[i] = lines[i].max(lines[i - 1] + distance);
        if lines[i] > lines[i + 1] - distance {
            lines[i] = 0.5 * (lines[i] + lines[i + 1] - distance);
        }
    }

    let lines = lines.map(cosine);
    let mut memory = [[0.0f32; 4]; N];
    let mut last = [0.0; 2];
    let mut factors = [0.0; N];
    for j in 0..=N {
        let mut value = if j == 0 { [1.0f32; 2] } else { [0.0; 2] };
        for (pair, memory) in lines.chunks_exact(2).zip(&mut memory) {
            let [a, b, c, d] = *memory;
            let next = [value[0] - 2.0 * pair[0] * a + b, value[1] - 2.0 * pair[1] * c + d];
            *memory = [value[0], a, value[1], c];
            value = next;
        }
        if j > 0 {
            factors[j - 1] = (value[0] + last[0] + value[1] - last[1]) * 0.5;
        }
        last = value;
    }
    factors
}

/// Makes the peaks of a filter wider.
pub fn flatten<const N: usize>(factors: &[f32; N], amount: f32) -> [f32; N] {
    let mut power = 1.0;
    factors.map(|factor| {
        power *= amount;
        power * factor
    })
}

/// The filter that gives the sound its tone.
#[derive(Clone, Debug)]
pub struct Tone<const N: usize>(pub [f32; N]);

impl<const N: usize> Tone<N> {
    pub fn apply(&mut self, factors: &[f32; N], sound: &mut [f32]) {
        let memory = &mut self.0;
        for sample in sound.iter_mut() {
            *sample += memory[0];
            for i in 0..N - 1 {
                memory[i] = memory[i + 1] - factors[i] * *sample;
            }
            memory[N - 1] = -factors[N - 1] * *sample;
        }
        // Damage can make it louder and louder.
        if !memory.iter().all(|value| value.is_finite()) {
            *memory = [0.0; N];
            sound.fill(0.0);
        }
    }
}

/// Takes away the lowest sounds.
#[derive(Clone, Debug, Default)]
pub struct LowCut([f32; 2]);

impl LowCut {
    pub fn apply(&mut self, is_wide: bool, sound: &mut [f32]) {
        let (pass, back) = if is_wide {
            ([0.98645, -1.97277, 0.98645], [-1.97226, 0.97332])
        } else {
            ([0.96446, -1.92879, 0.96446], [-1.92683, 0.93071])
        };
        let memory = &mut self.0;
        for sample in sound {
            let value = pass[0] * *sample + memory[0];
            memory[0] = memory[1] + pass[1] * *sample - back[0] * value;
            memory[1] = pass[2] * *sample - back[1] * value;
            *sample = value;
        }
    }
}

const JOIN_HISTORY: usize = JOIN.len() / 2 - 1;

/// Joins two bands into one with twice as many samples.
#[derive(Clone, Debug)]
pub struct Joiner {
    low: [f32; JOIN_HISTORY],
    high: [f32; JOIN_HISTORY],
}

impl Joiner {
    pub fn new() -> Self {
        Joiner { low: [0.0; JOIN_HISTORY], high: [0.0; JOIN_HISTORY] }
    }

    pub fn join(&mut self, low: &[f32], high: &[f32]) -> Vec<f32> {
        let low = [&self.low[..], low].concat();
        let high = [&self.high[..], high].concat();
        let sums: Vec<f32> = low.iter().zip(&high).map(|(low, high)| low + high).collect();
        let differences: Vec<f32> = low.iter().zip(&high).map(|(low, high)| low - high).collect();
        let end = low.len() - JOIN_HISTORY;
        self.low.copy_from_slice(&low[end..]);
        self.high.copy_from_slice(&high[end..]);
        let apply = |sound: &[f32], first: usize| {
            let factors = JOIN[first..].iter().step_by(2);
            2.0 * sound.iter().rev().zip(factors).map(|(a, b)| a * b).sum::<f32>()
        };
        let windows = differences.windows(JOIN_HISTORY + 1).zip(sums.windows(JOIN_HISTORY + 1));
        windows.flat_map(|(difference, sum)| [apply(difference, 0), apply(sum, 1)]).collect()
    }
}
