//! The DCT-IV, which is the core of the inverse MDCT and of filter banks, and its relatives.

use std::f64::consts::PI;

/// Computes `y[j] = Σ x[k] · exp(-2πi · j · k / size)` for one size.
#[derive(Clone, Debug)]
struct Fft {
    /// The odd part of the size. The steps with this width come first.
    odd: usize,
    /// Rotations for them.
    odd_twiddles: Vec<(f32, f32)>,
    /// Rotations, for each step after the other.
    twiddles: Vec<(f32, f32)>,
    /// Where each input goes.
    order: Vec<u32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

fn turn(angle: f64) -> (f32, f32) {
    (angle.cos() as f32, angle.sin() as f32)
}

impl Fft {
    /// The size is even. It is slow if the odd part is large.
    fn new(size: usize) -> Self {
        let bits = size.trailing_zeros();
        let odd = size >> bits;
        let mut twiddles = Vec::with_capacity(size);
        let mut width = if odd == 1 { 2 } else { odd };
        while width < size {
            twiddles.extend((0..width).map(|i| turn(-PI * i as f64 / width as f64)));
            width *= 2;
        }
        let blocks = 1 << bits;
        let order = |i: u32| (i % blocks).reverse_bits() >> (32 - bits);
        Fft {
            odd,
            odd_twiddles: (0..odd).map(|i| turn(-2.0 * PI * i as f64 / odd as f64)).collect(),
            twiddles,
            order: (0..size as u32).map(|i| order(i) * odd as u32 + i / blocks).collect(),
            re: vec![0.0; size],
            im: vec![0.0; size],
        }
    }

    /// Sets an input.
    fn set(&mut self, i: usize, (re, im): (f32, f32)) {
        let to = self.order[i] as usize;
        (self.re[to], self.im[to]) = (re, im);
    }

    /// Replaces the inputs with the outputs.
    fn run(&mut self) {
        let size = self.re.len();
        let mut width = 2;
        if self.odd == 1 {
            for (re, im) in self.re.chunks_exact_mut(2).zip(self.im.chunks_exact_mut(2)) {
                (re[0], re[1]) = (re[0] + re[1], re[0] - re[1]);
                (im[0], im[1]) = (im[0] + im[1], im[0] - im[1]);
            }
        } else {
            self.run_odd();
            width = self.odd;
        }
        let mut twiddles = &self.twiddles[..];
        while width < size {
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

    /// The first step for sizes that are not a power of 2.
    fn run_odd(&mut self) {
        let odd = self.odd;
        let mut input = vec![(0.0, 0.0); odd];
        for (re, im) in self.re.chunks_exact_mut(odd).zip(self.im.chunks_exact_mut(odd)) {
            for (pair, (&re, &im)) in input.iter_mut().zip(re.iter().zip(&*im)) {
                *pair = (re, im);
            }
            for (j, (re, im)) in re.iter_mut().zip(im).enumerate() {
                (*re, *im) = input[0];
                let mut turn = 0;
                for &(a, b) in &input[1..] {
                    turn += j;
                    if turn >= odd {
                        turn -= odd;
                    }
                    let (cos, sin) = self.odd_twiddles[turn];
                    *re += a * cos - b * sin;
                    *im += a * sin + b * cos;
                }
            }
        }
    }
}

/// Computes `y[j] = Σ x[k] · cos(π / size · (j + ½) · (k + ½))` for one size.
///
/// It is done with a complex FFT of half the size.
#[derive(Clone, Debug)]
pub(crate) struct Dct4 {
    size: usize,
    /// Rotations for before and after the FFT.
    turns: Vec<(f32, f32)>,
    fft: Fft,
}

impl Dct4 {
    /// The size can be divided by 4. It is fast if it is a power of 2, or one times a small number.
    pub fn new(size: usize) -> Self {
        assert!(size.is_multiple_of(4) && size >= 4);
        let angle = |i: usize| -PI * (8 * i + 1) as f64 / (8 * size) as f64;
        Dct4 {
            size,
            turns: (0..size / 2).map(|i| turn(angle(i))).collect(),
            fft: Fft::new(size / 2),
        }
    }

    /// Replaces the values with their transform.
    pub fn run(&mut self, values: &mut [f32]) {
        let size = self.size;
        let values = &mut values[..size];
        for (i, &(cos, sin)) in self.turns.iter().enumerate() {
            let (a, b) = (values[2 * i], values[size - 1 - 2 * i]);
            self.fft.set(i, (a * cos - b * sin, a * sin + b * cos));
        }
        self.fft.run();
        for (i, &(cos, sin)) in self.turns.iter().enumerate() {
            let (a, b) = (self.fft.re[i], self.fft.im[i]);
            values[2 * i] = a * cos - b * sin;
            values[size - 1 - 2 * i] = -(a * sin + b * cos);
        }
    }
}

/// Makes sound from the cosines and sines of its frequencies:
///
/// `y[j] = x[0] / 2 ± x[1] / 2 + Σ x[2k] · cos(2π / size · j · k) + x[2k + 1] · sin(2π / size · j · k)`,
/// where k goes from 1 to below half the size, and ± is a minus for each second j.
#[derive(Clone, Debug)]
pub(crate) struct Waves {
    size: usize,
    turns: Vec<(f32, f32)>,
    fft: Fft,
}

impl Waves {
    /// The size is a power of 2, and at least 4.
    pub fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size >= 4);
        let angle = |i: usize| 2.0 * PI * i as f64 / size as f64;
        Waves {
            size,
            turns: (0..size / 2).map(|i| turn(angle(i))).collect(),
            fft: Fft::new(size / 2),
        }
    }

    /// Replaces the values with their transform.
    pub fn run(&mut self, values: &mut [f32]) {
        let values = &mut values[..self.size];
        // Each complex output has two samples: the one with an even number, and the next one turned.
        let (low, high) = (values[0] / 2.0, values[1] / 2.0);
        self.fft.set(0, (low + high, high - low));
        for (i, &(cos, sin)) in self.turns.iter().enumerate().skip(1) {
            let (a, b) = (values[2 * i] / 2.0, values[2 * i + 1] / 2.0);
            let (c, d) = (values[self.size - 2 * i] / 2.0, values[self.size - 2 * i + 1] / 2.0);
            let (re, im) = (a - c, -b - d);
            let (re, im) = (-(re * sin + im * cos), re * cos - im * sin);
            // The FFT turns the other way around, so this is mirrored before and after it.
            self.fft.set(i, (a + c + re, -(d - b + im)));
        }
        self.fft.run();
        for (i, pair) in values.chunks_exact_mut(2).enumerate() {
            (pair[0], pair[1]) = (self.fft.re[i], -self.fft.im[i]);
        }
    }
}

/// Computes `y[j] = Σ x[k] · cos(π / size · (j + ½) · k)` for one size.
#[derive(Clone, Debug)]
pub(crate) struct Dct3 {
    turns: Vec<(f32, f32)>,
    waves: Waves,
    inner: Vec<f32>,
}

impl Dct3 {
    /// The size is a power of 2, and at least 4.
    pub fn new(size: usize) -> Self {
        let angle = |i: usize| PI * i as f64 / (2 * size) as f64;
        Dct3 {
            turns: (0..size / 2).map(|i| turn(angle(i))).collect(),
            waves: Waves::new(size),
            inner: vec![0.0; size],
        }
    }

    /// Replaces the values with their transform.
    pub fn run(&mut self, values: &mut [f32]) {
        let size = self.inner.len();
        let values = &mut values[..size];
        self.inner[0] = 2.0 * values[0];
        self.inner[1] = values[size / 2] * std::f32::consts::SQRT_2;
        for (i, &(cos, sin)) in self.turns.iter().enumerate().skip(1) {
            let (a, b) = (values[i], values[size - i]);
            self.inner[2 * i] = a * cos + b * sin;
            self.inner[2 * i + 1] = b * cos - a * sin;
        }
        self.waves.run(&mut self.inner);
        // The even samples go up, and then the odd ones come back.
        for i in 0..size / 2 {
            values[2 * i] = self.inner[i];
            values[2 * i + 1] = self.inner[size - 1 - i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare(size: usize, run: impl Fn(&mut [f32]), factor: impl Fn(usize, usize) -> f64) {
        let input: Vec<f32> = (0..size).map(|i| ((i * i * 7 + 3) % 11) as f32 - 5.0).collect();
        let mut output = input.clone();
        run(&mut output);
        for (j, &value) in output.iter().enumerate() {
            let sum: f64 = (0..size).map(|k| f64::from(input[k]) * factor(j, k)).sum();
            assert!((f64::from(value) - sum).abs() < 1e-3, "{size} {j}: {value} and not {sum}");
        }
    }

    #[test]
    fn same_as_the_definition() {
        for size in [4, 8, 32, 256] {
            let angle = PI / size as f64;
            let dct4 = |j: usize, k: usize| (angle * (j as f64 + 0.5) * (k as f64 + 0.5)).cos();
            compare(size, |values| Dct4::new(size).run(values), dct4);
            let dct3 = |j: usize, k: usize| (angle * (j as f64 + 0.5) * k as f64).cos();
            compare(size, |values| Dct3::new(size).run(values), dct3);
            let wave = |j: usize, k: usize| match k {
                0 => 0.5,
                1 if j.is_multiple_of(2) => 0.5,
                1 => -0.5,
                _ if k.is_multiple_of(2) => (angle * (j * k) as f64).cos(),
                _ => (angle * (j * (k - 1)) as f64).sin(),
            };
            compare(size, |values| Waves::new(size).run(values), wave);
        }
        for size in [12, 20, 60, 240, 480] {
            let angle = PI / size as f64;
            let dct4 = |j: usize, k: usize| (angle * (j as f64 + 0.5) * (k as f64 + 0.5)).cos();
            compare(size, |values| Dct4::new(size).run(values), dct4);
        }
    }
}
