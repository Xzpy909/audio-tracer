//! Joins the bands of a channel, and makes the low frequency channel from its few samples.

use super::number::{Number, FULL};
use super::tables::{EXACT_FILTER, FILTER, LOW_FILTER_128, LOW_FILTER_64};
use crate::dct::Dct4;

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
    fn size(&self) -> usize {
        BANDS
    }

    /// Makes samples from one sample of each band.
    fn join_bands(
        &mut self,
        history: &mut Self::History,
        is_exact: bool,
        bands: &[Self::Sample; BANDS],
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
    dct: Dct4,
    exact: Vec<f32>,
    normal: Vec<f32>,
}

impl FloatFilter {
    pub fn new() -> Self {
        // This also brings full loudness to 1.
        let scaled = |half: &[i32]| whole_filter(half).map(|factor| factor as f32 / FULL).collect();
        FloatFilter { dct: Dct4::new(BANDS), exact: scaled(&EXACT_FILTER), normal: scaled(&FILTER) }
    }
}

/// The samples of a channel that the filter still needs.
#[derive(Clone, Debug)]
pub(super) struct History {
    blocks: [[f32; BANDS]; BLOCKS],
    /// Where the newest block is. The older ones come after it.
    newest: usize,
}

impl Default for History {
    fn default() -> Self {
        History { blocks: [[0.0; BANDS]; BLOCKS], newest: 0 }
    }
}

impl Filter for FloatFilter {
    type Sample = f32;
    type History = History;

    fn join_bands(
        &mut self,
        history: &mut History,
        is_exact: bool,
        bands: &[f32; BANDS],
        output: &mut Vec<f32>,
    ) {
        let filter = if is_exact { &self.exact } else { &self.normal };
        history.newest = (history.newest + BLOCKS - 1) % BLOCKS;
        let newest = history.newest;
        history.blocks[newest] = *bands;
        self.dct.run(&mut history.blocks[newest]);

        let mut sums = [0.0; BANDS];
        for (age, filter) in filter.chunks_exact(BANDS).enumerate() {
            let block = &history.blocks[(newest + age) % BLOCKS];
            let pairs = block.iter().zip(block.iter().rev());
            let lines = sums.iter_mut().zip(filter).zip(pairs);
            if age % 2 == 0 {
                lines.for_each(|((sum, factor), (a, b))| *sum += factor * (a - b));
            } else {
                lines.for_each(|((sum, factor), (a, b))| *sum -= factor * (a + b));
            }
        }
        output.extend(sums);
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
        output.extend((0..step).map(|i| {
            let factors = filter[i..].iter().step_by(step);
            factors.zip(history.iter()).map(|(factor, sample)| factor * sample).sum::<f32>()
        }));
    }
}

/// Gives both halves of a filter.
pub(super) fn whole_filter(half: &[i32]) -> impl Iterator<Item = i32> + '_ {
    half.iter().copied().chain(half.iter().rev().map(|factor| -factor))
}
