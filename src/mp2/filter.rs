//! Joins the bands of a channel.

pub(crate) use super::bands::BANDS;
use super::tables::FILTER;
use crate::dct::Dct4;

/// How many blocks of samples the filter needs.
const BLOCKS: usize = 16;

/// The samples of a channel that the filter still needs.
#[derive(Clone, Debug)]
pub(crate) struct History {
    blocks: [[f32; 2 * BANDS]; BLOCKS],
    /// Where the newest block is. The older ones come after it.
    newest: usize,
}

impl History {
    pub fn new() -> Self {
        History { blocks: [[0.0; 2 * BANDS]; BLOCKS], newest: 0 }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Filter {
    factors: Box<[f32; 512]>,
    /// For 16, 8 and 4 values.
    dcts: [Dct4; 3],
}

impl Filter {
    pub fn new() -> Self {
        Filter {
            factors: Box::new(FILTER.map(|factor| factor as f32 / 65536.0)),
            dcts: [16, 8, 4].map(Dct4::new),
        }
    }

    /// Makes 32 samples from one sample of each band.
    pub fn join(&mut self, history: &mut History, bands: &[f32; BANDS], output: &mut Vec<f32>) {
        history.newest = (history.newest + BLOCKS - 1) % BLOCKS;
        let newest = history.newest;
        let waves = self.transform(bands);
        // The transform has a pattern that goes on after its 32 values.
        for (i, value) in history.blocks[newest].iter_mut().enumerate() {
            *value = match i {
                0..16 => waves[16 + i],
                16 => 0.0,
                17..48 => -waves[48 - i],
                _ => -waves[i - 48],
            };
        }

        let mut sums = [0.0; BANDS];
        for (age, factors) in self.factors.chunks_exact(BANDS).enumerate() {
            let block = &history.blocks[(newest + age) % BLOCKS];
            let half = if age % 2 == 0 { &block[..BANDS] } else { &block[BANDS..] };
            for ((sum, value), factor) in sums.iter_mut().zip(half).zip(factors) {
                *sum += value * factor;
            }
        }
        output.extend(sums);
    }

    /// Computes `y[j] = Σ x[k] · cos(π / 32 · j · (k + ½))`, a DCT-II.
    ///
    /// Its odd values are a DCT-IV of half the size, and its even values a DCT-II of half the size.
    fn transform(&mut self, bands: &[f32; BANDS]) -> [f32; BANDS] {
        let mut output = [0.0; BANDS];
        let mut values = *bands;
        let mut size = BANDS;
        for dct in &mut self.dcts {
            let step = BANDS / size;
            size /= 2;
            let mut odd = [0.0; BANDS / 2];
            for i in 0..size {
                let (a, b) = (values[i], values[2 * size - 1 - i]);
                values[i] = a + b;
                odd[i] = a - b;
            }
            dct.run(&mut odd[..size]);
            for (i, value) in odd[..size].iter().enumerate() {
                output[step * (2 * i + 1)] = *value;
            }
        }
        // cos(π / 8), cos(3π / 8) and cos(π / 4)
        const COS: [f32; 3] = [0.923_879_5, 0.382_683_43, std::f32::consts::FRAC_1_SQRT_2];
        let [a, b, c, d, ..] = values;
        output[0] = a + b + c + d;
        output[8] = (a - d) * COS[0] + (b - c) * COS[1];
        output[16] = (a + d - b - c) * COS[2];
        output[24] = (a - d) * COS[1] - (b - c) * COS[0];
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_is_the_same_as_its_definition() {
        let bands: [f32; BANDS] = std::array::from_fn(|i| ((i * i * 7 + 3) % 11) as f32 - 5.0);
        let output = Filter::new().transform(&bands);
        for (j, value) in output.into_iter().enumerate() {
            let angle = std::f64::consts::PI / 32.0 * j as f64;
            let term = |(k, &x): (usize, &f32)| f64::from(x) * (angle * (k as f64 + 0.5)).cos();
            let sum: f64 = bands.iter().enumerate().map(term).sum();
            assert!((f64::from(value) - sum).abs() < 1e-4, "{j}: {value} and not {sum}");
        }
    }
}
