//! The filter bank with 64 complex bands for the objects of E-AC-3, and for AC-4.
//!
//! 64 samples become one value for each band, and the other way around. Both together make the sound
//! 577 samples later.

use super::object_tables::WINDOW;
use crate::dct::Dct4;

pub(crate) const BANDS: usize = 64;

/// How many samples later the sound is after both directions.
pub(crate) const DELAY: usize = 577;

/// The real and the imaginary part of each band.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bands {
    pub re: [f32; BANDS],
    pub im: [f32; BANDS],
}

impl Bands {
    pub const SILENT: Bands = Bands { re: [0.0; BANDS], im: [0.0; BANDS] };

    /// Turns the phase back by 90 degrees.
    pub fn turn(self) -> Self {
        Bands { re: self.im, im: self.re.map(|value| -value) }
    }
}

/// Turns samples into bands.
#[derive(Clone, Debug)]
pub(crate) struct Analysis {
    /// The newest one is first.
    samples: [f32; WINDOW.len()],
}

/// Turns bands into samples.
#[derive(Clone, Debug)]
pub(crate) struct Synthesis {
    /// The newest group of 128 is first.
    values: [f32; 2 * WINDOW.len()],
}

impl Analysis {
    pub fn new() -> Self {
        Analysis { samples: [0.0; WINDOW.len()] }
    }

    /// Computes `Σ x[n] · exp(iπ / 64 · (band + ½) · (n - ½))`, where `x` is the sum of the parts of
    /// the window with 128 samples each.
    pub fn run(&mut self, samples: &[f32], transform: &mut Dct4) -> Bands {
        self.samples.copy_within(..WINDOW.len() - BANDS, BANDS);
        for (to, &sample) in self.samples.iter_mut().zip(samples.iter().rev()) {
            *to = sample;
        }
        let mut x = [0.0; 2 * BANDS];
        for (samples, window) in self.samples.chunks_exact(128).zip(WINDOW.chunks_exact(128)) {
            for ((x, sample), window) in x.iter_mut().zip(samples).zip(window) {
                *x += sample * window;
            }
        }
        // The second half of a wave is like the first one backwards.
        let mut bands = Bands::SILENT;
        for i in 0..BANDS {
            let (a, b) = (x[i + 1], if i > 0 { x[128 - i] } else { x[0] });
            // x[0] is on the other side of the start, where cosines stay and sines change the sign.
            let (cos, sin) = if i > 0 { (a - b, a + b) } else { (a + b, a - b) };
            bands.re[i] = cos;
            bands.im[BANDS - 1 - i] = sin;
        }
        transform.run(&mut bands.re);
        transform.run(&mut bands.im);
        change_signs(&mut bands.im);
        bands
    }
}

impl Synthesis {
    pub fn new() -> Self {
        Synthesis { values: [0.0; 2 * WINDOW.len()] }
    }

    /// Computes `Σ Re(bands[band] · exp(iπ / 64 · (band + ½) · (n - 127½))) / 64` for 128 values, and
    /// adds up what the window has of these and the last ones.
    pub fn run(&mut self, mut bands: Bands, transform: &mut Dct4, output: &mut Vec<f32>) {
        self.values.copy_within(..2 * WINDOW.len() - 128, 128);
        change_signs(&mut bands.im);
        transform.run(&mut bands.re);
        transform.run(&mut bands.im);
        for i in 0..BANDS {
            let (cos, sin) = (bands.re[i], bands.im[BANDS - 1 - i]);
            self.values[127 - i] = (cos + sin) / 64.0;
            self.values[i] = (sin - cos) / 64.0;
        }
        output.extend((0..BANDS).map(|i| -> f32 {
            let parts = self.values.chunks_exact(256).zip(WINDOW.chunks_exact(128));
            parts.map(|(v, window)| v[i] * window[i] + v[192 + i] * window[64 + i]).sum()
        }));
    }
}

/// With the other order, this turns a transform with cosines into one with sines.
fn change_signs(values: &mut [f32; BANDS]) {
    values.iter_mut().skip(1).step_by(2).for_each(|value| *value = -*value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn same_as_the_definition() {
        let mut transform = Dct4::new(BANDS);
        let mut analysis = Analysis::new();
        let samples: Vec<f32> = (0..64).map(|i| ((i * i * 7 + 3) % 11) as f32 - 5.0).collect();
        let bands = analysis.run(&samples, &mut transform);
        let mut synthesis = Synthesis::new();
        synthesis.run(bands, &mut transform, &mut Vec::new());
        for band in 0..BANDS {
            let (mut re, mut im) = (0.0, 0.0);
            for n in 0..64 {
                let angle = PI / 64.0 * (band as f64 + 0.5) * (n as f64 - 0.5);
                let x = f64::from(samples[63 - n] * WINDOW[n]);
                re += x * angle.cos();
                im += x * angle.sin();
            }
            assert!((f64::from(bands.re[band]) - re).abs() < 1e-4, "{band}");
            assert!((f64::from(bands.im[band]) - im).abs() < 1e-4, "{band}");
        }
        for (n, &value) in synthesis.values[..128].iter().enumerate() {
            let parts = (0..BANDS).map(|band| {
                let angle = PI / 64.0 * (band as f64 + 0.5) * (n as f64 - 127.5);
                let (re, im) = (f64::from(bands.re[band]), f64::from(bands.im[band]));
                (re * angle.cos() - im * angle.sin()) / 64.0
            });
            let sum: f64 = parts.sum();
            assert!((f64::from(value) - sum).abs() < 1e-4, "{n}");
        }
    }

    #[test]
    fn both_together_only_delay() {
        let mut transform = Dct4::new(BANDS);
        let (mut analysis, mut synthesis) = (Analysis::new(), Synthesis::new());
        let samples: Vec<f32> = (0..1920).map(|i| ((i * i * 7 + 3) % 31) as f32 - 15.0).collect();
        let mut output = Vec::new();
        for samples in samples.chunks(BANDS) {
            let bands = analysis.run(samples, &mut transform);
            synthesis.run(bands, &mut transform, &mut output);
        }
        for (i, (a, b)) in output[DELAY..].iter().zip(&samples).enumerate() {
            assert!((a - b).abs() < 0.05, "{i}: {a} and not {b}");
        }
    }
}
