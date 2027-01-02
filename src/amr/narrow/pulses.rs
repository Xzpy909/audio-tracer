//! The pulses, which are what the repeated sound does not have.

use super::tables::{SPREAD_MUCH, SPREAD_MUCH_795, SPREAD_SOME, SPREAD_SOME_795};
use super::{PART, R1020, R1220, R475, R515, R590, R670, R740, R795};
use crate::amr::fixed::*;

/// The codes of eight places, in which neighbours differ in one bit only.
const PLACES: [usize; 8] = [0, 1, 3, 2, 5, 6, 4, 7];

/// Reads the pulses of a part.
pub fn read(rate: usize, part: usize, codes: &[i16]) -> [i16; PART] {
    match rate {
        R1020 => return eight(codes),
        R1220 => return ten(codes),
        _ => {}
    }
    let code = codes[0] as usize;
    let bits = |from: usize, count: usize| code >> from & ((1 << count) - 1);
    let mut all = [0; 4];
    let places = match rate {
        R475 | R515 => {
            // Where the two pulses start, for each part and both kinds.
            let start = [[0, 2, 0, 3, 0, 2, 0, 3], [1, 3, 2, 4, 1, 4, 1, 4]][bits(6, 1)];
            all[0] = bits(0, 3) * 5 + start[2 * part];
            all[1] = bits(3, 3) * 5 + start[2 * part + 1];
            &all[..2]
        }
        R590 => {
            all[0] = bits(1, 3) * 5 + bits(0, 1) * 2 + 1;
            all[1] = bits(6, 3) * 5 + [0, 1, 2, 4][bits(4, 2)];
            &all[..2]
        }
        R670 => {
            all[0] = bits(0, 3) * 5;
            all[1] = bits(4, 3) * 5 + bits(3, 1) * 2 + 1;
            all[2] = bits(8, 3) * 5 + bits(7, 1) * 2 + 2;
            &all[..3]
        }
        R740 | R795 => {
            all[0] = PLACES[bits(0, 3)] * 5;
            all[1] = PLACES[bits(3, 3)] * 5 + 1;
            all[2] = PLACES[bits(6, 3)] * 5 + 2;
            all[3] = PLACES[bits(10, 3)] * 5 + 3 + bits(9, 1);
            &all[..]
        }
        _ => unreachable!("the other bitrates have more pulses"),
    };
    let mut pulses = [0; PART];
    for (i, &place) in places.iter().enumerate() {
        pulses[place] = if codes[1] >> i & 1 == 1 { 8191 } else { -8192 };
    }
    pulses
}

/// Places two pulses. The second has the other sign if it comes before the first.
fn add_pair(pulses: &mut [i16; PART], first: usize, second: usize, minus: bool, size: i16) {
    let size = if minus { -size } else { size };
    if first < PART {
        pulses[first] = size;
    }
    if second < PART {
        pulses[second] += if second < first { -size } else { size };
    }
}

fn ten(codes: &[i16]) -> [i16; PART] {
    let mut pulses = [0; PART];
    for track in 0..5 {
        let place = |code: i16| PLACES[(code & 7) as usize] * 5 + track;
        let (first, second) = (codes[track], codes[track + 5]);
        add_pair(&mut pulses, place(first), place(second), first & 8 != 0, 4096);
    }
    pulses
}

fn eight(codes: &[i16]) -> [i16; PART] {
    // Three places with ten values each are in ten bits: their upper parts as one number, and
    // their lowest bits.
    let three = |code: i16| {
        let (upper, lower) = ((code as usize >> 3).min(124), code as usize & 7);
        let part = upper % 25;
        [part % 5 * 2 + (lower & 1), part / 5 * 2 + (lower >> 1 & 1), upper / 25 * 2 + (lower >> 2)]
    };
    let [a, e, b] = three(codes[4]);
    let [c, g, f] = three(codes[5]);
    // The last two places are in seven bits.
    let (upper, lower) = (codes[6] as usize >> 2, codes[6] as usize & 3);
    let upper = (upper * 25 + 12) >> 5;
    let part = if upper / 5 % 2 == 1 { 4 - upper % 5 } else { upper % 5 };
    let (d, h) = (part * 2 + (lower & 1), upper / 5 * 2 + (lower >> 1));

    let mut pulses = [0; PART];
    for (track, [first, second]) in [[a, e], [b, f], [c, g], [d, h]].into_iter().enumerate() {
        let place = |place: usize| place * 4 + track;
        add_pair(&mut pulses, place(first), place(second), codes[track] != 0, 8191);
    }
    pulses
}

/// Spreads the pulses if the sound has no clear pitch, as a few pulses would be heard.
#[derive(Clone, Debug)]
pub struct Spreader {
    gains: [i16; 5],
    last: usize,
    last_gain: i16,
    /// The parts since the pulses got loud.
    onset: u8,
}

impl Spreader {
    pub fn new() -> Self {
        Spreader { gains: [0; 5], last: 0, last_gain: 0, onset: 0 }
    }

    /// Takes the gains of the pulses and of the repeated sound. `always` spreads as much as possible.
    pub fn apply(
        &mut self,
        rate: usize,
        pulses: &mut [i16; PART],
        gain: i16,
        pitch_gain: i16,
        always: bool,
    ) {
        /// From here on, sound has a pitch.
        const PITCH: i16 = 9830;
        self.gains.rotate_right(1);
        self.gains[0] = pitch_gain;
        let mut kind = match pitch_gain {
            ..=PITCH => 0,
            9831..14746 => 1,
            _ => 2,
        };
        if gain > round(shift(wide(self.last_gain, 16384), 2)) {
            self.onset = 2;
        } else {
            self.onset = self.onset.saturating_sub(1);
        }
        if self.onset == 0 {
            if self.gains.iter().filter(|&&gain| gain < PITCH).count() > 2 {
                kind = 0;
            }
            kind = if kind > self.last + 1 { kind - 1 } else { kind };
        } else if kind < 2 {
            kind += 1;
        }
        if gain < 10 {
            kind = 2;
        }
        if always {
            kind = 0;
        }
        self.last = kind;
        self.last_gain = gain;

        let shape = match (kind, rate) {
            (2.., _) | (_, R740 | R1020 | R1220) => return,
            (0, R795) => &SPREAD_MUCH_795,
            (_, R795) => &SPREAD_SOME_795,
            (0, _) => &SPREAD_MUCH,
            _ => &SPREAD_SOME,
        };
        let old = std::mem::replace(pulses, [0; PART]);
        for (place, &pulse) in old.iter().enumerate().filter(|(_, &pulse)| pulse != 0) {
            for (i, &size) in shape.iter().enumerate() {
                let to = &mut pulses[(place + i) % PART];
                *to = to.saturating_add(mul(pulse, size));
            }
        }
    }
}
