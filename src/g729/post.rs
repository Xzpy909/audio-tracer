//! What makes speech clearer at the end, in the simpler way of Annex A.

use super::{FILTER, LONGEST, ORDER, PART};
use crate::amr::fixed::*;
use crate::amr::synthesize;

const HISTORY: usize = LONGEST as usize;

#[derive(Clone, Debug)]
pub struct PostFilter {
    /// The last samples before the filter.
    memory: [i16; ORDER],
    /// The last samples after the filter was taken back.
    rest: [i16; HISTORY],
    /// The last one of them after the repetition.
    last: i16,
    /// The last samples after the new filter.
    output: [i16; ORDER],
    /// With 12 bits for the fraction.
    loudness: i16,
    /// For the filter that takes out very low frequencies.
    low_input: [i16; 2],
    low_output: [i32; 2],
}

impl PostFilter {
    pub fn new() -> Self {
        PostFilter {
            memory: [0; ORDER],
            rest: [0; HISTORY],
            last: 0,
            output: [0; ORDER],
            loudness: 4096,
            low_input: [0; 2],
            low_output: [0; 2],
        }
    }

    pub fn apply(
        &mut self,
        filter: &[i16; FILTER],
        sound: &[i16; PART],
        lag: Option<i16>,
    ) -> [i16; PART] {
        let back = weaker(filter, 18022);
        let forth = weaker(filter, 22938);

        // Take most of the filter back
        let mut rest = [0; HISTORY + PART];
        rest[..HISTORY].copy_from_slice(&self.rest);
        let mut before = [0; ORDER + PART];
        before[..ORDER].copy_from_slice(&self.memory);
        before[ORDER..].copy_from_slice(sound);
        for (rest, samples) in rest[HISTORY..].iter_mut().zip(before.windows(FILTER)) {
            let sum = (samples.iter().rev().zip(&back))
                .fold(0, |sum, (&sample, &factor)| mac(sum, sample, factor));
            *rest = round(shift(sum, 3));
        }
        self.memory.copy_from_slice(&sound[PART - ORDER..]);
        self.rest.copy_from_slice(&rest[PART..]);

        let mut clear = [0; PART];
        clear.copy_from_slice(&rest[HISTORY..]);
        if let Some((lag, now, then)) = lag.and_then(|lag| repetition(&rest, lag)) {
            for (i, sample) in clear.iter_mut().enumerate() {
                *sample = mul(*sample, now).saturating_add(mul(rest[HISTORY + i - lag], then));
            }
        }

        // The two filters make the sound duller, so make it sharper first
        let tilt = tilt(&back, &forth);
        for sample in &mut clear {
            let last = std::mem::replace(&mut self.last, *sample);
            *sample = sample.saturating_sub(mul(tilt, last));
        }
        let mut output = [0; PART];
        synthesize(&forth, &clear, &mut output, &self.output);
        self.output.copy_from_slice(&output[PART - ORDER..]);
        self.keep_loudness(sound, &mut output);
        output.map(|sample| self.without_low(sample))
    }

    /// Makes the new sound as loud as the old one was. This changes slowly.
    fn keep_loudness(&mut self, old: &[i16; PART], new: &mut [i16; PART]) {
        let [old, loud] = [old, &*new].map(|sound| energy(&sound.map(|sample| sample >> 2)));
        if loud == 0 {
            self.loudness = 0;
            return;
        }
        let mut aim = 0;
        if old > 0 {
            let (old_room, room) = (room(old), room(loud) - 1);
            let ratio = div(round(shift(loud, room)), round(shift(old, old_room)));
            let ratio = shift(i32::from(ratio) << 7, old_room - room);
            let root = if ratio > 0 {
                let room = self::room(ratio);
                let (root, exponent) = inverse_root(ratio << room, 31 - room);
                shift(root, exponent - 1)
            } else {
                0x3fff_ffff
            };
            aim = mul(round(shift(root, 9)), 3276);
        }
        for sample in new {
            self.loudness = mul(self.loudness, 29491).saturating_add(aim);
            *sample = (shift(wide(*sample, self.loudness), 3) >> 16) as i16;
        }
    }

    /// Takes out frequencies below 100 Hz.
    fn without_low(&mut self, sample: i16) -> i16 {
        let [last, before] = self.low_output;
        let [last_input, input_before] = self.low_input;
        let sum = mul_long(last, 15836).saturating_add(mul_long(before, -7667));
        let sum = mac(mac(mac(sum, sample, 7699), last_input, -15398), input_before, 7699);
        let output = shift(sum, 2);
        self.low_input = [sample, last_input];
        self.low_output = [output, last];
        round(shift(output, 1))
    }
}

/// Makes each factor of a filter smaller than the one before.
fn weaker(filter: &[i16; FILTER], factor: i16) -> [i16; FILTER] {
    let product = |a: i16, b: i16| ((i32::from(a) * i32::from(b) + 0x4000) >> 15) as i16;
    let mut power = factor;
    let mut weaker = *filter;
    for factor_now in &mut weaker[1..] {
        *factor_now = product(*factor_now, power);
        power = product(power, factor);
    }
    weaker
}

/// Looks for the lag where the sound repeats best, and how much to take of now and then.
fn repetition(rest: &[i16; HISTORY + PART], lag: i16) -> Option<(usize, i16, i16)> {
    let quiet = rest.map(|sample| sample >> 2);
    let now = &quiet[HISTORY..];
    let product =
        |start, a: &[i16], b: &[i16]| a.iter().zip(b).fold(start, |sum, (&a, &b)| mac(sum, a, b));
    let then = |lag: usize| &quiet[HISTORY - lag..][..PART];
    let middle = lag.clamp(4, 140) as usize;
    let (mut lag, mut likeness) = (0, i32::MIN);
    for new in middle - 3..=middle + 3 {
        let sum = product(0, now, then(new));
        if sum > likeness {
            (lag, likeness) = (new, sum);
        }
    }
    let likeness = likeness.max(0);
    let energies = [product(1, then(lag), then(lag)), product(1, now, now)];
    let room = room(likeness.max(energies[0]).max(energies[1]));
    let [likeness, then, now] =
        [likeness, energies[0], energies[1]].map(|value| round(value << room));
    if wide(likeness, likeness) < wide(then, now) >> 1 {
        return None;
    }
    if likeness > then {
        return Some((lag, 21845, 10923));
    }
    let part = mul(likeness, 0x4000) >> 1;
    let part = div(part, part + (then >> 1));
    Some((lag, i16::MAX - part, part))
}

/// How dull the two filters make the sound.
fn tilt(back: &[i16; FILTER], forth: &[i16; FILTER]) -> i16 {
    let mut input = [0; 22];
    input[..FILTER].copy_from_slice(back);
    let mut answer = [0; 22];
    synthesize(forth, &input, &mut answer, &[0; ORDER]);
    let next = answer.windows(2).fold(0, |sum, pair| mac(sum, pair[0], pair[1]));
    let next = (next >> 16) as i16;
    if next <= 0 {
        return 0;
    }
    div(mul(next, 26214), (energy(&answer) >> 16) as i16)
}
