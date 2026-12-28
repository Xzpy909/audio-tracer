//! Joins the bands of a channel, and makes the low frequency channel from its few samples.

use super::tables::{EXACT_FILTER, FILTER, LOW_FILTER_128, LOW_FILTER_64};
use crate::dct::Dct4;

/// How many bands there are. The filter makes this many samples at once.
pub(super) const BANDS: usize = 32;

/// How many blocks of samples the filter needs from before.
const BLOCKS: usize = 16;

/// The samples of a channel that the filter still needs.
#[derive(Clone)]
pub(super) struct History {
    blocks: [[f32; BANDS]; BLOCKS],
    /// Where the newest block is. The older ones come after it.
    newest: usize,
}

impl History {
    pub fn new() -> Self {
        History { blocks: [[0.0; BANDS]; BLOCKS], newest: 0 }
    }
}

/// Makes 32 samples from one sample of each band.
pub(super) fn join_bands(
    dct: &mut Dct4,
    history: &mut History,
    is_exact: bool,
    bands: [f32; BANDS],
    output: &mut Vec<f32>,
) {
    let filter = if is_exact { &EXACT_FILTER } else { &FILTER };
    history.newest = (history.newest + BLOCKS - 1) % BLOCKS;
    let newest = history.newest;
    history.blocks[newest] = bands;
    dct.run(&mut history.blocks[newest]);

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
    output.extend(sums.iter().map(|sum| sum * GAIN));
}

/// What brings full loudness to 1: 2 to the power of 5.5.
const GAIN: f32 = 32.0 * std::f32::consts::SQRT_2;

/// The last samples for low frequencies, from the newest one on.
pub(super) type LowHistory = [f32; 8];

/// Makes `step` samples for low frequencies from the newest one and the ones before.
pub(super) fn stretch_low(
    history: &mut LowHistory,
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
