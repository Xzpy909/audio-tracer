//! Turns the samples of a stream into 48000 per second. Streams that go with the pictures of a video have
//! a few more or less.

use std::f64::consts::PI;

/// How many samples on each side count for one.
const SIDE: usize = 32;

/// Changes how many samples there are, by `up / down`.
#[derive(Clone, Debug)]
pub struct Resampler {
    up: usize,
    down: usize,
    /// The factors for each place between two samples.
    factors: Vec<f32>,
}

/// The last samples of a channel, and where the next one is.
#[derive(Clone, Debug)]
pub struct Position {
    samples: Vec<f32>,
    place: usize,
}

impl Position {
    pub fn new() -> Self {
        Position { samples: vec![0.0; 2 * SIDE - 1], place: 0 }
    }

    /// A silent channel at the same place.
    pub fn silent(&self) -> Self {
        Position { samples: vec![0.0; self.samples.len()], place: self.place }
    }
}

impl Resampler {
    pub fn new(up: usize, down: usize) -> Self {
        let bessel = |x: f64| {
            let (mut sum, mut term) = (1.0, 1.0);
            for k in 1..40 {
                term *= (x / 2.0 / f64::from(k)).powi(2);
                sum += term;
            }
            sum
        };
        const SHAPE: f64 = 9.0;
        // What both rates have, with some room for the filter
        let limit = (up as f64 / down as f64).min(1.0) * (1.0 - 1.4 / SIDE as f64);
        let middle = bessel(SHAPE);
        let mut factors = Vec::with_capacity(up * 2 * SIDE);
        for place in 0..up {
            let start = factors.len();
            for i in 0..2 * SIDE {
                let x = i as f64 - (SIDE - 1) as f64 - place as f64 / up as f64;
                let window = bessel(SHAPE * (1.0 - (x / SIDE as f64).powi(2)).max(0.0).sqrt());
                let wave = if x == 0.0 { limit } else { (PI * limit * x).sin() / (PI * x) };
                factors.push((wave * window / middle) as f32);
            }
            let sum: f32 = factors[start..].iter().sum();
            factors[start..].iter_mut().for_each(|factor| *factor /= sum);
        }
        Resampler { up, down, factors }
    }

    /// How many samples come later: the filter needs some after the one that it makes.
    pub fn run(&self, samples: &[f32], position: &mut Position) -> Vec<f32> {
        position.samples.extend(samples);
        let mut output = Vec::with_capacity(samples.len() * self.up / self.down + 1);
        let mut start = 0;
        while let Some(samples) = position.samples.get(start..start + 2 * SIDE) {
            let factors = &self.factors[2 * SIDE * position.place..][..2 * SIDE];
            output.push(samples.iter().zip(factors).map(|(sample, factor)| sample * factor).sum());
            position.place += self.down;
            start += position.place / self.up;
            position.place %= self.up;
        }
        position.samples.drain(..start);
        output
    }
}
