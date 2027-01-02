//! Pauses, where only the kind of noise is sent, and not in every packet.

use super::lines::{even_cosines, Line, Lines};
use super::tables::NOISE_LEVELS;
use super::{random, repeat, FILTER, PART};
use crate::amr::fixed::*;
use crate::bits::BitReader;
use crate::error::Result;

/// What is in a packet with a pause.
pub struct Codes {
    way: usize,
    first: usize,
    second: usize,
    level: usize,
}

impl Codes {
    pub fn read(packet: &[u8]) -> Result<Self> {
        let mut bits = BitReader::new(packet);
        let mut read = |count| bits.bits(count).map(|bits| bits as usize);
        Ok(Codes { way: read(1)?, first: read(5)?, second: read(4)?, level: read(5)? })
    }
}

pub enum Kind {
    Sent(Codes),
    NotSent,
    Lost,
}

const SEED: i16 = 11111;

#[derive(Clone, Debug)]
pub struct Noise {
    seed: i16,
    cosines: Line,
    /// The level that was sent, and the one that slowly follows it.
    sent: i16,
    level: i16,
    /// The energy of the last packet: a number, and how far to shift it to the left.
    energy: (i16, i32),
}

impl Noise {
    pub fn new() -> Self {
        Noise { seed: SEED, cosines: even_cosines(), sent: 0, level: 0, energy: (0, 0) }
    }

    /// Remembers what speech was like. There is none if the packet is lost.
    pub fn after_speech(&mut self, source: Option<&[i16]>) {
        self.seed = SEED;
        if let Some(source) = source {
            self.measure(source);
        }
    }

    /// Remembers how loud a packet was before the filter.
    pub fn measure(&mut self, source: &[i16]) {
        let energy = energy(source);
        let room = room(energy);
        self.energy = (round(energy << room), 16 - room);
    }

    /// Reads a packet and gives the filters of both halves.
    pub fn start(&mut self, kind: &Kind, lines: &mut Lines, first: bool) -> [[i16; FILTER]; 2] {
        if let Kind::Sent(codes) = kind {
            self.cosines = lines.noise(codes.way, codes.first, codes.second);
            self.sent = NOISE_LEVELS[codes.level];
        } else if first {
            // The packet with the noise got lost
            self.sent = NOISE_LEVELS[self.nearest_level()];
        }
        self.level = if first {
            self.sent
        } else {
            let part = |level: i16, factor: i32| ((i32::from(level) * factor + 4) >> 3) as i16;
            part(self.level, 7) + part(self.sent, 1)
        };
        lines.filters(self.cosines)
    }

    /// The level that is as loud as the last packet.
    fn nearest_level(&self) -> usize {
        let energy = mul_long(shift(self.energy.0.into(), self.energy.1), 410);
        let (whole, fraction) = logarithm(energy);
        let loudness = i32::from(whole << 10) + ((i32::from(fraction) + 16) >> 5);
        match loudness {
            ..-2721 => 0,
            22112.. => 31,
            // Steps of 4 decibels, then of 2
            -2721..=5101 => (((loudness + 3401) * 48) >> 16).max(0) as usize,
            _ => (((loudness - 340) * 386) >> 18) as usize - 1,
        }
    }

    /// Makes the noise of half a packet: a little repeated sound, random numbers and four pulses.
    pub fn part(&mut self, source: &mut [i16], start: usize) {
        let codes = [0; 3].map(|_: i32| random(&mut self.seed) as u16);
        let random: [i16; PART] = std::array::from_fn(|_| {
            let sum: i32 = (0..12).map(|_| i32::from(random(&mut self.seed))).sum();
            (sum >> 7) as i16
        });
        let part = &mut source[start..start + PART];
        if self.level == 0 {
            part.fill(0);
            return;
        }

        // The random numbers get half of the level
        let energy = energy(&random) >> 1;
        let room = room(energy);
        let (root, exponent) = inverse_root(energy << room, 31 - room);
        let root = shift(root, exponent - 1);
        let level = self.level.saturating_add(mul_round(self.level, 19043));
        let factor = mul_long(root, level);
        let room = self::room(factor);
        let factor = (factor << room >> 16) as i16;
        let random =
            random.map(|sample| shift_round(mul_round(sample, factor).into(), room - 14) as i16);

        let third = match codes[0] & 3 {
            0 => -1,
            2 => 1,
            _ => 0,
        };
        repeat(source, start, 40 + (codes[0] >> 2 & 63) as i16, third);
        let pitch = (codes[2] & 0x1fff) as i16;
        let part = &mut source[start..start + PART];
        for (sample, &random) in part.iter_mut().zip(&random) {
            *sample = round(shift(wide(*sample, pitch), 1)).saturating_add(random);
        }

        let places = [
            5 * (codes[0] >> 8 & 7),
            5 * (codes[0] >> 12 & 7) + 1,
            5 * (codes[1] & 7) + 2,
            5 * (codes[1] >> 5 & 7) + 3 + (codes[1] >> 4 & 1),
        ]
        .map(usize::from);
        let signs = [codes[0] >> 11, codes[0] >> 15, codes[1] >> 3, codes[1] >> 8].map(|sign| {
            if sign & 1 == 1 {
                1
            } else {
                -1
            }
        });
        let pulses = Pulses { places, signs };

        // How loud the pulses have to be for the right level
        let aim = wide((wide(self.level, 10) >> 4) as i16, self.level);
        let down = pulses.room(part);
        let quiet: [i16; PART] = std::array::from_fn(|i| part[i] >> down);
        let sum = pulses.sum(part, down) >> 1;
        let missing = (aim >> (1 + 2 * down)).saturating_sub(self::energy(&quiet));
        let root = mac(missing, sum, sum);
        let factor = if root >= 0 {
            solve(root, sum, down + 1)
        } else {
            // The repeated sound is too loud already
            part.copy_from_slice(&random);
            let down = pulses.room(part) + 1;
            let sum = pulses.sum(part, down);
            let missing = shift(mul_long(aim, 24576), 1 - 2 * down);
            solve(mac(missing, sum, sum), sum, down)
        };
        for (place, sign) in pulses.places.into_iter().zip(pulses.signs) {
            part[place] = add(part[place], sign * factor);
        }
    }
}

fn mul_round(a: i16, b: i16) -> i16 {
    ((i32::from(a) * i32::from(b) + 0x4000) >> 15) as i16
}

fn add(a: i16, b: i16) -> i16 {
    a.saturating_add(b)
}

struct Pulses {
    places: [usize; 4],
    signs: [i16; 4],
}

impl Pulses {
    /// How far to shift samples to the right so that they have 12 bits.
    fn room(&self, sound: &[i16]) -> i32 {
        let peak = sound.iter().map(|sample| sample.unsigned_abs().min(0x7fff)).max().unwrap_or(0);
        (4 - peak.leading_zeros() as i32).max(0)
    }

    /// The samples at the places of the pulses, with their signs.
    fn sum(&self, sound: &[i16], down: i32) -> i16 {
        (self.places.iter().zip(self.signs))
            .fold(0, |sum: i16, (&place, sign)| sum.saturating_add(sign * (sound[place] >> down)))
    }
}

/// The smaller solution of a quadratic equation.
fn solve(root: i32, sum: i16, down: i32) -> i16 {
    let root = (2 * (root >> 3).max(0).isqrt()).min(0x7fff) as i16;
    let solutions = [root.saturating_sub(sum), 0i16.saturating_sub(sum.saturating_add(root))];
    let smaller = if solutions[0].saturating_abs() <= solutions[1].saturating_abs() {
        solutions[0]
    } else {
        solutions[1]
    };
    let factor = if down >= 2 {
        shift16(smaller, down - 2)
    } else {
        shift_round(smaller.into(), 2 - down) as i16
    };
    factor.clamp(-5000, 5000)
}
