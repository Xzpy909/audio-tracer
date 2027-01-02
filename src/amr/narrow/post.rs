//! Filters that hide the faults of the decoded sound.

use super::{synthesize, FILTER, ORDER, PACKET, PART, R1020};
use crate::amr::fixed::*;

#[derive(Clone, Debug)]
pub struct PostFilter {
    /// The end of the last packet, before and after the filter.
    input: [i16; ORDER],
    output: [i16; ORDER],
    /// The last sample before the high notes were raised.
    last: i16,
    gain: i16,
    /// The last two samples before and after the filter against humming.
    hum_input: [i16; 2],
    hum_output: [i32; 2],
}

/// 0.7, 0.75 and 0.55 to the power of 1 to 10.
const SEVEN: [i16; ORDER] = [22938, 16057, 11240, 7868, 5508, 3856, 2699, 1889, 1322, 925];
const SEVEN_AND_HALF: [i16; ORDER] =
    [24576, 18432, 13824, 10368, 7776, 5832, 4374, 3281, 2461, 1846];
const FIVE_AND_HALF: [i16; ORDER] = [18022, 9912, 5451, 2998, 1649, 907, 499, 274, 151, 83];

impl PostFilter {
    pub fn new() -> Self {
        PostFilter {
            input: [0; ORDER],
            output: [0; ORDER],
            last: 0,
            gain: 4096,
            hum_input: [0; 2],
            hum_output: [0; 2],
        }
    }

    pub fn apply(
        &mut self,
        rate: usize,
        samples: &mut [i16; PACKET],
        filters: &[[i16; FILTER]; 4],
    ) {
        for (part, filter) in samples.chunks_exact_mut(PART).zip(filters) {
            self.sharpen(rate, part, filter);
        }
        self.remove_hum(samples);
    }

    /// Makes the valleys between the strong notes deeper.
    fn sharpen(&mut self, rate: usize, part: &mut [i16], filter: &[i16; FILTER]) {
        let factors = if rate >= R1020 { [SEVEN, SEVEN_AND_HALF] } else { [FIVE_AND_HALF, SEVEN] };
        let [weaker, stronger] = factors.map(|factors| -> [i16; FILTER] {
            std::array::from_fn(|i| match i {
                0 => filter[0],
                i => round(wide(filter[i], factors[i - 1])),
            })
        });

        let mut input = [0; ORDER + PART];
        input[..ORDER].copy_from_slice(&self.input);
        input[ORDER..].copy_from_slice(part);
        self.input.copy_from_slice(&input[PART..]);
        let mut rest: [i16; PART] = std::array::from_fn(|i| {
            let sum = (weaker.iter().zip(input[i..=i + ORDER].iter().rev()))
                .fold(0, |sum, (&factor, &sample)| mac(sum, factor, sample));
            round(shift(sum, 3))
        });

        // Both filters together make the sound dull, which is undone here.
        let mut pulse = [0; 22];
        pulse[..FILTER].copy_from_slice(&weaker);
        let mut response = [0; 22];
        synthesize(&stronger, &pulse, &mut response, &[0; ORDER]);
        let likeness = |distance: usize| {
            let pairs = response.iter().zip(&response[distance..]);
            (pairs.fold(0, |sum, (&a, &b)| mac(sum, a, b)) >> 16) as i16
        };
        let tilt = match likeness(1) {
            ..=0 => 0,
            next => div(mul(next, 26214), likeness(0)),
        };
        for sample in &mut rest {
            let last = std::mem::replace(&mut self.last, *sample);
            *sample = sample.saturating_sub(mul(tilt, last));
        }

        synthesize(&stronger, &rest, part, &self.output);
        self.output.copy_from_slice(&part[PART - ORDER..]);

        // The loudness stays the same.
        let Some(target) = gain(&input[ORDER..], part) else {
            self.gain = 0;
            return;
        };
        let target = mul(target, 3276);
        for sample in part {
            self.gain = mul(self.gain, 29491).saturating_add(target);
            *sample = (shift(wide(*sample, self.gain), 3) >> 16) as i16;
        }
    }

    /// Removes everything below 60 Hz, and makes the sound twice as loud.
    fn remove_hum(&mut self, samples: &mut [i16; PACKET]) {
        for sample in samples {
            let [x1, x2] = self.hum_input;
            self.hum_input = [*sample, x1];
            let x = (i32::from(*sample) - 2 * i32::from(x1) + i32::from(x2)) * 7699;
            let [y1, y2] = self.hum_output;
            let old = |y: i32, factor: i64| ((i64::from(y) * factor) >> 15) as i32;
            let sum = old(y1, 15836).wrapping_add(old(y2, -7667)).wrapping_add(x);
            let y = shift(sum, 3);
            self.hum_output = [y >> 1, y1];
            *sample = round(shift(y, 1));
        }
    }
}

/// How much louder the new sound has to be to sound like the old, if there is any.
fn gain(old: &[i16], new: &[i16]) -> Option<i16> {
    let loudness = |samples: &[i16]| match energy(samples) {
        i32::MAX => samples.iter().fold(0, |sum, &x| mac(sum, x >> 2, x >> 2)),
        sum => sum >> 4,
    };
    let new = loudness(new);
    if new == 0 {
        return None;
    }
    let old = loudness(old);
    if old == 0 {
        return Some(0);
    }
    let (new_room, old_room) = (room(new) - 1, room(old));
    let ratio = div(round(shift(new, new_room)), round(shift(old, old_room)));
    let ratio = shift(shift(ratio.into(), 7), old_room - new_room);
    let room = room(ratio);
    let (root, exponent) = inverse_root(ratio << room, 31 - room);
    Some(round(shift(shift(root, exponent - 1), 9)))
}

/// Gives new sound the loudness of the old.
pub fn keep_loudness(old: &[i16], new: &mut [i16]) {
    if let Some(gain) = gain(old, new) {
        for sample in new {
            *sample = (shift(wide(*sample, gain), 3) >> 16) as i16;
        }
    }
}
