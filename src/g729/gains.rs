//! How loud the repeated sound and the pulses are.

use super::tables::{FACTORS_1, FACTORS_2, ORDER_1, ORDER_2};
use super::PART;
use crate::amr::fixed::*;

/// How much pulses are repeated, with 14 bits for the fraction.
pub const LEAST_REPEAT: i16 = 3277;
pub const MOST_REPEAT: i16 = 13017;

/// The lowest loudness that is remembered: -14 decibels, with 10 bits for the fraction.
const LEAST: i16 = -14 << 10;

#[derive(Clone, Debug)]
pub struct Gains {
    /// How wrong the guesses for the last four parts were, in decibels. The newest one comes first.
    past: [i16; 4],
    pitch: i16,
    pulses: i16,
}

impl Gains {
    pub fn new() -> Self {
        Gains { past: [LEAST; 4], pitch: 0, pulses: 0 }
    }

    /// The factor of the repeated sound with 14 bits for the fraction, and the one of the pulses with 1.
    pub fn next(&mut self, codes: [usize; 2], pulses: &[i16; PART]) -> (i16, i16) {
        let first = FACTORS_1[ORDER_1[codes[0]] as usize];
        let second = FACTORS_2[ORDER_2[codes[1]] as usize];
        self.pitch = first[0].saturating_add(second[0]);
        let factor = i32::from(first[1]) + i32::from(second[1]);

        // The loudness that the last parts let one guess, in decibels
        let (whole, fraction) = logarithm(energy(pulses));
        let mean = shift(mac(mul_parts(whole, fraction, -24660), 32588, 32), 10);
        let guess = (self.past.iter().zip([5571, 4751, 2785, 1556]))
            .fold(mean, |sum, (&past, factor)| mac(sum, past, factor));
        let guess = wide((guess >> 16) as i16, 5439) >> 8;
        let (whole, fraction) = ((guess >> 16) as i16, (guess >> 1 & 0x7fff) as i16);
        let product = wide(power(14, fraction) as i16, (factor >> 1) as i16);
        self.pulses = (shift(product, i32::from(whole) - 10) >> 16) as i16;

        let (whole, fraction) = logarithm(factor);
        let wrong = shift((i32::from(whole - 13) << 16) + 2 * i32::from(fraction), 13);
        self.remember(mul((wrong >> 16) as i16, 24660));
        (self.pitch, self.pulses)
    }

    /// The ones of a lost part, which get lower.
    pub fn lost(&mut self) -> (i16, i16) {
        self.pitch = mul(self.pitch, 29491).min(29491);
        self.pulses = mul(self.pulses, 32111);
        let mean = self.past.iter().map(|&past| i32::from(past)).sum::<i32>() >> 2;
        self.remember((mean as i16 - (4 << 10)).max(LEAST));
        (self.pitch, self.pulses)
    }

    fn remember(&mut self, wrong: i16) {
        self.past.rotate_right(1);
        self.past[0] = wrong;
    }
}
