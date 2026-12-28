//! Undoes the shaping of the noise, for samples with a correction.

use super::block::Flags;

/// The state of the filter that moved the noise to other frequencies.
#[derive(Clone, Debug, Default)]
pub(super) struct Shaper {
    /// The weight for each channel. 1024 stands for 1, and there are 16 more bits after the point.
    pub weights: [i32; 2],
    /// How the weights change.
    pub steps: [i32; 2],
    /// How much the last sample was off.
    pub errors: [i32; 2],
}

impl Shaper {
    /// Gives the exact samples of a channel. `exact` are the samples with their correction, which
    /// still have the shaped noise. `samples` are the ones without.
    pub fn undo(&mut self, flags: Flags, i: usize, samples: &[i32], exact: &mut [i32]) {
        let (weight, step, error) = (&mut self.weights[i], self.steps[i], &mut self.errors[i]);
        for (&sample, exact) in samples.iter().zip(exact) {
            let correction = exact.wrapping_sub(sample);
            *weight = weight.wrapping_add(step);
            let part = i64::from(*weight >> 16) * i64::from(*error) + 512;
            let mut noise = ((part >> 10) as i32).wrapping_neg();
            if flags.has_new_shape() && *weight < 0 && noise != 0 {
                if noise == *error {
                    noise -= noise.signum();
                }
                *error = noise.wrapping_sub(correction);
            } else {
                *error = correction.wrapping_neg();
            }
            *exact = exact.wrapping_sub(noise);
        }
    }
}
