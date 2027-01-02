//! How loud the repeated sound and the pulses are.

use super::tables::{GAINS_475, GAINS_HIGH, GAINS_LOW, PITCH_GAINS, PULSE_GAINS};
use super::{PART, R1020, R1220, R475, R515, R590, R670, R740, R795};
use crate::amr::fixed::*;

#[derive(Clone, Debug)]
pub struct Gains {
    /// The last changes of the gain of the pulses, in the two units that the bitrates need.
    changes: [i16; 4],
    changes_1220: [i16; 4],
    /// For packets that are missing.
    pitch: Last,
    pulses: Last,
}

/// The last five gains.
#[derive(Clone, Debug)]
struct Last {
    gains: [i16; 5],
    newest: i16,
    /// The last one of an intact packet.
    good: i16,
}

const LEAST: i16 = -14336;
const LEAST_1220: i16 = -2381;
/// The gain 1.
const ONE: i16 = 16384;

impl Last {
    /// The usual gain, but not more than the last one. It gets lower with each missing packet.
    fn usual(&self, factor: i16) -> i16 {
        mul(median(self.gains).min(self.newest), factor)
    }

    /// Remembers a gain. The first one after a missing packet must not be higher than the last.
    fn add(&mut self, gain: i16, missing: bool, was_missing: bool, limit: i16) -> i16 {
        let mut gain = gain;
        if !missing {
            if was_missing {
                gain = gain.min(self.good);
            }
            self.good = gain;
        }
        self.newest = gain.min(limit);
        self.gains.rotate_left(1);
        self.gains[4] = self.newest;
        gain
    }
}

/// The one in the middle of an odd number.
pub fn median<const N: usize>(mut values: [i16; N]) -> i16 {
    values.sort_unstable();
    values[N / 2]
}

impl Gains {
    pub fn new() -> Self {
        Gains {
            changes: [LEAST; 4],
            changes_1220: [LEAST_1220; 4],
            pitch: Last { gains: [1640; 5], newest: 0, good: ONE },
            pulses: Last { gains: [1; 5], newest: 0, good: 1 },
        }
    }

    /// Starts again, but the prediction goes on.
    pub fn forget(&mut self) {
        let (changes, changes_1220) = (self.changes, self.changes_1220);
        *self = Gains { changes, changes_1220, ..Gains::new() };
    }

    /// Goes on with the loudness of noise.
    pub fn set_noise(&mut self, change: i16) {
        self.changes = [change; 4];
        self.changes_1220 = [mul(change, 5443); 4];
    }

    fn push(&mut self, change_1220: i16, change: i16) {
        self.changes.rotate_right(1);
        self.changes[0] = change;
        self.changes_1220.rotate_right(1);
        self.changes_1220[0] = change_1220;
    }

    /// The gain of the pulses that is expected, as a logarithm.
    fn predict(&self, rate: usize, pulses: &[i16; PART]) -> (i16, i16) {
        let energy = energy(pulses);
        if rate == R1220 {
            let (whole, fraction) = logarithm(i32::from(round(energy)) * 52428);
            let energy = ((i32::from(whole) - 30) << 16) + (i32::from(fraction) << 1);
            let sum = (self.changes_1220.iter().zip([44, 37, 22, 12]))
                .fold(783741, |sum, (&change, factor)| mac(sum, change, factor));
            let gain = sum.saturating_sub(energy);
            return ((gain >> 17) as i16, (gain >> 2 & 0x7fff) as i16);
        }
        let (whole, fraction) = logarithm(energy);
        let mean = match rate {
            R670 => 32268 << 6,
            R740 => 32588 << 6,
            R795 => 17062 << 7,
            _ => 16678 << 7,
        };
        let energy = i32::from(whole) * -49320 + (((i32::from(fraction) * -24660) >> 15) << 1);
        let sum = (self.changes.iter().zip([5571, 4751, 2785, 1556]))
            .fold(shift(energy + mean, 10), |sum, (&change, factor)| mac(sum, change, factor));
        let gain = wide((sum >> 16) as i16, if rate == R740 { 5439 } else { 5443 }) >> 8;
        ((gain >> 16) as i16, (gain >> 1 & 0x7fff) as i16)
    }

    /// Reads the gain of the repeated sound, if it has its own code.
    pub fn read_pitch(&self, rate: usize, code: i16) -> i16 {
        let gain = PITCH_GAINS[code as usize];
        if rate == R1220 {
            gain & !3
        } else {
            gain
        }
    }

    /// Reads the gain of the pulses, if it has its own code.
    pub fn read_pulses(&mut self, rate: usize, code: i16, pulses: &[i16; PART]) -> i16 {
        let (whole, fraction) = self.predict(rate, pulses);
        let [factor, change_1220, change] = PULSE_GAINS[(code & 31) as usize];
        self.push(change_1220, change);
        if rate == R1220 {
            let gain = shift16(power(whole, fraction) as i16, 4);
            shift16(mul(gain, factor), 1)
        } else {
            let gain = wide(factor, power(14, fraction) as i16);
            (shift(gain, i32::from(whole) - 9) >> 16) as i16
        }
    }

    /// Reads both gains from one code. With 4.75 kbit/s the code is for two parts.
    pub fn read_both(
        &mut self,
        rate: usize,
        code: i16,
        pulses: &[i16; PART],
        second: bool,
    ) -> (i16, i16) {
        let code = code as usize;
        let [pitch, factor, change_1220, change] = match rate {
            R475 => {
                let [pitch, factor] = *GAINS_475[code][if second { 2.. } else { 0.. }]
                    .first_chunk()
                    .expect("there are four values");
                let (whole, fraction) = logarithm(factor.into());
                let whole = whole - 12;
                let change = round(shift(mul_parts(whole, fraction, 24660), 13));
                let change_1220 = shift_round(fraction.into(), 5) as i16;
                [pitch, factor, change_1220.saturating_add(shift16(whole, 10)), change]
            }
            R515 | R590 => GAINS_LOW[code],
            R670 | R740 | R1020 => GAINS_HIGH[code],
            _ => unreachable!("the other bitrates have two codes"),
        };
        let (whole, fraction) = self.predict(rate, pulses);
        self.push(change_1220, change);
        let gain = wide(factor, power(14, fraction) as i16);
        (pitch, (shift(gain, i32::from(whole) - 10) >> 16) as i16)
    }

    /// The gain of the repeated sound in a missing packet. `missing` is the number of them.
    pub fn guess_pitch(&self, missing: usize) -> i16 {
        self.pitch.usual([32767, 32112, 32112, 26214, 9830, 6553, 6553][missing])
    }

    /// The gain of the pulses in a missing packet.
    pub fn guess_pulses(&mut self, missing: usize) -> i16 {
        let mean = |changes: &[i16; 4], least: i16| {
            (changes.iter().fold(0i16, |sum, &x| sum.saturating_add(x)) >> 2).max(least)
        };
        self.push(mean(&self.changes_1220, LEAST_1220), mean(&self.changes, LEAST));
        self.pulses.usual(if missing == 6 { 22937 } else { 32112 })
    }

    pub fn add_pitch(&mut self, gain: i16, missing: bool, was_missing: bool) -> i16 {
        self.pitch.add(gain, missing, was_missing, ONE)
    }

    pub fn add_pulses(&mut self, gain: i16, missing: bool, was_missing: bool) -> i16 {
        self.pulses.add(gain, missing, was_missing, i16::MAX)
    }
}
