//! Turns DSD, which has one bit for each sample, into normal samples.

use std::f64::consts::PI;
use std::sync::LazyLock;

/// The bytes that count for one sample.
const BYTES: usize = 12;
/// Where the filter ends, as a part of the rate of the bits. That is 155 kHz for the most common
/// rate. Half of the new sample rate is 176 kHz there.
const CUTOFF: f64 = 0.055;
/// How much the filter keeps away from what is above, and how steep it is.
const KAISER: f64 = 10.0;

/// What each value of a byte adds to a sample, for each place of the byte.
static PARTS: LazyLock<Box<[[f32; 256]; BYTES]>> = LazyLock::new(|| {
    let size = 8 * BYTES;
    // A Bessel function
    let bessel = |x: f64| {
        let mut term = 1.0;
        (1..50).fold(1.0, |sum, i| {
            term *= (x / 2.0 / f64::from(i)).powi(2);
            sum + term
        })
    };
    let mut taps: Vec<f64> = (0..size)
        .map(|i| {
            let x = i as f64 - (size as f64 - 1.0) / 2.0;
            let window = bessel(KAISER * (1.0 - (2.0 * x / size as f64).powi(2)).sqrt());
            window * (2.0 * PI * CUTOFF * x).sin() / x
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|tap| *tap /= sum);
    let mut parts = Box::new([[0.0; 256]; BYTES]);
    for (part, taps) in parts.iter_mut().zip(taps.chunks(8)) {
        for (byte, value) in part.iter_mut().enumerate() {
            let sign = |i: usize| if byte << i & 0x80 != 0 { 1.0 } else { -1.0 };
            *value = taps.iter().enumerate().map(|(i, tap)| tap * sign(i)).sum::<f64>() as f32;
        }
    }
    parts
});

/// The filter for one channel. It gives one sample for each byte.
#[derive(Clone, Debug)]
pub(crate) struct DsdFilter {
    last: [u8; BYTES],
}

impl DsdFilter {
    pub fn new() -> Self {
        // The bits of silence
        DsdFilter { last: [0x55; BYTES] }
    }

    /// Takes 8 bits. The first one is the highest.
    #[inline]
    pub fn add(&mut self, bits: u8) -> f32 {
        self.last.copy_within(1.., 0);
        self.last[BYTES - 1] = bits;
        self.last.iter().zip(PARTS.iter()).map(|(&byte, part)| part[usize::from(byte)]).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How loud a tone is after the filter. The frequency is a part of the rate of the bits.
    fn loudness(frequency: f64) -> f64 {
        let mut filter = DsdFilter::new();
        let (mut error, mut sums) = (0.0, (0.0, 0.0));
        for i in 0..4000 {
            let mut byte = 0;
            for bit in 0..8 {
                error += 0.5 * (2.0 * PI * frequency * f64::from(8 * i + bit)).sin();
                let is_high = error > 0.0;
                error -= if is_high { 1.0 } else { -1.0 };
                byte = byte << 1 | u8::from(is_high);
            }
            let sample = f64::from(filter.add(byte));
            let angle = 2.0 * PI * frequency * f64::from(8 * i);
            sums = (sums.0 + sample * angle.cos(), sums.1 + sample * angle.sin());
        }
        sums.0.hypot(sums.1) / 2000.0
    }

    #[test]
    fn tones() {
        for (frequency, expected) in [(0.0004, 0.5), (0.007, 0.5), (0.1, 0.0)] {
            let loudness = loudness(frequency);
            assert!((loudness - expected).abs() < 0.005, "{frequency}: {loudness}");
        }
    }
}
