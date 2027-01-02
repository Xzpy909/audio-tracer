//! The pulses, which are what the repeated sound does not have.

use super::tables::{SPREAD_MUCH, SPREAD_SOME};
use super::PART;
use crate::bits::BitReader;
use crate::error::Result;

/// Up to six places of pulses in a track, each from 0 to 15. 16 is added for the other sign.
struct Places {
    all: [u8; 6],
    count: usize,
}

const MINUS: u32 = 16;

/// The code is as long as `bits` tells: each of the functions below takes its lowest bits only.
/// The places go from `from` to 2 to the power of `bits` more.
impl Places {
    fn push(&mut self, place: u32) {
        self.all[self.count] = place as u8;
        self.count += 1;
    }

    fn one(&mut self, code: u32, bits: u32, from: u32) {
        let place = (code & ((1 << bits) - 1)) + from;
        self.push(place + (code >> bits & 1) * MINUS);
    }

    /// The order of two pulses tells whether their signs differ.
    fn two(&mut self, code: u32, bits: u32, from: u32) {
        let mask = (1 << bits) - 1;
        let first = (code >> bits & mask) + from;
        let second = (code & mask) + from;
        let minus = code >> (2 * bits) & 1;
        let other = if second < first { 1 - minus } else { minus };
        self.push(first + minus * MINUS);
        self.push(second + other * MINUS);
    }

    /// Two of them are in the same half.
    fn three(&mut self, code: u32, bits: u32, from: u32) {
        let half = code >> (2 * bits - 1) & 1;
        self.two(code, bits - 1, from + (half << (bits - 1)));
        self.one(code >> (2 * bits), bits, from);
    }

    fn four_with_half(&mut self, code: u32, bits: u32, from: u32) {
        let half = code >> (2 * bits - 1) & 1;
        self.two(code, bits - 1, from + (half << (bits - 1)));
        self.two(code >> (2 * bits), bits, from);
    }

    /// The code tells how many are in each half.
    fn four(&mut self, code: u32, bits: u32, from: u32) {
        let less = bits - 1;
        let second = from + (1 << less);
        match code >> (4 * bits - 2) & 3 {
            0 => {
                let half = if code >> (4 * less + 1) & 1 == 1 { second } else { from };
                self.four_with_half(code, less, half);
            }
            1 => {
                self.one(code >> (3 * less + 1), less, from);
                self.three(code, less, second);
            }
            2 => {
                self.two(code >> (2 * less + 1), less, from);
                self.two(code, less, second);
            }
            _ => {
                self.three(code >> (less + 1), less, from);
                self.one(code, less, second);
            }
        }
    }

    fn five(&mut self, code: u32, bits: u32, from: u32) {
        let half = code >> (5 * bits - 1) & 1;
        self.three(code >> (2 * bits + 1), bits - 1, from + (half << (bits - 1)));
        self.two(code, bits, from);
    }

    fn six(&mut self, code: u32, bits: u32, from: u32) {
        let less = bits - 1;
        let second = from + (1 << less);
        let swapped = code >> (6 * bits - 5) & 1 == 1;
        let (most, rest) = if swapped { (second, from) } else { (from, second) };
        match code >> (6 * bits - 4) & 3 {
            kind @ 0..2 => {
                self.five(code >> bits, less, most);
                self.one(code, less, if kind == 0 { most } else { rest });
            }
            2 => {
                self.four(code >> (2 * less + 1), less, most);
                self.two(code, less, rest);
            }
            _ => {
                self.three(code >> (3 * less + 1), less, from);
                self.three(code, less, second);
            }
        }
    }
}

/// Reads the pulses of a part.
pub fn read(rate: usize, bits: &mut BitReader) -> Result<[i16; PART]> {
    let mut pulses = [0; PART];
    if rate == 0 {
        for track in 0..2 {
            let minus = bits.flag()?;
            pulses[bits.bits(5)? as usize * 2 + track] = if minus { -512 } else { 512 };
        }
        return Ok(pulses);
    }
    // How many pulses each track has, and the sizes of its code. The second part comes after the
    // first ones of all tracks.
    let tracks: [(u32, u32, u32); 4] = match rate {
        1 => [(1, 5, 0); 4],
        2 => [(2, 9, 0); 4],
        3 => [(3, 13, 0), (3, 13, 0), (2, 9, 0), (2, 9, 0)],
        4 => [(3, 13, 0); 4],
        5 => [(4, 2, 14); 4],
        6 => [(5, 10, 10), (5, 10, 10), (4, 2, 14), (4, 2, 14)],
        _ => [(6, 11, 11); 4],
    };
    let mut codes = [0; 4];
    for (code, (_, size, _)) in codes.iter_mut().zip(tracks) {
        *code = bits.bits(size)?;
    }
    for (track, (count, _, size)) in tracks.into_iter().enumerate() {
        let code = codes[track] << size | if size > 0 { bits.bits(size)? } else { 0 };
        let mut places = Places { all: [0; 6], count: 0 };
        match count {
            1 => places.one(code, 4, 0),
            2 => places.two(code, 4, 0),
            3 => places.three(code, 4, 0),
            4 => places.four(code, 4, 0),
            5 => places.five(code, 4, 0),
            _ => places.six(code, 4, 0),
        }
        for &place in &places.all[..places.count] {
            let to = &mut pulses[usize::from(place & 15) * 4 + track];
            *to += if u32::from(place) & MINUS == 0 { 512 } else { -512 };
        }
    }
    Ok(pulses)
}

/// Spreads the pulses if the sound has no clear pitch, as a few pulses would be heard.
#[derive(Clone, Debug)]
pub struct Spreader {
    last: usize,
    last_gain: i16,
    gains: [i16; 6],
}

impl Spreader {
    pub fn new() -> Self {
        Spreader { last: 0, last_gain: 0, gains: [0; 6] }
    }

    pub fn apply(&mut self, rate: usize, pulses: &mut [i16; PART], gain: i16, pitch_gain: i16) {
        /// From here on, sound has a pitch.
        const PITCH: i16 = 9830;
        let mut kind = match pitch_gain {
            ..PITCH => 0,
            PITCH..14746 => 1,
            _ => 2,
        };
        self.gains.rotate_right(1);
        self.gains[0] = pitch_gain;
        if gain.saturating_sub(self.last_gain) > self.last_gain.saturating_mul(2) {
            kind = (kind + 1).min(2);
        } else {
            if self.gains.iter().filter(|&&gain| gain < PITCH).count() > 2 {
                kind = 0;
            }
            if kind > self.last + 1 {
                kind -= 1;
            }
        }
        self.last = kind;
        self.last_gain = gain;

        let shape = match kind + rate.min(2) {
            0 => &SPREAD_MUCH,
            1 => &SPREAD_SOME,
            _ => return,
        };
        let mut all = [0i16; 2 * PART];
        for (place, &pulse) in pulses.iter().enumerate().filter(|(_, &pulse)| pulse != 0) {
            for (to, &size) in all[place..].iter_mut().zip(shape) {
                let product = (i32::from(pulse) * i32::from(size) + 0x4000) >> 15;
                *to = to.saturating_add(product as i16);
            }
        }
        *pulses = std::array::from_fn(|i| all[i].saturating_add(all[i + PART]));
    }
}
