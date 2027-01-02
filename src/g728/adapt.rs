//! Finding the filter that fits the last sound.

/// Adds up how similar the sound is to itself some samples before. Old sound counts less and less.
#[derive(Clone, Debug)]
pub struct History<const ORDER: usize> {
    /// The newest value comes first.
    window: &'static [i16],
    values: Vec<f64>,
    /// The sums for what is older than the window.
    old: Vec<f64>,
}

impl<const ORDER: usize> History<ORDER> {
    pub fn new(window: &'static [i16]) -> Self {
        History { window, values: vec![0.0; window.len()], old: vec![0.0; ORDER + 1] }
    }

    /// Adds new values. Gives the sums for each distance, if there is any sound. The last of them is not
    /// counted, as there are only `ORDER` distances.
    pub fn add<const N: usize>(&mut self, new: &[f64]) -> Option<[f64; N]> {
        let count = self.values.len();
        self.values.copy_within(new.len().., 0);
        self.values[count - new.len()..].copy_from_slice(new);
        let window = self.window.iter().rev().map(|&factor| f64::from(factor) / 32768.0);
        let values: Vec<f64> = self.values.iter().zip(window).map(|(a, b)| a * b).collect();
        let sum = |range: std::ops::Range<usize>, distance: usize| -> f64 {
            range.map(|i| values[i] * values[i - distance]).sum()
        };
        let middle = ORDER + new.len();
        for (distance, old) in self.old.iter_mut().enumerate() {
            *old = 0.75 * *old + sum(ORDER..middle, distance);
        }
        let mut sums = [0.0; N];
        for (distance, (to, old)) in sums.iter_mut().zip(&self.old).enumerate() {
            *to = old + sum(middle..count, distance);
        }
        // A bit of noise keeps the filter stable
        sums[0] *= 257.0 / 256.0;
        (sums[0] > 0.0).then_some(sums)
    }
}

/// Finds the factors that take away as much as possible of a sound. This is known as the method of Levinson
/// and Durbin. The first factor is 1.
pub fn solve<const N: usize>(sums: &[f64; N]) -> Option<[f64; N]> {
    let mut factors = [0.0; N];
    factors[0] = 1.0;
    let mut left = sums[0];
    if sums[N - 1] == 0.0 || left <= 0.0 {
        return None;
    }
    for order in 1..N {
        let sum: f64 = (0..order).map(|i| sums[order - i] * factors[i]).sum();
        let new = -sum / left;
        let before = factors;
        for i in 1..=order {
            factors[i] += new * before[order - i];
        }
        left += new * sum;
        if left <= 0.0 {
            return None;
        }
    }
    Some(factors)
}
