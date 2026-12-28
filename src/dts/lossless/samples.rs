//! Reads the samples of the channels, and undoes what makes them small.

use super::mix::multiply;
use super::sets::{to_signed, Band, Predictor, Set, DAMAGED};
use super::{Sound, HISTORY};
use crate::bits::BitReader;
use crate::error::Result;

/// How the samples of a segment are stored. The next segment can have the same.
#[derive(Clone, Debug, Default)]
pub(super) struct Codes {
    /// Whether all channels are stored the same way. Then there is only one code.
    is_shared: bool,
    codes: Vec<Code>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Code {
    is_rice: bool,
    /// For the samples at the start of the frame, which nothing predicts.
    first_bits: u32,
    /// How many of those there are. If a segment has the same codes as the first one, it starts
    /// with as many of them.
    first_count: usize,
    /// For the other samples.
    bits: u32,
    /// The bits of the few samples that are much louder, or 0 if there are none.
    loud_bits: u32,
}

impl Codes {
    /// Reads a segment of a band. `start` is where its samples belong.
    pub fn read(
        &mut self,
        data: &[u8],
        set: &Set,
        band: usize,
        start: usize,
        segment_bits: u32,
        sound: &mut Sound,
    ) -> Result<()> {
        let mut bits = BitReader::new(data);
        let settings = &set.bands[band];
        if start == 0 || !bits.flag()? {
            self.read_codes(&mut bits, set, (start == 0).then_some(&settings.predictors))?;
        }
        let range = start..start + (1 << segment_bits);
        for (i, samples) in sound.bands[band].iter_mut().enumerate() {
            let samples = &mut samples[range.clone()];
            let code = self.codes[if self.is_shared { 0 } else { i }];
            let (first, rest) = samples.split_at_mut_checked(code.first_count).ok_or(DAMAGED)?;
            if !code.is_rice {
                for sample in first {
                    *sample = to_signed(bits.bits(code.first_bits)?);
                }
                for sample in rest {
                    *sample = to_signed(bits.bits(code.bits)?);
                }
                continue;
            }
            for sample in first {
                *sample = read_rice(&mut bits, code.first_bits)?;
            }
            if code.loud_bits > 0 {
                for _ in 0..bits.bits(segment_bits)? {
                    let place = bits.size(segment_bits)?;
                    *rest.get_mut(place).ok_or(DAMAGED)? = 1;
                }
            }
            for sample in rest {
                *sample = match *sample {
                    0 => read_rice(&mut bits, code.bits)?,
                    _ => to_signed(bits.bits(code.loud_bits)?),
                };
            }
        }
        if band == 1 && start == 0 {
            let size = bits.bits(5)? + 1;
            for history in &mut sound.histories {
                for sample in &mut history[1..] {
                    *sample = bits.signed(size)?;
                }
            }
        }
        if settings.low_size > 0 {
            let start = data.len().checked_sub(settings.low_size).ok_or(DAMAGED)?;
            let mut bits = BitReader::new(&data[start..]);
            for (low, samples) in settings.low_bits.iter().zip(&mut sound.low_bits[band]) {
                if low.count > 0 {
                    for sample in &mut samples[range.clone()] {
                        *sample = bits.bits(low.count)? as i32;
                    }
                }
            }
        }
        Ok(())
    }

    /// Reads how the samples are stored. The first segment needs its predictors.
    fn read_codes(
        &mut self,
        bits: &mut BitReader,
        set: &Set,
        predictors: Option<&Vec<Predictor>>,
    ) -> Result<()> {
        self.is_shared = bits.flag()?;
        self.codes = vec![Code::default(); if self.is_shared { 1 } else { set.channels }];
        for code in &mut self.codes {
            code.is_rice = bits.flag()?;
            if code.is_rice && !self.is_shared && bits.flag()? {
                code.loud_bits = bits.bits(set.code_bits)? + 1;
            }
        }
        for (i, code) in self.codes.iter_mut().enumerate() {
            // Without a Rice code, there is no size of one bit.
            let mut read = || {
                let size = bits.bits(set.code_bits)?;
                Ok(size + u32::from(!code.is_rice && size > 0))
            };
            if let Some(predictors) = predictors {
                code.first_bits = read()?;
                let mut counts = predictors.iter().map(|predictor| match predictor {
                    Predictor::Fixed(_) => 0,
                    Predictor::Adaptive(factors) => factors.len(),
                });
                let count = if self.is_shared { counts.max() } else { counts.nth(i) };
                code.first_count = count.unwrap_or(0);
            }
            code.bits = read()?;
        }
        Ok(())
    }
}

/// Reads a number of zeros and a 1, and then the lowest bits.
#[inline]
fn read_rice(bits: &mut BitReader, count: u32) -> Result<i32> {
    let mut high = 0;
    let mut zeros = bits.ahead().leading_zeros();
    while zeros > 56 {
        bits.skip(56)?;
        high += 56;
        zeros = bits.ahead().leading_zeros();
    }
    high += zeros;
    bits.skip(zeros as usize + 1)?;
    Ok(to_signed(high << count | bits.bits(count)?))
}

impl Band {
    /// Undoes everything between the channels as they are stored and those that are played.
    pub fn predict(&self, channels: &mut [Vec<i32>]) {
        for (samples, predictor) in channels.iter_mut().zip(&self.predictors) {
            match predictor {
                Predictor::Fixed(count) => {
                    for _ in 0..*count {
                        let mut last = 0i32;
                        for sample in samples.iter_mut() {
                            *sample = sample.wrapping_add(last);
                            last = *sample;
                        }
                    }
                }
                Predictor::Adaptive(factors) => predict(samples, factors),
            }
        }
        for (pair, &factor) in channels.chunks_exact_mut(2).zip(&self.pairs) {
            let (first, second) = pair.split_at_mut(1);
            if factor != 0 {
                for (second, &first) in second[0].iter_mut().zip(&first[0]) {
                    *second = second.wrapping_add(multiply(first, factor, 3));
                }
            }
        }
        let mut sorted = vec![Vec::new(); channels.len()];
        for (channel, &to) in channels.iter_mut().zip(&self.order) {
            sorted[to] = std::mem::take(channel);
        }
        channels.swap_with_slice(&mut sorted);
    }

    /// Joins the samples with their lowest bits.
    pub fn add_low_bits(&self, channels: &mut [Vec<i32>], low_bits: &[Vec<i32>]) {
        for (i, (samples, low)) in channels.iter_mut().zip(&self.low_bits).enumerate() {
            if low.shift > 0 {
                samples.iter_mut().for_each(|sample| *sample = sample.wrapping_shl(low.shift));
            }
            if low.count > 0 {
                for (sample, &bits) in samples.iter_mut().zip(&low_bits[i]) {
                    *sample = sample.wrapping_add(bits << low.unused);
                }
            }
        }
    }
}

/// Adds what is expected from the samples before. The first samples have nothing to add.
fn predict(samples: &mut [i32], reflections: &[i32]) {
    // The newest sample has the first factor.
    let mut factors = [0i32; 15];
    for (i, &reflection) in reflections.iter().enumerate() {
        for j in 0..i.div_ceil(2) {
            let (a, b) = (factors[j], factors[i - j - 1]);
            factors[j] = a.wrapping_add(multiply(reflection, b, 16));
            factors[i - j - 1] = b.wrapping_add(multiply(reflection, a, 16));
        }
        factors[i] = reflection;
    }
    let count = reflections.len();
    for i in count..samples.len() {
        let last = samples[i - count..i].iter().rev();
        let sum: i64 = last.zip(&factors).map(|(&a, &b)| i64::from(a) * i64::from(b)).sum::<i64>();
        let expected = ((sum + (1 << 15)) >> 16).clamp(-(1 << 23), (1 << 23) - 1);
        samples[i] = samples[i].wrapping_sub(expected as i32);
    }
}

/// The factors of the first steps of `join`, in steps of 1/2^22. Together they make the low band
/// louder by the square root of 2, and the high band quieter by as much.
const VOLUME_FACTORS: [i32; 4] = [868669, -5931642, -1228483, 1 << 22];

/// The factors of the other steps, in steps of 1/2^23. Each pair turns two values around by an
/// angle: the first one is half its tangent, and the second one its sine.
const TURNS: [(i32, i32); 8] = [
    (-20577, 41153),
    (122631, -245210),
    (-393647, 785564),
    (904476, -1788164),
    (-1696305, 3259333),
    (2825313, -5074941),
    (-4430736, 6928550),
    (6791313, -8204883),
];

/// Joins the low and the high band of a channel. `history` has the low samples that come before,
/// in the state that the steps for the frame before left them.
pub(super) fn join(low: Vec<i32>, mut high: Vec<i32>, history: &[i32; HISTORY]) -> Vec<i32> {
    fn subtract(from: &mut [i32], other: &[i32], factor: i32, shift: u32) {
        for (from, &other) in from.iter_mut().zip(other) {
            *from = from.wrapping_sub(multiply(other, factor, shift));
        }
    }

    let count = low.len();
    let mut all = history.to_vec();
    all.extend(low);
    let low = &mut all[HISTORY..];
    for (i, factor) in VOLUME_FACTORS.into_iter().enumerate() {
        if i % 2 == 0 {
            subtract(low, &high, factor, 22);
        } else {
            subtract(&mut high, low, factor, 22);
        }
    }
    // Each turn is with a low sample that is one earlier.
    for (i, (outer, inner)) in TURNS.into_iter().enumerate() {
        let low = &mut all[HISTORY - i..][..count];
        subtract(low, &high, outer, 23);
        subtract(&mut high, low, inner, 23);
        subtract(low, &high, outer, 23);
    }
    high.into_iter().zip(&all[1..]).flat_map(|(high, &low)| [high, low]).collect()
}
