//! The noise that replaces pauses, for which packets have only the spectrum and the loudness.

use super::tables::LONG_GAINS;
use super::{limited, repeated, FRAME, PART, PAST};

/// Makes the noise of pauses.
#[derive(Clone, Debug)]
pub struct Noise {
    random: u16,
    /// The loudness of the last packet that had one.
    target: i32,
    /// The loudness now, which changes slowly.
    gain: i32,
}

impl Noise {
    /// Noise that is silent at first.
    pub fn new() -> Self {
        Noise { random: 12345, target: 0, gain: 0 }
    }

    /// Starts the random numbers again, which happens with each packet with sound.
    pub fn restart(&mut self) {
        self.random = 12345;
    }

    /// Sets the loudness from a packet.
    pub fn set(&mut self, code: u32) {
        self.target = 16 * loudness(code as i32);
    }

    /// Makes the noise silent, for a pause whose loudness got lost.
    pub fn mute(&mut self) {
        self.target = 0;
    }

    /// A random number below this limit.
    fn random(&mut self, limit: usize) -> usize {
        self.random = self.random.wrapping_mul(521).wrapping_add(259);
        (usize::from(self.random & 0x7fff) * limit) >> 15
    }

    /// Adds the noise of a packet after the sound that was before.
    pub fn run(&mut self, input: &mut [i16; PAST + FRAME], is_first: bool) {
        self.gain = if is_first { self.target } else { (7 * self.gain + self.target) >> 3 };
        let (first, second) = (123 + self.random(21), 123 + self.random(19));
        let pitches = [first, first - 1, second, second + 2];
        let factors: [_; 4] = std::array::from_fn(|_| &LONG_GAINS[1 + self.random(50)]);
        let bits: [_; 2] = std::array::from_fn(|_| self.random(1 << 13));
        let mut pulses = [0i64; FRAME];
        for (i, pulses) in pulses.chunks_exact_mut(PART).enumerate() {
            let mut free: [usize; 30] = std::array::from_fn(|i| i);
            let bits = bits[i / 2] >> (i % 2);
            let signs = bits >> if i % 2 == 0 { 2 } else { 7 };
            for k in 0..6 - i % 2 {
                let place = self.random(30 - k);
                let sign = if signs >> k & 1 == 1 { 1 } else { -1 };
                pulses[2 * free[place] + (bits & 1)] = sign;
                free[place] = free[29 - k];
            }
        }

        for (i, pulses) in pulses.chunks_exact(2 * PART).enumerate() {
            let start = PAST + 2 * i * PART;
            for k in 2 * i..2 * i + 2 {
                let past = input[k * PART..][..PAST].try_into().unwrap();
                let part = repeated(past, pitches[k], factors[k]);
                input[PAST + k * PART..][..PART].copy_from_slice(&part);
            }
            // The pulses get a factor that leads to the right loudness
            let sound = &mut input[start..start + 2 * PART];
            let product = sound.iter().zip(pulses).map(|(&a, b)| i64::from(a) * b).sum::<i64>();
            let energy = sound.iter().map(|&x| i64::from(x) * i64::from(x)).sum::<i64>();
            let wanted = (2 * PART) as f64 * (f64::from(self.gain) / 16.0).powi(2);
            let half = product as f64 / 11.0;
            let square = half * half - (energy as f64 - wanted) / 11.0;
            // Tiny differences can change all the following packets, so this rounds like FFmpeg
            let root = square.max(0.0).sqrt().trunc();
            let half = (half * 2.0).trunc() / 2.0;
            let factor = if product >= -1 { root - half } else { -root - half };
            for (sample, pulse) in sound.iter_mut().zip(pulses) {
                let sum = f64::from(*sample) + factor * *pulse as f64;
                *sample = limited(sum.floor() as i32);
            }
        }
    }
}

/// What the code for the loudness means. The steps get larger twice.
fn loudness(code: i32) -> i32 {
    match code {
        0..16 => code * 2,
        16..32 => code * 4 - 32,
        _ => code * 8 - 160,
    }
}
