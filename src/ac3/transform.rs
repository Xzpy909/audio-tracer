//! Turns the lines of a block into samples.

use crate::dct::Dct4;
use std::f64::consts::PI;

/// The number of new samples in a block.
pub(super) const BLOCK: usize = 256;

#[derive(Clone, Debug)]
pub(super) struct Transform {
    long: Dct4,
    short: Dct4,
    /// The rising half of the window.
    window: [f32; BLOCK],
}

/// The second half of the last block. It is the same again from its middle, but with the other
/// sign or not, so only a half of it is kept.
#[derive(Clone, Debug)]
pub(super) struct Overlap {
    half: [f32; BLOCK / 2],
}

impl Overlap {
    pub fn new() -> Self {
        Overlap { half: [0.0; BLOCK / 2] }
    }
}

impl Transform {
    pub fn new() -> Self {
        // A Kaiser-Bessel derived window
        let bessel = |x: f64| {
            let mut term = 1.0;
            let mut sum = 1.0;
            for i in 1..60 {
                term *= (x / 2.0 / f64::from(i)).powi(2);
                sum += term;
            }
            sum
        };
        let kaiser = |i: usize| {
            let place = 2.0 * i as f64 / BLOCK as f64 - 1.0;
            bessel(PI * 5.0 * (1.0 - place * place).max(0.0).sqrt())
        };
        let total: f64 = (0..=BLOCK).map(kaiser).sum();
        let mut sum = 0.0;
        let window = std::array::from_fn(|i| {
            sum += kaiser(i);
            (sum / total).sqrt() as f32
        });
        Transform { long: Dct4::new(BLOCK), short: Dct4::new(BLOCK / 2), window }
    }

    /// Replaces the lines with samples. `split` is for two short transforms, for sudden sounds.
    pub fn run(&mut self, lines: &mut [f32; BLOCK], split: bool, overlap: &mut Overlap) {
        const HALF: usize = BLOCK / 2;
        // Both halves of a block are symmetric. This is one half of each.
        let (mut first, mut second) = ([0.0; HALF], [0.0; HALF]);
        if split {
            for (i, pair) in lines.chunks_exact(2).enumerate() {
                (first[i], second[i]) = (pair[0], pair[1]);
            }
            self.short.run(&mut first);
            self.short.run(&mut second);
            // Put both in the order of the long transform.
            second.reverse();
        } else {
            self.long.run(lines);
            first.copy_from_slice(&lines[HALF..]);
            for (to, from) in second.iter_mut().zip(lines[..HALF].iter().rev()) {
                *to = *from;
            }
        }
        for i in 0..HALF {
            let (rising, falling) = (self.window[i], self.window[BLOCK - 1 - i]);
            let (new, old) = (first[i], overlap.half[i]);
            lines[i] = 2.0 * (old * falling - new * rising);
            lines[BLOCK - 1 - i] = 2.0 * (old * rising + new * falling);
        }
        overlap.half = second;
    }
}
