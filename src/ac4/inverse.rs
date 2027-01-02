//! Turns the lines of the spectrum into samples.

use crate::dct::Dct4;
use std::collections::HashMap;
use std::f64::consts::PI;

/// The transforms and windows for each length, which all channels share.
#[derive(Clone, Debug, Default)]
pub struct Transforms {
    transforms: HashMap<usize, Dct4>,
    windows: HashMap<usize, Vec<f32>>,
}

/// The rising half of a Kaiser-Bessel derived window.
fn make_window(size: usize) -> Vec<f32> {
    let alpha = match size {
        1536.. => 3.0,
        768.. => 4.0,
        384.. => 4.5,
        192.. => 5.0,
        _ => 6.0,
    };
    let bessel = |x: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..60 {
            term *= (x / 2.0 / f64::from(k)).powi(2);
            sum += term;
        }
        sum
    };
    let kaiser = |i: usize| {
        let place = 2.0 * i as f64 / size as f64 - 1.0;
        bessel(PI * alpha * (1.0 - place * place).max(0.0).sqrt())
    };
    let total: f64 = (0..=size).map(kaiser).sum();
    let mut sum = 0.0;
    let values = (0..size).map(|i| {
        sum += kaiser(i);
        (sum / total).sqrt() as f32
    });
    values.collect()
}

/// What is kept of a channel between blocks.
#[derive(Clone, Debug)]
pub struct Overlap {
    /// The second half of the last block, in the middle of a whole one. What comes before it is done.
    rest: Vec<f32>,
    /// The length of the last block.
    last: usize,
}

impl Overlap {
    pub fn new(frame: usize) -> Self {
        Overlap { rest: vec![0.0; frame], last: frame }
    }

    /// Adds the samples of some blocks to `output`. Without lines, it is silence.
    pub fn run(
        &mut self,
        lines: &[f32],
        blocks: &[usize],
        transforms: &mut Transforms,
        output: &mut Vec<f32>,
    ) {
        let full = self.rest.len();
        let mut lines = lines.to_vec();
        lines.resize(full, 0.0);
        let mut position = 0;
        let whole = [full];
        for &size in if blocks.is_empty() { &whole } else { blocks } {
            let values = &mut lines[position..position + size];
            position += size;
            let transform = transforms.transforms.entry(size).or_insert_with(|| Dct4::new(size));
            transform.run(values);
            let gain = 1.0 / size as f32;
            values.iter_mut().for_each(|value| *value *= gain);
            let slope = size.min(self.last);
            let window = transforms.windows.entry(slope).or_insert_with(|| make_window(slope));
            // The end of the last block goes down around the middle.
            let middle = full / 2;
            let (start, end) = (middle - slope / 2, middle + slope / 2);
            for (old, factor) in self.rest[start..end].iter_mut().zip(window.iter().rev()) {
                *old *= factor;
            }
            self.rest[end..].fill(0.0);
            for (i, factor) in window.iter().enumerate() {
                self.rest[start + i] += factor * left(values, size / 2 - slope / 2 + i);
            }
            for i in size / 2 + slope / 2..size {
                self.rest[middle - size / 2 + i] += left(values, i);
            }
            output.extend(&self.rest[..size]);
            let skip = (full - size) / 2;
            self.rest.copy_within(size..size + skip, 0);
            for i in 0..size / 2 {
                self.rest[skip + i] = -values[size / 2 - 1 - i];
                self.rest[skip + size / 2 + i] = -values[i];
            }
            self.last = size;
        }
    }
}

/// A sample of the first half of a block, from its transform.
fn left(values: &[f32], i: usize) -> f32 {
    let half = values.len() / 2;
    if i < half {
        values[half + i]
    } else {
        -values[values.len() + half - 1 - i]
    }
}
