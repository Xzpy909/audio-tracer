//! How loud the repeated sound and the pulses are.

use super::tables::{
    GAINS_HIGH, GAINS_LOW, PITCH_DOWN, PITCH_DOWN_LOST, PULSES_DOWN, PULSES_DOWN_LOST,
};
use super::{loudness, PART};
use crate::amr::fixed::*;

#[derive(Clone, Debug)]
pub struct Gains {
    /// The last changes of the gain of the pulses.
    changes: [i16; 4],
    last: i16,
    /// The last five of both, where damaged packets have a guess.
    pitch: [i16; 5],
    pulses: [i16; 5],
    /// The same of intact packets only.
    pub good_pitch: [i16; 5],
}

/// What is known about damaged packets.
#[derive(Clone, Copy, Debug)]
pub struct Damage {
    /// Whether nothing of the packet can be used.
    pub lost: bool,
    /// How many were damaged, up to 6.
    pub count: usize,
    /// The packets since somebody spoke.
    pub silent: i16,
}

fn push<const N: usize>(values: &mut [i16; N], value: i16) {
    values.rotate_left(1);
    values[N - 1] = value;
}

/// The one in the middle of five.
fn median(mut values: [i16; 5]) -> i16 {
    values.sort_unstable();
    values[2]
}

impl Gains {
    pub fn new() -> Self {
        Gains { changes: [-14336; 4], last: 0, pitch: [0; 5], pulses: [0; 5], good_pitch: [0; 5] }
    }

    /// One divided by the loudness of the pulses.
    fn norm(pulses: &[i16; PART]) -> i16 {
        let (energy, exponent) = loudness(pulses);
        let (root, exponent) = inverse_root(energy, exponent - 24);
        (shift(root, exponent - 3) >> 16) as i16
    }

    /// Gives the gains of the repeated sound and of the pulses for a damaged packet.
    pub fn guess(&mut self, damage: Damage, pulses: &[i16; PART]) -> (i16, i32) {
        let (pitch_down, pulses_down) = if damage.lost {
            (PITCH_DOWN_LOST[damage.count], PULSES_DOWN_LOST[damage.count])
        } else {
            (PITCH_DOWN[damage.count], PULSES_DOWN[damage.count])
        };
        let pitch = median(self.pitch).min(15565);
        let mut gain = median(self.pulses);
        if damage.silent <= 2 {
            gain = mul(pulses_down, gain);
        }
        let mean = self.changes.iter().map(|&x| i32::from(x)).sum::<i32>() >> 2;
        self.changes.rotate_right(1);
        self.changes[0] = (mean as i16).saturating_sub(3072).max(-14336);
        push(&mut self.pulses, gain);
        push(&mut self.pitch, pitch);
        (mul(pitch_down, pitch), wide(gain, Self::norm(pulses)))
    }

    /// Reads the gains.
    pub fn read(
        &mut self,
        low: bool,
        code: usize,
        was_damaged: bool,
        pulses: &[i16; PART],
    ) -> (i16, i32) {
        let expected = (self.changes.iter().zip([4096, 3277, 2458, 1638]))
            .fold(30 << 24, |sum, (&change, factor)| mac(sum, factor, change));
        let expected = ((expected >> 16) * 5443) >> 7;
        let gain = power(14, (expected >> 1 & 0x7fff) as i16) as i16;

        let [pitch, factor] = if low { GAINS_LOW[code] } else { GAINS_HIGH[code] };
        let mut gain = shift(wide(factor, gain), (expected >> 16) - 10);
        if was_damaged {
            let most = wide(self.last, 5120);
            if gain > most && gain > 6_553_600 {
                gain = most;
            }
        }
        self.last = round(shift(gain, 3));
        push(&mut self.pulses, self.last);
        push(&mut self.pitch, pitch);
        push(&mut self.good_pitch, pitch);

        let (whole, fraction) = logarithm(factor.into());
        let change = mul_wrapping(whole - 11, fraction, 24660) >> 3;
        self.changes.rotate_right(1);
        self.changes[0] = change as i16;
        let (high, low) = ((gain >> 16) as i16, (gain >> 1 & 0x7fff) as i16);
        (pitch, shift(mul_wrapping(high, low, Self::norm(pulses)), 3))
    }
}

/// Like [`mul_parts`], but without limits.
fn mul_wrapping(high: i16, low: i16, factor: i16) -> i32 {
    let (high, low, factor) = (i32::from(high), i32::from(low), i32::from(factor));
    (high * factor).wrapping_add((low * factor) >> 15) << 1
}
