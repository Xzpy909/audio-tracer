//! The filters from version 3.93 on. They guess each sample from the ones before.

/// The kind of numbers that a filter has as its weights.
pub(super) trait Weight: Copy + Default {
    /// Samples of 32 bits need larger numbers everywhere.
    const IS_LARGE: bool;

    /// The sum of all samples times their weight.
    fn sum(weights: &[Self], samples: &[i16]) -> i64;
    fn add(self, step: i16) -> Self;
    fn subtract(self, step: i16) -> Self;
}

impl Weight for i16 {
    const IS_LARGE: bool = false;

    #[inline]
    fn sum(weights: &[Self], samples: &[i16]) -> i64 {
        // The compiler does 16 at once.
        let products = weights.chunks_exact(16).zip(samples.chunks_exact(16)).map(|(a, b)| {
            let products = a.iter().zip(b).map(|(&a, &b)| i32::from(a) * i32::from(b));
            products.fold(0i32, |sum, product| sum.wrapping_add(product))
        });
        products.fold(0i32, |sum, product| sum.wrapping_add(product)).into()
    }

    #[inline]
    fn add(self, step: i16) -> Self {
        self.wrapping_add(step)
    }

    #[inline]
    fn subtract(self, step: i16) -> Self {
        self.wrapping_sub(step)
    }
}

impl Weight for i32 {
    const IS_LARGE: bool = true;

    fn sum(weights: &[Self], samples: &[i16]) -> i64 {
        weights.iter().zip(samples).map(|(&a, &b)| i64::from(a) * i64::from(b)).sum()
    }

    fn add(self, step: i16) -> Self {
        self.wrapping_add(step.into())
    }

    fn subtract(self, step: i16) -> Self {
        self.wrapping_sub(step.into())
    }
}

/// How the numbers are calculated. All programs do it the same way for 16 bits. For 24 bits, some
/// versions forgot to limit a part of them to 32 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Limits {
    Usual,
    Fewer,
}

/// The samples that fit in a buffer before the last ones have to move to its start.
const ROOM: usize = 512;

/// A long filter, whose weights get better with each sample.
struct LongFilter<W> {
    weights: Vec<W>,
    shift: u32,
    is_new: bool,
    limits: Limits,
    /// The last samples, and how much each one changes its weight.
    samples: Vec<i16>,
    steps: Vec<i16>,
    /// Where the next sample goes.
    next: usize,
    mean: i64,
}

impl<W: Weight> LongFilter<W> {
    fn new(length: usize, shift: u32, is_new: bool, limits: Limits) -> Self {
        let empty = vec![0; length + ROOM];
        LongFilter {
            weights: vec![W::default(); length],
            shift,
            is_new,
            limits,
            samples: empty.clone(),
            steps: empty,
            next: length,
            mean: 0,
        }
    }

    #[inline]
    fn apply(&mut self, rest: i64) -> i64 {
        let length = self.weights.len();
        let last = self.next - length..self.next;
        let sum = W::sum(&self.weights, &self.samples[last.clone()]);
        let weights = self.weights.iter_mut().zip(&self.steps[last]);
        if rest < 0 {
            weights.for_each(|(weight, &step)| *weight = weight.add(step));
        } else if rest > 0 {
            weights.for_each(|(weight, &step)| *weight = weight.subtract(step));
        }
        let mut sum = sum.wrapping_add(1 << (self.shift - 1));
        if self.limits == Limits::Usual {
            sum = fit::<W>(sum);
        }
        let sample = fit::<W>(rest.wrapping_add(sum >> self.shift));

        let i = self.next;
        self.samples[i] = sample.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        let sign = if (sample as i32) < 0 { 1 } else { -1 };
        if self.is_new {
            let size = sample.wrapping_abs();
            self.steps[i] = sign
                * match size {
                    _ if size > self.mean.wrapping_mul(3) => 32,
                    _ if size > self.mean.wrapping_mul(4) / 3 => 16,
                    0 => 0,
                    _ => 8,
                };
            self.mean += (size.wrapping_sub(self.mean)) / 16;
            for before in [1, 2, 8] {
                self.steps[i - before] >>= 1;
            }
        } else {
            self.steps[i] = if sample == 0 { 0 } else { 4 * sign };
            for before in [4, 8] {
                self.steps[i - before] >>= 1;
            }
        }

        self.next += 1;
        if self.next == length + ROOM {
            self.samples.copy_within(ROOM.., 0);
            self.steps.copy_within(ROOM.., 0);
            self.next = length;
        }
        sample
    }
}

/// Only samples of 32 bits have numbers above that.
#[inline]
fn fit<W: Weight>(value: i64) -> i64 {
    if W::IS_LARGE {
        value
    } else {
        i64::from(value as i32)
    }
}

/// Turns the numbers of a channel into samples.
pub(super) struct Predictor<W> {
    filters: Vec<LongFilter<W>>,
    limits: Limits,
    /// Since version 3.95, a channel is also guessed from the other one.
    is_joint: bool,
    /// The last samples, and how much they changed. The newest one comes first.
    own: [i64; 4],
    other: [i64; 5],
    own_weights: [i64; 4],
    other_weights: [i64; 5],
    last_other: i64,
    last: i64,
}

impl<W: Weight> Predictor<W> {
    /// `level` goes from 1 to 5.
    pub fn new(level: u16, version: u16, limits: Limits) -> Self {
        let sizes: &[(usize, u32)] = match level {
            1 => &[],
            2 => &[(16, 11)],
            3 => &[(64, 11)],
            4 => &[(32, 10), (256, 13)],
            _ => &[(16, 11), (256, 13), (1280, 15)],
        };
        let is_new = version >= 3980 || level == 5;
        let filters =
            sizes.iter().map(|&(length, shift)| LongFilter::new(length, shift, is_new, limits));
        Predictor {
            filters: filters.collect(),
            limits,
            is_joint: version >= 3950,
            own: [0; 4],
            other: [0; 5],
            own_weights: [360, 317, -109, 98],
            other_weights: [0; 5],
            last_other: 0,
            last: 0,
        }
    }

    /// Gives the next sample. `other` is the newest sample of the other channel.
    #[inline]
    pub fn apply(&mut self, rest: i64, other: i32) -> i32 {
        let rest = self.filters.iter_mut().fold(fit::<W>(rest), |rest, filter| filter.apply(rest));
        let sign = rest.signum();
        let sample = if self.is_joint {
            let other = i64::from(other);
            push(&mut self.other, fit::<W>(other - ((self.last_other * 31) >> 5)));
            self.last_other = other;
            let own = sum(&self.own, &self.own_weights);
            let other = sum(&self.other, &self.other_weights);
            let guess = if W::IS_LARGE || self.limits == Limits::Fewer {
                own.wrapping_add(other >> 1) >> 10
            } else {
                ((own as i32).wrapping_add(other as i32 >> 1) >> 10).into()
            };
            improve(&mut self.own_weights, &self.own, |sample| sign * i64::from(sample.signum()));
            improve(&mut self.other_weights, &self.other, |sample| {
                sign * i64::from(sample.signum())
            });
            rest.wrapping_add(guess)
        } else {
            let guess = sum(&self.own, &self.own_weights) as i32 >> 9;
            improve(&mut self.own_weights, &self.own, |s| if s < 0 { -sign } else { sign });
            rest.wrapping_add(guess.into())
        };
        let sample = fit::<W>(sample);
        push(&mut self.own, sample);
        self.last = fit::<W>(sample.wrapping_add(self.last.wrapping_mul(31) >> 5));
        self.last as i32
    }
}

#[inline]
fn sum<const N: usize>(samples: &[i64; N], weights: &[i64; N]) -> i64 {
    samples.iter().zip(weights).fold(0, |sum, (a, b)| sum.wrapping_add(a.wrapping_mul(*b)))
}

#[inline]
fn improve<const N: usize>(weights: &mut [i64; N], samples: &[i64; N], step: impl Fn(i32) -> i64) {
    for (weight, &sample) in weights.iter_mut().zip(samples) {
        *weight += step(sample as i32);
    }
}

/// Puts a new sample in front. All others become how much they changed.
#[inline]
fn push<const N: usize>(samples: &mut [i64; N], sample: i64) {
    samples.copy_within(..N - 1, 1);
    samples[0] = sample;
    samples[1] = sample.wrapping_sub(samples[1]);
}
