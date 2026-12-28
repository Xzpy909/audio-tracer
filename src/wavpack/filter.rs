//! The filters, which guess each sample from the ones before.

use super::DAMAGED;
use crate::error::Result;

/// One of up to 16 filters that are applied one after the other.
#[derive(Clone, Debug)]
pub(super) struct Pass {
    kind: Kind,
    /// How fast the weights change.
    delta: i32,
    /// The weight for each channel. 1024 stands for 1.
    pub weights: [i32; 2],
    /// The last samples of each channel. How many are used depends on the kind.
    history: [[i32; 8]; 2],
}

/// What a sample is guessed from.
#[derive(Clone, Copy, Debug)]
enum Kind {
    /// From the sample that is this far away.
    Delay(usize),
    /// From the line through the last two samples.
    Line,
    /// From a line that only goes up half as much.
    HalfLine,
    /// The first channel is guessed from the last sample of the second one, and the second channel
    /// from the first one.
    FirstToSecond,
    /// The same with the channels swapped.
    SecondToFirst,
    /// From the last sample of the other channel.
    Swapped,
}

impl Pass {
    /// Reads the list of filters. The last one is applied first.
    pub fn read_all(content: &[u8], channels: usize) -> Result<Vec<Self>> {
        if content.len() > 16 {
            return Err(DAMAGED);
        }
        let read = |&byte: &u8| {
            let kind = match byte & 31 {
                2 if channels == 2 => Kind::Swapped,
                3 if channels == 2 => Kind::SecondToFirst,
                4 if channels == 2 => Kind::FirstToSecond,
                distance @ 6..=13 => Kind::Delay(usize::from(distance) - 5),
                22 => Kind::Line,
                23 => Kind::HalfLine,
                _ => return Err(DAMAGED),
            };
            Ok(Pass { kind, delta: (byte >> 5).into(), weights: [0; 2], history: [[0; 8]; 2] })
        };
        content.iter().map(read).collect()
    }

    /// How many samples are stored.
    pub fn history_size(&self, channels: usize) -> usize {
        channels * self.depth()
    }

    fn depth(&self) -> usize {
        match self.kind {
            Kind::Delay(distance) => distance,
            Kind::Line | Kind::HalfLine => 2,
            _ => 1,
        }
    }

    pub fn read_history(
        &mut self,
        channels: usize,
        mut number: impl FnMut() -> Result<i32>,
    ) -> Result<()> {
        match self.kind {
            Kind::Line | Kind::HalfLine => {
                for history in &mut self.history[..channels] {
                    // The last sample comes first.
                    history[1] = number()?;
                    history[0] = number()?;
                }
            }
            _ => {
                for i in 0..self.depth() {
                    for history in &mut self.history[..channels] {
                        history[i] = number()?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Applies the filter to all channels of a block.
    ///
    /// `exact` are the samples with their correction, if it is for the sound before the filters.
    /// They get the same guesses added.
    pub fn apply(&mut self, channels: &mut [Vec<i32>], exact: Option<&mut [Vec<i32>]>) {
        match (exact, channels) {
            (None, channels) if self.is_separate() => {
                let states = self.weights.iter_mut().zip(&mut self.history);
                for (channel, (weight, history)) in channels.iter_mut().zip(states) {
                    apply_to_one(self.kind, self.delta, weight, history, channel, |_, _| ());
                }
            }
            (Some(exact), channels) if self.is_separate() => {
                let states = self.weights.iter_mut().zip(&mut self.history);
                for ((channel, exact), (weight, history)) in
                    channels.iter_mut().zip(exact).zip(states)
                {
                    apply_to_one(self.kind, self.delta, weight, history, channel, |i, guess| {
                        exact[i] = exact[i].wrapping_add(guess);
                    });
                }
            }
            (None, [first, second]) => self.apply_to_pair(first, second, |_, _| ()),
            (Some([exact_first, exact_second]), [first, second]) => {
                let kind = self.kind;
                self.apply_to_pair(first, second, |i, [first, second]: [Guess; 2]| {
                    // A guess from the other channel uses its exact sample.
                    let (a, b) = (&mut exact_first[i], &mut exact_second[i]);
                    match kind {
                        Kind::FirstToSecond => {
                            *a = a.wrapping_add(first.value);
                            *b = b.wrapping_add(weigh(second.weight, *a));
                        }
                        Kind::SecondToFirst => {
                            *b = b.wrapping_add(second.value);
                            *a = a.wrapping_add(weigh(first.weight, *b));
                        }
                        _ => {
                            *a = a.wrapping_add(first.value);
                            *b = b.wrapping_add(second.value);
                        }
                    }
                });
            }
            _ => {}
        }
    }

    /// Whether the channels do not need each other.
    fn is_separate(&self) -> bool {
        matches!(self.kind, Kind::Delay(_) | Kind::Line | Kind::HalfLine)
    }

    fn apply_to_pair(
        &mut self,
        first: &mut [i32],
        second: &mut [i32],
        mut report: impl FnMut(usize, [Guess; 2]),
    ) {
        let delta = self.delta;
        let [mut weight_a, mut weight_b] = self.weights;
        // The sources for the first and the second channel
        let [mut from_a, mut from_b] = [self.history[0][0], self.history[1][0]];
        for (i, (a, b)) in first.iter_mut().zip(second).enumerate() {
            let (rest_a, rest_b) = (*a, *b);
            let weights = [weight_a, weight_b];
            match self.kind {
                Kind::FirstToSecond => {
                    *a = rest_a.wrapping_add(weigh(weight_a, from_a));
                    from_b = *a;
                    *b = rest_b.wrapping_add(weigh(weight_b, from_b));
                }
                Kind::SecondToFirst => {
                    *b = rest_b.wrapping_add(weigh(weight_b, from_b));
                    let source = *b;
                    *a = rest_a.wrapping_add(weigh(weight_a, source));
                    adjust_limited(&mut weight_b, delta, from_b, rest_b);
                    adjust_limited(&mut weight_a, delta, source, rest_a);
                    from_b = *a;
                    report(i, guesses(weights, [rest_a, rest_b], [*a, *b]));
                    continue;
                }
                _ => {
                    *a = rest_a.wrapping_add(weigh(weight_a, from_a));
                    *b = rest_b.wrapping_add(weigh(weight_b, from_b));
                }
            }
            adjust_limited(&mut weight_a, delta, from_a, rest_a);
            adjust_limited(&mut weight_b, delta, from_b, rest_b);
            (from_a, from_b) = (*b, *a);
            report(i, guesses(weights, [rest_a, rest_b], [*a, *b]));
        }
        self.weights = [weight_a, weight_b];
        [self.history[0][0], self.history[1][0]] = [from_a, from_b];
    }
}

/// What was added to a sample.
struct Guess {
    weight: i32,
    value: i32,
}

#[inline]
fn guesses(weights: [i32; 2], rests: [i32; 2], samples: [i32; 2]) -> [Guess; 2] {
    std::array::from_fn(|i| Guess { weight: weights[i], value: samples[i].wrapping_sub(rests[i]) })
}

#[inline]
fn apply_to_one(
    kind: Kind,
    delta: i32,
    weight: &mut i32,
    history: &mut [i32; 8],
    channel: &mut [i32],
    mut report: impl FnMut(usize, i32),
) {
    let mut step = |i: usize, sample: &mut i32, source: i32| {
        let rest = *sample;
        let guess = weigh(*weight, source);
        *sample = rest.wrapping_add(guess);
        adjust(weight, delta, source, rest);
        report(i, guess);
    };
    match kind {
        Kind::Delay(distance) => {
            for i in 0..channel.len() {
                let source = if i < distance { history[i] } else { channel[i - distance] };
                step(i, &mut channel[i], source);
            }
        }
        _ => {
            let is_line = matches!(kind, Kind::Line);
            let [mut before, mut last, ..] = *history;
            for (i, sample) in channel.iter_mut().enumerate() {
                let source = if is_line {
                    last.wrapping_mul(2).wrapping_sub(before)
                } else {
                    last.wrapping_add(last.wrapping_sub(before) >> 1)
                };
                step(i, sample, source);
                (before, last) = (last, *sample);
            }
        }
    }
}

#[inline]
fn weigh(weight: i32, sample: i32) -> i32 {
    ((i64::from(weight) * i64::from(sample) + 512) >> 10) as i32
}

/// Changes a weight so that the last guess would have been better.
#[inline]
fn adjust(weight: &mut i32, delta: i32, source: i32, rest: i32) {
    if source != 0 && rest != 0 {
        *weight += if source ^ rest < 0 { -delta } else { delta };
    }
}

/// The same for weights that are at most 1.
#[inline]
fn adjust_limited(weight: &mut i32, delta: i32, source: i32, rest: i32) {
    if source != 0 && rest != 0 {
        *weight = if (source ^ rest) < 0 {
            (*weight - delta).max(-1024)
        } else {
            (*weight + delta).min(1024)
        };
    }
}
