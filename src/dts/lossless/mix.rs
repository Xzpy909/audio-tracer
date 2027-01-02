//! Takes channels out of others that they were mixed into.

use super::sets::{Set, DAMAGED};
use super::HISTORY;
use crate::bits::BitReader;
use crate::error::Result;

/// How the channels of a set are mixed into those before.
#[derive(Clone, Debug)]
pub(super) struct Mix {
    /// For each channel before: what it has to be multiplied with to be as loud as it was, in steps
    /// of 1/65536.
    pub scales: Vec<i32>,
    /// The opposite of the scales, in steps of 1/32768.
    quiet: Vec<i32>,
    /// For each channel before: how much of each channel of the set is in it, in steps of 1/32768.
    factors: Vec<Vec<i32>>,
}

impl Mix {
    pub fn read(bits: &mut BitReader, before: usize, channels: usize) -> Result<Self> {
        let mut mix = Mix { scales: Vec::new(), quiet: Vec::new(), factors: Vec::new() };
        for _ in 0..before {
            let (sign, loudness) = read_loudness(bits)?;
            // The scale makes it at most 100 times as loud.
            let loudness = loudness.filter(|&loudness| loudness > 0.0099).ok_or(DAMAGED)?;
            let scale = (65536.0 / loudness).round() as i32;
            let mut factors = Vec::new();
            for _ in 0..channels {
                let (sign, loudness) = read_loudness(bits)?;
                let factor = (32768.0 * loudness.unwrap_or(0.0)).round() as i32;
                factors.push(sign * multiply(factor, scale, 16));
            }
            mix.scales.push(sign * scale);
            mix.quiet.push(sign * (32768.0 * loudness).round() as i32);
            mix.factors.push(factors);
        }
        Ok(mix)
    }

    /// Changes this for channels that the next set is mixed into as well. That makes each of them
    /// more quiet.
    pub fn add_next(&mut self, next: &Mix) {
        let own = next.quiet[self.scales.len()..].to_vec();
        for (i, factors) in self.factors.iter_mut().enumerate() {
            let (scale, quiet) = (next.scales[i], next.quiet[i]);
            for (factor, &own) in factors.iter_mut().zip(&own) {
                *factor = multiply(multiply(*factor, scale, 16), own, 15);
            }
            self.scales[i] = multiply(self.scales[i], scale, 16);
            self.quiet[i] = multiply(self.quiet[i], quiet, 15);
        }
    }

    /// Takes the channels of the last set out of the others, in one band.
    pub fn undo(&self, sets: &mut [Set], sound: &mut [super::Sound], band: usize) {
        let Some((from, sound)) = sound.split_last_mut() else { return };
        let channels = sets.iter().zip(sound).filter(|(set, _)| set.is_in_order);
        let channels = channels
            .flat_map(|(_, sound)| sound.bands[band].iter_mut().zip(sound.histories.iter_mut()));
        for ((samples, history), factors) in channels.zip(&self.factors) {
            let from = from.bands[band].iter().zip(&from.histories);
            for ((from, from_history), &factor) in from.zip(factors).filter(|(_, &f)| f != 0) {
                for (sample, &from) in samples.iter_mut().zip(from) {
                    *sample = sample.wrapping_sub(multiply(from, factor, 15));
                }
                if band > 0 {
                    for i in 0..HISTORY {
                        history[i] = history[i].wrapping_sub(multiply(from_history[i], factor, 15));
                    }
                }
            }
        }
    }
}

/// Multiplies with a number that has `bits` bits after the point.
#[inline]
pub(super) fn multiply(a: i32, b: i32, bits: u32) -> i32 {
    ((i64::from(a) * i64::from(b) + (1 << (bits - 1))) >> bits) as i32
}

/// Reads a sign, and how loud something is. It is `None` for silence.
///
/// The codes are for steps of 0.5 dB from -60 dB on, of 0.25 dB from -30 dB on, and of 0.125 dB
/// from -15 dB on.
fn read_loudness(bits: &mut BitReader) -> Result<(i32, Option<f64>)> {
    let sign = if bits.flag()? { 1 } else { -1 };
    Ok((sign, loudness(bits.bits(8)?)?))
}

/// How loud something is for a code. It is `None` for silence.
pub(crate) fn loudness(code: u32) -> Result<Option<f64>> {
    let step = match code {
        0 => return Ok(None),
        code => f64::from(code - 1),
    };
    let decibels = if step <= 60.0 {
        step / 2.0 - 60.0
    } else if step <= 120.0 {
        step / 4.0 - 45.0
    } else if step <= 240.0 {
        step / 8.0 - 30.0
    } else {
        return Err(DAMAGED);
    };
    Ok(Some(from_decibels(decibels)))
}

/// The step near -3 dB is exactly half of the power.
pub(super) fn from_decibels(decibels: f64) -> f64 {
    if decibels == -3.0 {
        std::f64::consts::FRAC_1_SQRT_2
    } else {
        10f64.powf(decibels / 20.0)
    }
}
