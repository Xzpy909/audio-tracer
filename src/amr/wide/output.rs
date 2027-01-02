//! Turns the decoded sound with 12.8 kHz into the sound that is heard, and adds the highest notes.

use super::lines::{self, Filter, Lines};
use super::tables::{BELOW_7K, BETWEEN_UP, FROM_6K_TO_7K, HIGH_GAINS};
use super::{eighth, loudness, random, HIGH_PART, ORDER, ORDER_HIGH, PART};
use crate::amr::fixed::*;

#[derive(Clone, Debug)]
pub struct Output {
    /// The last output of the filter: the upper 16 bits, and 12 bits below.
    last: [i16; ORDER],
    last_low: [i16; ORDER],
    /// The last sample before the lowest notes are removed.
    dull: i16,
    hum: TwoSteps,
    /// Only the notes above 400 Hz tell how loud the highest notes are.
    low_notes: TwoSteps,
    /// The last samples with 12.8 kHz.
    slow: [i16; 24],
    random: i16,
    high: [i16; ORDER_HIGH],
    high_band: [i16; 30],
    high_end: [i16; 30],
}

/// The last two samples before and after a filter.
#[derive(Clone, Debug, Default)]
struct TwoSteps {
    input: [i16; 2],
    output: [i32; 2],
}

/// What a part needs besides its sound.
pub struct Part<'a> {
    pub filter: &'a Filter,
    /// How far the sound is shifted to the left.
    pub left: i32,
    /// The lines for the highest notes. Only 6.6 kbit/s has them.
    pub lines: Option<Lines>,
    /// The gain of the highest notes, if it is stored.
    pub gain: Option<usize>,
    /// Whether nobody spoke in the last packet.
    pub silent: bool,
    /// Whether the bitrate is the highest one.
    pub highest: bool,
}

impl Output {
    pub fn new() -> Self {
        Output {
            last: [0; ORDER],
            last_low: [0; ORDER],
            dull: 0,
            hum: TwoSteps::default(),
            low_notes: TwoSteps::default(),
            slow: [0; 24],
            random: 21845,
            high: [0; ORDER_HIGH],
            high_band: [0; 30],
            high_end: [0; 30],
        }
    }

    pub fn apply(&mut self, part: &Part, sound: &[i16; PART]) -> [i16; HIGH_PART] {
        let samples = self.synthesize(part.filter, part.left, sound).map(|(high, low)| {
            let sum = shift(mac(i32::from(high) << 16, low, 8), 3);
            let sum = i64::from(sum) + 2 * i64::from(self.dull) * 11141;
            self.dull = ((2 * sum + 0x8000) >> 16).clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            self.hum.remove_hum(self.dull)
        });
        let without_low = samples.map(|sample| self.low_notes.remove_low_notes(sample));
        let output = self.speed_up(&samples);
        let high = self.highest_notes(part, sound, &without_low);
        std::array::from_fn(|i| output[i].saturating_add(high[i]))
    }

    /// Gives the sound the shape of the mouth, with 28 bits.
    fn synthesize(
        &mut self,
        filter: &Filter,
        left: i32,
        sound: &[i16; PART],
    ) -> [(i16, i16); PART] {
        let room = room16(filter[0]) + 1;
        let first = shift16(filter[0], -(4 + left));
        let sum = |sum: i32, last: &[i16; ORDER]| {
            filter[1..].iter().zip(last).fold(sum, |sum, (&factor, &last)| msu(sum, last, factor))
        };
        sound.map(|sample| {
            let low = sum(0, &self.last_low) >> 12;
            let all = shift(sum(mac(low, sample, first), &self.last), room);
            let high = (all >> 16) as i16;
            let low = msu(all >> 4, high, 2048) as i16;
            self.last.rotate_right(1);
            self.last[0] = high;
            self.last_low.rotate_right(1);
            self.last_low[0] = low;
            (high, low)
        })
    }

    /// Makes 16 kHz from 12.8 kHz: five samples from four.
    fn speed_up(&mut self, samples: &[i16; PART]) -> [i16; HIGH_PART] {
        let mut all = [0; 24 + PART];
        all[..24].copy_from_slice(&self.slow);
        all[24..].copy_from_slice(samples);
        self.slow.copy_from_slice(&all[PART..]);
        std::array::from_fn(|i| {
            let (group, place) = (i / 5 * 4, i % 5);
            if place == 0 {
                return all[12 + group];
            }
            let pairs = BETWEEN_UP[place - 1].iter().zip(&all[group + place..]);
            let sum = pairs.fold(0x2000i32, |sum, (&factor, &sample)| {
                sum.wrapping_add(i32::from(factor) * i32::from(sample))
            });
            (shift(sum, 2) >> 16) as i16
        })
    }

    /// The notes above 6 kHz are made up from noise.
    fn highest_notes(
        &mut self,
        part: &Part,
        sound: &[i16; PART],
        without_low: &[i16; PART],
    ) -> [i16; HIGH_PART] {
        let noise: [i16; HIGH_PART] = std::array::from_fn(|_| random(&mut self.random) >> 3);
        let sound = sound.map(eighth);
        // The noise gets the loudness of the sound.
        let (target, target_exponent) = loudness(&sound);
        let (now, mut exponent) = loudness(&noise);
        let (target, mut now) = ((target >> 16) as i16, (now >> 16) as i16);
        if now > target {
            now >>= 1;
            exponent += 1;
        }
        let ratio = i32::from(div(now, target)) << 16;
        let (root, exponent) =
            inverse_root(ratio, exponent - target_exponent + 2 * (part.left - 3));
        let gain = (shift(root, exponent + 1) >> 16) as i16;
        let noise = noise.map(|sample| ((i32::from(sample) * i32::from(gain)) >> 15) as i16);

        let mut noise = match part.gain {
            Some(gain) => noise.map(|sample| mul(sample, HIGH_GAINS[gain]).wrapping_mul(2)),
            None => {
                let gain = high_gain(without_low, part.silent);
                noise.map(|sample| mul(sample, gain))
            }
        };
        match &part.lines {
            Some(lines) => {
                let filter = lines::weaken(&lines::extend(lines), 29491);
                filter_noise(&filter, &mut noise, &mut self.high);
            }
            None => {
                let filter = lines::weaken(part.filter, 19661);
                filter_noise(&filter, &mut noise, &mut self.high[..ORDER]);
            }
        }
        let band: [i16; 31] = std::array::from_fn(|i| FROM_6K_TO_7K[i.min(30 - i)]);
        let noise = remove(&band, &noise.map(|sample| sample >> 2), &mut self.high_band);
        if part.highest {
            remove(&BELOW_7K, &noise, &mut self.high_end)
        } else {
            noise
        }
    }

    /// Forgets the lines of the highest notes that other bitrates do not have.
    pub fn forget_highest_lines(&mut self) {
        self.high[ORDER..].fill(0);
    }
}

impl TwoSteps {
    /// Removes everything below 50 Hz.
    fn remove_hum(&mut self, sample: i16) -> i16 {
        let [x1, x2] = self.input;
        self.input = [sample, x1];
        let parts = |y: i32| (i64::from(y >> 16), i64::from(y >> 1 & 0x7fff));
        let ((high1, low1), (high2, low2)) = (parts(self.output[0]), parts(self.output[1]));
        let low = (low2 * -8021 + low1 * 16211 + 8192) >> 14;
        let input = (i64::from(sample) - 2 * i64::from(x1) + i64::from(x2)) * 4053;
        let sum = low + 2 * (high2 * -8021 + high1 * 16211 + input);
        let y = (4 * sum).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        self.output = [y, self.output[0]];
        round(shift(y, 1))
    }

    /// Removes everything below 400 Hz.
    fn remove_low_notes(&mut self, sample: i16) -> i16 {
        let [x1, x2] = self.input;
        self.input = [sample, x1];
        let parts = |y: i32| (i64::from(y >> 16), i64::from(y >> 1 & 0x7fff));
        let ((high1, low1), (high2, low2)) = (parts(self.output[0]), parts(self.output[1]));
        let low = (low1 * 29280 + low2 * -14160 + 8192) >> 13;
        let input = (i64::from(sample) - 2 * i64::from(x1) + i64::from(x2)) * 915;
        let y = (low + 4 * (high1 * 29280 + high2 * -14160 + input)) as i32;
        self.output = [y, self.output[0]];
        (y.wrapping_add(0x8000) >> 16) as i16
    }
}

/// Dull sound, as in vowels, has less of the highest notes.
fn high_gain(sound: &[i16; PART], silent: bool) -> i16 {
    let energy = sound.iter().fold(1, |sum, &x| mac(sum, x, x));
    let likeness = sound.windows(2).fold(1, |sum, pair| mac(sum, pair[0], pair[1]));
    let room = room(energy);
    let (energy, likeness) = ((energy << room >> 16) as i16, (likeness << room >> 16) as i16);
    let gain = 32767 - if likeness > 0 { div(likeness, energy) } else { 0 };
    let gain = if silent { mul(gain, 20480).saturating_mul(2) } else { gain };
    gain.max(3277)
}

/// Gives noise the shape of the mouth. The newest sample of the memory comes first. Its end is for
/// filters with fewer lines.
fn filter_noise(filter: &[i16], noise: &mut [i16; HIGH_PART], last: &mut [i16]) {
    let room = room16(filter[0]) + 1;
    for sample in noise {
        let sum = (filter[1..].iter().zip(&*last))
            .fold(wide(*sample, filter[0] >> 1), |sum, (&factor, &last)| msu(sum, factor, last));
        *sample = round(shift(sum, room));
        last.rotate_right(1);
        last[0] = *sample;
    }
}

/// Filters notes out.
fn remove(
    filter: &[i16; 31],
    samples: &[i16; HIGH_PART],
    last: &mut [i16; 30],
) -> [i16; HIGH_PART] {
    let mut all = [0; 30 + HIGH_PART];
    all[..30].copy_from_slice(last);
    all[30..].copy_from_slice(samples);
    last.copy_from_slice(&all[HIGH_PART..]);
    std::array::from_fn(|i| {
        round(filter.iter().zip(&all[i..]).fold(0, |sum, (&factor, &x)| mac(sum, x, factor)))
    })
}
