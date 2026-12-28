//! The DCT-IV, which is the core of the inverse MDCT and of filter banks.

use std::f64::consts::PI;

/// Computes `y[j] = Σ x[k] · cos(π / size · (j + ½) · (k + ½))` for one size.
///
/// It is done with a complex FFT of half the size.
#[derive(Clone, Debug)]
pub(crate) struct Dct4 {
    size: usize,
    /// Rotations for before and after the FFT.
    turns: Vec<(f32, f32)>,
    /// Rotations inside of the FFT, for each step after the other.
    twiddles: Vec<(f32, f32)>,
    /// Where each input of the FFT goes.
    order: Vec<u32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Dct4 {
    /// The size is a power of 2, and at least 4.
    pub fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size >= 4);
        let half = size / 2;
        let turn = |angle: f64| (angle.cos() as f32, angle.sin() as f32);
        let mut twiddles = Vec::with_capacity(half);
        let mut width = 2;
        while width < half {
            twiddles.extend((0..width).map(|i| turn(-PI * i as f64 / width as f64)));
            width *= 2;
        }
        let bits = half.trailing_zeros();
        Dct4 {
            size,
            turns: (0..half).map(|i| turn(-PI * (8 * i + 1) as f64 / (8 * size) as f64)).collect(),
            twiddles,
            order: (0..half as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect(),
            re: vec![0.0; half],
            im: vec![0.0; half],
        }
    }

    /// Replaces the values with their transform.
    pub fn run(&mut self, values: &mut [f32]) {
        let size = self.size;
        let values = &mut values[..size];
        for (i, (&(cos, sin), &to)) in self.turns.iter().zip(&self.order).enumerate() {
            let (a, b) = (values[2 * i], values[size - 1 - 2 * i]);
            self.re[to as usize] = a * cos - b * sin;
            self.im[to as usize] = a * sin + b * cos;
        }
        self.fft();
        for (i, &(cos, sin)) in self.turns.iter().enumerate() {
            let (a, b) = (self.re[i], self.im[i]);
            values[2 * i] = a * cos - b * sin;
            values[size - 1 - 2 * i] = -(a * sin + b * cos);
        }
    }

    fn fft(&mut self) {
        let half = self.re.len();
        for (re, im) in self.re.chunks_exact_mut(2).zip(self.im.chunks_exact_mut(2)) {
            (re[0], re[1]) = (re[0] + re[1], re[0] - re[1]);
            (im[0], im[1]) = (im[0] + im[1], im[0] - im[1]);
        }
        let mut width = 2;
        let mut twiddles = &self.twiddles[..];
        while width < half {
            let (now, later) = twiddles.split_at(width);
            twiddles = later;
            let blocks = self.re.chunks_exact_mut(2 * width);
            for (re, im) in blocks.zip(self.im.chunks_exact_mut(2 * width)) {
                let (re0, re1) = re.split_at_mut(width);
                let (im0, im1) = im.split_at_mut(width);
                let low = re0.iter_mut().zip(im0);
                let high = re1.iter_mut().zip(im1);
                for (((a, b), (c, d)), &(cos, sin)) in low.zip(high).zip(now) {
                    let (x, y) = (*c * cos - *d * sin, *c * sin + *d * cos);
                    (*a, *c) = (*a + x, *a - x);
                    (*b, *d) = (*b + y, *b - y);
                }
            }
            width *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_as_the_definition() {
        for size in [4, 8, 32, 256] {
            let input: Vec<f32> = (0..size).map(|i| ((i * i * 7 + 3) % 11) as f32 - 5.0).collect();
            let mut output = input.clone();
            Dct4::new(size).run(&mut output);
            for (j, &value) in output.iter().enumerate() {
                let angle = PI / size as f64 * (j as f64 + 0.5);
                let terms = input.iter().enumerate();
                let sum: f64 =
                    terms.map(|(k, &x)| f64::from(x) * (angle * (k as f64 + 0.5)).cos()).sum();
                assert!((f64::from(value) - sum).abs() < 1e-3, "{size} {j}: {value} and not {sum}");
            }
        }
    }
}
