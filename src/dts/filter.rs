//! Joins the bands of a channel, and makes the low frequency channel from its few samples.

use super::number::{Number, FULL};
use super::tables::{EXACT_FILTER, FILTER, LOW_FILTER_128, LOW_FILTER_64, WIDE_FILTER};
use crate::dct::Dct4;
use std::f32::consts::SQRT_2;

/// How many bands there are. The filter mostly makes this many samples at once.
pub(super) const BANDS: usize = 32;

/// How many blocks of samples the filter needs from before.
const BLOCKS: usize = 16;

/// Makes the samples of a channel from its bands.
pub(super) trait Filter {
    /// The numbers it works with.
    type Sample: Number;
    /// What it needs from the samples before.
    type History: Clone + Default;

    /// How many samples it makes from one sample of each band.
    fn size(&self) -> usize;

    /// Sets whether it makes twice as many samples as normal.
    fn set_wide(&mut self, is_wide: bool);

    /// Makes samples from one sample of each band. There can be twice as many bands if it is wide.
    fn join_bands(
        &mut self,
        history: &mut Self::History,
        is_exact: bool,
        bands: &[Self::Sample],
        output: &mut Vec<Self::Sample>,
    );

    /// Makes samples for low frequencies from the newest one and the ones before. `step` says how
    /// many of the normal samples it stands for.
    fn stretch_low(
        &mut self,
        history: &mut LowHistory<Self::Sample>,
        newest: Self::Sample,
        step: usize,
        output: &mut Vec<Self::Sample>,
    );
}

/// The last samples for low frequencies, from the newest one on.
pub(super) type LowHistory<N> = [N; 8];

/// A filter with floating point.
#[derive(Clone, Debug)]
pub(super) struct FloatFilter {
    is_wide: bool,
    dct: Dct4,
    wide_dct: Dct4,
    wide: Vec<f32>,
    /// The last sample for low frequencies, if it is wide.
    last_low: f32,
    exact: Vec<f32>,
    normal: Vec<f32>,
}

impl FloatFilter {
    pub fn new() -> Self {
        // This also brings full loudness to 1.
        let scaled = |half: &[i32]| -> Vec<f32> {
            whole_filter(half).map(|factor| factor as f32 / FULL).collect()
        };
        FloatFilter {
            is_wide: false,
            dct: Dct4::new(BANDS),
            wide_dct: Dct4::new(2 * BANDS),
            exact: scaled(&EXACT_FILTER),
            normal: scaled(&FILTER),
            wide: scaled(&WIDE_FILTER).iter().map(|factor: &f32| factor * SQRT_2).collect(),
            last_low: 0.0,
        }
    }
}

/// The samples of a channel that the filter still needs.
#[derive(Clone, Debug)]
pub(super) struct History {
    blocks: [[f32; 2 * BANDS]; BLOCKS],
    /// Where the newest block is. The older ones come after it.
    newest: usize,
}

impl Default for History {
    fn default() -> Self {
        History { blocks: [[0.0; 2 * BANDS]; BLOCKS], newest: 0 }
    }
}

impl Filter for FloatFilter {
    type Sample = f32;
    type History = History;

    fn size(&self) -> usize {
        if self.is_wide {
            2 * BANDS
        } else {
            BANDS
        }
    }

    fn set_wide(&mut self, is_wide: bool) {
        self.is_wide = is_wide;
        self.last_low = 0.0;
    }

    fn join_bands(
        &mut self,
        history: &mut History,
        is_exact: bool,
        bands: &[f32],
        output: &mut Vec<f32>,
    ) {
        let size = self.size();
        let (filter, dct) = match is_exact {
            _ if self.is_wide => (&self.wide, &mut self.wide_dct),
            true => (&self.exact, &mut self.dct),
            false => (&self.normal, &mut self.dct),
        };
        history.newest = (history.newest + BLOCKS - 1) % BLOCKS;
        let newest = history.newest;
        let block = &mut history.blocks[newest][..size];
        block.fill(0.0);
        block.iter_mut().zip(bands).for_each(|(to, &band)| *to = band);
        dct.run(block);

        let mut sums = [0.0; 2 * BANDS];
        let sums = &mut sums[..size];
        for (age, filter) in filter.chunks_exact(size).enumerate() {
            let block = &history.blocks[(newest + age) % BLOCKS][..size];
            let pairs = block.iter().zip(block.iter().rev());
            let lines = sums.iter_mut().zip(filter).zip(pairs);
            if age % 2 == 0 {
                lines.for_each(|((sum, factor), (a, b))| *sum += factor * (a - b));
            } else {
                lines.for_each(|((sum, factor), (a, b))| *sum -= factor * (a + b));
            }
        }
        output.extend_from_slice(sums);
    }

    fn stretch_low(
        &mut self,
        history: &mut LowHistory<f32>,
        newest: f32,
        step: usize,
        output: &mut Vec<f32>,
    ) {
        let filter = if step == 64 { &LOW_FILTER_64 } else { &LOW_FILTER_128 };
        history.rotate_right(1);
        history[0] = newest;
        for i in 0..step {
            let factors = filter[i..].iter().step_by(step);
            let sample = factors.zip(history.iter()).map(|(a, b)| a * b).sum();
            if self.is_wide {
                // Two samples between this one and the last one
                output.push(0.25 * sample + 0.75 * self.last_low);
                output.push(0.75 * sample + 0.25 * self.last_low);
                self.last_low = sample;
            } else {
                output.push(sample);
            }
        }
    }
}

/// Gives both halves of a filter.
pub(super) fn whole_filter(half: &[i32]) -> impl Iterator<Item = i32> + '_ {
    half.iter().copied().chain(half.iter().rev().map(|factor| -factor))
}
