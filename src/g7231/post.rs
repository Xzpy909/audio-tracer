//! Filters that make the sound clearer.

use super::{limited, rounded, FRAME, ORDER, PART, PAST};

/// A part that is similar to the current one, from before or after it.
#[derive(Clone, Copy, Default)]
struct Similar {
    /// The product of both parts.
    product: i64,
    energy: i64,
    /// 0 if there is none.
    start: usize,
}

/// Makes the repetitions in a part of a packet stronger.
pub fn clearer(
    input: &[i16; PAST + FRAME],
    part: usize,
    pitch: usize,
    is_high: bool,
) -> [i16; PART] {
    let start = PAST + part * PART;
    let sound: [i16; PART] = *input[start..].first_chunk().unwrap();

    // The standard rounds at all the places where this does
    let loudest = loudest(input);
    let quiet = input.map(|x| x >> 4u32.saturating_sub(loudest.leading_zeros()));
    let own = &quiet[start..start + PART];
    let pick = |is_before: bool| {
        let mut best = Similar::default();
        for distance in pitch - 3..=pitch + 3 {
            let start = if is_before { start - distance } else { start + distance };
            let Some(other) = quiet.get(start..start + PART) else { continue };
            let product = product(own, other);
            if product > best.product {
                best = Similar { product, energy: 0, start };
            }
        }
        let other = &quiet[best.start..][..PART];
        best.energy = if best.start > 0 { product(other, other) } else { 0 };
        best
    };
    let (mut after, mut before, mut own) = (pick(false), pick(true), product(own, own));

    // All products get the same shift so that the largest one has 15 bits
    let values =
        [&mut own, &mut after.product, &mut after.energy, &mut before.product, &mut before.energy];
    let largest = values.iter().map(|x| **x).max().unwrap();
    for value in values {
        *value = with_15_bits(*value, largest).0;
    }
    let half = 1 << 14;
    let multiplied = |a: i64, b: i64| (a * b + half) >> 15;
    let square = |x: i64| multiplied(x, x);
    let is_before = after.start == 0
        || before.start > 0
            && square(before.product) * after.energy > square(after.product) * before.energy;
    let best = if is_before { before } else { after };
    if best.start == 0 || square(best.product) * 4 <= multiplied(best.energy, own) {
        return sound;
    }

    let factor = match best.product >= best.energy {
        true => 32767,
        false => (best.product << 15) / best.energy,
    };
    let factor = (factor * if is_high { 6144 } else { 8192 }) >> 15;
    let total = 2 * factor * best.product + ((factor * factor) >> 15) * best.energy + half;
    // The result is as loud as before
    let scale = (own << 15) / (own + (total >> 15));
    let scale = 2 * ((scale as f64 / 32768.0).sqrt() * 16384.0) as i64;
    let factor = (factor * scale) >> 15;
    std::array::from_fn(|i| {
        let sum = i64::from(sound[i]) * scale + i64::from(input[best.start + i]) * factor;
        limited(((sum + half) >> 15) as i32)
    })
}

/// A filter that makes the peaks of the spectrum stronger.
#[derive(Clone, Debug)]
pub struct PostFilter {
    before: [i16; ORDER],
    after: [i16; ORDER],
    tilt: i16,
    gain: i16,
}

impl PostFilter {
    pub fn new() -> Self {
        PostFilter { before: [0; ORDER], after: [0; ORDER], tilt: 0, gain: 1 << 12 }
    }

    /// Changes a part, which has half the usual loudness before.
    pub fn run(&mut self, filter: &[i16; ORDER], sound: &mut [i16; PART]) {
        let shift = 4u32.saturating_sub(loudest(sound).leading_zeros());
        let quiet = sound.map(|x| x >> shift);
        let energy = product(&quiet, &quiet);
        let tilt = if energy > 0 {
            let upper = energy.checked_ilog2().unwrap().saturating_sub(14);
            (-product(&quiet[1..], &quiet) << 15).div_euclid(energy >> upper << upper)
        } else {
            0
        };
        let tilt = tilt.clamp(-32767, 32767) as i32;
        self.tilt = ((i32::from(self.tilt) * 3 + tilt) >> 2) as i16;
        let tilt = (i32::from(self.tilt) >> 2) & !3;

        let widened = |width: f64| -> [i32; ORDER] {
            std::array::from_fn(|i| {
                let factor = (32768.0 * width.powi(i as i32 + 1)).round() as i32;
                (i32::from(filter[i]) * factor + (1 << 14)) >> 15
            })
        };
        let (zeros, poles) = (widened(0.65), widened(0.75));
        let sum = |factors: &[i32; ORDER], past: &[i16; ORDER]| {
            factors.iter().zip(past).map(|(a, &b)| i64::from(a * i32::from(b))).sum::<i64>()
        };
        for sample in sound.iter_mut() {
            let new = sum(&poles, &self.after) - sum(&zeros, &self.before);
            let new = (i64::from(*sample) << 13) + new;
            let new = (8 * new).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
            let last = i32::from(self.after[0]);
            self.before.copy_within(..ORDER - 1, 1);
            self.before[0] = *sample;
            self.after.copy_within(..ORDER - 1, 1);
            self.after[0] = rounded(new);
            *sample = rounded(new.saturating_add(2 * tilt * last));
        }

        // The sound gets twice as loud as before the filter
        let quiet = sound.map(|x| x >> 2);
        let new = (2 * product(&quiet, &quiet)).min(i32::MAX.into());
        let target = ratio((energy << (2 * shift)) >> 3, new);
        for sample in sound.iter_mut() {
            self.gain = rounded((15 * i32::from(self.gain) + target) << 12);
            let gain = i32::from(self.gain);
            *sample = rounded((i32::from(*sample) * (gain + (gain >> 4))).saturating_mul(32));
        }
    }
}

fn loudest(sound: &[i16]) -> u16 {
    sound.iter().map(|x| x.unsigned_abs()).max().unwrap()
}

fn product(a: &[i16], b: &[i16]) -> i64 {
    a.iter().zip(b).map(|(&a, &b)| i64::from(a) * i64::from(b)).sum()
}

/// Shifts a number in the way that gives another one 15 bits. Also gives the bits of that one.
fn with_15_bits(value: i64, other: i64) -> (i64, i32) {
    let size = 64 - other.leading_zeros() as i32;
    (if size > 15 { value >> (size - 15) } else { value << (15 - size) }, size)
}

/// The square root of a fraction with 12 bits after the point.
fn ratio(a: i64, b: i64) -> i32 {
    if a == 0 || b == 0 {
        return 1 << 12;
    }
    let ((a, size_a), (b, size_b)) = (with_15_bits(a, a), with_15_bits(b, b));
    let ratio = ((a << 15) / b) as f64 * 2f64.powi(size_a - size_b - 15);
    2 * (ratio.sqrt() * 2048.0).min(16383.0) as i32
}
