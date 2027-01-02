//! Background noise, which is made up while nobody speaks.

use super::lines::{self, Lines};
use super::tables::{FIRST_LINES, MADE_UP, NOISE_LINES, ROOTS};
use super::{synthesize, Speech, FILTER, ORDER, PACKET, PART};
use crate::amr::fixed::*;
use crate::amr::pause::{Pause, State};

/// How many packets are remembered.
const HISTORY: usize = 8;

#[derive(Clone, Debug)]
pub struct Noise {
    pub pause: Pause,
    loudness: i16,
    old_loudness: i16,
    random: i32,
    lines: Lines,
    old_lines: Lines,
    line_history: [Lines; HISTORY],
    line_changes: [Lines; HISTORY],
    /// The mean gain of the filters.
    filter_gain: i16,
    loudness_history: [i16; HISTORY],
    newest: usize,
    adjustment: i16,
}

impl Noise {
    pub fn new() -> Self {
        let lines = [1384, 2077, 3420, 5108, 6742, 8122, 9863, 11092, 12714, 13701];
        Noise {
            pause: Pause::new(State::Noise),
            loudness: 3500,
            old_loudness: 3500,
            random: 0x7081_6958,
            lines: FIRST_LINES,
            old_lines: FIRST_LINES,
            line_history: [lines; HISTORY],
            line_changes: [[0; ORDER]; HISTORY],
            filter_gain: 0,
            loudness_history: [3500; HISTORY],
            newest: 0,
            adjustment: 0,
        }
    }

    /// Remembers speech, as noise can start with the same loudness.
    pub fn remember(&mut self, lines: &Lines, samples: &[i16; PACKET]) {
        self.newest = (self.newest + 1) % HISTORY;
        self.line_history[self.newest] = *lines;
        let (whole, fraction) = logarithm(energy(samples));
        let loudness = (whole << 10) + (fraction >> 5) - (7497 + 1024);
        self.loudness_history[self.newest] = loudness;
    }

    /// Starts from the last packets of speech.
    fn start_from_history(&mut self, rate: usize) {
        self.adjustment = ADJUSTMENTS[rate];
        let next = (self.newest + 1) % HISTORY;
        self.line_history[next] = self.line_history[self.newest];
        self.loudness_history[next] = self.loudness_history[self.newest];
        let loudness =
            self.loudness_history.iter().rev().fold(0i16, |sum, &x| sum.saturating_add(x >> 3));
        self.loudness = loudness.saturating_sub(self.adjustment);
        let mean: Lines = std::array::from_fn(|i| {
            (self.line_history.iter().map(|lines| i32::from(lines[i])).sum::<i32>() >> 3) as i16
        });
        self.lines = lines::cosines(&mean);
        for (changes, lines) in self.line_changes.iter_mut().zip(&self.line_history) {
            for i in 0..ORDER {
                let change = mul(lines[i].saturating_sub(mean[i]), CHANGES[i]);
                let size = match change.saturating_abs() {
                    size @ 656.. => (655 + ((size - 655) >> 2)).min(1310),
                    size => size,
                };
                changes[i] = if change < 0 { -size } else { size };
            }
        }
    }

    /// Makes noise. The codes are those of a packet that describes it.
    pub fn make(
        &mut self,
        state: State,
        rate: usize,
        codes: &[i16],
        speech: &mut Speech,
    ) -> ([i16; PACKET], [i16; FILTER]) {
        if self.pause.starts_from_speech() {
            self.start_from_history(rate);
        }
        if self.pause.describes {
            self.old_lines = self.lines;
            self.old_loudness = self.loudness;
            if self.pause.has_data {
                self.pause.set_pace();
                speech.lines.differences = NOISE_LINES[codes[0] as usize];
                let lines = speech.lines.read(rate, true, Some(&codes[1..4]));
                self.lines = lines::cosines(&lines);
                speech.lines.differences = [0; ORDER];
                self.loudness = match codes[4] {
                    0 => i16::MIN,
                    code => (code << 9) - 5120,
                };
                if self.pause.is_first() {
                    self.old_lines = self.lines;
                    self.old_loudness = self.loudness;
                }
            }
            speech.gains.set_noise(((self.loudness >> 1) - 9000).clamp(-14436, 0));
        }
        let step = (i32::from(ADJUSTMENTS[rate]) * 32 * 3277) >> 15;
        self.adjustment = mul(self.adjustment, 29491).saturating_add((step >> 5) as i16);

        // Goes from the last description to the new one.
        let place = self.pause.place(1);
        let rest = 16384 - place;
        let loudness = mac(wide(place, self.loudness), rest, self.old_loudness);
        let cosines: Lines = std::array::from_fn(|i| {
            let sum = mul(place, self.lines[i]).saturating_add(mul(rest, self.old_lines[i]));
            sum.saturating_mul(2)
        });

        // The lines move a bit, as they do in real noise.
        let amount = 4096 - mul(self.filter_gain.wrapping_sub(2457), 9830);
        let amount = if amount > 4095 { i16::MAX } else { amount.max(0) << 3 };
        let change = self.line_changes[self.random_bits(3)];
        let mut steady = lines::from_cosines(&cosines);
        let mut moving = steady;
        for (line, change) in moving.iter_mut().zip(change) {
            *line = line.saturating_add(mul(amount, change));
        }
        lines::keep_apart(&mut steady);
        lines::keep_apart(&mut moving);
        speech.lines.last = steady;
        let filter = lines::filter(&lines::cosines(&steady));
        let moving = lines::filter(&lines::cosines(&moving));

        // The gain of the filter must not change the loudness.
        let left =
            reflections(&filter).iter().fold(i16::MAX, |left, &r| mul(left, i16::MAX - mul(r, r)));
        let (whole, fraction) = logarithm(left.into());
        let gain = shift16(whole - 15, 12).saturating_add(fraction >> 3);
        let gain = 0i16.saturating_sub(gain) >> 1;
        self.filter_gain = mul(29491, self.filter_gain).saturating_add(mul(3277, gain));
        let level = (loudness >> 10)
            .saturating_add(4 << 16)
            .saturating_sub(i32::from(gain) << 4)
            .saturating_add(i32::from(self.adjustment) << 5);
        let level = power((level >> 16) as i16, (level >> 1 & 0x7fff) as i16) as i16;

        let mut samples = [0; PACKET];
        for part in samples.chunks_exact_mut(PART) {
            let mut pulses = [0; PART];
            for k in 0..10 {
                let place = self.random_bits(2) * 10 + k;
                let pulse = if self.random_bits(1) == 1 { 4096 } else { -4096 };
                pulses[place] = mul(level, pulse);
            }
            synthesize(&moving, &pulses, part, &speech.synthesis);
            speech.synthesis.copy_from_slice(&part[PART - ORDER..]);
        }

        if self.pause.fade(state) {
            self.old_lines = self.lines;
            self.old_loudness = self.loudness;
            self.loudness = self.loudness.saturating_sub(256);
        }
        (samples, filter)
    }

    fn random_bits(&mut self, count: u32) -> usize {
        (0..count).fold(0, |bits, _| {
            let bit = self.random & 1;
            let next = bit ^ self.random >> 28 & 1;
            self.random = self.random >> 1 | next << 30;
            bits << 1 | bit as usize
        })
    }
}

/// How much of the changes of each line stays.
const CHANGES: Lines = [20000, 20000, 20000, 20000, 20000, 18000, 16384, 8192, 0, 0];
/// The noise is a bit different for each bitrate.
const ADJUSTMENTS: [i16; 8] = [-1023, -878, -732, -586, -440, -294, -148, 0];

/// Turns the filter into reflections between tubes.
fn reflections(filter: &[i16; FILTER]) -> Lines {
    let mut all = [0; ORDER];
    let mut old: Lines = std::array::from_fn(|i| filter[i + 1]);
    for i in (0..ORDER).rev() {
        if old[i].saturating_abs() >= 4096 {
            return [0; ORDER];
        }
        all[i] = old[i] << 3;
        let left = i32::MAX - wide(all[i], all[i]);
        let room = room(left);
        let factor = div(16384, round(left << room));
        let mut new = [0; ORDER];
        for j in 0..i {
            let sum = msu(i32::from(old[j]) << 16, all[i], old[i - j - 1]);
            let value = shift_round(wide(factor, round(sum)), 15 - room);
            if value.saturating_abs() > 0x7fff {
                return [0; ORDER];
            }
            new[j] = value as i16;
        }
        old = new;
    }
    all
}

/// Makes up the codes of a missing packet.
pub fn make_up(random: &mut i16, sizes: &[u8]) -> [i16; super::CODES] {
    *random = random.wrapping_mul(31821).wrapping_add(13849);
    let start = (*random & 127) as usize;
    let mut codes = [0; super::CODES];
    for (i, (code, &size)) in codes.iter_mut().zip(sizes).enumerate() {
        *code = MADE_UP[start + i] & ((1 << size) - 1);
    }
    codes
}

/// The square root, and how far it has to be shifted to the right.
pub fn root(value: i32) -> (i32, i32) {
    if value <= 0 {
        return (0, 0);
    }
    let room = room(value) & !1;
    let value = value << room >> 10;
    let index = (value >> 15 & 63) as usize;
    let index = if index > 15 { index - 16 } else { index };
    (between(&ROOTS, index, (value & 0x7fff) as i16), room / 2)
}
