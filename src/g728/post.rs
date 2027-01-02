//! The filters that make speech clearer.

use super::{CYCLE, PART};

/// The factors of the short filter.
pub const ORDER: usize = 10;

/// The shortest and the longest time after which a voice repeats itself, in samples.
const LEAST: usize = 20;
const MOST: usize = 140;
/// The samples in which the repetition is looked for.
const WINDOW: usize = 100;

#[derive(Clone, Debug)]
pub struct PostFilter {
    /// The filter for the next cycle, and how much treble it has.
    next: ([f64; ORDER + 1], f64),
    filter: [f64; ORDER + 1],
    tilt: f64,
    /// The sound with the newest sample last.
    sound: [f64; MOST + WINDOW + PART],
    /// The same after taking away what the filter knows already.
    rest: [f64; MOST + WINDOW],
    /// Each fourth sample of that, without its treble.
    coarse: [f64; (MOST + WINDOW) / 4],
    coarse_input: [f64; 3],
    coarse_output: [f64; 3],
    period: usize,
    /// How strong the repetition is made.
    strength: f64,
    /// The input and the output of the short filter, with the newest sample first.
    input: [f64; ORDER],
    output: [f64; ORDER],
    gain: f64,
}

/// Moves the samples, and puts a new one at the start.
fn push<const N: usize>(samples: &mut [f64; N], new: f64) {
    samples.copy_within(..N - 1, 1);
    samples[0] = new;
}

/// Compares the last samples with those some time before. Gives the sum of the products, and how strong the
/// repetition is.
fn compare(samples: &[f64], distance: usize) -> (f64, f64) {
    let start = samples.len() - WINDOW;
    let (mut sum, mut size) = (0.0, 0.0);
    for (now, before) in samples[start..].iter().zip(&samples[start - distance..]) {
        sum += now * before;
        size += before * before;
    }
    (sum, if size == 0.0 { 0.0 } else { (sum / size).clamp(0.0, 1.0) })
}

impl PostFilter {
    pub fn new() -> Self {
        let mut filter = [0.0; ORDER + 1];
        filter[0] = 1.0;
        PostFilter {
            next: (filter, 0.0),
            filter,
            tilt: 0.0,
            sound: [0.0; MOST + WINDOW + PART],
            rest: [0.0; MOST + WINDOW],
            coarse: [0.0; (MOST + WINDOW) / 4],
            coarse_input: [0.0; 3],
            coarse_output: [0.0; 3],
            period: LEAST,
            strength: 0.0,
            input: [0.0; ORDER],
            output: [0.0; ORDER],
            gain: 1.0,
        }
    }

    /// Sets the filter for the next cycle.
    pub fn set(&mut self, filter: [f64; ORDER + 1], tilt: f64) {
        self.next = (filter, 0.15 * tilt);
    }

    /// Starts a new cycle.
    pub fn change(&mut self) {
        (self.filter, self.tilt) = self.next;
    }

    /// Filters a part of a cycle. `found` gets how strong the repetition is, and its time.
    pub fn run(
        &mut self,
        part: &[f64],
        place: usize,
        mut found: impl FnMut(f64, usize),
    ) -> [f64; PART] {
        let end = self.sound.len() - PART;
        self.sound.copy_within(PART.., 0);
        self.sound[end..].copy_from_slice(part);
        self.rest.copy_within(PART.., 0);
        let rest_end = self.rest.len() - PART;
        for i in 0..PART {
            let past = self.sound[..=end + i].iter().rev().zip(&self.filter);
            self.rest[rest_end + i] = past.map(|(a, b)| a * b).sum();
        }
        if place == 2 {
            self.period = self.find_period();
            // The newest part does not count here
            let (_, strength) = compare(&self.sound[..end], self.period);
            self.strength = if strength < 0.6 { 0.0 } else { 0.15 * strength };
            found(strength, self.period);
        }

        let mut result = [0.0; PART];
        for (i, result) in result.iter_mut().enumerate() {
            let now = end + i;
            let repeated = self.sound[now] + self.strength * self.sound[now - self.period];
            let input = repeated / (1.0 + self.strength);
            let mut sample = input;
            let (mut zeros, mut poles) = (1.0, 1.0);
            for k in 0..ORDER {
                zeros *= 0.65;
                poles *= 0.75;
                let factor = self.filter[k + 1];
                sample += factor * (zeros * self.input[k] - poles * self.output[k]);
            }
            *result = sample + self.tilt * self.output[0];
            push(&mut self.input, input);
            push(&mut self.output, sample);
        }

        // As loud as before
        let size = |samples: &[f64]| samples.iter().map(|x| x.abs()).sum::<f64>();
        let after = size(&result);
        let gain = if after > 0.0 { size(part) / after } else { 1.0 };
        result.map(|sample| {
            self.gain = 0.99 * self.gain + (1.0 - 0.99) * gain;
            self.gain * sample
        })
    }

    fn find_period(&mut self) -> usize {
        const INPUT: [f64; 4] = [0.0357081667, -0.0069956244, -0.0069956244, 0.0357081667];
        const OUTPUT: [f64; 3] = [-2.34036589, 2.01190019, -0.614109218];
        let coarse_end = self.coarse.len() - CYCLE / 4;
        self.coarse.copy_within(CYCLE / 4.., 0);
        for i in 0..CYCLE {
            let input = self.rest[self.rest.len() - CYCLE + i];
            let mut sample = INPUT[0] * input;
            for k in 0..3 {
                sample += INPUT[k + 1] * self.coarse_input[k] - OUTPUT[k] * self.coarse_output[k];
            }
            push(&mut self.coarse_input, input);
            push(&mut self.coarse_output, sample);
            if i % 4 == 3 {
                self.coarse[coarse_end + i / 4] = sample;
            }
        }

        let best = |range: std::ops::RangeInclusive<usize>, sum: &dyn Fn(usize) -> f64| {
            let mut best = (f64::NEG_INFINITY, *range.start());
            for distance in range {
                let sum = sum(distance);
                if sum > best.0 {
                    best = (sum, distance);
                }
            }
            best.1
        };
        let window = MOST / 4..self.coarse.len();
        let coarse = best(LEAST / 4..=MOST / 4, &|distance| {
            window.clone().map(|i| self.coarse[i] * self.coarse[i - distance]).sum()
        });
        let exact = |distance| compare(&self.rest, distance).0;
        let period = best((4 * coarse - 3).max(LEAST)..=(4 * coarse + 3).min(MOST), &exact);
        if period <= self.period + 6 {
            return period;
        }
        // It can be twice or more often as long as the real one, which is near the last one then
        let near = best((self.period - 6).max(LEAST)..=(self.period + 6).min(MOST), &exact);
        if compare(&self.rest, near).1 <= 0.4 * compare(&self.rest, period).1 {
            period
        } else {
            near
        }
    }
}
