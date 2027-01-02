//! Joins the bands of a channel with whole numbers.
//!
//! Each step rounds as the standard says, as lossless DTS needs exactly the same samples as its
//! encoder had.

use super::filter::{whole_filter, Filter, LowHistory, BANDS};
use super::number::{limit, shift_round};
use super::tables::{EXACT_FILTER, FILTER, WHOLE_LOW_FILTER_64, WIDE_FILTER};
use std::f64::consts::PI;

/// The most samples that the bands give at a time.
const MOST: usize = 2 * BANDS;

/// Joins bands with whole numbers.
#[derive(Clone, Debug)]
pub(super) struct ExactFilter {
    /// Whether to make twice as many samples as normal. Then the upper half of the sound is empty,
    /// and the lossless part fills it.
    pub is_wide: bool,
    /// Factors for the cosine transforms of 8 values, in steps of 1/2^23.
    odd: [[i64; 8]; 8],
    even: [[i64; 8]; 8],
    /// The factors for the samples, in steps of 1/2^21.
    exact: Vec<i64>,
    normal: Vec<i64>,
    wide: Vec<i64>,
    /// The factors for low frequencies, in steps of 1/2^23.
    low: Vec<i64>,
    /// The last sample for low frequencies.
    last_low: i32,
}

/// What a channel needs from before.
#[derive(Clone, Debug)]
pub(super) struct ExactHistory {
    blocks: [[i32; MOST]; 16],
    newest: usize,
    /// The sums from the blocks before the last one, which are rounded on their own.
    sums: [i32; MOST],
}

impl Default for ExactHistory {
    fn default() -> Self {
        ExactHistory { blocks: [[0; MOST]; 16], newest: 0, sums: [0; MOST] }
    }
}

/// Factors of the transform in steps of 1/2^23: 1/2 divided by the cosine of 1/32, 3/32, ... of half
/// a circle. The next ones have steps of 1/64 and 1/128. Some of them are rounded less well than
/// they could be, but the encoder has the same.
const HALF_16: [i64; 8] =
    [4214598, 4383036, 4755871, 5425934, 6611520, 8897610, 14448934, 42791536];

const WHOLE_16: [i64; 16] = [
    4199362, 4240198, 4323885, 4454708, 4639772, 4890013, 5221943, 5660703, -6245623, -7040975,
    -8158494, -9809974, -12450076, -17261920, -28585092, -85479984,
];

const WHOLE_32: [i64; 32] = [
    4195568, 4205700, 4226086, 4256977, 4298755, 4351949, 4417251, 4495537, 4587901, 4695690,
    4820557, 4964534, 5130115, 5320382, 5539164, 5791261, -6082752, -6421430, -6817439, -7284203,
    -7839855, -8509474, -9328732, -10350140, -11654242, -13371208, -15725922, -19143224, -24533560,
    -34264200, -57015280, -170908480,
];

/// The same as the last ones, but with 1/8 in the place of 1/2.
const LAST_32: [i64; 32] = [
    1048892, 1051425, 1056522, 1064244, 1074689, 1087987, 1104313, 1123884, 1146975, 1173922,
    1205139, 1241133, 1282529, 1330095, 1384791, 1447815, -1520688, -1605358, -1704360, -1821051,
    -1959964, -2127368, -2332183, -2587535, -2913561, -3342802, -3931480, -4785806, -6133390,
    -8566050, -14253820, -42727120,
];

/// With steps of 1/256, and 1/8 divided by the square root of 2.
const LAST_64: [i64; 64] = [
    741511, 741958, 742853, 744199, 746001, 748262, 750992, 754197, 757888, 762077, 766777, 772003,
    777772, 784105, 791021, 798546, 806707, 815532, 825054, 835311, 846342, 858193, 870912, 884554,
    899181, 914860, 931667, 949686, 969011, 989747, 1012012, 1035941, -1061684, -1089412, -1119320,
    -1151629, -1186595, -1224511, -1265719, -1310613, -1359657, -1413400, -1472490, -1537703,
    -1609974, -1690442, -1780506, -1881904, -1996824, -2128058, -2279225, -2455101, -2662128,
    -2909200, -3208956, -3579983, -4050785, -4667404, -5509372, -6726913, -8641940, -12091426,
    -20144284, -60420720,
];

const ONE: f64 = (1 << 23) as f64;

impl ExactFilter {
    pub fn new() -> Self {
        let cos = |i: usize, size: f64| (i as f64 * PI / size).cos();
        let whole = |value: f64| (value * ONE).round() as i64;
        // The transform here has other signs than its definition.
        let signed = |half: &[i32], size: usize, scale: i64| {
            let factors = whole_filter(half).enumerate().map(|(i, factor)| {
                let is_other = i / size % 2 == 1 || i % size >= size / 2;
                scale * i64::from(if is_other { -factor } else { factor })
            });
            factors.collect()
        };
        let half = WHOLE_LOW_FILTER_64.iter();
        let low = half.clone().chain(half.rev()).copied();
        ExactFilter {
            is_wide: false,
            odd: std::array::from_fn(|i| {
                std::array::from_fn(|j| whole(cos((2 * i + 1) * (2 * j + 1), 32.0)))
            }),
            even: std::array::from_fn(|i| {
                std::array::from_fn(|j| whole(cos((2 * i + 1) * j, 16.0)))
            }),
            exact: signed(&EXACT_FILTER, BANDS, 1),
            normal: signed(&FILTER, BANDS, 1),
            wide: signed(&WIDE_FILTER, MOST, 2),
            low: low.map(i64::from).collect(),
            last_low: 0,
        }
    }

    /// The cosine transform of the bands.
    fn transform(&self, bands: &[i32]) -> [i32; MOST] {
        let loudness: u64 = bands.iter().map(|band| u64::from(band.unsigned_abs())).sum();
        let shift = if loudness > 0x40_0000 { 2 } else { 0 };
        let mut all = [0; MOST];
        for (value, &band) in all.iter_mut().zip(bands) {
            *value = shift_round(i64::from(band), shift) as i32;
        }
        let values = &mut all[..self.size()];

        // It is split in halves until there are only transforms of 8 values.
        let mut size = values.len();
        while size > 8 {
            for (i, part) in values.chunks_exact_mut(size).enumerate() {
                split(part, i == 0);
            }
            values.iter_mut().for_each(|value| *value = limit((*value).into()));
            size /= 2;
        }
        for (i, part) in values.chunks_exact_mut(8).enumerate() {
            let factors = if i == 0 { &self.odd } else { &self.even };
            let input: [i32; 8] = std::array::from_fn(|i| part[i]);
            for (output, factors) in part.iter_mut().zip(factors) {
                let products = input.iter().zip(factors).map(|(&a, &b)| i64::from(a) * b);
                *output = limit(shift_round(products.sum(), 23));
            }
        }
        while size < values.len() {
            size *= 2;
            let factors: &[i64] = match (size, size == values.len()) {
                (16, _) => &WHOLE_16,
                (32, false) => &WHOLE_32,
                (32, true) => &LAST_32,
                _ => &LAST_64,
            };
            for (i, part) in values.chunks_exact_mut(size).enumerate() {
                match i {
                    0 => join_first(part, factors),
                    _ if size == 16 => join_other(part, &HALF_16),
                    _ => join_other(part, &WHOLE_16.map(i64::abs)),
                }
            }
            if size < values.len() {
                values.iter_mut().for_each(|value| *value = limit((*value).into()));
            }
        }

        values.iter_mut().for_each(|value| *value = limit(i64::from(*value) << shift));
        let (first, second) = values.split_at_mut(size / 2);
        second.reverse();
        for (a, b) in first.iter_mut().zip(second) {
            (*a, *b) = (limit((*a - *b).into()), limit((*a + *b).into()));
        }
        all
    }
}

impl Filter for ExactFilter {
    type Sample = i32;
    type History = ExactHistory;

    fn set_wide(&mut self, is_wide: bool) {
        self.is_wide = is_wide;
    }

    fn size(&self) -> usize {
        if self.is_wide {
            MOST
        } else {
            BANDS
        }
    }

    fn join_bands(
        &mut self,
        history: &mut ExactHistory,
        is_exact: bool,
        bands: &[i32],
        output: &mut Vec<i32>,
    ) {
        let size = self.size();
        let filter = match is_exact {
            _ if self.is_wide => &self.wide,
            true => &self.exact,
            false => &self.normal,
        };
        history.newest = (history.newest + 15) % 16;
        let newest = history.newest;
        history.blocks[newest] = self.transform(bands);
        let mut sums = history.sums.map(|sum| i64::from(sum) << 21);
        let mut next = [0i64; MOST];
        for (age, filter) in filter.chunks_exact(size).enumerate() {
            let block = &history.blocks[(newest + age / 2 * 2) % 16][..size];
            let sums = if age % 2 == 0 { &mut sums } else { &mut next };
            // The second half of the samples has the same values backwards.
            let half = if age % 2 == 0 { &block[..size / 2] } else { &block[size / 2..] };
            let values = half.iter().chain(half.iter().rev());
            for ((sum, factor), &value) in sums.iter_mut().zip(filter).zip(values) {
                *sum += factor * i64::from(value);
            }
        }
        output.extend(sums[..size].iter().map(|&sum| limit(shift_round(sum, 21))));
        history.sums = next.map(|sum| shift_round(sum, 21) as i32);
    }

    fn stretch_low(
        &mut self,
        history: &mut LowHistory<i32>,
        newest: i32,
        step: usize,
        output: &mut Vec<i32>,
    ) {
        history.rotate_right(1);
        history[0] = newest;
        for i in 0..step {
            let factors = self.low[i..].iter().step_by(step);
            let products = factors.zip(history.iter()).map(|(a, &b)| a * i64::from(b));
            let sample = limit(shift_round(products.sum(), 23));
            if self.is_wide {
                // Two samples between this one and the last one, with about 1/4 and 3/4 of it
                let (new, last) = (i64::from(sample), i64::from(self.last_low));
                output.push(limit(shift_round(2097471 * new + 6291137 * last, 23)));
                output.push(limit(shift_round(6291137 * new + 2097471 * last, 23)));
                self.last_low = sample;
            } else {
                output.push(sample);
            }
        }
    }
}

/// Splits a transform into two of half the size. The first half gets the values for the first one.
fn split(values: &mut [i32], is_first: bool) {
    let mut copy = [0; MOST];
    let copy = &mut copy[..values.len()];
    copy.copy_from_slice(values);
    let (even, odd) = values.split_at_mut(copy.len() / 2);
    for (i, (a, b)) in even.iter_mut().zip(odd).enumerate() {
        let before = if i > 0 { copy[2 * i - 1] } else { 0 };
        if is_first {
            *a = copy[2 * i] + copy[2 * i + 1];
            *b = copy[2 * i] + before;
        } else {
            *a = copy[2 * i];
            *b = copy[2 * i + 1] + before;
        }
    }
}

/// Joins the results of the first two transforms. The second half of the values comes backwards.
fn join_first(values: &mut [i32], factors: &[i64]) {
    let mut copy = [0; MOST];
    let copy = &mut copy[..values.len()];
    copy.copy_from_slice(values);
    let (first, second) = copy.split_at(values.len() / 2);
    for (i, (&a, &b)) in first.iter().zip(second).enumerate() {
        let (a, b) = (i64::from(a), i64::from(b));
        let j = values.len() - 1 - i;
        values[i] = shift_round(factors[i] * (a + b), 23) as i32;
        values[j] = shift_round(factors[j] * (a - b), 23) as i32;
    }
}

/// The same for two others.
fn join_other(values: &mut [i32], factors: &[i64]) {
    let mut copy = [0; MOST];
    let copy = &mut copy[..values.len()];
    copy.copy_from_slice(values);
    let (first, second) = copy.split_at(values.len() / 2);
    for (i, (&a, &b)) in first.iter().zip(second).enumerate() {
        let b = shift_round(factors[i] * i64::from(b), 23) as i32;
        values[i] = a + b;
        values[values.len() - 1 - i] = a - b;
    }
}
